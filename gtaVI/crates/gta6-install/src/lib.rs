//! Puts PqpNavi into the GTA 6 game folder once for every engine that runs the title. The title imports
//! `libHttpClient.GDK.dll`, and the engines map the title's DLLs from the game folder, so that file becomes PqpNavi's
//! proxy (`title-proxy`), the original stays beside it as `libHttpClient.GDK.orig.dll` for the proxy to pass every call
//! to, and the connector goes in as `PqpNavi6.dll`. Each step is decided by the files as they are, so a second run, a
//! run that stopped halfway and a game update that put a new original back all end the same way.

pub mod pe;

use std::path::{Path, PathBuf};

pub const TITLE_EXE: &str = "game_scarlett_master.exe";
pub const TITLE_DLL: &str = "libHttpClient.GDK.dll";
pub const KEPT_DLL: &str = "libHttpClient.GDK.orig.dll";
pub const CONNECTOR_DLL: &str = "PqpNavi6.dll";
/// Bytes only the proxy holds (`MARKER` in `title-proxy/src/lib.rs`).
pub const PROXY_MARKER: &[u8] = b"PqpNavi6 title proxy for libHttpClient.GDK.dll";

pub struct Package {
    pub proxy: Vec<u8>,
    pub connector: Vec<u8>,
}

pub fn is_proxy(dll: &[u8]) -> bool {
    dll.windows(PROXY_MARKER.len()).any(|w| w == PROXY_MARKER)
}

/// Whether the proxy exports every export of the original under the same name and ordinal.
pub fn check_compatible(original: &[u8], proxy: &[u8]) -> Result<(), String> {
    let proxy = pe::exports(proxy).map_err(|e| format!("the proxy: {e}"))?;
    let missing: Vec<String> = pe::exports(original)
        .map_err(|e| format!("{TITLE_DLL}: {e}"))?
        .into_iter()
        .filter(|e| !proxy.contains(e))
        .map(|e| format!("{} (ordinal {})", e.name, e.ordinal))
        .collect();
    match missing.is_empty() {
        true => Ok(()),
        false => Err(format!(
            "this game's {TITLE_DLL} has exports the proxy lacks, so this PqpNavi does not fit this game version: {}",
            missing.join(", ")
        )),
    }
}

struct Folder(PathBuf);

impl Folder {
    fn open(game: &Path) -> Result<Folder, String> {
        match game.join(TITLE_EXE).is_file() {
            true => Ok(Folder(game.to_path_buf())),
            false => Err(format!("{}: no {TITLE_EXE}, so not the GTA 6 game folder", game.display())),
        }
    }

    fn read(&self, name: &str) -> Result<Option<Vec<u8>>, String> {
        match std::fs::read(self.0.join(name)) {
            Ok(b) => Ok(Some(b)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{name}: {e}")),
        }
    }

    /// Writes beside the file and renames over it, so the file is either the old or the new one.
    fn put(&self, name: &str, bytes: &[u8]) -> Result<(), String> {
        let new = self.0.join(format!("{name}.pqpnavi-new"));
        std::fs::write(&new, bytes).map_err(|e| format!("{}: {e}", new.display()))?;
        std::fs::rename(&new, self.0.join(name)).map_err(|e| format!("{name}: {e}"))
    }

    fn remove(&self, name: &str) -> Result<(), String> {
        std::fs::remove_file(self.0.join(name)).map_err(|e| format!("{name}: {e}"))
    }
}

fn original_gone() -> String {
    format!("the game's own {TITLE_DLL} is gone (neither it nor {KEPT_DLL} is the original): verify the game files")
}

/// Installs or updates PqpNavi in `game`; returns what it changed, nothing when it was already in place.
pub fn install(game: &Path, package: &Package) -> Result<Vec<String>, String> {
    let folder = Folder::open(game)?;
    if !is_proxy(&package.proxy) {
        return Err("the proxy given is not PqpNavi's title proxy".into());
    }
    let title = folder.read(TITLE_DLL)?;
    let kept = folder.read(KEPT_DLL)?;
    let original = match (&title, &kept) {
        (Some(t), _) if !is_proxy(t) => t,
        (_, Some(k)) if !is_proxy(k) => k,
        _ => return Err(original_gone()),
    };
    check_compatible(original, &package.proxy)?;
    let mut done = Vec::new();
    if kept.as_ref() != Some(original) {
        folder.put(KEPT_DLL, original)?;
        done.push(format!("kept the game's {TITLE_DLL} as {KEPT_DLL}"));
    }
    if title.as_ref() != Some(&package.proxy) {
        folder.put(TITLE_DLL, &package.proxy)?;
        done.push(format!("put the proxy in as {TITLE_DLL}"));
    }
    if folder.read(CONNECTOR_DLL)?.as_ref() != Some(&package.connector) {
        folder.put(CONNECTOR_DLL, &package.connector)?;
        done.push(format!("put the connector in as {CONNECTOR_DLL}"));
    }
    Ok(done)
}

/// Puts the game's own `libHttpClient.GDK.dll` back and removes PqpNavi's DLLs; returns what it changed. The user's
/// `PqpNavi.ini`, voices and log stay.
pub fn uninstall(game: &Path) -> Result<Vec<String>, String> {
    let folder = Folder::open(game)?;
    let title = folder.read(TITLE_DLL)?;
    let kept = folder.read(KEPT_DLL)?;
    let mut done = Vec::new();
    if title.as_deref().is_none_or(is_proxy) {
        let original = kept.as_deref().filter(|k| !is_proxy(k)).ok_or_else(original_gone)?;
        folder.put(TITLE_DLL, original)?;
        done.push(format!("put the game's {TITLE_DLL} back"));
    }
    if kept.is_some() {
        folder.remove(KEPT_DLL)?;
        done.push(format!("removed {KEPT_DLL}"));
    }
    if folder.read(CONNECTOR_DLL)?.is_some() {
        folder.remove(CONNECTOR_DLL)?;
        done.push(format!("removed {CONNECTOR_DLL}"));
    }
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pe::tests::fake_dll;

    const NAMES: [&str; 3] = ["HCAddCallRoutedHandler", "HCInitialize", "HCWinHttpSuspend"];

    struct Game(PathBuf);

    impl Game {
        fn new(original: &[u8]) -> Game {
            let dir = std::env::temp_dir().join(format!(
                "gta6-install-{}-{:?}",
                std::process::id(),
                std::thread::current().id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(TITLE_EXE), b"title").unwrap();
            std::fs::write(dir.join(TITLE_DLL), original).unwrap();
            std::fs::write(dir.join("PqpNavi.ini"), b"user settings").unwrap();
            Game(dir)
        }

        fn file(&self, name: &str) -> Option<Vec<u8>> {
            std::fs::read(self.0.join(name)).ok()
        }

        fn files(&self) -> Vec<String> {
            let mut v: Vec<String> = std::fs::read_dir(&self.0)
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            v.sort();
            v
        }
    }

    impl Drop for Game {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn original() -> Vec<u8> {
        fake_dll(&NAMES, b"the game's code")
    }

    fn package() -> Package {
        let mut names = NAMES.to_vec();
        names.push("pqpnavi_entry");
        Package { proxy: fake_dll(&names, PROXY_MARKER), connector: b"connector".to_vec() }
    }

    fn installed(game: &Game, package: &Package) {
        assert_eq!(game.file(TITLE_DLL), Some(package.proxy.clone()));
        assert_eq!(game.file(KEPT_DLL), Some(original()));
        assert_eq!(game.file(CONNECTOR_DLL), Some(package.connector.clone()));
    }

    #[test]
    fn install_keeps_the_original_and_puts_the_proxy_and_connector_in() {
        let game = Game::new(&original());
        let package = package();
        assert_eq!(install(&game.0, &package).unwrap().len(), 3);
        installed(&game, &package);
        assert_eq!(game.file("PqpNavi.ini"), Some(b"user settings".to_vec()));
    }

    #[test]
    fn a_second_install_changes_nothing() {
        let game = Game::new(&original());
        let package = package();
        install(&game.0, &package).unwrap();
        let files = game.files();
        assert_eq!(install(&game.0, &package), Ok(vec![]));
        assert_eq!(game.files(), files);
        installed(&game, &package);
    }

    #[test]
    fn an_install_that_stopped_after_keeping_the_original_finishes() {
        let game = Game::new(&original());
        std::fs::write(game.0.join(KEPT_DLL), original()).unwrap();
        std::fs::write(game.0.join(format!("{TITLE_DLL}.pqpnavi-new")), b"half").unwrap();
        let package = package();
        install(&game.0, &package).unwrap();
        installed(&game, &package);
    }

    #[test]
    fn a_new_proxy_or_connector_replaces_the_installed_one_and_the_original_stays() {
        let game = Game::new(&original());
        install(&game.0, &package()).unwrap();
        let mut newer = package();
        newer.proxy.extend_from_slice(b"v2");
        newer.connector = b"connector v2".to_vec();
        assert_eq!(install(&game.0, &newer).unwrap().len(), 2);
        installed(&game, &newer);
    }

    #[test]
    fn after_a_game_update_put_a_new_original_back_install_keeps_the_new_one() {
        let game = Game::new(&original());
        install(&game.0, &package()).unwrap();
        let updated = fake_dll(&NAMES, b"the game's updated code");
        std::fs::write(game.0.join(TITLE_DLL), &updated).unwrap();
        install(&game.0, &package()).unwrap();
        assert_eq!(game.file(KEPT_DLL), Some(updated));
        assert!(is_proxy(&game.file(TITLE_DLL).unwrap()));
    }

    #[test]
    fn an_original_with_an_export_the_proxy_lacks_is_refused_and_nothing_changes() {
        let mut names = NAMES.to_vec();
        names.push("HCZNewInAnUpdate");
        let game = Game::new(&fake_dll(&names, b""));
        let files = game.files();
        let err = install(&game.0, &package()).unwrap_err();
        assert!(err.contains("HCZNewInAnUpdate"), "{err}");
        assert_eq!(game.files(), files);
    }

    #[test]
    fn with_the_proxy_in_place_and_no_original_kept_install_and_uninstall_refuse() {
        let game = Game::new(&package().proxy);
        assert!(install(&game.0, &package()).is_err());
        assert!(uninstall(&game.0).is_err());
        assert_eq!(game.file(TITLE_DLL), Some(package().proxy));
    }

    #[test]
    fn a_folder_without_the_title_is_refused() {
        let game = Game::new(&original());
        std::fs::remove_file(game.0.join(TITLE_EXE)).unwrap();
        assert!(install(&game.0, &package()).is_err());
        assert_eq!(game.file(KEPT_DLL), None);
    }

    #[test]
    fn uninstall_puts_the_original_back_removes_pqpnavis_dlls_and_keeps_user_files() {
        let game = Game::new(&original());
        let before = game.files();
        install(&game.0, &package()).unwrap();
        assert_eq!(uninstall(&game.0).unwrap().len(), 3);
        assert_eq!(game.file(TITLE_DLL), Some(original()));
        assert_eq!(game.files(), before);
        assert_eq!(uninstall(&game.0), Ok(vec![]));
    }

    #[test]
    fn an_uninstall_that_stopped_after_putting_the_original_back_finishes() {
        let game = Game::new(&original());
        let before = game.files();
        install(&game.0, &package()).unwrap();
        std::fs::write(game.0.join(TITLE_DLL), original()).unwrap();
        uninstall(&game.0).unwrap();
        assert_eq!(game.files(), before);
        assert_eq!(game.file(TITLE_DLL), Some(original()));
    }
}
