mod disasm;
mod rpf9;

use disasm::PeImage;
use rpf9::{Archive, Crypto};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// The lock every script command handler holds around its body (7,755 references).
const SCRIPT_COMMAND_LOCK: u64 = 0xAAD_44E0;
/// Resolves a 16-byte script object reference to the object it names (0x526E340, 0xC51680, 0x350170 call it).
const REF_RESOLVE: u64 = 0x43_72D0;

fn game_dir() -> PathBuf {
    std::env::var_os("GTA6_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"G:\Games\GTA.6.Recomp-InsaneRamZes"))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = args.first().map(String::as_str) else {
        eprintln!(
            "Usage: gta6-recon <rpf-check|rpf-list|rpf-search|gxt-entries|gxt-scan|gxt-en|nodes-scan|world-scan|disasm|xrefs|str-xrefs|native-handlers|handlers-reaching|ref-resolvers|func|...> ..."
        );
        std::process::exit(1);
    };
    let dir = game_dir();
    match cmd {
        "rpf-check" => cmd_rpf_check(&dir),
        "rpf-list" => cmd_rpf_list(&dir, args.get(1).expect("archive name")),
        "rpf-search" => cmd_rpf_search(&dir, args.get(1).expect("keyword"), &args[2..]),
        "dump-entry" => cmd_dump_entry(&dir, &args[1..]),
        "psin-info" => cmd_psin_info(&dir, &args[1..]),
        "gxt-entries" => cmd_gxt_entries(&dir, args.get(1).map_or("data.rpf", String::as_str)),
        "gxt-scan" => cmd_gxt_scan(&dir, &args[1..]),
        "gxt-en" => cmd_gxt_en(&dir, args.get(1).map(String::as_str)),
        "nodes-scan" => cmd_nodes_scan(&dir, args.get(1).map(String::as_str)),
        "nodes-stats" => cmd_nodes_stats(&dir, args.get(1).map(String::as_str)),
        "world-scan" => cmd_world_scan(&dir, args.get(1).map(String::as_str)),
        "disasm" => cmd_disasm(&dir, &args[1..]),
        "xrefs" => cmd_xrefs(&dir, &args[1..]),
        "str-xrefs" => cmd_str_xrefs(&dir, &args[1..]),
        "disp" => cmd_disp(&dir, &args[1..]),
        "lsns-match" => cmd_lsns_match(&dir, &args[1], &args[2]),
        "nodes-dump" => cmd_nodes_dump(&dir, &args[1]),
        "streets" => cmd_streets(&dir, args.get(1).expect("output TSV")),
        "course-route" => cmd_course_route(&dir, &args[1], &args[2]),
        "course-scan" => cmd_course_scan(&dir, &args[1..]),
        "course-judge" => cmd_course_judge(&args[1]),
        "map-check" => cmd_map_check(&dir, &args[1], &args[2..]),
        "rpf-dump-all" => cmd_rpf_dump_all(&dir, &args[1], Path::new(&args[2])),
        "func" => {
            let pe = PeImage::load(&dir.join("game_scarlett_master.exe")).expect("load pe");
            for a in &args[1..] {
                let rva = u64::from_str_radix(a.trim_start_matches("0x"), 16).expect("hex rva");
                match pe.function_of(rva) {
                    Some((b, e)) => {
                        let callers: Vec<String> = pe
                            .find_xrefs(b)
                            .into_iter()
                            .map(|(ip, k)| match pe.function_of(ip) {
                                Some((cb, _)) => format!("{k} {ip:#x} (in {cb:#x})"),
                                None => format!("{k} {ip:#x}"),
                            })
                            .collect();
                        let data: Vec<String> = pe.data_pointers_to(b).iter().map(|a| format!("{a:#x}")).collect();
                        println!(
                            "{rva:#x} in {b:#x}..{e:#x}; refs: {}; data ptrs: {}",
                            callers.join(", "),
                            data.join(" ")
                        );
                    }
                    None => println!("{rva:#x} not in a .pdata function"),
                }
            }
        }
        "lsns-ids" => cmd_lsns_ids(&dir, &args[1]),
        "ref-resolvers" => {
            // Functions that resolve a script object reference (`call 0x4372D0`) and then check its class with a
            // 32-bit class id through vtable slot 1, and how many handlers reach each within two calls.
            let pe = PeImage::load(&dir.join("game_scarlett_master.exe")).expect("load pe");
            let mut by_fn: std::collections::BTreeMap<u64, u32> = Default::default();
            for (ip, kind) in pe.find_xrefs(REF_RESOLVE) {
                if kind != "CALL" {
                    continue;
                }
                let Some((b, _)) = pe.function_of(ip) else { continue };
                for l in pe.disasm(ip, 0x20) {
                    if let Some(i) = l.find("mov edx,") {
                        let v = l[i + 8..].trim().trim_end_matches('h');
                        if let Ok(h) = u32::from_str_radix(v.split_whitespace().next().unwrap_or(""), 16) {
                            by_fn.insert(b, h);
                        }
                        break;
                    }
                }
            }
            let mut uses: std::collections::HashMap<u32, (usize, Vec<u64>)> = Default::default();
            let mut cache: std::collections::HashMap<u64, Vec<u64>> = Default::default();
            for (h, _, _) in pe.native_handlers(SCRIPT_COMMAND_LOCK) {
                let mut seen: HashSet<u32> = HashSet::new();
                let first = cache.entry(h).or_insert_with(|| pe.callees(h)).clone();
                let mut all = first.clone();
                for c in first {
                    all.extend(cache.entry(c).or_insert_with(|| pe.callees(c)).clone());
                }
                for c in all {
                    if let Some(&cls) = by_fn.get(&c)
                        && seen.insert(cls)
                    {
                        let e = uses.entry(cls).or_default();
                        e.0 += 1;
                        if e.1.len() < 3 {
                            e.1.push(h);
                        }
                    }
                }
                if !seen.is_empty() {
                    let cls: Vec<String> = seen.iter().map(|c| format!("{c:08x}")).collect();
                    eprintln!("{h:08x} {}", cls.join(","));
                }
            }
            let mut rows: Vec<_> = uses.into_iter().collect();
            rows.sort_by_key(|(_, (n, _))| std::cmp::Reverse(*n));
            for (cls, (n, ex)) in rows {
                let fns: Vec<String> =
                    by_fn.iter().filter(|(_, c)| **c == cls).map(|(f, _)| format!("{f:x}")).collect();
                let ex: Vec<String> = ex.iter().map(|h| format!("{h:x}")).collect();
                println!("class {cls:08x}: {n} handlers (e.g. {}), resolvers {}", ex.join(","), fns.join(","));
            }
        }
        "reach-counts" => {
            // For the functions listed in a file (first hex word per line), the functions each reaches within
            // `depth` direct calls; prints the most shared ones, so a common helper of a handler group shows up.
            let pe = PeImage::load(&dir.join("game_scarlett_master.exe")).expect("load pe");
            let depth: usize = args[1].parse().expect("depth");
            let roots: Vec<u64> = std::fs::read_to_string(&args[2])
                .expect("function list")
                .lines()
                .filter_map(|l| u64::from_str_radix(l.split_whitespace().next()?.trim_start_matches("0x"), 16).ok())
                .collect();
            let mut cache: std::collections::HashMap<u64, Vec<u64>> = Default::default();
            let mut counts: std::collections::HashMap<u64, usize> = Default::default();
            for &root in &roots {
                let mut seen: HashSet<u64> = HashSet::from([root]);
                let mut frontier = vec![root];
                for _ in 0..depth {
                    let mut next = Vec::new();
                    for f in frontier {
                        for c in cache.entry(f).or_insert_with(|| pe.callees(f)).clone() {
                            if pe.function_of(c).is_some_and(|(b, _)| b == c) && seen.insert(c) {
                                next.push(c);
                            }
                        }
                    }
                    frontier = next;
                }
                for f in seen {
                    if f != root {
                        *counts.entry(f).or_default() += 1;
                    }
                }
            }
            let mut rows: Vec<_> = counts.into_iter().collect();
            rows.sort_by_key(|&(f, n)| (std::cmp::Reverse(n), f));
            println!("{} roots", roots.len());
            for (f, n) in rows.into_iter().take(40) {
                println!("{f:08x} {n}");
            }
        }
        "joaat" => {
            for n in &args[1..] {
                println!("{:08x} {n}", rpf9::joaat(n));
            }
        }
        "hash-names" => cmd_hash_names(&args[1], &args[2..]),
        "self-rel-to" => {
            let pe = PeImage::load(&dir.join("game_scarlett_master.exe")).expect("load pe");
            let t = u64::from_str_radix(args[1].trim_start_matches("0x"), 16).expect("hex") as i64;
            for s in pe.sections.iter().filter(|s| s.name != ".text") {
                let data = &pe.bytes[s.raw as usize..(s.raw + s.rsize) as usize];
                for (i, w) in data.windows(4).enumerate() {
                    let p = s.va as i64 + i as i64;
                    let v = i32::from_le_bytes(w.try_into().unwrap()) as i64;
                    if p + v == t || p + 4 + v == t {
                        println!("{} {p:#x}: i32 {v:#x}", s.name);
                    }
                }
            }
        }
        "handlers-reaching" => {
            let pe = PeImage::load(&dir.join("game_scarlett_master.exe")).expect("load pe");
            let depth: usize = args[1].parse().expect("depth");
            let hex = |s: &str| u64::from_str_radix(s.trim_start_matches("0x"), 16).expect("hex");
            let mut targets: HashSet<u64> = HashSet::new();
            for a in &args[2..] {
                // `refs:LO:HI:TEXT`: every function with an instruction that references [LO, HI) and contains TEXT.
                if let Some(spec) = a.strip_prefix("refs:") {
                    let p: Vec<&str> = spec.splitn(3, ':').collect();
                    for l in pe.find_refs(hex(p[0]), hex(p[1])) {
                        if l.contains(p.get(2).copied().unwrap_or(""))
                            && let Some((b, _)) = pe.function_of(hex(&l[..8]))
                        {
                            targets.insert(b);
                        }
                    }
                    eprintln!("{a}: {} functions", targets.len());
                } else {
                    targets.insert(hex(a));
                }
            }
            let mut cache: std::collections::HashMap<u64, Vec<u64>> = Default::default();
            for (h, id, _) in pe.native_handlers(SCRIPT_COMMAND_LOCK) {
                let mut frontier = vec![(h, vec![h])];
                let mut seen: HashSet<u64> = HashSet::from([h]);
                'search: for _ in 0..depth {
                    let mut next = Vec::new();
                    for (f, path) in frontier {
                        let cs = cache.entry(f).or_insert_with(|| pe.callees(f)).clone();
                        for c in cs {
                            let mut p = path.clone();
                            p.push(c);
                            if targets.contains(&c) {
                                let p: Vec<String> = p.iter().map(|a| format!("{a:x}")).collect();
                                println!("{h:08x} {:016x} {}", id.unwrap_or(0), p.join(" > "));
                                break 'search;
                            }
                            if seen.insert(c) {
                                next.push((c, p));
                            }
                        }
                    }
                    frontier = next;
                }
            }
        }
        "native-handlers" => {
            let pe = PeImage::load(&dir.join("game_scarlett_master.exe")).expect("load pe");
            let hs = pe.native_handlers(SCRIPT_COMMAND_LOCK);
            let with_id = hs.iter().filter(|h| h.1.is_some()).count();
            let distinct: HashSet<u64> = hs.iter().filter_map(|h| h.1).collect();
            eprintln!("{} functions take the lock; {with_id} have an id, {} distinct", hs.len(), distinct.len());
            for (b, id, calls) in &hs {
                let calls: Vec<String> = calls.iter().filter(|&&c| c != 0x4b40).map(|c| format!("{c:x}")).collect();
                let id = id.map_or("-".to_owned(), |id| format!("{id:016x}"));
                println!("{b:08x} {id} [{}] {}", pe.handler_signature(*b), calls.join(","));
            }
        }
        "switch-to" => {
            let pe = PeImage::load(&dir.join("game_scarlett_master.exe")).expect("load pe");
            let wanted: Vec<u64> =
                args[1..].iter().map(|s| u64::from_str_radix(s.trim_start_matches("0x"), 16).expect("hex")).collect();
            for (ip, n, table) in pe.switches() {
                if table == 0 || n > 100_000 {
                    continue;
                }
                let Some(off) = pe.rva_to_off(table) else { continue };
                for i in 0..n as usize {
                    let Some(c) = pe.bytes.get(off + i * 4..off + i * 4 + 4) else { break };
                    let t = (table as i64 + i32::from_le_bytes(c.try_into().unwrap()) as i64) as u64;
                    if wanted.contains(&t) {
                        println!("{t:#x} is case {i} of the switch at {ip:#x} (table {table:#x}, {n} cases)");
                    }
                }
            }
        }
        "exe-find-u32" => {
            let pe = PeImage::load(&dir.join("game_scarlett_master.exe")).expect("load pe");
            let list = std::fs::read_to_string(&args[1]).expect("value list");
            let wanted: std::collections::HashMap<u32, String> = list
                .lines()
                .filter_map(|l| {
                    let mut it = l.split_whitespace();
                    let v = u32::from_str_radix(it.next()?.trim_start_matches("0x"), 16).ok()?;
                    Some((v, it.next().unwrap_or("").to_owned()))
                })
                .collect();
            for s in &pe.sections {
                let data = &pe.bytes[s.raw as usize..(s.raw + s.rsize) as usize];
                let mut hits: std::collections::BTreeMap<u32, Vec<u64>> = Default::default();
                for (i, w) in data.windows(4).enumerate() {
                    let v = u32::from_le_bytes(w.try_into().unwrap());
                    if wanted.contains_key(&v) {
                        hits.entry(v).or_default().push(s.va as u64 + i as u64);
                    }
                }
                println!("SECTION {} {} of {} values found", s.name, hits.len(), wanted.len());
                for (v, at) in hits.iter().take(60) {
                    let shown: Vec<String> = at.iter().take(4).map(|a| format!("{a:#x}")).collect();
                    println!("  {v:08x} {} x{} {}", wanted[v], at.len(), shown.join(" "));
                }
            }
        }
        "switches" => {
            let pe = PeImage::load(&dir.join("game_scarlett_master.exe")).expect("load pe");
            let min: u64 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(64);
            for (ip, n, table) in pe.switches().into_iter().filter(|&(_, n, _)| n >= min && n < 100_000) {
                println!("{ip:#x} cases={n} table={table:#x}");
            }
        }
        "rpf-find-hash" => {
            let archives: Vec<&str> = args[1].split(',').collect();
            let dump = std::env::var("RECON_DUMP_DIR").ok();
            cmd_rpf_find_hash(&dir, &archives, &args[2..], dump.as_deref());
        }
        "refs" => {
            let hex = |s: &String| u64::from_str_radix(s.trim_start_matches("0x"), 16).expect("hex rva");
            let from = hex(&args[1]);
            let to = args.get(2).map_or(from + 1, hex);
            let pe = PeImage::load(&dir.join("game_scarlett_master.exe")).expect("load pe");
            for line in pe.find_refs(from, to) {
                println!("{line}");
            }
        }
        "field-uses" => {
            let disp = u64::from_str_radix(args[1].trim_start_matches("0x"), 16).expect("hex displacement");
            let after = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(4);
            let pe = PeImage::load(&dir.join("game_scarlett_master.exe")).expect("load pe");
            for (ip, lines) in pe.field_uses(disp, after) {
                println!("{ip:08x}: {}", lines.join(" | "));
            }
        }
        "global-vec-arith" => {
            let pe = PeImage::load(&dir.join("game_scarlett_master.exe")).expect("load pe");
            for s in &pe.sections {
                println!("SECTION {} va={:#x} vsize={:#x}", s.name, s.va, s.vsize);
            }
            for (target, n, first) in pe.writable_vector_arith().into_iter().take(40) {
                println!("{target:#x} {n} first at {first:#x}");
            }
        }
        other => {
            eprintln!("unknown command {other}");
            std::process::exit(1);
        }
    }
}

fn cmd_rpf_check(dir: &Path) {
    let crypto = Crypto::from_game_dir(dir).expect("crypto");
    println!("Crypto OK: tables at file offset {:#x}, {} keys", crypto.tables_offset, crypto.key_count());
    for name in [
        "appdata0.rpf",
        "common.rpf",
        "data.rpf",
        "script.rpf",
        "packs.rpf",
        "levels.rpf",
        "navmeshes.rpf",
        "audio.rpf",
    ] {
        let p = dir.join(name);
        if !p.exists() {
            continue;
        }
        match rpf9::open_toc_from_file(&p, &crypto) {
            Ok((hdr, entries, key_idx)) => {
                println!(
                    "  {name:16} key={key_idx:2} declared={:5} recovered={:5} payload_start={:#x}",
                    hdr.entry_count,
                    entries.len(),
                    hdr.payload_start
                );
            }
            Err(e) => println!("  {name:16} ERROR: {e}"),
        }
    }
}

fn cmd_rpf_list(dir: &Path, name: &str) {
    use std::io::{Read, Seek, SeekFrom};
    let crypto = Crypto::from_game_dir(dir).expect("crypto");
    let path = dir.join(name);
    let (hdr, entries, key_idx) = rpf9::open_toc_from_file(&path, &crypto).expect("open rpf");
    let mut f = std::fs::File::open(&path).expect("open file");
    println!("{name}: key={key_idx} declared={} entries={}", hdr.entry_count, entries.len());
    for e in &entries {
        let mut raw_head = vec![0u8; (e.size as usize).min(4096)];
        let _ = f.seek(SeekFrom::Start(e.offset)).and_then(|_| f.read_exact(&mut raw_head));
        let head = if raw_head.len() >= 2 && rpf9::zlib_head(&raw_head[..2]) {
            let mut h = Vec::new();
            let _ = flate2::read::ZlibDecoder::new(raw_head.as_slice()).take(32).read_to_end(&mut h);
            h
        } else {
            raw_head[..raw_head.len().min(32)].to_vec()
        };
        let kind = rpf9::sniff(&head);
        let h = e.name_hash.map_or("-".into(), |h| format!("{h:08x}"));
        println!(
            "  [{:4}] off={:#010x} sz={:8} dec={:?} hash={h} kind={kind} flags={:#x}",
            e.index, e.offset, e.size, e.decoded_size, e.flags
        );
        if kind == "rpf" && e.size <= 32 * 1024 * 1024 {
            let mut sub_raw = vec![0u8; e.size as usize];
            if f.seek(SeekFrom::Start(e.offset)).and_then(|_| f.read_exact(&mut sub_raw)).is_ok() {
                let sub_bytes = if rpf9::zlib_head(&sub_raw[..2]) {
                    rpf9::inflate_zlib_chain(&sub_raw).unwrap_or(sub_raw)
                } else {
                    sub_raw
                };
                if let Ok(sub) = Archive::open(&sub_bytes, &crypto) {
                    println!("    -> nested rpf key={} entries={}", sub.key_index, sub.entries.len());
                    for se in sub.entries.iter().take(15) {
                        let sh = se.name_hash.map_or("-".into(), |x| format!("{x:08x}"));
                        let sk = rpf9::sniff(&sub.head(se, 32));
                        println!("       [{:4}] sz={:7} hash={sh} kind={sk}", se.index, se.size);
                    }
                    if sub.entries.len() > 15 {
                        println!("       ... ({} more)", sub.entries.len() - 15);
                    }
                }
            }
        }
    }
}

fn search_archive(prefix: &str, arch: &Archive, crypto: &Crypto, kw: &str, depth: usize) {
    let kw_low = kw.to_ascii_lowercase();
    for e in &arch.entries {
        let head = arch.head(e, 16);
        let kind = rpf9::sniff(&head);
        let label = format!("{prefix}/#{}({:?})", e.index, e.name_hash.map(|h| format!("{h:08x}")));
        if kind == "rpf" && depth < 3 {
            if let Ok(sub_bytes) = arch.read_entry(e)
                && let Ok(sub) = Archive::open(&sub_bytes, crypto)
            {
                search_archive(&label, &sub, crypto, kw, depth + 1);
            }
            continue;
        }
        if matches!(kind, "xml" | "psin" | "rbf" | "0drp" | "bin")
            && let Ok(raw) = arch.read_entry(e)
        {
            // Search readable ASCII runs
            let strs = ascii_strings(&raw, 4);
            let mut shown = 0;
            for s in strs {
                if s.to_ascii_lowercase().contains(&kw_low) {
                    if shown == 0 {
                        println!("MATCH {label} [{kind}, {} bytes]:", raw.len());
                    }
                    if shown < 10 {
                        println!("  {s}");
                    }
                    shown += 1;
                }
            }
            if shown > 10 {
                println!("  ... ({} total matches)", shown);
            }
        }
    }
}

fn ascii_strings(data: &[u8], min_len: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < data.len() {
        if (0x20..0x7F).contains(&data[i]) || data[i] == b'\t' {
            let mut j = i;
            while j < data.len() && ((0x20..0x7F).contains(&data[j]) || data[j] == b'\t') {
                j += 1;
            }
            if j - i >= min_len {
                out.push(String::from_utf8_lossy(&data[i..j]).into_owned());
            }
            i = j + 1;
        } else {
            i += 1;
        }
    }
    out
}

fn cmd_rpf_search(dir: &Path, kw: &str, archives: &[String]) {
    let crypto = Crypto::from_game_dir(dir).expect("crypto");
    for name in archives {
        let bytes = std::fs::read(dir.join(name)).expect("read rpf");
        let arch = Archive::open(&bytes, &crypto).expect("open rpf");
        search_archive(name, &arch, &crypto, kw, 0);
    }
}

fn cmd_dump_entry(dir: &Path, args: &[String]) {
    let crypto = Crypto::from_game_dir(dir).expect("crypto");
    let parts: Vec<&str> = args[0].split('/').collect();
    let bytes = std::fs::read(dir.join(parts[0])).expect("read rpf");
    let arch = Archive::open(&bytes, &crypto).expect("open rpf");
    let idx: usize = parts[1].parse().expect("index");
    let mut data = arch.read_entry(&arch.entries[idx]).expect("read entry");
    if let Some(sub_s) = parts.get(2) {
        let sub_idx: usize = sub_s.parse().expect("sub index");
        let sub = Archive::open(&data, &crypto).expect("open sub rpf");
        data = sub.read_entry(&sub.entries[sub_idx]).expect("read sub entry");
    }
    println!("Entry {} decoded={} bytes, head={:?}", args[0], data.len(), &data[..data.len().min(32)]);
    if let Some(rows) = rpf9::parse_gxt_0drpz(&data) {
        println!("0DRPz GXT table: {} rows", rows.len());
        for (h, s) in rows.iter().take(120) {
            println!("  {h:08x}: {s:?}");
        }
        return;
    }
    for s in ascii_strings(&data, 4).into_iter().take(200) {
        println!("  {s}");
    }
}

fn cmd_psin_info(dir: &Path, args: &[String]) {
    let crypto = Crypto::from_game_dir(dir).expect("crypto");
    let parts: Vec<&str> = args[0].split('/').collect();
    let bytes = std::fs::read(dir.join(parts[0])).expect("read rpf");
    let arch = Archive::open(&bytes, &crypto).expect("open rpf");
    let idx: usize = parts[1].parse().expect("index");
    let mut data = arch.read_entry(&arch.entries[idx]).expect("read entry");
    if let Some(sub_s) = parts.get(2) {
        let sub_idx: usize = sub_s.parse().expect("sub index");
        let sub = Archive::open(&data, &crypto).expect("open sub rpf");
        data = sub.read_entry(&sub.entries[sub_idx]).expect("read sub entry");
    }
    let mut off = 0usize;
    while off + 8 <= data.len() {
        let tag = String::from_utf8_lossy(&data[off..off + 4]);
        let len = u32::from_be_bytes(data[off + 4..off + 8].try_into().unwrap()) as usize;
        if len < 8 || off + len > data.len() {
            println!("  @{off:#x} BAD tag={tag:?} len={len:#x}");
            break;
        }
        println!("  @{off:#x} {tag} len={len:#x} ({len} bytes)");
        let body = &data[off + 8..off + len];
        if &data[off..off + 4] == b"LSNS" {
            for (i, c) in body.as_chunks::<8>().0.iter().enumerate().take(40) {
                let v = u64::from_le_bytes(*c);
                println!("    LSNS[{i:2}] = {v:#018x}");
            }
            println!("    LSNS total 8-byte entries: {}", body.len() / 8);
        } else if &data[off..off + 4] == b"LRSC" {
            let head_hex: Vec<String> = body.iter().take(64).map(|b| format!("{b:02x}")).collect();
            println!("    LRSC head: {}", head_hex.join(" "));
            for s in ascii_strings(body, 4).into_iter().take(40) {
                println!("    LRSC str: {s:?}");
            }
        }
        off += len;
    }
}

/// The `LSNS` words of every PSIN chunk file in `archive`, matched against `known` ("0xHASH NAME ..." lines, e.g.
/// from a GTA V or RDR2 native database): how many match as stored, and how many after the rotation that matches
/// most, per file and in all.
fn cmd_lsns_match(dir: &Path, archive: &str, known_path: &str) {
    use std::collections::HashMap;
    let known: HashMap<u64, String> = std::fs::read_to_string(known_path)
        .expect("known list")
        .lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            let h = u64::from_str_radix(it.next()?.trim_start_matches("0x"), 16).ok()?;
            Some((h, it.next()?.to_owned()))
        })
        .collect();
    let crypto = Crypto::from_game_dir(dir).expect("crypto");
    let p = dir.join(archive);
    let mut f = std::fs::File::open(&p).expect("open rpf");
    let len = f.metadata().expect("meta").len();
    let (mut files, mut words, mut raw_hits) = (0usize, 0usize, 0usize);
    let mut rot_hits = [0usize; 64];
    let mut named: HashMap<String, usize> = HashMap::new();
    let mut seen_in: HashMap<u64, usize> = HashMap::new();
    walk_rpf_entries(&mut f, &crypto, 0, len, archive, 0, &mut |label, _e, head, reader| {
        if !head.starts_with(b"PSIN") {
            return;
        }
        let Ok(data) = reader() else { return };
        let mut off = 0usize;
        while off + 8 <= data.len() {
            let tag = &data[off..off + 4];
            let clen = u32::from_be_bytes(data[off + 4..off + 8].try_into().unwrap()) as usize;
            if clen < 8 || off + clen > data.len() {
                break;
            }
            if tag == b"LSNS" {
                files += 1;
                let vals: Vec<u64> =
                    data[off + 8..off + clen].as_chunks::<8>().0.iter().map(|c| u64::from_le_bytes(*c)).collect();
                words += vals.len();
                let distinct: std::collections::HashSet<u64> = vals.iter().copied().collect();
                for v in distinct {
                    *seen_in.entry(v).or_default() += 1;
                }
                let hits = vals.iter().filter(|v| known.contains_key(v)).count();
                raw_hits += hits;
                for v in &vals {
                    if let Some(n) = known.get(v) {
                        *named.entry(n.clone()).or_default() += 1;
                    }
                    for (r, slot) in rot_hits.iter_mut().enumerate() {
                        if known.contains_key(&v.rotate_left(r as u32)) {
                            *slot += 1;
                        }
                    }
                }
                if files <= 5 {
                    println!("{label}: {} words, {hits} known as stored", vals.len());
                }
            }
            off += clen;
        }
    });
    println!("LSNS in {files} files: {words} words, {} distinct, {raw_hits} known as stored", seen_in.len());
    let mut common: Vec<(u64, usize)> = seen_in.into_iter().collect();
    common.sort_by_key(|&(_, n)| std::cmp::Reverse(n));
    println!("words in the most files: {:x?}", &common[..12.min(common.len())]);
    let mut best: Vec<(usize, usize)> = rot_hits.iter().copied().enumerate().collect();
    best.sort_by_key(|&(_, n)| std::cmp::Reverse(n));
    println!("rotate_left hits (top 5): {:?}", &best[..5]);
    let mut names: Vec<_> = named.into_iter().collect();
    names.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    for (n, c) in names.iter().take(40) {
        println!("  {c:5} {n}");
    }
}

fn cmd_gxt_entries(dir: &Path, name: &str) {
    let crypto = Crypto::from_game_dir(dir).expect("crypto");
    let bytes = std::fs::read(dir.join(name)).expect("read rpf");
    let arch = Archive::open(&bytes, &crypto).expect("open rpf");
    fn walk(prefix: &str, arch: &Archive, crypto: &Crypto, depth: usize) {
        for e in &arch.entries {
            let head = arch.head(e, 32);
            let kind = rpf9::sniff(&head);
            let h = e.name_hash.map_or("-".into(), |x| format!("{x:08x}"));
            if kind == "rpf" && depth < 3 {
                if let Ok(sb) = arch.read_entry(e)
                    && let Ok(sub) = Archive::open(&sb, crypto)
                {
                    walk(&format!("{prefix}/#{}({h})", e.index), &sub, crypto, depth + 1);
                }
            } else if kind == "0drp"
                && let Ok(raw) = arch.read_entry(e)
                && let Some(rows) = rpf9::parse_gxt_0drpz(&raw)
            {
                let sample: Vec<&str> =
                    rows.iter().map(|(_, s)| s.as_str()).filter(|s| !s.is_empty()).take(3).collect();
                println!("GXT {prefix}/#{} hash={h} rows={}: {:?}", e.index, rows.len(), sample);
            }
        }
    }
    walk(name, &arch, &crypto, 0);
}

fn cmd_gxt_scan(dir: &Path, archives: &[String]) {
    let keywords = [
        "toll",
        "camera",
        "speed",
        "radar",
        "red light",
        "redlight",
        "gps",
        "freeway",
        "expressway",
        "highway",
        "interstate",
        "turnpike",
        "causeway",
        "parkway",
        "bridge",
        "tunnel",
        "fog",
        "sunpass",
        "nav",
    ];
    for name in archives {
        let p = dir.join(name);
        println!("=== Scanning {name} for 0DRPz GXT tables ===");
        let tables = rpf9::scan_gxt_file(&p).expect("scan_gxt_file");
        let total: usize = tables.iter().map(|(_, rows)| rows.len()).sum();
        println!("Found {} tables, {} total rows", tables.len(), total);
        let mut seen = HashSet::new();
        for (off, rows) in &tables {
            for (h, s) in rows {
                let low = s.to_ascii_lowercase();
                if keywords.iter().any(|k| low.contains(k)) && seen.insert((h, s.clone())) {
                    println!("  @{off:#x} {h:08x}: {s:?}");
                }
            }
        }
    }
}

fn cmd_disasm(dir: &Path, args: &[String]) {
    let rva = u64::from_str_radix(args[0].trim_start_matches("0x"), 16).expect("hex rva");
    let len = args
        .get(1)
        .and_then(|s| match s.strip_prefix("0x") {
            Some(h) => usize::from_str_radix(h, 16).ok(),
            None => s.parse().ok(),
        })
        .unwrap_or(256);
    let pe = PeImage::load(&dir.join("game_scarlett_master.exe")).expect("load pe");
    for line in pe.disasm(rva, len) {
        println!("{line}");
    }
}

fn cmd_xrefs(dir: &Path, args: &[String]) {
    let rva = u64::from_str_radix(args[0].trim_start_matches("0x"), 16).expect("hex rva");
    let pe = PeImage::load(&dir.join("game_scarlett_master.exe")).expect("load pe");
    for (at, kind) in pe.find_xrefs(rva) {
        println!("  {kind:4} at rva {at:#x}");
    }
}

fn cmd_disp(dir: &Path, args: &[String]) {
    let pe = PeImage::load(&dir.join("game_scarlett_master.exe")).expect("load pe");
    for arg in args {
        let disp = u64::from_str_radix(arg.trim_start_matches("0x"), 16).expect("hex displacement");
        for line in pe.find_disp(disp) {
            println!("{line}");
        }
    }
}

fn cmd_str_xrefs(dir: &Path, args: &[String]) {
    let pe = PeImage::load(&dir.join("game_scarlett_master.exe")).expect("load pe");
    for (rva, s) in pe.find_rdata_strings(&args[0]) {
        let xrefs = pe.find_xrefs(rva);
        println!("STR rva={rva:#x} ({} xrefs): {s:?}", xrefs.len());
        for (at, kind) in xrefs.iter().take(10) {
            println!("  {kind:4} at rva {at:#x}");
        }
    }
}

fn english_text(dir: &Path) -> Option<(usize, Vec<rpf9::GxtRow>)> {
    let crypto = Crypto::from_game_dir(dir).expect("crypto");
    let data = std::fs::read(dir.join("data.rpf")).expect("read data.rpf");
    let arch = Archive::open(&data, &crypto).expect("open data.rpf");
    let mut english: Option<(usize, Vec<(u32, String)>)> = None;

    for e in &arch.entries {
        if e.size < 5_000_000 {
            continue;
        }
        let s = e.offset as usize;
        let end = (s + e.size as usize).min(data.len());
        let tables = rpf9::scan_gxt_slice(&data[s..end]);
        if tables.is_empty() {
            continue;
        }
        let mut all_rows = Vec::new();
        for (_, rows) in tables {
            all_rows.extend(rows);
        }
        let is_en = all_rows.iter().any(|(_, v)| v == "Personal Vehicles" || v == "GPS Route" || v == "Tollbooth");
        let sample: Vec<&str> = all_rows.iter().map(|(_, v)| v.as_str()).filter(|v| v.len() > 3).take(5).collect();
        println!(
            "data.rpf/#{} hash={:?} size={} gxt_rows={} en={is_en} sample={:?}",
            e.index,
            e.name_hash.map(|h| format!("{h:08x}")),
            e.size,
            all_rows.len(),
            sample
        );
        if is_en && english.as_ref().is_none_or(|(_, cur)| all_rows.len() > cur.len()) {
            english = Some((e.index, all_rows));
        }
    }

    english
}

fn street_keys_from(text: &str, out: &mut std::collections::HashMap<u32, (String, String)>) {
    let mut rest = text;
    while let Some(i) = rest.find("<Item key=\"") {
        let t = &rest[i + 11..];
        let Some(j) = t.find('"') else { break };
        let key = &t[..j];
        rest = &t[j..];
        let after = rest.trim_start_matches(|c| c != '>').get(1..).unwrap_or("").trim_start();
        if let Some((name, _)) = after.strip_prefix("<Name>").and_then(|x| x.split_once("</Name>"))
            && !name.trim().is_empty()
        {
            out.entry(rpf9::joaat(&key.to_ascii_lowercase()))
                .or_insert_with(|| (key.to_owned(), name.trim().to_owned()));
        }
    }
}

fn cmd_streets(dir: &Path, out_path: &str) {
    use std::collections::{BTreeSet, HashMap};
    use std::io::Write;
    let crypto = Crypto::from_game_dir(dir).expect("crypto");
    let common = std::fs::read(dir.join("common.rpf")).expect("read common.rpf");
    let arch = Archive::open(&common, &crypto).expect("open common.rpf");
    let mut keys = HashMap::new();
    walk_mem_archive("common.rpf", &arch, &crypto, 0, &mut |_, _, head, read| {
        if rpf9::sniff(head) == "xml"
            && let Ok(raw) = read()
        {
            street_keys_from(&String::from_utf8_lossy(&raw), &mut keys);
        }
    });
    let (_, rows) = english_text(dir).expect("English text table");
    let text: HashMap<_, _> = rows.into_iter().filter(|(h, _)| *h != 0).collect();
    let hashes: BTreeSet<_> = read_road_nodes(dir).iter().map(|n| n.street).filter(|&h| h != 0).collect();
    let mut w = std::io::BufWriter::new(std::fs::File::create(out_path).expect("create streets"));
    writeln!(w, "hash\tkey\tlabel\ttext").unwrap();
    for h in hashes {
        if let Some((key, label)) = keys.get(&h) {
            let name = text.get(&rpf9::joaat(&label.to_ascii_lowercase())).map_or("", String::as_str);
            writeln!(w, "{h:08x}\t{key}\t{label}\t{name}").unwrap();
        }
    }
    w.flush().unwrap();
}

fn cmd_gxt_en(dir: &Path, out_path: Option<&str>) {
    let Some((idx, rows)) = english_text(dir) else {
        println!("English language entry not found");
        return;
    };
    println!("Selected English GXT from data.rpf/#{idx}: {} rows", rows.len());
    if let Some(p) = out_path {
        use std::io::Write;
        let mut f = std::fs::File::create(p).expect("create gxt out");
        for (h, s) in &rows {
            let escaped = s.replace('\t', "\\t").replace('\r', "\\r").replace('\n', "\\n");
            let _ = writeln!(f, "{h:08x}\t{escaped}");
        }
        println!("Wrote {} rows to {p}", rows.len());
    }

    let road_kw = [
        "freeway",
        "expressway",
        "highway",
        "turnpike",
        "parkway",
        "causeway",
        "interstate",
        "skyway",
        "bridge",
        "tunnel",
        " ex ",
        "fwy",
        "hwy",
        "expy",
        "tpke",
        "pkwy",
        "route ",
        "state road",
    ];
    let misc_kw = ["toll", "sunpass", "camera", "speed", "radar", "red light", "gps", "fog", "personal vehicle"];

    println!("=== English road/highway candidates ===");
    let mut seen = HashSet::new();
    for (h, s) in &rows {
        let low = s.to_ascii_lowercase();
        if s.len() <= 80 && road_kw.iter().any(|k| low.contains(k)) && seen.insert((*h, s.clone())) {
            println!("  {h:08x} (joaat={:08x}): {s:?}", rpf9::joaat(s));
        }
    }
    println!("=== English toll/camera/gps/fog/vehicle candidates ===");
    for (h, s) in &rows {
        let low = s.to_ascii_lowercase();
        if misc_kw.iter().any(|k| low.contains(k)) && seen.insert((*h, s.clone())) {
            println!("  {h:08x}: {s:?}");
        }
    }
}

fn walk_rpf_entries<F>(
    f: &mut std::fs::File,
    crypto: &Crypto,
    base_off: u64,
    byte_len: u64,
    prefix: &str,
    depth: usize,
    cb: &mut F,
) where
    F: FnMut(&str, &rpf9::Entry, &[u8], &mut dyn FnMut() -> Result<Vec<u8>, String>),
{
    let Ok((_, entries, _)) = rpf9::open_toc_at(f, base_off, byte_len, crypto) else {
        return;
    };
    for e in &entries {
        let label = format!("{prefix}/#{}({:?})", e.index, e.name_hash.map(|h| format!("{h:08x}")));
        let head = rpf9::read_head_from_file(f, e, 32);
        let is_rpf = head.starts_with(b"9FPR");
        if is_rpf && depth < 3 {
            if !rpf9::read_head_from_file(f, e, 4).is_empty() && !is_zlib_entry(f, e) {
                walk_rpf_entries(f, crypto, e.offset, e.size, &label, depth + 1, cb);
                continue;
            }
            if depth < 2
                && e.size <= 32 * 1024 * 1024
                && let Ok(sub_bytes) = rpf9::read_entry_from_file(f, e)
                && let Ok(sub) = Archive::open(&sub_bytes, crypto)
            {
                walk_mem_archive(&label, &sub, crypto, depth + 1, cb);
                continue;
            }
        }
        let mut reader = || rpf9::read_entry_from_file(f, e);
        cb(&label, e, &head, &mut reader);
    }
}

fn is_zlib_entry(f: &mut std::fs::File, e: &rpf9::Entry) -> bool {
    use std::io::{Read, Seek, SeekFrom};
    let mut b = [0u8; 2];
    f.seek(SeekFrom::Start(e.offset)).and_then(|_| f.read_exact(&mut b)).is_ok() && rpf9::zlib_head(&b)
}

fn walk_mem_archive<F>(prefix: &str, arch: &Archive, crypto: &Crypto, depth: usize, cb: &mut F)
where
    F: FnMut(&str, &rpf9::Entry, &[u8], &mut dyn FnMut() -> Result<Vec<u8>, String>),
{
    for e in &arch.entries {
        let label = format!("{prefix}/#{}({:?})", e.index, e.name_hash.map(|h| format!("{h:08x}")));
        let head = arch.head(e, 32);
        if depth < 3
            && rpf9::sniff(&head) == "rpf"
            && let Ok(sub_bytes) = arch.read_entry(e)
            && let Ok(sub) = Archive::open(&sub_bytes, crypto)
        {
            walk_mem_archive(&label, &sub, crypto, depth + 1, cb);
            continue;
        }
        let mut reader = || arch.read_entry(e);
        cb(&label, e, &head, &mut reader);
    }
}

/// Lists the archive entries whose decoded bytes hold `joaat(name)` (little-endian) for any of `names`, with the
/// readable strings around the first hit; `dump_dir` keeps every matching entry.
fn cmd_rpf_find_hash(dir: &Path, archives: &[&str], names: &[String], dump_dir: Option<&str>) {
    let crypto = Crypto::from_game_dir(dir).expect("crypto");
    let wanted: Vec<(String, [u8; 4])> = names.iter().map(|n| (n.clone(), rpf9::joaat(n).to_le_bytes())).collect();
    for (n, h) in &wanted {
        println!("HASH {n} = {:08x}", u32::from_le_bytes(*h));
    }
    for arch_name in archives {
        let p = dir.join(arch_name);
        let mut f = std::fs::File::open(&p).expect("open rpf");
        let len = f.metadata().expect("meta").len();
        walk_rpf_entries(&mut f, &crypto, 0, len, arch_name, 0, &mut |label, e, _head, reader| {
            if e.size > 64 * 1024 * 1024 {
                return;
            }
            let Ok(raw) = reader() else { return };
            let mut hit = false;
            for (n, h) in &wanted {
                let at: Vec<usize> = raw.windows(4).enumerate().filter(|(_, w)| w == h).map(|(i, _)| i).collect();
                if at.is_empty() {
                    continue;
                }
                hit = true;
                println!("MATCH {label} [{} bytes] {n} x{} first at {:#x}", raw.len(), at.len(), at[0]);
            }
            if hit && let Some(d) = dump_dir {
                let safe: String = label.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
                let _ = std::fs::write(Path::new(d).join(format!("{safe}.bin")), &raw);
            }
        });
    }
}

/// Matches the `LSNS` words of every `script.rpf` PSIN file, read after the chunk's 12-byte header
/// (`u32 1`, `u32 0x101`, `u32 byte length`), against the handler ids listed in `handlers` (`native-handlers`
/// output). Prints the header shapes seen and the hit counts.
fn cmd_lsns_ids(dir: &Path, handlers: &str) {
    use std::collections::HashMap;
    let ids: HashMap<u64, String> = std::fs::read_to_string(handlers)
        .expect("handler list")
        .lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            let rva = it.next()?.to_owned();
            Some((u64::from_str_radix(it.next()?, 16).ok()?, rva))
        })
        .collect();
    let crypto = Crypto::from_game_dir(dir).expect("crypto");
    let mut f = std::fs::File::open(dir.join("script.rpf")).expect("open rpf");
    let len = f.metadata().expect("meta").len();
    let mut heads: HashMap<(u32, u32, bool), usize> = HashMap::new();
    let (mut words, mut hits, mut files) = (0usize, 0usize, 0usize);
    let mut used: HashMap<u64, usize> = HashMap::new();
    let first_file: std::cell::RefCell<Vec<u64>> = Default::default();
    walk_rpf_entries(&mut f, &crypto, 0, len, "script.rpf", 0, &mut |label, _e, head, reader| {
        if !head.starts_with(b"PSIN") {
            return;
        }
        let Ok(data) = reader() else { return };
        let mut off = 0usize;
        while off + 8 <= data.len() {
            let clen = u32::from_be_bytes(data[off + 4..off + 8].try_into().unwrap()) as usize;
            if clen < 8 || off + clen > data.len() {
                break;
            }
            if &data[off..off + 4] == b"LSNS" {
                let body = &data[off + 8..off + clen];
                let u = |i: usize| u32::from_le_bytes(body[i..i + 4].try_into().unwrap());
                let n_bytes = u(8) as usize;
                *heads.entry((u(0), u(4), n_bytes + 12 == body.len())).or_default() += 1;
                let vals: Vec<u64> = body[12..].as_chunks::<8>().0.iter().map(|c| u64::from_le_bytes(*c)).collect();
                let h = vals.iter().filter(|v| ids.contains_key(v)).count();
                for v in vals.iter().filter(|v| ids.contains_key(v)) {
                    *used.entry(*v).or_default() += 1;
                }
                files += 1;
                if files == 1 {
                    *first_file.borrow_mut() = vals.clone();
                }
                if files <= 3 {
                    println!("{label}: {} words, {h} handler ids", vals.len());
                }
                words += vals.len();
                hits += h;
            }
            off += clen;
        }
    });
    let first = first_file.borrow();
    let id_list: Vec<u64> = ids.keys().copied().collect();
    let mut xor: HashMap<u64, usize> = HashMap::new();
    let mut sub: HashMap<u64, usize> = HashMap::new();
    let mut rot = 0usize;
    for (i, w) in first.iter().enumerate() {
        for id in &id_list {
            *xor.entry(w ^ id).or_default() += 1;
            *sub.entry(w.wrapping_sub(*id)).or_default() += 1;
        }
        for r in 0..64 {
            if ids.contains_key(&w.rotate_left(r)) {
                rot += 1;
                println!("  word {i} rotl {r} is a handler id");
            }
        }
    }
    let top = |m: &HashMap<u64, usize>| m.values().copied().max().unwrap_or(0);
    println!("first file: best xor key covers {}, best add key covers {}, rotations hit {rot}", top(&xor), top(&sub));
    println!("LSNS headers (version, flags, length matches): {heads:?}");
    println!("{files} files, {words} words, {hits} are handler ids; {} of {} handlers used", used.len(), ids.len());
}

/// Tries 64-bit string hashes of every name in `name_files` (`0xHASH NAME NAMESPACE` lines, the GTA V / RDR2
/// native lists), in several spellings, against the handler ids in `handlers`; prints each hit.
fn cmd_hash_names(handlers: &str, name_files: &[String]) {
    let ids: HashSet<u64> = std::fs::read_to_string(handlers)
        .expect("handler list")
        .lines()
        .filter_map(|l| u64::from_str_radix(l.split_whitespace().nth(1)?, 16).ok())
        .collect();
    let fnv1a =
        |s: &[u8]| s.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3));
    let fnv1 = |s: &[u8]| s.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &b| h.wrapping_mul(0x100_0000_01b3) ^ b as u64);
    let oat = |s: &[u8]| {
        let mut h = 0u64;
        for &b in s {
            h = h.wrapping_add(b as u64);
            h = h.wrapping_add(h << 10);
            h ^= h >> 6;
        }
        h = h.wrapping_add(h << 3);
        h ^= h >> 11;
        h.wrapping_add(h << 15)
    };
    let murmur64a = |s: &[u8], seed: u64| {
        let m = 0xc6a4_a793_5bd1_e995u64;
        let mut h = seed ^ (s.len() as u64).wrapping_mul(m);
        let (chunks, rest) = s.as_chunks::<8>();
        for c in chunks {
            let mut k = u64::from_le_bytes(*c).wrapping_mul(m);
            k ^= k >> 47;
            h = (h ^ k.wrapping_mul(m)).wrapping_mul(m);
        }
        if !rest.is_empty() {
            for (i, &b) in rest.iter().enumerate() {
                h ^= (b as u64) << (8 * i);
            }
            h = h.wrapping_mul(m);
        }
        h ^= h >> 47;
        h = h.wrapping_mul(m);
        h ^ (h >> 47)
    };
    let crc64 = |s: &[u8], poly: u64| {
        let mut c = !0u64;
        for &b in s {
            c ^= b as u64;
            for _ in 0..8 {
                c = if c & 1 != 0 { (c >> 1) ^ poly } else { c >> 1 };
            }
        }
        !c
    };
    type H<'a> = (&'a str, Box<dyn Fn(&[u8]) -> u64 + 'a>);
    let hashes: Vec<H> = vec![
        ("fnv1a", Box::new(fnv1a)),
        ("fnv1", Box::new(fnv1)),
        ("oat64", Box::new(oat)),
        ("murmur64a0", Box::new(move |s| murmur64a(s, 0))),
        ("crc64ecma", Box::new(move |s| crc64(s, 0xC96C_5795_D787_0F42))),
        ("crc64iso", Box::new(move |s| crc64(s, 0xD800_0000_0000_0000))),
    ];
    let mut tried = 0usize;
    for f in name_files {
        for line in std::fs::read_to_string(f).expect("names").lines() {
            let mut it = line.split_whitespace();
            let (Some(_), Some(name)) = (it.next(), it.next()) else { continue };
            let ns = it.next().unwrap_or("");
            let lower = name.to_ascii_lowercase();
            let spellings = [
                name.to_owned(),
                lower.clone(),
                format!("{ns}::{name}"),
                format!("{}::{lower}", ns.to_ascii_lowercase()),
                format!("{ns}_{name}"),
            ];
            for sp in &spellings {
                for (hn, h) in &hashes {
                    tried += 1;
                    let v = h(sp.as_bytes());
                    for (form, val) in [("", v), ("~", !v), ("swap", v.swap_bytes())] {
                        if ids.contains(&val) {
                            println!("HIT {hn}{form} {sp:?} = {val:016x}");
                        }
                    }
                }
            }
        }
    }
    println!("tried {tried} name/hash pairs against {} ids", ids.len());
}

/// Writes every leaf entry of `archive`, decoded, to `out` as `<label>.bin`.
fn cmd_rpf_dump_all(dir: &Path, archive: &str, out: &Path) {
    let crypto = Crypto::from_game_dir(dir).expect("crypto");
    std::fs::create_dir_all(out).expect("out dir");
    let mut f = std::fs::File::open(dir.join(archive)).expect("open rpf");
    let len = f.metadata().expect("meta").len();
    let mut n = 0usize;
    walk_rpf_entries(&mut f, &crypto, 0, len, archive, 0, &mut |label, _e, _head, reader| {
        let Ok(raw) = reader() else {
            println!("FAIL {label}");
            return;
        };
        let safe: String = label.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
        std::fs::write(out.join(format!("{safe}.bin")), &raw).expect("write entry");
        n += 1;
    });
    println!("wrote {n} entries to {}", out.display());
}

fn cmd_nodes_scan(dir: &Path, dump_dir: Option<&str>) {
    use std::collections::HashMap;
    let crypto = Crypto::from_game_dir(dir).expect("crypto");
    let mut targets: HashMap<u32, String> = HashMap::with_capacity(16_000);
    for id in 0..4800u32 {
        for cand in [format!("nodes{id}"), format!("nodes{id}.ynd"), format!("nodes{id}.ynv")] {
            targets.insert(rpf9::joaat(&cand), cand);
        }
    }
    let mut dumped = 0usize;
    let mut total_matched = 0usize;
    let mut hdr_counts: HashMap<[u8; 8], usize> = HashMap::new();
    let mut nav1_samples = 0usize;
    let mut nav4_samples = 0usize;
    let mut nav4_dumped = false;

    for arch_name in ["navmeshes.rpf", "levels.rpf", "data.rpf", "packs.rpf", "common.rpf"] {
        let p = dir.join(arch_name);
        if !p.exists() {
            continue;
        }
        let mut f = std::fs::File::open(&p).expect("open rpf");
        let len = f.metadata().expect("meta").len();
        walk_rpf_entries(&mut f, &crypto, 0, len, arch_name, 0, &mut |label, e, head, reader| {
            if let Some(h) = e.name_hash
                && let Some(name) = targets.get(&h)
            {
                total_matched += 1;
                if total_matched <= 15 {
                    println!("NODE HIT {label}: {name} off={:#x} sz={} dec={:?}", e.offset, e.size, e.decoded_size);
                }
                if let Ok(raw) = reader() {
                    if let Some(d) = dump_dir
                        && dumped < 3
                    {
                        let out = Path::new(d).join(format!("{name}.bin"));
                        let _ = std::fs::write(&out, &raw);
                        println!("  dumped {} bytes -> {}", raw.len(), out.display());
                        dumped += 1;
                    }
                    if raw.len() >= 8 {
                        let k: [u8; 8] = raw[..8].try_into().unwrap();
                        *hdr_counts.entry(k).or_default() += 1;
                    }
                }
            }
            if arch_name == "navmeshes.rpf" && rpf9::sniff(head) == "0drp" {
                let is_1 = label.starts_with("navmeshes.rpf/#1(");
                let is_4 = label.starts_with("navmeshes.rpf/#4(");
                if ((is_1 && nav1_samples < 3) || (is_4 && nav4_samples < 3))
                    && let Ok(raw) = reader()
                {
                    if is_1 {
                        nav1_samples += 1;
                    } else {
                        nav4_samples += 1;
                        if !nav4_dumped && let Some(d) = dump_dir {
                            let out = Path::new(d).join("navmeshes_4_sample.0drp.bin");
                            let _ = std::fs::write(&out, &raw);
                            println!("  dumped navmeshes/#4 sample ({} bytes) -> {}", raw.len(), out.display());
                            nav4_dumped = true;
                        }
                    }
                    println!("0DRPz {label} sz={} desc={:x?}", raw.len(), rpf9::describe_0drpz(&raw));
                }
            }
        });
    }
    println!("Total nodes%d name_hash hits: {total_matched}, unique 8B headers: {hdr_counts:?}");
}

fn cmd_world_scan(dir: &Path, extra_names: Option<&str>) {
    use std::collections::HashMap;
    let crypto = Crypto::from_game_dir(dir).expect("crypto");
    let mut interesting = vec![
        "tollbooth",
        "toll_booth",
        "tollgate",
        "toll_gate",
        "toll_barrier",
        "tollbarrier",
        "toll_plaza",
        "tollplaza",
        "sunpass",
        "ezpass",
        "speedcamera",
        "speed_camera",
        "speed_cam",
        "speedcam",
        "traffic_camera",
        "traffic_cam",
        "redlight_camera",
        "red_light_camera",
        "cctv",
        "gantry",
        "toll_gantry",
        "prop_toll_gate",
        "prop_tollbooth",
        "ds_18_toll_booth_attendant_1",
        "ma_mar_01_toll_booth_attendant_1",
        "port_parking_toll_booth_security_1",
    ]
    .into_iter()
    .map(|s| (rpf9::joaat(&s.to_ascii_lowercase()), s.to_string()))
    .collect::<HashMap<u32, String>>();

    if let Some(path) = extra_names
        && let Ok(txt) = std::fs::read_to_string(path)
    {
        for line in txt.lines() {
            let trimmed = line.trim();
            if !trimmed.is_empty() {
                interesting.insert(rpf9::joaat(&trimmed.to_ascii_lowercase()), trimmed.to_string());
            }
        }
    }

    let p = dir.join("levels.rpf");
    let mut f = std::fs::File::open(&p).expect("open levels.rpf");
    let len = f.metadata().expect("meta").len();

    let mut files_0drpz = 0usize;
    let mut mapdata_files = 0usize;
    let mut entity_count = 0usize;
    let mut min_x = f32::MAX;
    let mut max_x = f32::MIN;
    let mut min_y = f32::MAX;
    let mut max_y = f32::MIN;
    let mut hits = Vec::new();

    let mut last_top = String::new();
    let mut top_seen = 0usize;
    walk_rpf_entries(&mut f, &crypto, 0, len, "levels.rpf", 0, &mut |label, e, head, reader| {
        if let Some(top) = label.strip_prefix("levels.rpf/#").and_then(|s| s.split('/').next())
            && top != last_top
        {
            last_top = top.to_string();
            top_seen += 1;
            if top_seen.is_multiple_of(250) {
                eprintln!(
                    "[world-scan] top={top_seen} files_0drpz={files_0drpz} mapdata={mapdata_files} ents={entity_count}"
                );
            }
        }
        if e.size < 64 || e.size > 2_000_000 || rpf9::sniff(head) != "0drp" {
            return;
        }
        files_0drpz += 1;
        let Ok(raw) = reader() else { return };
        let Some((stride, ents)) = rpf9::parse_0drpz_entities(&raw) else { return };
        mapdata_files += 1;
        if mapdata_files <= 3 {
            println!("CMapData sample {label} stride={stride:#x} ents={}", ents.len());
        }
        for (arch, pos) in ents {
            entity_count += 1;
            min_x = min_x.min(pos[0]);
            max_x = max_x.max(pos[0]);
            min_y = min_y.min(pos[1]);
            max_y = max_y.max(pos[1]);
            if let Some(name) = interesting.get(&arch) {
                hits.push((name.clone(), arch, pos, label.to_string()));
            }
        }
    });

    println!(
        "levels.rpf: 0DRPz_files={files_0drpz} mapdata_files={mapdata_files} entities={entity_count} bbox=[x:{min_x:.1}..{max_x:.1}, y:{min_y:.1}..{max_y:.1}]"
    );
    println!("Interesting archetype hits: {}", hits.len());
    for (name, arch, pos, label) in hits.iter().take(100) {
        println!("  {name} ({arch:08x}) at ({:.1}, {:.1}, {:.1}) in {label}", pos[0], pos[1], pos[2]);
    }
}

fn le_u16(b: &[u8], off: usize) -> u16 {
    u16::from_le_bytes(b[off..off + 2].try_into().unwrap())
}

fn le_u32(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes(b[off..off + 4].try_into().unwrap())
}

fn le_u64(b: &[u8], off: usize) -> u64 {
    u64::from_le_bytes(b[off..off + 8].try_into().unwrap())
}

fn le_f32(b: &[u8], off: usize) -> f32 {
    f32::from_le_bytes(b[off..off + 4].try_into().unwrap())
}

/// One road node from `levels.rpf/#1456`, with what its links say about the road.
struct RoadNode {
    addr: u32,
    pos: [f32; 3],
    /// `+0x0C` u64 (SixNG `paths.rs` `NODE_FLAGS`).
    flags: u64,
    class: u8,
    street: u32,
    links: u8,
    /// Most lanes any of its links has in one direction.
    lanes: u8,
    /// `+0x24` read as an f16, the speed limit in m/s in the Xbox build's layout (walkthestars/GTA6-Asset-Info,
    /// formats/16-roads.md).
    speed: f32,
    /// Each link as (target address, lanes `+0x1A`, lanes `+0x1B`, flags `+0x14`).
    out: Vec<(u32, u8, u8, u32)>,
}

/// An IEEE 754 half-precision value.
fn f16_to_f32(h: u16) -> f32 {
    let (sign, exp, frac) = (u32::from(h >> 15), u32::from((h >> 10) & 0x1F), u32::from(h & 0x3FF));
    let mag = match exp {
        0 => frac as f32 * 2f32.powi(-24),
        0x1F if frac == 0 => f32::INFINITY,
        0x1F => f32::NAN,
        _ => f32::from_bits((exp + 112) << 23 | frac << 13),
    };
    if sign == 1 { -mag } else { mag }
}

/// Every node of every `nodes%d` region file (layout in docs/gta6-evidence.md 2.1).
fn read_road_nodes(dir: &Path) -> Vec<RoadNode> {
    let crypto = Crypto::from_game_dir(dir).expect("crypto");
    let regions: std::collections::HashMap<u32, u32> =
        (0..4800u32).map(|id| (rpf9::joaat(&format!("nodes{id}")), id)).collect();
    let mut f = std::fs::File::open(dir.join("levels.rpf")).expect("open levels.rpf");
    let len = f.metadata().expect("meta").len();
    let (_, top, _) = rpf9::open_toc_at(&mut f, 0, len, &crypto).expect("levels toc");
    let nodes_rpf = top.into_iter().find(|e| e.index == 1456).expect("levels/#1456");
    let (_, entries, _) = rpf9::open_toc_at(&mut f, nodes_rpf.offset, nodes_rpf.size, &crypto).expect("#1456 toc");
    let mut out = Vec::new();
    for e in &entries {
        if !e.name_hash.is_some_and(|h| regions.contains_key(&h)) {
            continue;
        }
        let Ok(raw) = rpf9::read_entry_from_file(&mut f, e) else { continue };
        if raw.len() < 0x50 {
            continue;
        }
        let Some(desc) = le_u64(&raw, 0x38).checked_sub(0x5000_0000).map(|v| v as usize) else { continue };
        let table = le_u64(&raw, 0x08).checked_sub(0x5000_0000).map_or(raw.len(), |v| v as usize);
        let (mut nodes, mut links) = (None, None);
        let mut off = desc;
        while off + 16 <= table.min(raw.len()) {
            let (h, sz, ptr) = (le_u32(&raw, off), le_u32(&raw, off + 4) as usize, le_u64(&raw, off + 8));
            if let Some(p) = ptr.checked_sub(0x5000_0000).map(|v| v as usize)
                && p + sz <= raw.len()
            {
                match h {
                    0xa2a1_07f9 => nodes = Some((p, sz / 0x34)),
                    0x7177_e247 => links = Some((p, sz / 0x20)),
                    _ => {}
                }
            }
            off += 16;
        }
        let Some((n_off, n_cnt)) = nodes else { continue };
        let (l_off, l_cnt) = links.unwrap_or((0, 0));
        for i in 0..n_cnt {
            let no = n_off + i * 0x34;
            let base = i16::from_le_bytes([raw[no + 0x26], raw[no + 0x27]]);
            let count = raw[no + 0x2c];
            let links: Vec<(u32, u8, u8, u32)> = (0..count as usize)
                .filter_map(|k| usize::try_from(base).ok().map(|b| b + k))
                .filter(|&li| li < l_cnt)
                .map(|li| {
                    let lo = l_off + li * 0x20;
                    (le_u32(&raw, lo + 4), raw[lo + 0x1a], raw[lo + 0x1b], le_u32(&raw, lo + 0x14))
                })
                .collect();
            let lanes = links.iter().map(|l| l.1.max(l.2)).max().unwrap_or(0);
            out.push(RoadNode {
                addr: le_u32(&raw, no + 0x14),
                pos: [le_f32(&raw, no), le_f32(&raw, no + 4), le_f32(&raw, no + 8)],
                flags: le_u64(&raw, no + 0x0c),
                class: raw[no + 0x2b],
                street: le_u32(&raw, no + 0x20),
                links: count,
                lanes,
                speed: f16_to_f32(u16::from_le_bytes([raw[no + 0x24], raw[no + 0x25]])),
                out: links,
            });
        }
    }
    out
}

/// Writes every road node as a TSV row.
fn cmd_nodes_dump(dir: &Path, out_path: &str) {
    use std::io::Write;
    let nodes = read_road_nodes(dir);
    let mut w = std::io::BufWriter::new(std::fs::File::create(out_path).expect("create"));
    writeln!(w, "addr\tx\ty\tz\tflags\tclass\tstreet\tlinks\tlanes\tspeed\tout").unwrap();
    for n in &nodes {
        let out: Vec<String> =
            n.out.iter().map(|(to, back, fwd, flags)| format!("{to:08x}/{back}/{fwd}/{flags:x}")).collect();
        writeln!(
            w,
            "{:08x}\t{:.2}\t{:.2}\t{:.2}\t{:016x}\t{}\t{:08x}\t{}\t{}\t{:.2}\t{}",
            n.addr,
            n.pos[0],
            n.pos[1],
            n.pos[2],
            n.flags,
            n.class,
            n.street,
            n.links,
            n.lanes,
            n.speed,
            out.join(" ")
        )
        .unwrap();
    }
    println!("{} nodes -> {out_path}", nodes.len());
}

/// The car road graph: nodes without the footpath (`0x1000`), water (`0x8`) or blocked (`0x40`, evidence 2.1)
/// flag, and each link a car may take from its node (`+0x1B` lanes, link flag 4 clear), with its length.
struct RoadGraph {
    nodes: Vec<RoadNode>,
    next: Vec<Vec<(usize, f64)>>,
}

const FOOTPATH: u64 = 0x1000;
/// Boat routes: 88.5% of the 23,984 nodes with this flag sit at z 0.30 (sea level), against 0.06% of the other
/// car nodes; a course spawned on one put the car in the water, 188 m from the GPS route's start.
const WATER: u64 = 0x8;
const NODE_BLOCKED: u64 = 0x40;
const LINK_BLOCKED: u32 = 4;
/// Class of the 70/60/65 mph three-lane one-way carriageways (`nodes-dump`, speed `+0x24`).
const FREEWAY_CLASS: u8 = 0;

fn car_node(n: &RoadNode) -> bool {
    n.flags & (FOOTPATH | WATER | NODE_BLOCKED) == 0
}

fn dist2(a: [f32; 3], b: [f32; 3]) -> f64 {
    f64::from(a[0] - b[0]).hypot(f64::from(a[1] - b[1]))
}

/// The heading from `a` to `b` in the game's convention: 0 along +y, counter-clockwise, degrees.
fn bearing(a: [f32; 3], b: [f32; 3]) -> f64 {
    f64::from(a[0] - b[0]).atan2(f64::from(b[1] - a[1])).to_degrees()
}

/// `d` in [-180, 180): positive turns left.
fn wrap(d: f64) -> f64 {
    (d + 540.0).rem_euclid(360.0) - 180.0
}

impl RoadGraph {
    fn new(nodes: Vec<RoadNode>) -> Self {
        let index: std::collections::HashMap<u32, usize> =
            nodes.iter().enumerate().filter(|(_, n)| car_node(n)).map(|(i, n)| (n.addr, i)).collect();
        let next = nodes
            .iter()
            .map(|n| {
                if !car_node(n) {
                    return Vec::new();
                }
                n.out
                    .iter()
                    .filter(|l| l.2 > 0 && l.3 & LINK_BLOCKED == 0)
                    .filter_map(|l| index.get(&l.0).map(|&j| (j, dist2(n.pos, nodes[j].pos))))
                    .collect()
            })
            .collect();
        RoadGraph { nodes, next }
    }

    /// The quickest path by each node's speed limit, as node indices.
    fn path(&self, from: usize, to: usize) -> Option<Vec<usize>> {
        use std::cmp::Reverse;
        let mut cost = vec![f64::INFINITY; self.nodes.len()];
        let mut prev = vec![usize::MAX; self.nodes.len()];
        let mut heap = std::collections::BinaryHeap::new();
        cost[from] = 0.0;
        heap.push(Reverse((0f64.to_bits(), from)));
        while let Some(Reverse((c, i))) = heap.pop() {
            let c = f64::from_bits(c);
            if c > cost[i] {
                continue;
            }
            if i == to {
                break;
            }
            let speed = f64::from(self.nodes[i].speed).max(5.0);
            for &(j, len) in &self.next[i] {
                let nc = c + len / speed;
                if nc < cost[j] {
                    cost[j] = nc;
                    prev[j] = i;
                    heap.push(Reverse((nc.to_bits(), j)));
                }
            }
        }
        if cost[to].is_infinite() {
            return None;
        }
        let mut path = vec![to];
        while *path.last().unwrap() != from {
            path.push(prev[*path.last().unwrap()]);
        }
        path.reverse();
        Some(path)
    }

    /// What a driver meets along `path` starting with heading `heading`: (metres from the start, node index, what).
    /// A turn is a heading change of 30° or more between 20 m before and 20 m after a junction node; a keep is a
    /// junction the path leaves within 30° while another forward branch leaves within 50°.
    fn events(&self, path: &[usize], heading: f64) -> Vec<(f64, usize, String)> {
        let pts: Vec<[f32; 3]> = path.iter().map(|&i| self.nodes[i].pos).collect();
        let mut cum = vec![0.0];
        for w in pts.windows(2) {
            cum.push(cum.last().unwrap() + dist2(w[0], w[1]));
        }
        let back = |k: usize| (0..k).rev().find(|&b| cum[k] - cum[b] >= 20.0).unwrap_or(0);
        let ahead = |k: usize| (k + 1..pts.len()).find(|&f| cum[f] - cum[k] >= 20.0).unwrap_or(pts.len() - 1);
        let mut out = Vec::new();
        let first = bearing(pts[0], pts[ahead(0)]);
        if wrap(first - heading).abs() > 135.0 {
            out.push((0.0, path[0], format!("uturn-start (path {first:.0}, car {heading:.0})")));
        }
        let mut last_turn: Option<(f64, f64)> = None;
        for k in 1..pts.len() - 1 {
            let (n, before) = (&self.nodes[path[k]], &self.nodes[path[k - 1]]);
            if before.class != FREEWAY_CLASS && n.class == FREEWAY_CLASS {
                out.push((cum[k], path[k], format!("freeway-on from class {}", before.class)));
            }
            if before.class == FREEWAY_CLASS && n.class != FREEWAY_CLASS {
                out.push((cum[k], path[k], format!("freeway-off to class {}", n.class)));
            }
            if n.out.len() < 3 {
                continue;
            }
            let into = bearing(pts[back(k)], pts[k]);
            let turn = wrap(bearing(pts[k], pts[ahead(k)]) - into);
            if turn.abs() >= 30.0 {
                if last_turn.is_some_and(|(at, t)| cum[k] - at < 25.0 && t.signum() == turn.signum()) {
                    continue;
                }
                last_turn = Some((cum[k], turn));
                let side = if turn > 0.0 { "L" } else { "R" };
                let sharp = if turn.abs() >= 110.0 { " sharp" } else { "" };
                out.push((cum[k], path[k], format!("turn-{side}{sharp} {turn:+.0}")));
                continue;
            }
            let own = wrap(bearing(pts[k], pts[k + 1]) - into);
            let other = self.next[path[k]]
                .iter()
                .filter(|&&(j, _)| j != path[k + 1] && j != path[k - 1])
                .map(|&(j, _)| wrap(bearing(pts[k], self.nodes[j].pos) - into))
                .filter(|o| o.abs() < 50.0)
                .min_by(|a, b| a.abs().total_cmp(&b.abs()));
            if let Some(o) = other {
                let side = if own > o { "L" } else { "R" };
                out.push((cum[k], path[k], format!("keep-{side} {own:+.0} (other {o:+.0})")));
            }
        }
        out
    }

    fn nearest_car_node(&self, p: [f64; 2]) -> Option<usize> {
        NodeGrid::new(&self.nodes).nearest(p, 200.0, |n| car_node(n) && n.class != FREEWAY_CLASS).map(|(i, _)| i)
    }

    fn length(&self, path: &[usize]) -> f64 {
        path.windows(2).map(|w| dist2(self.nodes[w[0]].pos, self.nodes[w[1]].pos)).sum()
    }

    fn freeway_m(&self, path: &[usize]) -> f64 {
        path.windows(2)
            .filter(|w| self.nodes[w[0]].class == FREEWAY_CLASS && self.nodes[w[1]].class == FREEWAY_CLASS)
            .map(|w| dist2(self.nodes[w[0]].pos, self.nodes[w[1]].pos))
            .sum()
    }

    /// The heading along the first forward link of node `i`.
    fn heading_at(&self, i: usize) -> Option<f64> {
        self.next[i].first().map(|&(j, _)| bearing(self.nodes[i].pos, self.nodes[j].pos))
    }
}

fn parse_floats(s: &str) -> Vec<f64> {
    s.split(',').map(|v| v.trim().parse().expect("number")).collect()
}

/// `course-route sx,sy[,heading] dx,dy`: the quickest car path between the nodes nearest two points, what a driver
/// meets on it, and the `PqpNavi.test.ini` course keys for it. Without a heading the car faces along the road.
fn cmd_course_route(dir: &Path, from: &str, to: &str) {
    let g = RoadGraph::new(read_road_nodes(dir));
    let (f, t) = (parse_floats(from), parse_floats(to));
    let s = g.nearest_car_node([f[0], f[1]]).expect("no car node near the start");
    let d = g.nearest_car_node([t[0], t[1]]).expect("no car node near the destination");
    let heading = f.get(2).copied().or_else(|| g.heading_at(s)).unwrap_or(0.0);
    let Some(path) = g.path(s, d) else {
        println!("no path from {:08x} to {:08x}", g.nodes[s].addr, g.nodes[d].addr);
        return;
    };
    let (sn, dn) = (&g.nodes[s], &g.nodes[d]);
    println!(
        "start {:08x} class {} at {:.1},{:.1},{:.1}; destination {:08x} class {} at {:.1},{:.1},{:.1}",
        sn.addr, sn.class, sn.pos[0], sn.pos[1], sn.pos[2], dn.addr, dn.class, dn.pos[0], dn.pos[1], dn.pos[2]
    );
    println!("path: {} nodes, {:.0} m, {:.0} m on freeway", path.len(), g.length(&path), g.freeway_m(&path));
    for (at, i, what) in g.events(&path, heading) {
        let n = &g.nodes[i];
        println!(
            "  {at:7.0} m  {:08x} class {:2} {:5.2} m/s  ({:.1},{:.1})  {what}",
            n.addr, n.class, n.speed, n.pos[0], n.pos[1]
        );
    }
    println!(
        "spawn_at={:.1},{:.1},{:.1},{heading:.0}\nwaypoint={:.1},{:.1},{:.1}",
        sn.pos[0],
        sn.pos[1],
        sn.pos[2] + 1.0,
        dn.pos[0],
        dn.pos[1],
        dn.pos[2]
    );
}

/// `course-scan cx,cy radius pairs seed [min_m max_m]`: random start and destination nodes within `radius` of a
/// centre (the start mid-road, facing along it), one line per path between `min_m` and `max_m` long with counts of
/// what it meets.
fn cmd_course_scan(dir: &Path, args: &[String]) {
    let g = RoadGraph::new(read_road_nodes(dir));
    let c = parse_floats(&args[0]);
    let radius: f64 = args[1].parse().expect("radius");
    let pairs: usize = args[2].parse().expect("pairs");
    let mut seed: u64 = args[3].parse().expect("seed");
    let (min_m, max_m) = (
        args.get(4).map_or(1000.0, |v| v.parse().expect("min_m")),
        args.get(5).map_or(3000.0, |v| v.parse().expect("max_m")),
    );
    let mut rand = |n: usize| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) as usize % n
    };
    let near = |n: &RoadNode| {
        car_node(n) && f64::from(n.pos[0] - c[0] as f32).hypot(f64::from(n.pos[1] - c[1] as f32)) <= radius
    };
    let starts: Vec<usize> = (0..g.nodes.len())
        .filter(|&i| near(&g.nodes[i]) && g.nodes[i].class != FREEWAY_CLASS && g.nodes[i].out.len() == 2)
        .filter(|&i| !g.next[i].is_empty())
        .collect();
    let ends: Vec<usize> =
        (0..g.nodes.len()).filter(|&i| near(&g.nodes[i]) && g.nodes[i].class != FREEWAY_CLASS).collect();
    println!("{} start nodes, {} destination nodes", starts.len(), ends.len());
    for _ in 0..pairs {
        let (s, d) = (starts[rand(starts.len())], ends[rand(ends.len())]);
        let Some(path) = g.path(s, d) else { continue };
        let len = g.length(&path);
        if !(min_m..=max_m).contains(&len) {
            continue;
        }
        let heading = g.heading_at(s).unwrap_or(0.0);
        let events = g.events(&path, heading);
        let count = |p: &str| events.iter().filter(|e| e.2.starts_with(p)).count();
        let sharp_r = events.iter().filter(|e| e.2.starts_with("turn-R sharp")).count();
        let (sn, dn) = (&g.nodes[s], &g.nodes[d]);
        println!(
            "{:.1},{:.1},{:.1},{heading:.0} -> {:.1},{:.1},{:.1} len={len:.0} fw={:.0} L={} R={} sharpR={sharp_r} keep={} on={} off={}",
            sn.pos[0],
            sn.pos[1],
            sn.pos[2] + 1.0,
            dn.pos[0],
            dn.pos[1],
            dn.pos[2],
            g.freeway_m(&path),
            count("turn-L"),
            count("turn-R"),
            count("keep"),
            count("freeway-on"),
            count("freeway-off"),
        );
    }
}

/// The value of ` key=` in a log line, up to the next space.
fn log_field<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let at = line.find(&format!(" {key}="))? + key.len() + 2;
    Some(line[at..].split(' ').next().unwrap_or(""))
}

fn log_v3(s: &str) -> Option<[f32; 3]> {
    let v: Vec<f32> = s.split(',').map(|c| c.parse().ok()).collect::<Option<_>>()?;
    (v.len() == 3).then(|| [v[0], v[1], v[2]])
}

/// One GPS slot 0 route as a `ROUTE` line logged it (points in driving order), at the last `gt` before it.
struct LoggedRoute {
    gt: u32,
    pts: Vec<[f32; 3]>,
    /// (point index, flag, maneuver, side).
    turns: Vec<[u32; 4]>,
}

/// A game turn-table entry as it stood over the run: where it sits, its code and side, when it was listed.
struct SeenTurn {
    pos: [f32; 3],
    maneuver: u32,
    side: u32,
    flags: Vec<u32>,
    first_gt: u32,
    last_gt: u32,
    /// The route's heading change 20 m and 40 m either side of the point, positive left.
    geometry: (f64, f64),
}

/// Along `pts` (cumulative `cum`), the heading change at `k` measured `reach` metres either side.
fn bend(pts: &[[f32; 3]], cum: &[f64], k: usize, reach: f64) -> f64 {
    let back = (0..k).rev().find(|&b| cum[k] - cum[b] >= reach).unwrap_or(0);
    let ahead = (k + 1..pts.len()).find(|&f| cum[f] - cum[k] >= reach).unwrap_or(pts.len() - 1);
    if back == k || ahead == k {
        return 0.0;
    }
    wrap(bearing(pts[k], pts[ahead]) - bearing(pts[back], pts[k]))
}

fn cumulative(pts: &[[f32; 3]]) -> Vec<f64> {
    let mut cum = vec![0.0];
    for w in pts.windows(2) {
        cum.push(cum.last().unwrap() + dist2(w[0], w[1]));
    }
    cum
}

const MANEUVER_CUES: [&str; 17] = [
    "turn_left",
    "turn_right",
    "keep_left",
    "keep_right",
    "u_turn",
    "exit_left",
    "exit_right",
    "highway_enter",
    "and_then_turn_left",
    "and_then_turn_right",
    "and_then_keep_left",
    "and_then_keep_right",
    "and_then_u_turn",
    "and_then_exit_left",
    "and_then_exit_right",
    "and_then_highway_enter",
    "sharp_curve",
];

/// `course-judge <log>`: a course run's driven track set against GPS slot 0's turn table and PqpNavi's cues. Lists
/// the course steps, every turn-table entry (code, side, the route's bend there, how close the car came and how it
/// turned there), the turns the car drove (a heading change of 45° or more over 30 m either side), and every cue
/// with the car's position and the next driven turn's side and track distance.
fn cmd_course_judge(path: &str) {
    let text = std::fs::read_to_string(path).expect("read log");
    let mut gt = 0u32;
    let mut track: Vec<(u32, [f32; 3], f32)> = Vec::new();
    let mut routes: Vec<LoggedRoute> = Vec::new();
    let mut cues: Vec<(u32, String)> = Vec::new();
    println!("== course");
    for line in text.lines() {
        if let Some(g) = log_field(line, "gt").and_then(|g| g.parse().ok()) {
            gt = g;
        }
        let kind = line.split(' ').next().unwrap_or("");
        match kind {
            "T" if log_field(line, "car") != Some("0") => {
                let (Some(pos), Some(spd)) = (
                    log_field(line, "pos").and_then(log_v3),
                    log_field(line, "spd").and_then(|v| v.parse::<f32>().ok()),
                ) else {
                    continue;
                };
                track.push((gt, pos, spd));
            }
            "ROUTE" if log_field(line, "slot") == Some("0") => {
                let inner = |key: &str| {
                    let start = line.find(&format!("{key}=["))? + key.len() + 2;
                    Some(&line[start..start + line[start..].find(']')?])
                };
                let pts: Vec<[f32; 3]> =
                    inner("pts").unwrap_or("").split(';').filter(|s| !s.is_empty()).filter_map(log_v3).collect();
                let turns: Vec<[u32; 4]> = inner("turns")
                    .unwrap_or("")
                    .split_whitespace()
                    .filter_map(|w| {
                        let v: Vec<u32> = w.split(':').map(|n| n.parse().ok()).collect::<Option<_>>()?;
                        <[u32; 4]>::try_from(v).ok()
                    })
                    .collect();
                routes.push(LoggedRoute { gt, pts, turns });
            }
            "CUE" | "DROP" => cues.push((gt, line.to_owned())),
            "COURSE" if !line.contains(" driving: ") => println!("{line}"),
            "GPSREAD" => println!("{line}"),
            _ => {}
        }
    }
    let tpos: Vec<[f32; 3]> = track.iter().map(|t| t.1).collect();
    let tcum = cumulative(&tpos);
    let at_gt = |g: u32| track.iter().position(|t| t.0 >= g).unwrap_or(track.len().saturating_sub(1));
    println!("\n== track: {} samples, {:.0} m driven", track.len(), tcum.last().copied().unwrap_or(0.0));

    let mut seen: Vec<SeenTurn> = Vec::new();
    for r in &routes {
        let cum = cumulative(&r.pts);
        for &[index, flag, maneuver, side] in &r.turns {
            let Some(&pos) = r.pts.get(index as usize) else { continue };
            let k = index as usize;
            match seen.iter_mut().find(|s| s.maneuver == maneuver && s.side == side && dist2(s.pos, pos) < 8.0) {
                Some(s) => {
                    s.last_gt = r.gt;
                    if !s.flags.contains(&flag) {
                        s.flags.push(flag);
                    }
                }
                None => seen.push(SeenTurn {
                    pos,
                    maneuver,
                    side,
                    flags: vec![flag],
                    first_gt: r.gt,
                    last_gt: r.gt,
                    geometry: (bend(&r.pts, &cum, k, 20.0), bend(&r.pts, &cum, k, 40.0)),
                }),
            }
        }
    }
    let cue_node = |line: &str| log_field(line, "node").and_then(log_v3);
    let at_turn = |line: &str, pos: [f32; 3]| cue_node(line).is_some_and(|n| dist2(n, pos) < 15.0);
    println!(
        "\n== game turn-table entries (slot 0; geometry and car: heading change, + left; cues whose node is the entry)"
    );
    for s in &seen {
        let mut said: Vec<String> = Vec::new();
        for (g, line) in cues.iter().filter(|(_, l)| at_turn(l, s.pos)) {
            let what = format!(
                "{}{}{} rem {} gt {g}{}",
                if line.starts_with("DROP") { "dropped " } else { "" },
                log_field(line, "event").unwrap_or("?"),
                log_field(line, "at").map_or(String::new(), |a| format!("@{a}")),
                log_field(line, "rem").unwrap_or("?"),
                log_field(line, "spd").map_or(String::new(), |v| format!(" {v} m/s")),
            );
            said.push(what);
        }
        let near = (0..track.len()).min_by(|&a, &b| dist2(tpos[a], s.pos).total_cmp(&dist2(tpos[b], s.pos)));
        let driven = near.map_or("no track".to_owned(), |k| {
            format!(
                "closest {:.1} m at gt {}, car {:+.0} (30 m) {:+.0} (60 m)",
                dist2(tpos[k], s.pos),
                track[k].0,
                bend(&tpos, &tcum, k, 30.0),
                bend(&tpos, &tcum, k, 60.0)
            )
        });
        println!(
            "  ({}, {}) flag {:?} at {:.1},{:.1} listed gt {}..{}: route {:+.0}/{:+.0}; {driven}",
            s.maneuver, s.side, s.flags, s.pos[0], s.pos[1], s.first_gt, s.last_gt, s.geometry.0, s.geometry.1
        );
        for w in &said {
            println!("      {w}");
        }
    }
    println!("\n== maneuver cues said at no turn-table entry with code 2 to 6");
    for (g, line) in cues.iter().filter(|(_, l)| l.starts_with("CUE")) {
        let event = log_field(line, "event").unwrap_or("?");
        let turn = seen.iter().any(|s| (2..=6).contains(&s.maneuver) && at_turn(line, s.pos));
        if MANEUVER_CUES.contains(&event) && !turn {
            println!("  gt {g}: {line}");
        }
    }

    let bends: Vec<f64> = (0..track.len()).map(|k| bend(&tpos, &tcum, k, 30.0)).collect();
    let mut driven: Vec<usize> = Vec::new();
    for k in 0..track.len() {
        if bends[k].abs() < 45.0 || track[k].2 < 1.0 {
            continue;
        }
        let window = (0..track.len()).filter(|&j| (tcum[j] - tcum[k]).abs() <= 40.0);
        if window.clone().all(|j| bends[j].abs() <= bends[k].abs())
            && driven.last().is_none_or(|&d| tcum[k] - tcum[d] > 40.0)
        {
            driven.push(k);
        }
    }
    println!("\n== driven turns (car heading change over 30 m either side >= 45°)");
    for &k in &driven {
        let entry = seen
            .iter()
            .filter(|s| dist2(s.pos, tpos[k]) < 30.0)
            .map(|s| format!("({}, {}) {:.0} m", s.maneuver, s.side, dist2(s.pos, tpos[k])))
            .collect::<Vec<_>>();
        println!(
            "  gt {} at {:.1},{:.1} track {:.0} m: {:+.0} (60 m {:+.0}); game entries within 30 m: {}",
            track[k].0,
            tpos[k][0],
            tpos[k][1],
            tcum[k],
            bends[k],
            bend(&tpos, &tcum, k, 60.0),
            if entry.is_empty() { "none".to_owned() } else { entry.join(", ") }
        );
    }

    println!("\n== cues (car at the cue; for maneuver cues the next driven turn)");
    for (g, line) in &cues {
        let k = at_gt(*g);
        let car = track.get(k).map_or("no car".to_owned(), |t| {
            format!("car {:.1},{:.1} {:.1} m/s track {:.0} m", t.1[0], t.1[1], t.2, tcum[k])
        });
        let event = log_field(line, "event").unwrap_or("?");
        let next = if MANEUVER_CUES.contains(&event) {
            driven.iter().find(|&&d| track[d].0 >= *g).map_or("; no driven turn after it".to_owned(), |&d| {
                format!(
                    "; next driven turn {:+.0} at gt {} ({:.1},{:.1}), {:.0} m on",
                    bends[d],
                    track[d].0,
                    tpos[d][0],
                    tpos[d][1],
                    tcum[d] - tcum[k]
                )
            })
        } else {
            String::new()
        };
        println!("  {line}\n      {car}{next}");
    }
}

/// Open GTA 6 Map's stated transform from its map units (0..1024) to game metres.
fn map_to_game(x: f64, y: f64) -> [f64; 2] {
    [x * 32.0 - 16384.0, 16384.0 - y * 32.0]
}

/// Nearest-node lookup on a 64 m grid.
struct NodeGrid<'a> {
    nodes: &'a [RoadNode],
    cells: std::collections::HashMap<(i32, i32), Vec<usize>>,
}

impl<'a> NodeGrid<'a> {
    const CELL: f64 = 64.0;

    fn new(nodes: &'a [RoadNode]) -> Self {
        let mut cells: std::collections::HashMap<(i32, i32), Vec<usize>> = Default::default();
        for (i, n) in nodes.iter().enumerate() {
            cells.entry(Self::key(n.pos[0] as f64, n.pos[1] as f64)).or_default().push(i);
        }
        NodeGrid { nodes, cells }
    }

    fn key(x: f64, y: f64) -> (i32, i32) {
        ((x / Self::CELL).floor() as i32, (y / Self::CELL).floor() as i32)
    }

    /// The nearest node within `max` metres (2D) that `keep` accepts, and its distance.
    fn nearest(&self, p: [f64; 2], max: f64, keep: impl Fn(&RoadNode) -> bool) -> Option<(usize, f64)> {
        let (cx, cy) = Self::key(p[0], p[1]);
        let r = (max / Self::CELL).ceil() as i32;
        let mut best: Option<(usize, f64)> = None;
        for gx in cx - r..=cx + r {
            for gy in cy - r..=cy + r {
                for &i in self.cells.get(&(gx, gy)).into_iter().flatten() {
                    let n = &self.nodes[i];
                    let d = ((n.pos[0] as f64 - p[0]).powi(2) + (n.pos[1] as f64 - p[1]).powi(2)).sqrt();
                    if d <= max && keep(n) && best.is_none_or(|(_, b)| d < b) {
                        best = Some((i, d));
                    }
                }
            }
        }
        best
    }
}

/// Checks the Open GTA 6 Map transform against the game's road nodes, then snaps that map's named places, route
/// shields and the requested points to nodes. `map_dir` holds its roads.json, routes.json and places.json.
fn cmd_map_check(dir: &Path, map_dir: &str, points: &[String]) {
    use serde_json::Value;
    let nodes = read_road_nodes(dir);
    let grid = NodeGrid::new(&nodes);
    println!("game nodes: {}", nodes.len());
    let read = |name: &str| -> Value {
        serde_json::from_str(&std::fs::read_to_string(Path::new(map_dir).join(name)).expect(name)).expect(name)
    };
    let roads = read("roads.json");
    let mut by_kind: std::collections::BTreeMap<String, Vec<[f64; 2]>> = Default::default();
    for f in roads["features"].as_array().expect("features") {
        let kind = f["properties"]["kind"].as_str().unwrap_or("?").to_owned();
        let coords = f["geometry"]["coordinates"].as_array().cloned().unwrap_or_default();
        let pts = by_kind.entry(kind).or_default();
        for c in coords.iter().step_by(4) {
            if let (Some(x), Some(y)) = (c[0].as_f64(), c[1].as_f64()) {
                pts.push([x, y]);
            }
        }
    }
    let stats = |pts: &[[f64; 2]], shift: [f64; 2], keep: &dyn Fn(&RoadNode) -> bool| -> (f64, f64, f64) {
        let mut ds: Vec<f64> = pts
            .iter()
            .map(|&[x, y]| {
                let g = map_to_game(x, y);
                grid.nearest([g[0] + shift[0], g[1] + shift[1]], 200.0, keep).map_or(200.0, |(_, d)| d)
            })
            .collect();
        ds.sort_by(f64::total_cmp);
        let within = |m: f64| ds.iter().filter(|&&d| d <= m).count() as f64 / ds.len().max(1) as f64;
        (ds[ds.len() / 2], within(16.0), within(32.0))
    };
    let any = |_: &RoadNode| true;
    let multi = |n: &RoadNode| n.lanes >= 2;
    for (kind, pts) in &by_kind {
        let (med, w16, w32) = stats(pts, [0.0, 0.0], &any);
        let (mmed, mw16, mw32) = stats(pts, [0.0, 0.0], &multi);
        println!(
            "{kind:8} {:6} vertices: nearest node median {med:.1} m, within 16 m {:.1}%, within 32 m {:.1}% | nearest multi-lane node median {mmed:.1} m, within 16 m {:.1}%, within 32 m {:.1}%",
            pts.len(),
            w16 * 100.0,
            w32 * 100.0,
            mw16 * 100.0,
            mw32 * 100.0
        );
    }
    if let Some(hw) = by_kind.get("highway") {
        println!("highway vertices against shifted transforms (median m to the nearest multi-lane node):");
        for sx in [-64.0, -32.0, 0.0, 32.0, 64.0] {
            let row: Vec<String> = [-64.0, -32.0, 0.0, 32.0, 64.0]
                .iter()
                .map(|&sy| format!("{:6.1}", stats(hw, [sx, sy], &multi).0))
                .collect();
            println!("  dx={sx:+5}: dy=-64..+64 {}", row.join(" "));
        }
        let flipped: Vec<[f64; 2]> = hw.iter().map(|&[x, y]| [x, 1024.0 - y]).collect();
        println!("  y flipped (control): median {:.1} m", stats(&flipped, [0.0, 0.0], &multi).0);
    }
    let snap = |label: &str, x: f64, y: f64| {
        let g = map_to_game(x, y);
        let line = |name: &str, hit: Option<(usize, f64)>| match hit {
            Some((i, d)) => {
                let n = &nodes[i];
                format!(
                    "{name} {:08x} ({:.1},{:.1},{:.1}) {d:.0} m lanes={} links={} class={} flags={:08x} street={:08x}",
                    n.addr, n.pos[0], n.pos[1], n.pos[2], n.lanes, n.links, n.class, n.flags, n.street
                )
            }
            None => format!("{name} none within 400 m"),
        };
        println!(
            "{label} map=({x:.1},{y:.1}) game=({:.0},{:.0}) | {} | {}",
            g[0],
            g[1],
            line("node", grid.nearest(g, 400.0, any)),
            line("multi-lane", grid.nearest(g, 400.0, multi))
        );
    };
    println!("route shields:");
    for r in read("routes.json").as_array().expect("routes") {
        snap(
            &format!("  {} {}", r["ref"].as_str().unwrap_or("?"), r["kind"].as_str().unwrap_or("?")),
            r["x"].as_f64().unwrap_or(0.0),
            r["y"].as_f64().unwrap_or(0.0),
        );
    }
    println!("places (transport, safehouse):");
    for p in read("places.json").as_array().expect("places") {
        if matches!(p["kind"].as_str(), Some("transport" | "safehouse")) {
            snap(
                &format!(
                    "  {} {:?} [{}]",
                    p["id"].as_str().unwrap_or("?"),
                    p["name"].as_str().unwrap_or("?"),
                    p["area"].as_str().unwrap_or("")
                ),
                p["x"].as_f64().unwrap_or(0.0),
                p["y"].as_f64().unwrap_or(0.0),
            );
        }
    }
    println!("requested points (game x,y):");
    for p in points {
        let v: Vec<f64> = p.split(',').filter_map(|s| s.trim().parse().ok()).collect();
        if let [gx, gy] = v[..] {
            snap(&format!("  {p}"), (gx + 16384.0) / 32.0, (16384.0 - gy) / 32.0);
        }
    }
}

fn cmd_nodes_stats(dir: &Path, gxt_tsv: Option<&str>) {
    use std::collections::{BTreeMap, HashMap};

    let crypto = Crypto::from_game_dir(dir).expect("crypto");
    let mut gxt: HashMap<u32, String> = HashMap::new();
    if let Some(tsv_path) = gxt_tsv
        && let Ok(txt) = std::fs::read_to_string(tsv_path)
    {
        for line in txt.lines() {
            let mut it = line.splitn(3, '\t');
            if let (Some(hx), Some(s)) = (it.next(), it.last())
                && let Ok(h) = u32::from_str_radix(hx.trim_start_matches("0x"), 16)
            {
                gxt.entry(h).or_insert_with(|| s.to_string());
            }
        }
    }

    let mut targets: HashMap<u32, u32> = HashMap::with_capacity(4800);
    for id in 0..4800u32 {
        targets.insert(rpf9::joaat(&format!("nodes{id}")), id);
    }

    let p = dir.join("levels.rpf");
    let mut f = std::fs::File::open(&p).expect("open levels.rpf");
    let len = f.metadata().expect("meta").len();
    let (_, top, _) = rpf9::open_toc_at(&mut f, 0, len, &crypto).expect("levels top toc");
    let nodes_rpf = top.into_iter().find(|e| e.index == 1456).expect("levels/#1456");
    let (_, sub_entries, _) = rpf9::open_toc_at(&mut f, nodes_rpf.offset, nodes_rpf.size, &crypto).expect("#1456 toc");

    let mut region_count = 0usize;
    let mut total_nodes = 0u64;
    let mut total_links = 0u64;
    let mut min_pos = [f32::MAX; 3];
    let mut max_pos = [f32::MIN; 3];
    let mut regions: BTreeMap<u32, (usize, usize, f32, f32)> = BTreeMap::new();
    let mut node_0c_bits = [0u64; 32];
    let mut node_30_bits = [0u64; 32];
    let mut node_2a: BTreeMap<u8, u64> = BTreeMap::new();
    let mut node_2b: BTreeMap<u8, u64> = BTreeMap::new();
    let mut node_2d: BTreeMap<u8, u64> = BTreeMap::new();
    let mut node_2e: BTreeMap<u8, u64> = BTreeMap::new();
    let mut node_2f: BTreeMap<u8, u64> = BTreeMap::new();
    let mut link_14_bits = [0u64; 32];
    let mut link_1a: BTreeMap<u8, u64> = BTreeMap::new();
    let mut link_1b: BTreeMap<u8, u64> = BTreeMap::new();
    let mut link_18: BTreeMap<u8, u64> = BTreeMap::new();
    let mut link_19: BTreeMap<u8, u64> = BTreeMap::new();
    let mut link_1e: BTreeMap<u16, u64> = BTreeMap::new();
    let mut nonzero_20 = 0u64;
    let mut gxt_hits_20: Vec<(u32, u32, String)> = Vec::new();
    let mut gxt_hits_any: Vec<(u32, usize, u32, String)> = Vec::new();
    let mut sample_20_vals: Vec<(u32, usize, u32)> = Vec::new();

    for e in &sub_entries {
        let Some(&reg_id) = e.name_hash.as_ref().and_then(|h| targets.get(h)) else {
            continue;
        };
        let Ok(raw) = rpf9::read_entry_from_file(&mut f, e) else {
            continue;
        };
        if raw.len() < 0x50 {
            continue;
        }
        let desc_ptr = le_u64(&raw, 0x38);
        let tbl_ptr = le_u64(&raw, 0x08);
        let Some(desc_off) = desc_ptr.checked_sub(0x5000_0000).map(|v| v as usize) else {
            continue;
        };
        let tbl_off = tbl_ptr.checked_sub(0x5000_0000).map_or(raw.len(), |v| v as usize);

        let mut nodes_span = None;
        let mut links_span = None;
        let mut off = desc_off;
        while off + 16 <= tbl_off.min(raw.len()) {
            let h = le_u32(&raw, off);
            let sz = le_u32(&raw, off + 4) as usize;
            let ptr = le_u64(&raw, off + 8);
            if let Some(p_off) = ptr.checked_sub(0x5000_0000).map(|v| v as usize)
                && p_off + sz <= raw.len()
            {
                if h == 0xa2a1_07f9 {
                    nodes_span = Some((p_off, sz));
                } else if h == 0x7177_e247 {
                    links_span = Some((p_off, sz));
                }
            }
            off += 16;
        }

        let Some((n_off, n_sz)) = nodes_span else { continue };
        let n_cnt = n_sz / 0x34;
        let l_cnt = links_span.map_or(0, |(_, l_sz)| l_sz / 0x20);
        region_count += 1;
        total_nodes += n_cnt as u64;
        total_links += l_cnt as u64;

        let mut first_xy = (0.0f32, 0.0f32);
        for i in 0..n_cnt {
            let no = n_off + i * 0x34;
            let x = le_f32(&raw, no);
            let y = le_f32(&raw, no + 4);
            let z = le_f32(&raw, no + 8);
            if x.is_finite() && y.is_finite() && z.is_finite() && x.abs() < 100_000.0 && y.abs() < 100_000.0 {
                if i == 0 {
                    first_xy = (x, y);
                }
                min_pos[0] = min_pos[0].min(x);
                min_pos[1] = min_pos[1].min(y);
                min_pos[2] = min_pos[2].min(z);
                max_pos[0] = max_pos[0].max(x);
                max_pos[1] = max_pos[1].max(y);
                max_pos[2] = max_pos[2].max(z);
            }
            let f0c = le_u32(&raw, no + 0x0c);
            let f30 = le_u32(&raw, no + 0x30);
            for b in 0..32 {
                if (f0c >> b) & 1 != 0 {
                    node_0c_bits[b] += 1;
                }
                if (f30 >> b) & 1 != 0 {
                    node_30_bits[b] += 1;
                }
            }
            *node_2a.entry(raw[no + 0x2a]).or_default() += 1;
            *node_2b.entry(raw[no + 0x2b]).or_default() += 1;
            *node_2d.entry(raw[no + 0x2d]).or_default() += 1;
            *node_2e.entry(raw[no + 0x2e]).or_default() += 1;
            *node_2f.entry(raw[no + 0x2f]).or_default() += 1;

            let v20 = le_u32(&raw, no + 0x20);
            if v20 != 0 {
                nonzero_20 += 1;
                if sample_20_vals.len() < 15 {
                    sample_20_vals.push((reg_id, i, v20));
                }
                if let Some(s) = gxt.get(&v20)
                    && gxt_hits_20.len() < 30
                {
                    gxt_hits_20.push((reg_id, v20, s.clone()));
                }
            }
        }
        regions.insert(reg_id, (n_cnt, l_cnt, first_xy.0, first_xy.1));

        if let Some((l_off, _)) = links_span {
            for i in 0..l_cnt {
                let lo = l_off + i * 0x20;
                let f14 = le_u32(&raw, lo + 0x14);
                for (b, slot) in link_14_bits.iter_mut().enumerate() {
                    if (f14 >> b) & 1 != 0 {
                        *slot += 1;
                    }
                }
                *link_18.entry(raw[lo + 0x18]).or_default() += 1;
                *link_19.entry(raw[lo + 0x19]).or_default() += 1;
                *link_1a.entry(raw[lo + 0x1a]).or_default() += 1;
                *link_1b.entry(raw[lo + 0x1b]).or_default() += 1;
                *link_1e.entry(le_u16(&raw, lo + 0x1e)).or_default() += 1;
            }
        }

        if !gxt.is_empty() && gxt_hits_any.len() < 40 {
            for o in (0x60..raw.len().saturating_sub(4)).step_by(4) {
                let val = le_u32(&raw, o);
                if val > 0x10_0000
                    && let Some(s) = gxt.get(&val)
                {
                    gxt_hits_any.push((reg_id, o, val, s.clone()));
                    if gxt_hits_any.len() >= 40 {
                        break;
                    }
                }
            }
        }
    }

    println!("regions={region_count} total_nodes={total_nodes} total_links={total_links}");
    println!(
        "bbox x=[{:.2} .. {:.2}] ({:.2} km), y=[{:.2} .. {:.2}] ({:.2} km), z=[{:.2} .. {:.2}]",
        min_pos[0],
        max_pos[0],
        (max_pos[0] - min_pos[0]) / 1000.0,
        min_pos[1],
        max_pos[1],
        (max_pos[1] - min_pos[1]) / 1000.0,
        min_pos[2],
        max_pos[2]
    );
    if let (Some((&rmin, _)), Some((&rmax, _))) = (regions.iter().next(), regions.iter().next_back()) {
        println!("region id range: {rmin}..={rmax}");
    }
    println!("sample region origins (id -> (r/60, r%60) | nodes, links, x, y):");
    for (&id, &(nc, lc, x, y)) in regions.iter().step_by((regions.len() / 16).max(1)) {
        println!("  nodes{id:4} ({:2},{:2}) n={nc:4} l={lc:4} xy=({x:.1}, {y:.1})", id / 60, id % 60);
    }
    println!(
        "node +0x0C active bits: {:?}",
        node_0c_bits.iter().enumerate().filter(|&(_, &c)| c > 0).collect::<Vec<_>>()
    );
    println!(
        "node +0x30 active bits: {:?}",
        node_30_bits.iter().enumerate().filter(|&(_, &c)| c > 0).collect::<Vec<_>>()
    );
    println!("node +0x2A vals: {node_2a:?}");
    println!("node +0x2B vals: {node_2b:?}");
    println!("node +0x2D vals: {node_2d:?}");
    println!("node +0x2E vals: {node_2e:?}");
    println!("node +0x2F vals: {node_2f:?}");
    println!("node +0x20 nonzero={nonzero_20}, samples={sample_20_vals:x?}, gxt_hits={gxt_hits_20:?}");
    println!(
        "link +0x14 active bits: {:?}",
        link_14_bits.iter().enumerate().filter(|&(_, &c)| c > 0).collect::<Vec<_>>()
    );
    println!("link +0x18 vals: {link_18:?}");
    println!("link +0x19 vals: {link_19:?}");
    println!("link +0x1A vals: {link_1a:?}");
    println!("link +0x1B vals: {link_1b:?}");
    println!("link +0x1E vals (first 20): {:?}", link_1e.iter().take(20).collect::<Vec<_>>());
    println!("any aligned GXT hits across #1456: {gxt_hits_any:?}");
}
