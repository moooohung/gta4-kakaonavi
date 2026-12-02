//! Installs PqpNavi into the GTA 6 game folder, where every engine finds it, or takes it out again.
//!
//!   gta6-install install <game folder> [<proxy dll> <connector dll>]
//!   gta6-install uninstall <game folder>
//!   gta6-install exports <libHttpClient.GDK.dll>
//!
//! Without the two DLLs, install takes `gta6_title_proxy.dll` and `gta6_pqpnavi.dll` from this program's folder.
//! `exports` writes the proxy's export list (`title-proxy/src/exports.rs`) from the game's own DLL.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use gta6_install::{Package, install, pe, uninstall};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["install", game] => beside_this_program().and_then(|dir| {
            run(install(Path::new(game), &package(&dir.join("gta6_title_proxy.dll"), &dir.join("gta6_pqpnavi.dll"))?))
        }),
        ["install", game, proxy, connector] => {
            package(Path::new(proxy), Path::new(connector)).and_then(|p| run(install(Path::new(game), &p)))
        }
        ["uninstall", game] => run(uninstall(Path::new(game))),
        ["exports", dll] => export_list(Path::new(dll)).map(|list| print!("{list}")),
        _ => {
            Err("usage: gta6-install install <game folder> [<proxy dll> <connector dll>] | uninstall <game folder> | \
                  exports <libHttpClient.GDK.dll>"
                .into())
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

fn beside_this_program() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| format!("this program's path: {e}"))?;
    Ok(exe.with_file_name(""))
}

fn package(proxy: &Path, connector: &Path) -> Result<Package, String> {
    let read = |p: &Path| std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()));
    Ok(Package { proxy: read(proxy)?, connector: read(connector)? })
}

fn run(done: Result<Vec<String>, String>) -> Result<(), String> {
    let done = done?;
    if done.is_empty() {
        println!("nothing to change");
    }
    for line in done {
        println!("{line}");
    }
    Ok(())
}

/// The proxy's `exports!` list: every named export, its slot the ordinal less one.
fn export_list(dll: &Path) -> Result<String, String> {
    let bytes = std::fs::read(dll).map_err(|e| format!("{}: {e}", dll.display()))?;
    let exports = pe::exports(&bytes)?;
    let mut out = format!(
        "// `gta6-install exports {}`: the game's exports, each with its ordinal less one.\nexports! {{\n",
        dll.file_name().map_or_else(|| dll.display().to_string(), |n| n.to_string_lossy().into_owned())
    );
    for (slot, e) in exports.iter().enumerate() {
        if usize::from(e.ordinal) != slot + 1 {
            return Err(format!(
                "{}: ordinal {} where {} was expected; the proxy needs ordinals 1 to n",
                e.name,
                e.ordinal,
                slot + 1
            ));
        }
        out += &format!("    {slot} {},\n", e.name);
    }
    out += "}\n";
    Ok(out)
}
