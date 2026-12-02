//! The game's English text, for street names: a language patch replaces the text the game shows (and
//! GET_STRING_FROM_HASH_KEY returns) through `update/common/text`, but `common/text/american.gxt` stays English.
//! Ultimate ASI Loader serves the `update` copy to every kernelbase CreateFileW in the game, so the file is
//! opened with ntdll's NtCreateFile, which it does not hook.
//!
//! A GTA IV GXT file: u16 version 4, u16 bits per character 16, then "TABL", its size and entries of a table
//! name (8 bytes) and offset (u32). The MAIN table at its offset is "TKEY", its size and entries of a text offset
//! and key hash (u32 each), then "TDAT", its size and the texts as NUL-terminated UTF-16LE.

use std::collections::HashMap;
use std::path::Path;

/// The bytes of the file at the absolute path `path` as it is on disk.
pub fn read_from_disk(path: &Path) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    use std::os::windows::{ffi::OsStrExt, io::FromRawHandle};
    use windows_sys::Wdk::Foundation::OBJECT_ATTRIBUTES;
    use windows_sys::Wdk::Storage::FileSystem::{
        FILE_NON_DIRECTORY_FILE, FILE_OPEN, FILE_SYNCHRONOUS_IO_NONALERT, NtCreateFile,
    };
    use windows_sys::Win32::Foundation::{OBJ_CASE_INSENSITIVE, UNICODE_STRING};
    use windows_sys::Win32::Storage::FileSystem::{FILE_GENERIC_READ, FILE_SHARE_READ};

    let mut name: Vec<u16> = r"\??\".encode_utf16().chain(path.as_os_str().encode_wide()).collect();
    let bytes = (name.len() * 2) as u16;
    let unicode = UNICODE_STRING { Length: bytes, MaximumLength: bytes, Buffer: name.as_mut_ptr() };
    let attributes = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: core::ptr::null_mut(),
        ObjectName: &unicode,
        Attributes: OBJ_CASE_INSENSITIVE,
        SecurityDescriptor: core::ptr::null(),
        SecurityQualityOfService: core::ptr::null(),
    };
    let mut handle = core::ptr::null_mut();
    let mut io = unsafe { core::mem::zeroed() };
    let status = unsafe {
        NtCreateFile(
            &mut handle,
            FILE_GENERIC_READ,
            &attributes,
            &mut io,
            core::ptr::null(),
            0,
            FILE_SHARE_READ,
            FILE_OPEN,
            FILE_SYNCHRONOUS_IO_NONALERT | FILE_NON_DIRECTORY_FILE,
            core::ptr::null(),
            0,
        )
    };
    if status < 0 {
        return Err(std::io::Error::other(format!("NtCreateFile {}: NTSTATUS {status:#010X}", path.display())));
    }
    let mut out = Vec::new();
    unsafe { std::fs::File::from_raw_handle(handle) }.read_to_end(&mut out)?;
    Ok(out)
}

/// The MAIN table of GXT file `bytes`: text by key hash; None when `bytes` is not a whole GXT file with one.
pub fn main_table(bytes: &[u8]) -> Option<HashMap<u32, String>> {
    let slice = |at: usize, len: usize| bytes.get(at..at.checked_add(len)?);
    let u16_at = |at: usize| slice(at, 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
    let u32_at = |at: usize| slice(at, 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let offset = |at: usize| u32_at(at).and_then(|v| usize::try_from(v).ok());
    let le32 = |b: &[u8]| u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
    if (u16_at(0)?, u16_at(2)?) != (4, 16) || slice(4, 4)? != b"TABL" {
        return None;
    }
    let (tables, _) = slice(12, offset(8)?)?.as_chunks::<12>();
    let main = tables.iter().find(|e| e[..8] == *b"MAIN\0\0\0\0")?;
    let keys = usize::try_from(le32(&main[8..])).ok()?;
    if slice(keys, 4)? != b"TKEY" {
        return None;
    }
    let key_entries = slice(keys.checked_add(8)?, offset(keys.checked_add(4)?)?)?;
    let data = keys.checked_add(8)?.checked_add(key_entries.len())?;
    if slice(data, 4)? != b"TDAT" {
        return None;
    }
    let texts = slice(data.checked_add(8)?, offset(data.checked_add(4)?)?)?;
    let mut table = HashMap::new();
    for entry in key_entries.as_chunks::<8>().0 {
        let start = usize::try_from(le32(&entry[..4])).ok()?;
        let units =
            texts.get(start..)?.as_chunks::<2>().0.iter().map(|&u| u16::from_le_bytes(u)).take_while(|&u| u != 0);
        table.insert(le32(&entry[4..]), char::decode_utf16(units).map(|c| c.unwrap_or('\u{FFFD}')).collect());
    }
    Some(table)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gxt(entries: &[(u32, &str)]) -> Vec<u8> {
        let mut data = Vec::new();
        let mut keys = Vec::new();
        for &(hash, text) in entries {
            keys.extend((data.len() as u32).to_le_bytes());
            keys.extend(hash.to_le_bytes());
            data.extend(text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
        }
        let mut out = [4u16.to_le_bytes(), 16u16.to_le_bytes()].concat();
        out.extend(b"TABL");
        out.extend(24u32.to_le_bytes());
        out.extend(b"OTHER\0\0\0");
        out.extend(0u32.to_le_bytes());
        out.extend(b"MAIN\0\0\0\0");
        out.extend(36u32.to_le_bytes());
        out.extend(b"TKEY");
        out.extend((keys.len() as u32).to_le_bytes());
        out.extend(keys);
        out.extend(b"TDAT");
        out.extend((data.len() as u32).to_le_bytes());
        out.extend(data);
        out
    }

    #[test]
    fn main_table_reads_each_text_by_its_key() {
        let table = main_table(&gxt(&[(0x4AE4D8AC, "East Borough Bridge"), (7, "Bismarck Ave")])).unwrap();
        assert_eq!(table.get(&0x4AE4D8AC).map(String::as_str), Some("East Borough Bridge"));
        assert_eq!(table.get(&7).map(String::as_str), Some("Bismarck Ave"));
        assert_eq!(table.len(), 2);
    }

    #[test]
    fn reads_a_file_from_disk() {
        let path = std::env::temp_dir().join(format!("pqpnavi-text-{}.gxt", std::process::id()));
        std::fs::write(&path, gxt(&[(1, "Hove Beach")])).unwrap();
        let read = read_from_disk(&std::path::absolute(&path).unwrap());
        std::fs::remove_file(&path).unwrap();
        assert_eq!(main_table(&read.unwrap()).unwrap()[&1], "Hove Beach");
        assert!(read_from_disk(&std::env::temp_dir().join("pqpnavi-text-missing.gxt")).is_err());
    }

    #[test]
    fn other_files_have_no_table() {
        assert_eq!(main_table(b"not a gxt file"), None);
        assert_eq!(main_table(&gxt(&[])[..20]), None);
    }

    #[test]
    fn damaged_files_are_read_without_panicking() {
        let good = gxt(&[(1, "Hove Beach"), (2, "Broker Bridge")]);
        for len in 0..good.len() {
            assert_eq!(main_table(&good[..len]), None, "cut at {len}");
        }
        // Every offset and size of the file, pointed far away or set to wrap around.
        for at in (8..good.len() - 4).step_by(2) {
            for value in [u32::MAX, u32::MAX - 7, 0x8000_0000, good.len() as u32] {
                let mut bad = good.clone();
                bad[at..at + 4].copy_from_slice(&value.to_le_bytes());
                main_table(&bad);
            }
        }
    }
}
