//! Copies GTA 6 story saves between the engines that run the Xbox title, so a game started on one goes on in another.
//!
//!   gta6-saves list
//!   gta6-saves copy <from> <to>...
//!
//! `<from>` and `<to>` are engine names from `ENGINES` or the title's data folder of another engine (the folder holding
//! `saves`). Every engine keeps the title's connected storage the same way, `saves\<user>\<scid>\<container>~<hash>\
//! v<n>\{0,1,manifest}`, with nothing engine-specific in it, so a copy is the container folders as they are.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::SystemTime;

struct Engine {
    name: &'static str,
    /// The title's data folder, under %LOCALAPPDATA%.
    data: &'static str,
    processes: &'static [&'static str],
}

const ENGINES: &[Engine] = &[
    Engine { name: "foxhound", data: r"victory\data\7952987A", processes: &["Foxhound.exe", "victory.exe"] },
    Engine { name: "leila", data: r"Leila\data\7952987A", processes: &["leila.exe", "victory.exe"] },
    Engine { name: "mandy", data: r"Leonida\d3d12\data\7952987A", processes: &["leonida.exe", "leonida_sm.exe"] },
];

/// A save container's folder below `saves`: user, service config and `<container>~<hash>`.
const CONTAINER_DEPTH: usize = 3;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["list"] => list(),
        ["copy", from, ref to @ ..] if !to.is_empty() => copy_all(from, to),
        _ => Err("usage: gta6-saves list | gta6-saves copy <from> <to>...".into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

fn local_app_data() -> Result<PathBuf, String> {
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from).ok_or_else(|| "LOCALAPPDATA is not set".into())
}

/// The data folder `name` stands for: a listed engine's, or a folder given by path.
fn data_dir(name: &str) -> Result<PathBuf, String> {
    match ENGINES.iter().find(|e| e.name.eq_ignore_ascii_case(name)) {
        Some(e) => Ok(local_app_data()?.join(e.data)),
        None if Path::new(name).is_dir() => Ok(PathBuf::from(name)),
        None => Err(format!(
            "{name}: neither an engine ({}) nor a folder",
            ENGINES.iter().map(|e| e.name).collect::<Vec<_>>().join(", ")
        )),
    }
}

fn list() -> Result<(), String> {
    for e in ENGINES {
        let saves = local_app_data()?.join(e.data).join("saves");
        println!("{} ({})", e.name, saves.display());
        let containers = containers(&saves).map_err(|err| format!("{}: {err}", saves.display()))?;
        if containers.is_empty() {
            println!("  no saves");
        }
        for c in containers {
            let newest = versions(&saves.join(&c)).into_iter().max_by_key(|(n, _)| *n);
            let (version, data) =
                newest.map_or((0, 0), |(n, dir)| (n, std::fs::metadata(dir.join("0")).map_or(0, |m| m.len())));
            let age = modified(&saves.join(&c)).map_or(String::from("?"), |s| format!("{} min ago", s / 60));
            println!("  {:<60} v{version:<3} {data:>9} bytes  {age}", c.display());
        }
    }
    Ok(())
}

fn copy_all(from: &str, to: &[&str]) -> Result<(), String> {
    let running = running_engines();
    if !running.is_empty() {
        return Err(format!("close the game first: {} still running", running.join(", ")));
    }
    let source = data_dir(from)?.join("saves");
    let found = containers(&source).map_err(|e| format!("{}: {e}", source.display()))?;
    if found.is_empty() {
        return Err(format!("{}: no saves to copy", source.display()));
    }
    for name in to {
        let target = data_dir(name)?.join("saves");
        if target == source {
            return Err(format!("{name}: the same saves as {from}"));
        }
        let backup = copy_saves(&source, &target).map_err(|e| format!("{}: {e}", target.display()))?;
        if let Some(b) = backup {
            println!("{name}: the saves it had are kept in {}", b.display());
        }
        println!("{name}: {} containers copied from {from}", found.len());
    }
    Ok(())
}

/// Puts every container of `source` into `target` in place of the target's own copy of that container, after keeping
/// the target's saves in a `saves-backup-<unix time>` folder beside them. Containers only the target has stay.
fn copy_saves(source: &Path, target: &Path) -> std::io::Result<Option<PathBuf>> {
    let backup = match target.is_dir() {
        true => {
            let unix = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs());
            let b = target.with_file_name(format!("saves-backup-{unix}"));
            copy_tree(target, &b)?;
            Some(b)
        }
        false => None,
    };
    for c in containers(source)? {
        let dest = target.join(&c);
        if dest.exists() {
            std::fs::remove_dir_all(&dest)?;
        }
        copy_tree(&source.join(&c), &dest)?;
    }
    Ok(backup)
}

/// The container folders below `saves`, relative to it.
fn containers(saves: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut level = vec![PathBuf::new()];
    if !saves.is_dir() {
        return Ok(Vec::new());
    }
    for _ in 0..CONTAINER_DEPTH {
        let mut next = Vec::new();
        for rel in level {
            for entry in std::fs::read_dir(saves.join(&rel))? {
                let entry = entry?;
                if entry.file_type()?.is_dir() {
                    next.push(rel.join(entry.file_name()));
                }
            }
        }
        level = next;
    }
    level.sort();
    Ok(level)
}

/// A container's `v<n>` folders.
fn versions(container: &Path) -> Vec<(u32, PathBuf)> {
    std::fs::read_dir(container)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| Some((e.file_name().to_str()?.strip_prefix('v')?.parse().ok()?, e.path())))
        .collect()
}

/// Seconds since a file below `dir` last changed.
fn modified(dir: &Path) -> Option<u64> {
    let newest = walk(dir).into_iter().filter_map(|p| std::fs::metadata(p).ok()?.modified().ok()).max()?;
    SystemTime::now().duration_since(newest).ok().map(|d| d.as_secs())
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        match entry.file_type() {
            Ok(t) if t.is_dir() => out.extend(walk(&entry.path())),
            Ok(_) => out.push(entry.path()),
            Err(_) => {}
        }
    }
    out
}

fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let dest = to.join(entry.file_name());
        match entry.file_type()?.is_dir() {
            true => copy_tree(&entry.path(), &dest)?,
            false => {
                std::fs::copy(entry.path(), &dest)?;
            }
        }
    }
    Ok(())
}

/// The listed engines' processes that run now.
fn running_engines() -> Vec<String> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
    };
    let known: Vec<&str> = ENGINES.iter().flat_map(|e| e.processes.iter().copied()).collect();
    let mut found = Vec::new();
    // SAFETY: a process snapshot read into a zeroed, sized entry and closed after.
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return vec!["(the process list could not be read)".into()];
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut ok = Process32FirstW(snap, &mut entry) != 0;
        while ok {
            let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
            if known.iter().any(|k| k.eq_ignore_ascii_case(&name)) && !found.contains(&name) {
                found.push(name);
            }
            ok = Process32NextW(snap, &mut entry) != 0;
        }
        CloseHandle(snap);
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let unix = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("gta6-saves-{tag}-{unix}"));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn put(root: &Path, rel: &str, body: &str) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, body).unwrap();
    }

    const PLAYER: &str = r"0009000000000001\00000000-0000-0000-0000-00007952987a\Player~333dc56ddffd8ea0";
    const STORY: &str = r"0009000000000001\00000000-0000-0000-0000-00007952987a\SARC0015~f3ad35e1a05a7da0";
    const OTHER: &str = r"0009000000000001\00000000-0000-0000-0000-00007952987a\Extra~0000000000000000";

    #[test]
    fn a_copied_container_is_the_sources_alone_and_the_targets_old_saves_are_kept() {
        let (from, to) = (scratch("from").join("saves"), scratch("to").join("saves"));
        put(&from, &format!(r"{PLAYER}\v8\0"), "fox player");
        put(&from, &format!(r"{STORY}\v6\0"), "fox story");
        // The target's own player has a version the source lacks; left beside the copy, the engine could load it.
        put(&to, &format!(r"{PLAYER}\v3\0"), "new game player");
        put(&to, &format!(r"{OTHER}\v1\0"), "only here");

        let backup = copy_saves(&from, &to).unwrap().expect("the target had saves");

        assert_eq!(std::fs::read_to_string(to.join(PLAYER).join(r"v8\0")).unwrap(), "fox player");
        assert!(!to.join(PLAYER).join("v3").exists());
        assert_eq!(std::fs::read_to_string(to.join(STORY).join(r"v6\0")).unwrap(), "fox story");
        assert_eq!(std::fs::read_to_string(to.join(OTHER).join(r"v1\0")).unwrap(), "only here");
        assert_eq!(std::fs::read_to_string(backup.join(PLAYER).join(r"v3\0")).unwrap(), "new game player");
        assert_eq!(std::fs::read_to_string(from.join(STORY).join(r"v6\0")).unwrap(), "fox story");
    }
}
