//! The named exports of a 64-bit PE file, read from its bytes.

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Export {
    pub ordinal: u16,
    pub name: String,
}

const PE32_PLUS: u16 = 0x20B;

fn u16_at(b: &[u8], at: usize) -> Result<u16, String> {
    b.get(at..at + 2).map(|s| u16::from_le_bytes([s[0], s[1]])).ok_or_else(|| format!("truncated at {at:#X}"))
}

fn u32_at(b: &[u8], at: usize) -> Result<u32, String> {
    b.get(at..at + 4)
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
        .ok_or_else(|| format!("truncated at {at:#X}"))
}

/// The file's named exports in ordinal order.
pub fn exports(file: &[u8]) -> Result<Vec<Export>, String> {
    if file.get(..2) != Some(b"MZ") {
        return Err("not a PE file".into());
    }
    let nt = u32_at(file, 0x3C)? as usize;
    if file.get(nt..nt + 4) != Some(b"PE\0\0") {
        return Err("not a PE file".into());
    }
    let sections = u16_at(file, nt + 6)? as usize;
    let optional = nt + 24;
    let optional_size = u16_at(file, nt + 20)? as usize;
    if u16_at(file, optional)? != PE32_PLUS {
        return Err("not a 64-bit PE file".into());
    }
    let table = optional + optional_size;
    let offset = |rva: u32| -> Result<usize, String> {
        for i in 0..sections {
            let s = table + i * 40;
            let (size, va, raw_size, raw) =
                (u32_at(file, s + 8)?, u32_at(file, s + 12)?, u32_at(file, s + 16)?, u32_at(file, s + 20)?);
            if (va..va + size.max(raw_size)).contains(&rva) {
                return Ok((rva - va + raw) as usize);
            }
        }
        Err(format!("RVA {rva:#X} in no section"))
    };
    let dir_rva = u32_at(file, optional + 112)?;
    if dir_rva == 0 {
        return Ok(Vec::new());
    }
    let dir = offset(dir_rva)?;
    let base = u32_at(file, dir + 16)?;
    let names = u32_at(file, dir + 24)? as usize;
    let (name_table, ordinal_table) = (offset(u32_at(file, dir + 32)?)?, offset(u32_at(file, dir + 36)?)?);
    let mut out = (0..names)
        .map(|i| {
            let at = offset(u32_at(file, name_table + 4 * i)?)?;
            let end = file[at..].iter().position(|&c| c == 0).ok_or("export name runs off the file")?;
            let name = String::from_utf8(file[at..at + end].to_vec()).map_err(|_| "export name not UTF-8")?;
            let ordinal = u16::try_from(base + u32::from(u16_at(file, ordinal_table + 2 * i)?))
                .map_err(|_| "ordinal past 65535")?;
            Ok(Export { ordinal, name })
        })
        .collect::<Result<Vec<_>, String>>()?;
    out.sort_by_key(|e| e.ordinal);
    Ok(out)
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A PE32+ image with one section holding an export directory of `names` (ordinals from 1 in this order) and
    /// `extra` bytes after it.
    pub fn fake_dll(names: &[&str], extra: &[u8]) -> Vec<u8> {
        const SECTION_RVA: u32 = 0x1000;
        const RAW: usize = 0x200;
        let nt = 0x40;
        let optional_size = 240usize;
        let mut sect = vec![0u8; 40];
        let n = names.len() as u32;
        let (functions, name_rvas, ordinals) = (40u32, 40 + 4 * n, 40 + 8 * n);
        let mut strings = Vec::new();
        let mut name_table = Vec::new();
        let strings_at = ordinals + 2 * n;
        for name in names {
            name_table.extend_from_slice(&(SECTION_RVA + strings_at + strings.len() as u32).to_le_bytes());
            strings.extend_from_slice(name.as_bytes());
            strings.push(0);
        }
        sect[16..20].copy_from_slice(&1u32.to_le_bytes());
        sect[20..24].copy_from_slice(&n.to_le_bytes());
        sect[24..28].copy_from_slice(&n.to_le_bytes());
        sect[28..32].copy_from_slice(&(SECTION_RVA + functions).to_le_bytes());
        sect[32..36].copy_from_slice(&(SECTION_RVA + name_rvas).to_le_bytes());
        sect[36..40].copy_from_slice(&(SECTION_RVA + ordinals).to_le_bytes());
        for i in 0..n {
            sect.extend_from_slice(&(0x2000 + i).to_le_bytes());
        }
        sect.extend_from_slice(&name_table);
        for i in 0..n as u16 {
            sect.extend_from_slice(&i.to_le_bytes());
        }
        sect.extend_from_slice(&strings);
        sect.extend_from_slice(extra);
        let mut f = vec![0u8; RAW];
        f[..2].copy_from_slice(b"MZ");
        f[0x3C..0x40].copy_from_slice(&(nt as u32).to_le_bytes());
        f[nt..nt + 4].copy_from_slice(b"PE\0\0");
        f[nt + 4..nt + 6].copy_from_slice(&0x8664u16.to_le_bytes());
        f[nt + 6..nt + 8].copy_from_slice(&1u16.to_le_bytes());
        f[nt + 20..nt + 22].copy_from_slice(&(optional_size as u16).to_le_bytes());
        let opt = nt + 24;
        f[opt..opt + 2].copy_from_slice(&PE32_PLUS.to_le_bytes());
        f[opt + 112..opt + 116].copy_from_slice(&SECTION_RVA.to_le_bytes());
        f[opt + 116..opt + 120].copy_from_slice(&(sect.len() as u32).to_le_bytes());
        let s = opt + optional_size;
        f[s..s + 5].copy_from_slice(b".edat");
        f[s + 8..s + 12].copy_from_slice(&(sect.len() as u32).to_le_bytes());
        f[s + 12..s + 16].copy_from_slice(&SECTION_RVA.to_le_bytes());
        f[s + 16..s + 20].copy_from_slice(&(sect.len() as u32).to_le_bytes());
        f[s + 20..s + 24].copy_from_slice(&(RAW as u32).to_le_bytes());
        f.extend_from_slice(&sect);
        f
    }

    #[test]
    fn exports_come_back_by_ordinal_with_their_names() {
        let dll = fake_dll(&["HCInitialize", "HCCleanup"], b"");
        assert_eq!(
            exports(&dll),
            Ok(vec![
                Export { ordinal: 1, name: "HCInitialize".into() },
                Export { ordinal: 2, name: "HCCleanup".into() }
            ])
        );
    }

    #[test]
    fn bytes_that_are_not_a_pe_file_are_refused() {
        assert!(exports(b"hello").is_err());
        assert!(exports(&fake_dll(&["A"], b"")[..0x150]).is_err());
    }

    /// The game's own `libHttpClient.GDK.dll` (set `GTA6_DIR` to the game folder).
    #[test]
    #[ignore = "needs the game folder"]
    fn the_games_http_client_exports_129_names_from_hc_add_call_routed_handler_to_hc_win_http_suspend() {
        let dir = std::env::var_os("GTA6_DIR").expect("GTA6_DIR");
        let dll = std::fs::read(std::path::Path::new(&dir).join("libHttpClient.GDK.dll")).unwrap();
        let ex = exports(&dll).unwrap();
        assert_eq!(ex.len(), 129);
        assert_eq!(ex[0], Export { ordinal: 1, name: "HCAddCallRoutedHandler".into() });
        assert_eq!(ex[128], Export { ordinal: 129, name: "HCWinHttpSuspend".into() });
    }
}
