use iced_x86::{Decoder, DecoderOptions, Formatter, IntelFormatter};
use std::fs::File;
use std::io::Read;
use std::path::Path;

pub struct PeImage {
    #[expect(dead_code)]
    pub image_base: u64,
    pub bytes: Vec<u8>,
    pub sections: Vec<Section>,
}

#[derive(Clone, Debug)]
pub struct Section {
    pub name: String,
    pub va: u32,
    pub vsize: u32,
    pub raw: u32,
    pub rsize: u32,
}

impl PeImage {
    pub fn load(path: &Path) -> Result<Self, String> {
        let mut bytes = Vec::new();
        File::open(path)
            .map_err(|e| format!("{}: {e}", path.display()))?
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        let lfanew = u32::from_le_bytes(bytes[0x3C..0x40].try_into().unwrap()) as usize;
        let num_sec = u16::from_le_bytes(bytes[lfanew + 6..lfanew + 8].try_into().unwrap()) as usize;
        let opt_sz = u16::from_le_bytes(bytes[lfanew + 20..lfanew + 22].try_into().unwrap()) as usize;
        let opt = lfanew + 24;
        let image_base = u64::from_le_bytes(bytes[opt + 24..opt + 32].try_into().unwrap());
        let sec_off = opt + opt_sz;
        let mut sections = Vec::with_capacity(num_sec);
        for i in 0..num_sec {
            let s = &bytes[sec_off + i * 40..sec_off + (i + 1) * 40];
            let name = String::from_utf8_lossy(s[..8].split(|&b| b == 0).next().unwrap_or(&[])).into_owned();
            let u = |o: usize| u32::from_le_bytes(s[o..o + 4].try_into().unwrap());
            sections.push(Section { name, vsize: u(8), va: u(12), rsize: u(16), raw: u(20) });
        }
        Ok(PeImage { image_base, bytes, sections })
    }

    pub fn rva_to_off(&self, rva: u64) -> Option<usize> {
        for s in &self.sections {
            let va = s.va as u64;
            let sz = s.rsize.min(s.vsize) as u64;
            if rva >= va && rva < va + sz {
                return Some((s.raw as u64 + (rva - va)) as usize);
            }
        }
        None
    }

    pub fn read_cstr(&self, rva: u64) -> Option<String> {
        let off = self.rva_to_off(rva)?;
        let slice = self.bytes.get(off..)?;
        let len = slice.iter().take(120).position(|&b| b == 0)?;
        if len >= 2 && slice[..len].iter().all(|&b| (0x20..0x7F).contains(&b)) {
            Some(String::from_utf8_lossy(&slice[..len]).into_owned())
        } else {
            None
        }
    }

    pub fn disasm(&self, rva: u64, len: usize) -> Vec<String> {
        let Some(off) = self.rva_to_off(rva) else {
            return vec![format!("RVA {rva:#x} unmapped")];
        };
        let end = (off + len).min(self.bytes.len());
        let code = &self.bytes[off..end];
        let mut decoder = Decoder::with_ip(64, code, rva, DecoderOptions::NONE);
        let mut fmt = IntelFormatter::new();
        let mut out = Vec::new();
        let mut line = String::new();
        for instr in &mut decoder {
            line.clear();
            fmt.format(&instr, &mut line);
            let mut note = String::new();
            if instr.is_ip_rel_memory_operand() {
                let target = instr.ip_rel_memory_address();
                note = format!(" ; [rva {target:#x}]");
                if let Some(s) = self.read_cstr(target) {
                    note.push_str(&format!(" \"{s}\""));
                }
            } else if instr.is_call_near() || instr.is_jmp_near() || instr.is_jcc_short_or_near() {
                let target = instr.near_branch_target();
                note = format!(" ; -> {target:#x}");
            }
            out.push(format!("{:08x}: {:<42}{}", instr.ip(), line, note));
        }
        out
    }

    /// Decodes `.text` linearly and lists instructions whose register-based memory operand has displacement `disp`.
    pub fn find_disp(&self, disp: u64) -> Vec<String> {
        let text = &self.sections[0];
        let code = &self.bytes[text.raw as usize..(text.raw + text.rsize) as usize];
        let mut decoder = Decoder::with_ip(64, code, text.va as u64, DecoderOptions::NONE);
        let mut fmt = IntelFormatter::new();
        let mut out = Vec::new();
        let mut line = String::new();
        for instr in &mut decoder {
            if instr.memory_displacement64() != disp
                || instr.is_ip_rel_memory_operand()
                || instr.memory_base() == iced_x86::Register::None
            {
                continue;
            }
            line.clear();
            fmt.format(&instr, &mut line);
            out.push(format!("{:08x}: {line}", instr.ip()));
        }
        out
    }

    /// Decodes `.text` linearly and lists instructions whose RIP-relative operand or near branch lands in `[from, to)`.
    pub fn find_refs(&self, from: u64, to: u64) -> Vec<String> {
        let text = &self.sections[0];
        let code = &self.bytes[text.raw as usize..(text.raw + text.rsize) as usize];
        let mut decoder = Decoder::with_ip(64, code, text.va as u64, DecoderOptions::NONE);
        let mut fmt = IntelFormatter::new();
        let mut out = Vec::new();
        let mut line = String::new();
        for instr in &mut decoder {
            let target = if instr.is_ip_rel_memory_operand() {
                instr.ip_rel_memory_address()
            } else if instr.is_call_near() || instr.is_jmp_near() {
                instr.near_branch_target()
            } else {
                continue;
            };
            if !(from..to).contains(&target) {
                continue;
            }
            line.clear();
            fmt.format(&instr, &mut line);
            out.push(format!("{:08x}: {line}", instr.ip()));
        }
        out
    }

    /// For each vector load of `[reg+disp]`, the next `after` instructions, so recurring conversions of that field show up.
    pub fn field_uses(&self, disp: u64, after: usize) -> Vec<(u64, Vec<String>)> {
        use iced_x86::Mnemonic::*;
        let text = &self.sections[0];
        let code = &self.bytes[text.raw as usize..(text.raw + text.rsize) as usize];
        let decoder = Decoder::with_ip(64, code, text.va as u64, DecoderOptions::NONE);
        let instrs: Vec<_> = decoder.into_iter().collect();
        let mut fmt = IntelFormatter::new();
        let mut out = Vec::new();
        for (i, instr) in instrs.iter().enumerate() {
            if instr.memory_displacement64() != disp
                || instr.is_ip_rel_memory_operand()
                || instr.memory_base() == iced_x86::Register::None
                || !matches!(instr.mnemonic(), Vmovaps | Vmovups | Movaps | Movups)
                || instr.op0_kind() != iced_x86::OpKind::Register
            {
                continue;
            }
            let lines = instrs[i..(i + 1 + after).min(instrs.len())]
                .iter()
                .map(|x| {
                    let mut s = String::new();
                    fmt.format(x, &mut s);
                    s
                })
                .collect();
            out.push((instr.ip(), lines));
        }
        out
    }

    /// Counts, per target, packed float add/sub instructions whose RIP-relative operand lies in a writable section.
    pub fn writable_vector_arith(&self) -> Vec<(u64, usize, u64)> {
        use iced_x86::Mnemonic::*;
        let writable: Vec<(u64, u64)> = self
            .sections
            .iter()
            .filter(|s| s.name != ".text" && s.name != ".rdata" && !s.name.starts_with(".pdata"))
            .map(|s| (s.va as u64, s.va as u64 + s.vsize as u64))
            .collect();
        let text = &self.sections[0];
        let code = &self.bytes[text.raw as usize..(text.raw + text.rsize) as usize];
        let mut decoder = Decoder::with_ip(64, code, text.va as u64, DecoderOptions::NONE);
        let mut hits: std::collections::BTreeMap<u64, (usize, u64)> = Default::default();
        for instr in &mut decoder {
            if !instr.is_ip_rel_memory_operand() || !matches!(instr.mnemonic(), Vaddps | Vsubps | Addps | Subps) {
                continue;
            }
            let target = instr.ip_rel_memory_address();
            if writable.iter().any(|&(a, b)| (a..b).contains(&target)) {
                let e = hits.entry(target).or_insert((0, instr.ip()));
                e.0 += 1;
            }
        }
        let mut out: Vec<_> = hits.into_iter().map(|(t, (n, first))| (t, n, first)).collect();
        out.sort_by_key(|&(_, n, _)| std::cmp::Reverse(n));
        out
    }

    /// Scans `.text` for RIP-relative memory references (`disp32`) or `E8`/`E9` near branches to `target_rva`.
    pub fn find_xrefs(&self, target_rva: u64) -> Vec<(u64, &'static str)> {
        let text = &self.sections[0];
        let base_off = text.raw as usize;
        let base_rva = text.va as u64;
        let slice = &self.bytes[base_off..base_off + text.rsize as usize];
        let mut hits = Vec::new();
        // Fast scan: check every 4-byte aligned/unaligned slot where (instr_end_rva + i32) == target_rva
        for pos in 0..slice.len().saturating_sub(4) {
            let disp = i32::from_le_bytes(slice[pos..pos + 4].try_into().unwrap()) as i64;
            let next_rva = base_rva + pos as u64 + 4;
            if (next_rva as i64 + disp) as u64 != target_rva {
                continue;
            }
            // Check 1-2 bytes before `pos` for opcode clues
            let b1 = pos.checked_sub(1).map_or(0, |i| slice[i]);
            let b2 = pos.checked_sub(2).map_or(0, |i| slice[i]);
            let kind = if b1 == 0xE8 {
                "CALL"
            } else if b1 == 0xE9 {
                "JMP"
            } else if b2 == 0x0F && (0x80..=0x8F).contains(&b1) {
                "JCC"
            } else if b2 == 0x8D && (b1 & 0xC7) == 0x05 {
                "LEA"
            } else if matches!(b2, 0x8B | 0x89 | 0x8A | 0x88 | 0x01 | 0x03 | 0x39 | 0x3B | 0xF3 | 0xF2)
                && (b1 & 0xC7) == 0x05
            {
                "MEM"
            } else {
                continue;
            };
            let instr_rva = base_rva + pos as u64 - if matches!(kind, "CALL" | "JMP") { 1 } else { 2 };
            hits.push((instr_rva, kind));
        }
        hits
    }

    pub fn find_rdata_strings(&self, substr: &str) -> Vec<(u64, String)> {
        let needle = substr.to_ascii_lowercase();
        let Some(rdata) = self.sections.iter().find(|s| s.name == ".rdata") else { return Vec::new() };
        let base_off = rdata.raw as usize;
        let slice = &self.bytes[base_off..base_off + rdata.rsize as usize];
        let mut out = Vec::new();
        let mut i = 0;
        while i < slice.len() {
            if (0x20..0x7F).contains(&slice[i]) {
                let mut j = i;
                while j < slice.len() && (0x20..0x7F).contains(&slice[j]) {
                    j += 1;
                }
                if j < slice.len() && slice[j] == 0 && j - i >= 3 {
                    let s = String::from_utf8_lossy(&slice[i..j]);
                    if s.to_ascii_lowercase().contains(&needle) {
                        out.push((rdata.va as u64 + i as u64, s.into_owned()));
                    }
                }
                i = j + 1;
            } else {
                i += 1;
            }
        }
        out
    }
}
