use flate2::read::ZlibDecoder;
use std::collections::HashSet;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

pub const HEADER_SIZE: usize = 0x40;
pub const KEY_BLOB_SIZE: usize = 0x10F4;
pub const KEY_TABLE_OFFSET: usize = 0x066E_4940;
pub const KEY_COUNT: usize = 22;
pub const TABLES_SIZE: usize = 0x5000;

pub const TAG_IV: [u8; 16] =
    [0xC1, 0x7A, 0xAD, 0x4C, 0x53, 0xD6, 0x0E, 0xFA, 0xD6, 0x01, 0xD6, 0xAE, 0xBA, 0x5F, 0xC6, 0x0E];

const RECORDS_COL: u64 = 0x33F7_0DFA_F2C5_0989;
const NAME_HASHES_COL: u64 = 0xB707_6B62_45D3_5FB5;
const COMPACT_COL: u64 = 0xBA18_0AFB_232D_1B4B;
const COLUMN_IDS: [u64; 8] = [
    RECORDS_COL,
    NAME_HASHES_COL,
    COMPACT_COL,
    0x73BC_B72D_CE74_F11F,
    0xE0C1_2D7A_5D48_84C5,
    0xB6F5_BDB2_C66D_A2E9,
    0x2860_30A3_58A7_89FB,
    0x9045_6C0F_BC4D_5746,
];

pub fn joaat(name: &str) -> u32 {
    let mut h: u32 = 0;
    for b in name.bytes() {
        h = h.wrapping_add(b as u32);
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h.wrapping_add(h << 15)
}

pub struct Crypto {
    pub tables_offset: usize,
    tables: Vec<u8>,
    keys: Vec<[u8; KEY_BLOB_SIZE]>,
}

impl Crypto {
    pub fn from_game_dir(game_dir: &Path) -> Result<Self, String> {
        let exe_path = game_dir.join("game_scarlett_master.exe");
        let appdata_path = game_dir.join("appdata0.rpf");
        let mut exe = File::open(&exe_path).map_err(|e| format!("{}: {e}", exe_path.display()))?;
        let appdata = std::fs::read(&appdata_path).map_err(|e| format!("{}: {e}", appdata_path.display()))?;

        // Read the 22 key blobs at KEY_TABLE_OFFSET (key 0 has 32 extra bytes after it, so key 1+ sits at
        // KEY_TABLE_OFFSET + index * KEY_STRIDE + 0x20? Wait: forge9 doc says after key 0 there are 44 bytes instead of 12,
        // meaning stride for index 1..21 could be shifted by +0x20 OR keys 1..21 sit at KEY_STRIDE + 0x20. Let's scan by magic!)
        exe.seek(SeekFrom::Start(0x05F3_FE00)).map_err(|e| e.to_string())?;
        let mut rdata = vec![0u8; 0x008A_0E00];
        exe.read_exact(&mut rdata).map_err(|e| e.to_string())?;

        let magics: [[u8; 4]; 7] = [
            [0x8E, 0x9B, 0x3B, 0x4E],
            [0x5D, 0xCE, 0x18, 0x27],
            [0x7E, 0x53, 0x31, 0x41],
            [0x50, 0x4F, 0x86, 0x5E],
            [0x44, 0xAB, 0x24, 0x6F],
            [0xFB, 0x4B, 0xF4, 0x3F],
            [0xAA, 0x38, 0xAA, 0x57],
        ];
        let mut keys = Vec::new();
        let start = KEY_TABLE_OFFSET - 0x05F3_FE00;
        let mut pos = start;
        while keys.len() < KEY_COUNT && pos + KEY_BLOB_SIZE <= rdata.len() {
            if magics.iter().any(|m| rdata[pos..pos + 4] == *m) {
                let mut blob = [0u8; KEY_BLOB_SIZE];
                blob.copy_from_slice(&rdata[pos..pos + KEY_BLOB_SIZE]);
                keys.push(blob);
                pos += KEY_BLOB_SIZE;
            } else {
                pos += 4;
            }
        }
        if keys.len() != KEY_COUNT {
            return Err(format!("expected {KEY_COUNT} key blobs, found {}", keys.len()));
        }

        // Find candidate 0x1000 S-box + 0x4000 T-table blocks in .rdata and test against appdata0.rpf.
        let mut i = 0usize;
        while i + TABLES_SIZE <= rdata.len() {
            if is_perm(&rdata[i..i + 256]) && (1..16).all(|k| is_perm(&rdata[i + k * 256..i + (k + 1) * 256])) {
                let tables = rdata[i..i + TABLES_SIZE].to_vec();
                let cand = Crypto { tables_offset: 0x05F3_FE00 + i, tables, keys: keys.clone() };
                if Archive::open(&appdata, &cand).is_ok_and(|a| !a.entries.is_empty()) {
                    return Ok(cand);
                }
                i += TABLES_SIZE;
                continue;
            }
            i += 16;
        }
        Err("could not locate RPF9 tables in .rdata".into())
    }

    pub fn key_count(&self) -> usize {
        self.keys.len()
    }

    pub fn schedule(&self, index: usize) -> KeySchedule<'_> {
        let blob = &self.keys[index];
        let mut round_keys = [0u32; 60];
        for (i, rk) in round_keys.iter_mut().enumerate() {
            let o = 4 + i * 4;
            *rk = u32::from_le_bytes([blob[o], blob[o + 1], blob[o + 2], blob[o + 3]]);
        }
        KeySchedule { round_keys, sboxes: &blob[4 + 0xF0..4 + 0x10F0], tables: &self.tables }
    }
}

fn is_perm(b: &[u8]) -> bool {
    let mut seen = [false; 256];
    for &v in b {
        if seen[v as usize] {
            return false;
        }
        seen[v as usize] = true;
    }
    true
}

pub struct KeySchedule<'a> {
    round_keys: [u32; 60],
    sboxes: &'a [u8],
    tables: &'a [u8],
}

impl<'a> KeySchedule<'a> {
    #[inline]
    fn sbox(&self, table: usize, value: u8) -> u8 {
        self.tables[table * 0x100 + value as usize]
    }

    #[inline]
    fn ttable(&self, table: usize, value: usize) -> u32 {
        let at = 0x1000 + table * 0x400 + value * 4;
        u32::from_le_bytes(self.tables[at..at + 4].try_into().unwrap())
    }

    pub fn decrypt_block(&self, input: &[u8; 16]) -> [u8; 16] {
        let rk = &self.round_keys;
        let mut w5 = u32::from_be_bytes([
            self.sbox(0, input[0]),
            self.sbox(1, input[1]),
            self.sbox(2, input[2]),
            self.sbox(3, input[3]),
        ]) ^ rk[0];
        let mut w6 = u32::from_be_bytes([
            self.sbox(4, input[4]),
            self.sbox(5, input[5]),
            self.sbox(6, input[6]),
            self.sbox(7, input[7]),
        ]) ^ rk[1];
        let mut w13 = u32::from_be_bytes([
            self.sbox(8, input[8]),
            self.sbox(9, input[9]),
            self.sbox(10, input[10]),
            self.sbox(11, input[11]),
        ]) ^ rk[2];
        let mut w4 = u32::from_be_bytes([
            self.sbox(12, input[12]),
            self.sbox(13, input[13]),
            self.sbox(14, input[14]),
            self.sbox(15, input[15]),
        ]) ^ rk[3];

        let mut rk_at = 5;
        let mut round = 0u32;
        let (mut w7, mut w9, mut w8, mut w10);
        let (mut b1, mut b2, mut b3);
        loop {
            w7 = self.ttable(10, ((w13 >> 8) & 0xff) as usize)
                ^ self.ttable(13, ((w4 >> 16) & 0xff) as usize)
                ^ self.ttable(0, (w5 >> 24) as usize)
                ^ self.ttable(7, (w6 & 0xff) as usize)
                ^ rk[rk_at - 1];
            w9 = self.ttable(1, ((w5 >> 16) & 0xff) as usize)
                ^ self.ttable(14, ((w4 >> 8) & 0xff) as usize)
                ^ self.ttable(4, (w6 >> 24) as usize)
                ^ self.ttable(11, (w13 & 0xff) as usize)
                ^ rk[rk_at];
            w8 = self.ttable(5, ((w6 >> 16) & 0xff) as usize)
                ^ self.ttable(2, ((w5 >> 8) & 0xff) as usize)
                ^ self.ttable(8, (w13 >> 24) as usize)
                ^ self.ttable(15, (w4 & 0xff) as usize)
                ^ rk[rk_at + 1];
            w10 = self.ttable(9, ((w13 >> 16) & 0xff) as usize)
                ^ self.ttable(6, ((w6 >> 8) & 0xff) as usize)
                ^ self.ttable(12, (w4 >> 24) as usize)
                ^ self.ttable(3, (w5 & 0xff) as usize)
                ^ rk[rk_at + 2];
            b1 = ((w7 >> 16) & 0xff) as u8;
            b2 = ((w10 >> 8) & 0xff) as u8;
            b3 = ((w9 >> 16) & 0xff) as u8;
            if round == 0x0C {
                break;
            }
            round += 2;
            w5 = self.ttable(10, ((w8 >> 8) & 0xff) as usize)
                ^ self.ttable(13, ((w10 >> 16) & 0xff) as usize)
                ^ self.ttable(0, (w7 >> 24) as usize)
                ^ self.ttable(7, (w9 & 0xff) as usize)
                ^ rk[rk_at + 3];
            w6 = self.ttable(1, b1 as usize)
                ^ self.ttable(14, b2 as usize)
                ^ self.ttable(4, (w9 >> 24) as usize)
                ^ self.ttable(11, (w8 & 0xff) as usize)
                ^ rk[rk_at + 4];
            w13 = self.ttable(2, ((w7 >> 8) & 0xff) as usize)
                ^ self.ttable(5, b3 as usize)
                ^ self.ttable(8, (w8 >> 24) as usize)
                ^ self.ttable(15, (w10 & 0xff) as usize)
                ^ rk[rk_at + 5];
            w4 = self.ttable(6, ((w9 >> 8) & 0xff) as usize)
                ^ self.ttable(9, ((w8 >> 16) & 0xff) as usize)
                ^ self.ttable(12, (w10 >> 24) as usize)
                ^ self.ttable(3, (w7 & 0xff) as usize)
                ^ rk[rk_at + 6];
            rk_at += 8;
        }

        let indexes = [
            (w7 >> 24) as u8,
            ((w10 >> 16) & 0xff) as u8,
            ((w8 >> 8) & 0xff) as u8,
            w9 as u8,
            (w9 >> 24) as u8,
            b1,
            b2,
            w8 as u8,
            (w8 >> 24) as u8,
            b3,
            ((w7 >> 8) & 0xff) as u8,
            w10 as u8,
            (w10 >> 24) as u8,
            ((w8 >> 16) & 0xff) as u8,
            ((w9 >> 8) & 0xff) as u8,
            w7 as u8,
        ];
        let mut out = [0u8; 16];
        for (i, idx) in indexes.into_iter().enumerate() {
            out[i] = self.sboxes[i * 0x100 + idx as usize];
        }
        out
    }

    pub fn decrypt_cbc(&self, data: &mut [u8], iv: &[u8; 16]) {
        let mut prev = *iv;
        for block in data.as_chunks_mut::<16>().0 {
            let input = *block;
            let mut plain = self.decrypt_block(&input);
            for (p, pv) in plain.iter_mut().zip(prev.iter()) {
                *p ^= *pv;
            }
            prev = input;
            *block = plain;
        }
    }
}

#[derive(Debug, Clone)]
pub struct Header {
    pub payload_start: u32,
    pub trailer_size: u32,
    pub entry_count: u32,
    #[expect(dead_code)]
    pub key_id: u32,
    #[expect(dead_code)]
    pub flags: u32,
}

impl Header {
    pub fn parse(data: &[u8]) -> Result<Self, String> {
        if data.len() < HEADER_SIZE || &data[0..4] != b"9FPR" {
            return Err("not an RPF9 archive".into());
        }
        let u32_at = |o: usize| u32::from_le_bytes(data[o..o + 4].try_into().unwrap());
        Ok(Header {
            payload_start: u32_at(0x04),
            trailer_size: u32_at(0x0C),
            entry_count: u32_at(0x24),
            key_id: u32_at(0x28),
            flags: u32_at(0x2C),
        })
    }
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub index: usize,
    pub offset: u64,
    pub size: u64,
    pub decoded_size: Option<u64>,
    pub flags: u32,
    pub name_hash: Option<u32>,
}

impl Entry {
    pub fn is_zlib(&self, data: &[u8]) -> bool {
        let off = self.offset as usize;
        data.get(off..off + 2).is_some_and(zlib_head)
    }

    pub fn raw_len(&self) -> u64 {
        self.decoded_size.filter(|d| d.next_multiple_of(16) == self.size).unwrap_or(self.size)
    }
}

pub fn zlib_head(data: &[u8]) -> bool {
    data.len() >= 2 && data[0] == 0x78 && u16::from_be_bytes([data[0], data[1]]).is_multiple_of(31)
}

fn column(plain: &[u8], id: u64) -> Option<(usize, usize, u64)> {
    let at = plain.windows(8).position(|w| w == id.to_le_bytes())?;
    let d = plain.get(at + 8..at + 24)?;
    let word = |o: usize| u32::from_le_bytes(d[o..o + 4].try_into().unwrap()) as usize;
    Some((word(0), word(4), u64::from_le_bytes(d[8..16].try_into().unwrap())))
}

fn decode_record(b: &[u8]) -> Option<(u64, u32, u64, u64)> {
    if b.len() < 24 {
        return None;
    }
    let word = |at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap());
    let quad = |at: usize| u64::from_le_bytes(b[at..at + 8].try_into().unwrap());
    let (units, flags, stored) = (word(0), word(4), quad(8));
    let offset = (u64::from(units) | u64::from(flags & 1) << 32) * 16;
    (units != 0 && stored != 0).then(|| (offset, flags & !1, stored.saturating_mul(16), quad(16)))
}

fn decode_wide(b: &[u8], stride: usize) -> Option<(u64, u32, u64, u64)> {
    if b.len() < stride || stride < 32 {
        return None;
    }
    let quad = |at: usize| u64::from_le_bytes(b[at..at + 8].try_into().unwrap());
    let (units, stored) = (quad(0), quad(16));
    let flags = quad(8) as u32;
    (units != 0 && stored != 0).then(|| (units * 16, flags, stored.saturating_mul(16), quad(24)))
}

fn detect_records(plain: &[u8], data_start: u64, end: u64, declared: usize) -> Option<(usize, usize, usize)> {
    let (count, rec_off, col_stride) = column(plain, RECORDS_COL).unwrap_or((declared, 0, 24u64));
    let stride = (col_stride as usize).max(24);
    if count == 0 {
        return None;
    }
    let dir_end = COLUMN_IDS
        .iter()
        .filter_map(|id| plain.windows(8).position(|w| w == id.to_le_bytes()))
        .max()
        .map_or(0, |a| a + 24);
    let wide = stride > 24;
    let valid = |s: usize| {
        let mut spans = Vec::with_capacity(count);
        for i in 0..count {
            let rec = &plain[s + i * stride..];
            let (offset, _, stored, decoded) = if wide { decode_wide(rec, stride)? } else { decode_record(rec)? };
            if offset < data_start || offset.saturating_add(stored) > end || decoded >> 32 != 0 {
                return None;
            }
            spans.push((offset, stored));
        }
        spans.sort_unstable();
        spans.windows(2).all(|w| w[0] == w[1] || w[0].0 + w[0].1 <= w[1].0).then_some(())
    };
    ((dir_end + rec_off).next_multiple_of(8)..)
        .step_by(8)
        .take_while(|&s| s + count * stride <= plain.len())
        .find(|&s| valid(s).is_some())
        .map(|s| (s, count, stride))
}

fn detect_compact(plain: &[u8], data: &[u8], data_start: u64) -> Option<(usize, usize)> {
    let dir = plain.windows(8).position(|w| w == COMPACT_COL.to_le_bytes())?;
    let count = u32::from_le_bytes(plain.get(dir + 8..dir + 12)?.try_into().unwrap()) as usize;
    let valid = |at: usize| {
        let blocks = u32::from_le_bytes(plain[at + 8..at + 12].try_into().unwrap()) as u64;
        let units = u32::from_le_bytes(plain[at + 12..at + 16].try_into().unwrap()) as u64;
        let (start, end) = (units * 16, (units + blocks) * 16);
        blocks > 1
            && start >= data_start
            && end <= data.len() as u64
            && data[start as usize..(start + 16) as usize].iter().all(|&b| b == 0)
    };
    ((dir + 24).next_multiple_of(8)..)
        .step_by(8)
        .take_while(|&s| s + count * 20 <= plain.len())
        .find(|&s| (0..count).all(|i| valid(s + i * 20)))
        .map(|s| (s, count))
}

pub struct Archive<'a> {
    pub data: &'a [u8],
    #[expect(dead_code)]
    pub header: Header,
    pub entries: Vec<Entry>,
    pub key_index: usize,
}

impl<'a> Archive<'a> {
    /// Opens an RPF9 archive mapped/held in memory; for huge files (>4GB), pass the file header + TOC + check
    /// `open_file` below.
    pub fn open(data: &'a [u8], crypto: &Crypto) -> Result<Self, String> {
        let header = Header::parse(data)?;
        let end = header.payload_start as usize;
        if end > data.len() || end <= HEADER_SIZE {
            return Err(format!("payload_start {end:#x} out of bounds"));
        }
        let ciphertext = &data[HEADER_SIZE..end];
        let declared = header.entry_count as usize;
        let archive_end = (data.len() as u64).saturating_sub(u64::from(header.trailer_size));
        let mut best: Option<(usize, usize, usize, Vec<u8>, bool)> = None;
        let mut best_key = 0;
        for idx in 0..crypto.key_count() {
            let sched = crypto.schedule(idx);
            let mut plain = ciphertext.to_vec();
            sched.decrypt_cbc(&mut plain, &TAG_IV);
            let found = detect_records(&plain, end as u64, archive_end, declared)
                .map(|(s, n, stride)| (s, n, stride, false))
                .or_else(|| detect_compact(&plain, data, end as u64).map(|(s, n)| (s, n, 20, true)));
            let Some((start, run, stride, compact)) = found else { continue };
            if best.as_ref().is_none_or(|(br, ..)| run > *br) {
                best = Some((run, start, stride, plain, compact));
                best_key = idx;
            }
        }
        let Some((run, start, stride, plain, compact)) = best else {
            return Err("no TOC records recovered with any key".into());
        };
        let mut entries: Vec<Entry> = if compact {
            (0..run)
                .map(|index| {
                    let at = start + index * 20;
                    let w = |o: usize| u32::from_le_bytes(plain[at + o..at + o + 4].try_into().unwrap());
                    Entry {
                        index,
                        offset: u64::from(w(12)) * 16 + 16,
                        size: u64::from(w(8)) * 16 - 16,
                        decoded_size: None,
                        flags: w(4),
                        name_hash: None,
                    }
                })
                .collect()
        } else {
            (0..run)
                .filter_map(|index| {
                    let rec = &plain[start + index * stride..start + (index + 1) * stride];
                    let (offset, flags, size, decoded) =
                        if stride > 24 { decode_wide(rec, stride)? } else { decode_record(rec)? };
                    Some(Entry { index, offset, size, decoded_size: Some(decoded), flags, name_hash: None })
                })
                .collect()
        };

        let rec_col = if compact { COMPACT_COL } else { RECORDS_COL };
        if let (Some((_, rec_off, _)), Some((cnt, off, 4))) = (column(&plain, rec_col), column(&plain, NAME_HASHES_COL))
            && let Some(at) = (start + off).checked_sub(rec_off)
            && let Some(bytes) = plain.get(at..at + cnt * 4)
        {
            for (i, c) in bytes.as_chunks::<4>().0.iter().enumerate() {
                if let Some(e) = entries.get_mut(i) {
                    let h = u32::from_le_bytes(*c);
                    e.name_hash = (h != 0).then_some(h);
                }
            }
        }
        Ok(Archive { data, header, entries, key_index: best_key })
    }

    pub fn read_entry(&self, e: &Entry) -> Result<Vec<u8>, String> {
        let start = e.offset as usize;
        let end = start + e.size as usize;
        let raw = self.data.get(start..end).ok_or_else(|| format!("entry #{} out of bounds", e.index))?;
        if !e.is_zlib(self.data) {
            return Ok(raw[..e.raw_len() as usize].to_vec());
        }
        inflate_zlib_chain(raw)
    }

    pub fn head(&self, e: &Entry, n: usize) -> Vec<u8> {
        let start = (e.offset as usize).min(self.data.len());
        let end = (start + e.size as usize).min(self.data.len());
        let raw = &self.data[start..end];
        if !e.is_zlib(self.data) {
            return raw[..raw.len().min(n)].to_vec();
        }
        let mut head = Vec::new();
        let _ = ZlibDecoder::new(raw).take(n as u64).read_to_end(&mut head);
        head
    }
}

pub fn inflate_zlib_chain(data: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut pos = 0;
    while pos < data.len() {
        if data[pos] != 0x78 {
            break;
        }
        let mut d = ZlibDecoder::new(&data[pos..]);
        d.read_to_end(&mut out).map_err(|e| format!("zlib at {pos:#x}: {e}"))?;
        let consumed = d.total_in() as usize;
        if consumed == 0 {
            break;
        }
        pos += consumed;
        pos += (16 - (pos % 16)) % 16;
    }
    Ok(out)
}

pub fn sniff(head: &[u8]) -> &'static str {
    if head.len() < 4 {
        return "bin";
    }
    if head.get(0x10..0x15) == Some(b"0DRPz") {
        return "0drp";
    }
    match &head[..4] {
        b"9FPR" => "rpf",
        b"PSIN" => "psin",
        b"RBF0" => "rbf",
        b"ADAT" => "awc",
        b"SGD5" => "sgd5",
        b"RDS5" => "rds5",
        b"GFX\x00" | b"CFX\x00" => "gfx",
        [0x3C, 0x3F, 0x78, 0x6D] | [0xEF, 0xBB, 0xBF, 0x3C] => "xml",
        _ if head.starts_with(b"0DRP") => "0drp",
        _ if head.starts_with(b"KB2") => "bk2",
        _ => "bin",
    }
}

fn detect_compact_file(
    plain: &[u8],
    f: &mut File,
    base_off: u64,
    byte_len: u64,
    data_start: u64,
) -> Option<(usize, usize)> {
    let dir = plain.windows(8).position(|w| w == COMPACT_COL.to_le_bytes())?;
    let count = u32::from_le_bytes(plain.get(dir + 8..dir + 12)?.try_into().unwrap()) as usize;
    if count == 0 {
        return None;
    }
    let valid_bounds = |at: usize| {
        let blocks = u32::from_le_bytes(plain[at + 8..at + 12].try_into().unwrap()) as u64;
        let units = u32::from_le_bytes(plain[at + 12..at + 16].try_into().unwrap()) as u64;
        let (start, end) = (units * 16, (units + blocks) * 16);
        (blocks > 1 && start >= data_start && end <= byte_len).then_some(start)
    };
    ((dir + 24).next_multiple_of(8)..)
        .step_by(8)
        .take_while(|&s| s + count * 20 <= plain.len())
        .find(|&s| {
            let Some(first_starts) = (0..count).map(|i| valid_bounds(s + i * 20)).collect::<Option<Vec<_>>>() else {
                return false;
            };
            first_starts.into_iter().take(8).all(|start| {
                let mut z = [0u8; 16];
                f.seek(SeekFrom::Start(base_off + start)).and_then(|_| f.read_exact(&mut z)).is_ok()
                    && z.iter().all(|&b| b == 0)
            })
        })
        .map(|s| (s, count))
}

/// Opens an RPF9 header + TOC at `base_off..base_off+byte_len` inside an open file without reading payloads.
pub fn open_toc_at(
    f: &mut File,
    base_off: u64,
    byte_len: u64,
    crypto: &Crypto,
) -> Result<(Header, Vec<Entry>, usize), String> {
    f.seek(SeekFrom::Start(base_off)).map_err(|e| e.to_string())?;
    let mut hdr_bytes = [0u8; HEADER_SIZE];
    f.read_exact(&mut hdr_bytes).map_err(|e| e.to_string())?;
    let header = Header::parse(&hdr_bytes)?;
    let end = header.payload_start as usize;
    if end as u64 > byte_len || end <= HEADER_SIZE {
        return Err(format!("payload_start {end:#x} out of bounds"));
    }
    let mut ciphertext = vec![0u8; end - HEADER_SIZE];
    f.read_exact(&mut ciphertext).map_err(|e| e.to_string())?;
    let declared = header.entry_count as usize;
    let archive_end = byte_len.saturating_sub(u64::from(header.trailer_size));
    let mut best: Option<(usize, usize, usize, Vec<u8>, bool)> = None;
    let mut best_key = 0;
    for idx in 0..crypto.key_count() {
        let sched = crypto.schedule(idx);
        let mut plain = ciphertext.clone();
        sched.decrypt_cbc(&mut plain, &TAG_IV);
        let found = detect_records(&plain, end as u64, archive_end, declared)
            .map(|(s, n, stride)| (s, n, stride, false))
            .or_else(|| detect_compact_file(&plain, f, base_off, byte_len, end as u64).map(|(s, n)| (s, n, 20, true)));
        let Some((start, run, stride, compact)) = found else {
            continue;
        };
        if best.as_ref().is_none_or(|(br, ..)| run > *br) {
            best = Some((run, start, stride, plain, compact));
            best_key = idx;
        }
    }
    let Some((run, start, stride, plain, compact)) = best else {
        return Err("no TOC records recovered with any key".into());
    };
    let mut entries: Vec<Entry> = if compact {
        (0..run)
            .map(|index| {
                let at = start + index * 20;
                let w = |o: usize| u32::from_le_bytes(plain[at + o..at + o + 4].try_into().unwrap());
                Entry {
                    index,
                    offset: base_off + u64::from(w(12)) * 16 + 16,
                    size: u64::from(w(8)) * 16 - 16,
                    decoded_size: None,
                    flags: w(4),
                    name_hash: None,
                }
            })
            .collect()
    } else {
        (0..run)
            .filter_map(|index| {
                let rec = &plain[start + index * stride..start + (index + 1) * stride];
                let (offset, flags, size, decoded) =
                    if stride > 24 { decode_wide(rec, stride)? } else { decode_record(rec)? };
                Some(Entry {
                    index,
                    offset: base_off + offset,
                    size,
                    decoded_size: Some(decoded),
                    flags,
                    name_hash: None,
                })
            })
            .collect()
    };
    let rec_col = if compact { COMPACT_COL } else { RECORDS_COL };
    if let (Some((_, rec_off, _)), Some((cnt, off, 4))) = (column(&plain, rec_col), column(&plain, NAME_HASHES_COL))
        && let Some(at) = (start + off).checked_sub(rec_off)
        && let Some(bytes) = plain.get(at..at + cnt * 4)
    {
        for (i, c) in bytes.as_chunks::<4>().0.iter().enumerate() {
            if let Some(e) = entries.get_mut(i) {
                let h = u32::from_le_bytes(*c);
                e.name_hash = (h != 0).then_some(h);
            }
        }
    }
    Ok((header, entries, best_key))
}

/// Opens an arbitrarily large RPF9 file (like levels.rpf 76 GB) by reading only its header + TOC from disk!
pub fn open_toc_from_file(path: &Path, crypto: &Crypto) -> Result<(Header, Vec<Entry>, usize), String> {
    let mut f = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let file_len = f.metadata().map_err(|e| e.to_string())?.len();
    open_toc_at(&mut f, 0, file_len, crypto)
}

pub type GxtRow = (u32, String);
pub type GxtFileTable = (u64, Vec<GxtRow>);
pub type GxtSliceTable = (usize, Vec<GxtRow>);
pub type EntityPlacement = (u32, [f32; 3]);

/// Extracts `(label hash, string)` rows from a decompressed `0DRPz` `zldbmt` text resource.
pub fn parse_gxt_0drpz(data: &[u8]) -> Option<Vec<GxtRow>> {
    if data.len() < 0x60 || &data[0x10..0x15] != b"0DRPz" {
        return None;
    }
    let vptr = |p: u64| ((p >> 28) == 5).then_some((p & 0x0FFF_FFFF) as usize);
    let u32_at = |o: usize| Some(u32::from_le_bytes(data.get(o..o + 4)?.try_into().ok()?));
    let u64_at = |o: usize| Some(u64::from_le_bytes(data.get(o..o + 8)?.try_into().ok()?));
    let desc = vptr(u64_at(0x38)?)?;
    if u32_at(desc)? != 0xA847_8889 {
        return None;
    }
    let row_bytes = u32_at(desc + 4)? as usize;
    let row_start = vptr(u64_at(desc + 8)?)?;
    if !row_bytes.is_multiple_of(16) {
        return None;
    }
    let rows = data.get(row_start..row_start.checked_add(row_bytes)?)?;
    let descriptor = |reference: u64| desc.checked_add(((reference & 0x000F_FFFF) as usize).checked_sub(1)? * 16);
    let mut labels = std::collections::HashMap::new();
    for (_, size, start) in describe_0drpz(data)?.into_iter().filter(|&(kind, ..)| kind == 0x101) {
        // Each group has 16 control bytes and 16 entries, each with a label hash and a reference into the row table.
        for group in data.get(start..start.checked_add(size as usize)?)?.as_chunks::<272>().0 {
            for (slot, _) in group[..16].iter().enumerate().filter(|(_, c)| **c & 0x80 == 0) {
                let e = &group[16 + slot * 16..32 + slot * 16];
                let hash = u32::from_le_bytes(e[..4].try_into().unwrap());
                let reference = u64::from_le_bytes(e[8..].try_into().unwrap());
                let offset = usize::try_from(reference >> 20).ok()?;
                if descriptor(reference) == Some(desc) && offset.is_multiple_of(16) && offset < row_bytes {
                    labels.insert(offset / 16, hash);
                }
            }
        }
    }
    let mut out = Vec::with_capacity(rows.len() / 16);
    for (i, row) in rows.as_chunks::<16>().0.iter().enumerate() {
        let reference = u64::from_le_bytes(row[8..16].try_into().unwrap());
        let offset = usize::try_from(reference >> 20).ok()?;
        let pdesc = descriptor(reference)?;
        if u32_at(pdesc)? != 0x10 {
            return None;
        }
        let pool_start = vptr(u64_at(pdesc + 8)?)?;
        let pool_bytes = u32_at(pdesc + 4)? as usize;
        let pool = data.get(pool_start..pool_start.checked_add(pool_bytes)?)?;
        let rem = pool.get(offset..)?;
        let end = rem.iter().position(|&b| b == 0)?;
        if let Ok(s) = std::str::from_utf8(&rem[..end]) {
            out.push((labels.get(&i).copied().unwrap_or(0), s.to_owned()));
        }
    }
    Some(out)
}

/// Scans an arbitrary RPF file on disk (even 76 GB) for `0DRPz` GXT text tables via zlib stream headers.
pub fn scan_gxt_file(path: &Path) -> Result<Vec<GxtFileTable>, String> {
    const CHUNK: usize = 8 * 1024 * 1024;
    let mut f = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut buf = Vec::new();
    let mut tmp = vec![0u8; CHUNK];
    let mut file_off = 0u64;
    let mut found = Vec::new();
    let mut seen_offsets = HashSet::new();
    loop {
        let n = f.read(&mut tmp).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&tmp[..n]);
        let limit = if n == CHUNK { buf.len().saturating_sub(2 * 1024 * 1024) } else { buf.len() };
        let mut i = 0;
        while i + 64 < limit {
            if buf[i] == 0x78 && matches!(buf[i + 1], 0x01 | 0x5E | 0x9C | 0xDA) && zlib_head(&buf[i..i + 2]) {
                let mut dec = ZlibDecoder::new(&buf[i..]);
                let mut hdr = [0u8; 0x60];
                if dec.read_exact(&mut hdr).is_ok() && &hdr[0x10..0x15] == b"0DRPz" {
                    let abs = file_off + i as u64;
                    if seen_offsets.insert(abs) {
                        // Read rest of zlib chain if small enough (<= 16MB)
                        if let Ok(raw) = inflate_bounded(&buf[i..], 16 * 1024 * 1024)
                            && let Some(rows) = parse_gxt_0drpz(&raw)
                        {
                            found.push((abs, rows));
                        }
                    }
                }
            }
            i += 16;
        }
        if limit > 0 {
            buf.drain(..limit);
            file_off += limit as u64;
        }
    }
    Ok(found)
}

/// Extracts all decompressed `0DRPz` GXT `(hash, string)` tables from an arbitrary byte slice.
pub fn scan_gxt_slice(buf: &[u8]) -> Vec<GxtSliceTable> {
    let mut found = Vec::new();
    let mut seen = HashSet::new();
    let mut i = 0usize;
    while i + 64 < buf.len() {
        if buf[i] == 0x78 && matches!(buf[i + 1], 0x01 | 0x5E | 0x9C | 0xDA) && zlib_head(&buf[i..i + 2]) {
            let mut dec = ZlibDecoder::new(&buf[i..]);
            let mut hdr = [0u8; 0x60];
            if dec.read_exact(&mut hdr).is_ok()
                && &hdr[0x10..0x15] == b"0DRPz"
                && seen.insert(i)
                && let Ok(raw) = inflate_bounded(&buf[i..], 16 * 1024 * 1024)
                && let Some(rows) = parse_gxt_0drpz(&raw)
            {
                found.push((i, rows));
            }
        }
        i += 16;
    }
    found
}

/// Reads only the first `n` uncompressed bytes of an entry from disk without inflating the full payload.
pub fn read_head_from_file(f: &mut File, e: &Entry, n: usize) -> Vec<u8> {
    let cap = (e.size as usize).min(4096);
    let mut raw = vec![0u8; cap];
    if f.seek(SeekFrom::Start(e.offset)).and_then(|_| f.read_exact(&mut raw)).is_err() {
        return Vec::new();
    }
    if raw.len() >= 2 && zlib_head(&raw[..2]) {
        let mut h = Vec::new();
        let _ = ZlibDecoder::new(raw.as_slice()).take(n as u64).read_to_end(&mut h);
        h
    } else {
        raw.truncate(n.min(raw.len()));
        raw
    }
}

/// Reads and decompresses a single RPF9 entry directly from an open file without loading the full archive.
pub fn read_entry_from_file(f: &mut File, e: &Entry) -> Result<Vec<u8>, String> {
    let len = usize::try_from(e.size).map_err(|_| "entry too large".to_string())?;
    let mut raw = vec![0u8; len];
    f.seek(SeekFrom::Start(e.offset)).map_err(|err| err.to_string())?;
    f.read_exact(&mut raw).map_err(|err| err.to_string())?;
    if raw.len() >= 2 && zlib_head(&raw[..2]) {
        inflate_bounded(&raw, 64 * 1024 * 1024)
    } else {
        let trim = usize::try_from(e.raw_len()).unwrap_or(raw.len()).min(raw.len());
        raw.truncate(trim);
        Ok(raw)
    }
}

/// Parses `CEntityDef` (`0xCE50_1483`) placements from a `0DRPz` map-data resource.
/// Returns `(stride_used, Vec<EntityPlacement>)`.
pub fn parse_0drpz_entities(data: &[u8]) -> Option<(usize, Vec<EntityPlacement>)> {
    if data.len() < 0x60 || &data[0x10..0x15] != b"0DRPz" {
        return None;
    }
    let vptr = |p: u64| ((p >> 28) == 5).then_some((p & 0x0FFF_FFFF) as usize);
    let u16_at = |o: usize| Some(u16::from_le_bytes(data.get(o..o + 2)?.try_into().ok()?));
    let u32_at = |o: usize| Some(u32::from_le_bytes(data.get(o..o + 4)?.try_into().ok()?));
    let u64_at = |o: usize| Some(u64::from_le_bytes(data.get(o..o + 8)?.try_into().ok()?));
    let nbl = usize::from(u16_at(0x4C)?);
    let desc = vptr(u64_at(0x38)?)?;
    const ENTITY_DEF_HASH: u32 = 0xCE50_1483;
    let mut out = Vec::new();
    let mut detected_stride = 0usize;
    for i in 0..nbl {
        let rec = desc + i * 16;
        if rec + 16 > data.len() {
            break;
        }
        if u32_at(rec)? != ENTITY_DEF_HASH {
            continue;
        }
        let sz = u32_at(rec + 4)? as usize;
        let ptr = vptr(u64_at(rec + 8)?)?;
        let blk = data.get(ptr..ptr.checked_add(sz)?)?;
        // Detect entity stride (0x90..=0x100, 8-aligned) where archetype != 0 and [x,y,z] at +0x38 are finite world coords.
        let stride = [0x90usize, 0x98, 0xA0, 0xA8, 0xB0, 0xB8, 0xC0, 0xC8, 0xD0, 0xE0]
            .into_iter()
            .filter(|&st| sz >= st && sz.is_multiple_of(st))
            .find(|&st| {
                let mut ok = 0usize;
                for c in blk.chunks_exact(st).take(4) {
                    let arch = u32::from_le_bytes(c[0x44..0x48].try_into().unwrap());
                    let x = f32::from_le_bytes(c[0x38..0x3C].try_into().unwrap());
                    let y = f32::from_le_bytes(c[0x3C..0x40].try_into().unwrap());
                    let z = f32::from_le_bytes(c[0x40..0x44].try_into().unwrap());
                    if arch != 0
                        && x.is_finite()
                        && y.is_finite()
                        && z.is_finite()
                        && x.abs() < 50_000.0
                        && y.abs() < 50_000.0
                        && z.abs() < 5_000.0
                    {
                        ok += 1;
                    }
                }
                ok > 0 && ok == (sz / st).min(4)
            });
        let Some(st) = stride else { continue };
        detected_stride = st;
        for c in blk.chunks_exact(st) {
            let arch = u32::from_le_bytes(c[0x44..0x48].try_into().unwrap());
            let x = f32::from_le_bytes(c[0x38..0x3C].try_into().unwrap());
            let y = f32::from_le_bytes(c[0x3C..0x40].try_into().unwrap());
            let z = f32::from_le_bytes(c[0x40..0x44].try_into().unwrap());
            if arch != 0 && x.is_finite() && y.is_finite() && z.is_finite() {
                out.push((arch, [x, y, z]));
            }
        }
    }
    (!out.is_empty()).then_some((detected_stride, out))
}

/// Lists valid `(struct_hash, byte_len, data_offset)` records from a `0DRPz` resource descriptor table.
pub fn describe_0drpz(data: &[u8]) -> Option<Vec<(u32, u32, usize)>> {
    if data.len() < 0x50 || &data[0x10..0x15] != b"0DRPz" {
        return None;
    }
    let vptr = |p: u64| ((p >> 28) == 5).then_some((p & 0x0FFF_FFFF) as usize);
    let u16_at = |o: usize| Some(u16::from_le_bytes(data.get(o..o + 2)?.try_into().ok()?));
    let u32_at = |o: usize| Some(u32::from_le_bytes(data.get(o..o + 4)?.try_into().ok()?));
    let u64_at = |o: usize| Some(u64::from_le_bytes(data.get(o..o + 8)?.try_into().ok()?));
    let desc = vptr(u64_at(0x38)?)?;
    let hint = usize::from(u16_at(0x4C).unwrap_or(0)).max(usize::from(u16_at(0x20).unwrap_or(0))).clamp(8, 128);
    let mut out = Vec::new();
    for i in 0..hint {
        let rec = desc + i * 16;
        if rec + 16 > data.len() {
            break;
        }
        let hash = u32_at(rec)?;
        let sz = u32_at(rec + 4)?;
        let Some(ptr) = vptr(u64_at(rec + 8)?) else { break };
        if hash == 0 {
            break;
        }
        out.push((hash, sz, ptr));
    }
    Some(out)
}

fn inflate_bounded(data: &[u8], max_bytes: usize) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut pos = 0;
    while pos < data.len() {
        if data[pos] != 0x78 {
            break;
        }
        let mut d = ZlibDecoder::new(&data[pos..]).take((max_bytes - out.len() + 1) as u64);
        d.read_to_end(&mut out).map_err(|e| e.to_string())?;
        if out.len() > max_bytes {
            return Err("exceeded max_bytes".into());
        }
        let consumed = d.into_inner().total_in() as usize;
        if consumed == 0 {
            break;
        }
        pos += consumed;
        pos += (16 - (pos % 16)) % 16;
    }
    Ok(out)
}
