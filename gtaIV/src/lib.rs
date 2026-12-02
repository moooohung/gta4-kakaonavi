//! PqpNavi.asi: standalone GTA IV plugin that speaks GPS guidance in Korean voice packs. Hooks one
//! CGame::Process sub-call (chained, never replaced) and runs the guide on the game thread once per frame.

mod autotest;
mod focus;
mod gps;
mod marks;
mod mem;
mod natives;
mod navi;
mod rails;
pub mod replay;
mod text;
mod world;

use core::ffi::c_void;
use pqpnavi_core::log;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use windows_sys::Win32::System::LibraryLoader::GetModuleFileNameW;
use windows_sys::Win32::System::SystemServices::{DLL_PROCESS_ATTACH, DLL_THREAD_ATTACH};

/// The CGame::Process call FusionFix chains onto; hooking the same site keeps both in the chain whatever the load order.
const FRAME_CALL: &str = "E8 ? ? ? ? E8 ? ? ? ? E8 ? ? ? ? B9 ? ? ? ? E8 ? ? ? ? E8 ? ? ? ? E8 ? ? ? ? E8 ? ? ? ? B9";
const GET_NATIVE_ADDRESS_CALL: &str = "E8 ? ? ? ? 8B D8 85 DB 75 ? 50";
/// CTimer::ms_bUserPause then CTimer::ms_bScriptPause, as read in the game's own pause check.
const PAUSE_FLAGS: &str = "0A 05 ? ? ? ? 0A 05 ? ? ? ? 75 ? F6 43";

static PREV_FRAME_FN: AtomicUsize = AtomicUsize::new(0);
static USER_PAUSE: AtomicUsize = AtomicUsize::new(0);
static SCRIPT_PAUSE: AtomicUsize = AtomicUsize::new(0);
static PLUGIN: Mutex<Option<Plugin>> = Mutex::new(None);

struct Plugin {
    /// Next to the ASI: `PqpNavi.ini`, `PqpNavi.test.ini` and the `PqpNavi/voices` directory.
    module: PathBuf,
    /// Opened on the first frame the player is playing; audio and pack decoding stay out of DllMain.
    navi: Option<navi::Navi>,
    test: Option<autotest::AutoTest>,
    was_playing: bool,
}

impl Plugin {
    fn new(module: &Path, test: Option<autotest::AutoTest>) -> Plugin {
        Plugin { module: module.to_owned(), navi: None, test, was_playing: false }
    }

    fn tick(&mut self) {
        let player = natives::player_index();
        let playing = natives::is_player_playing(player);
        if playing != self.was_playing {
            self.was_playing = playing;
            log!("player {player} playing={playing}");
        }
        if !playing {
            return;
        }
        let ped = natives::player_char(player);
        let now = natives::game_timer();
        let module = &self.module;
        let navi = self.navi.get_or_insert_with(|| {
            let game = module_path(core::ptr::null_mut()).with_file_name("");
            navi::Navi::start(
                &module.with_extension("ini"),
                &module.with_extension("").join("voices"),
                &game.join("common").join("text").join("american.gxt"),
                &game.join("common").join("data").join("paths"),
            )
        });
        if let Some(test) = &mut self.test {
            test.tick(player, ped, now);
            match test.take_voice_switch() {
                Some(autotest::VoiceSwitch::To(id)) => navi.switch_to(ped, now, &id),
                None => {}
            }
            navi.trace = test.running();
            navi.background = test.background();
        }
        navi.tick(ped, now);
    }
}

static LAST_PAUSE: AtomicUsize = AtomicUsize::new(usize::MAX);

fn paused() -> bool {
    let flag = |a: &AtomicUsize| unsafe { (a.load(Ordering::Relaxed) as *const u8).read_volatile() };
    let (user, script) = (flag(&USER_PAUSE), flag(&SCRIPT_PAUSE));
    let state = (user as usize) << 8 | script as usize;
    if LAST_PAUSE.swap(state, Ordering::Relaxed) != state {
        log!("frame: userPause={user} scriptPause={script}");
    }
    user != 0 || script != 0
}

extern "C" fn frame_hook() {
    if !paused() {
        let r = std::panic::catch_unwind(|| {
            if let Some(p) = PLUGIN.lock().unwrap().as_mut() {
                p.tick();
            }
        });
        if r.is_err() {
            log!("plugin panicked; PqpNavi disabled");
            gps::set_muted(false);
            *PLUGIN.lock().unwrap_or_else(|e| e.into_inner()) = None;
            PLUGIN.clear_poison();
        }
    }
    let prev: extern "C" fn() = unsafe { core::mem::transmute(PREV_FRAME_FN.load(Ordering::Relaxed)) };
    prev();
}

fn module_path(module: *mut c_void) -> PathBuf {
    let mut buf = [0u16; 1024];
    let len = unsafe { GetModuleFileNameW(module, buf.as_mut_ptr(), buf.len() as u32) } as usize;
    PathBuf::from(String::from_utf16_lossy(&buf[..len]))
}

fn single(name: &str, pattern: &str) -> Option<usize> {
    let hits = mem::find_all(pattern);
    log!(
        "pattern {name}: {} match(es){}",
        hits.len(),
        hits.first().map_or(String::new(), |a| format!(", first at {a:08X}"))
    );
    hits.first().copied()
}

fn install(module: *mut c_void) {
    let path = module_path(module);
    log::open(&path.with_extension("log"));
    let unix = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    log!("==== PqpNavi {} loaded, unix={unix}, module={}", env!("CARGO_PKG_VERSION"), path.display());
    let test = autotest::AutoTest::new(path.with_extension("test.ini"));
    if test.as_ref().is_some_and(autotest::AutoTest::background) {
        focus::block_activation();
    }

    let (Some(frame), Some(gna), Some(pause)) = (
        single("frame call", FRAME_CALL),
        single("getNativeAddress call", GET_NATIVE_ADDRESS_CALL),
        single("pause flags", PAUSE_FLAGS),
    ) else {
        log!("required pattern missing; plugin inactive");
        return;
    };
    if !gps::init(mem::base()) {
        return;
    }
    world::init(mem::base());
    natives::init(mem::call_target(gna));
    USER_PAUSE.store(mem::read_u32(pause + 2) as usize, Ordering::Relaxed);
    SCRIPT_PAUSE.store(mem::read_u32(pause + 8) as usize, Ordering::Relaxed);
    *PLUGIN.lock().unwrap() = Some(Plugin::new(&path, test));

    let prev = mem::call_target(frame);
    PREV_FRAME_FN.store(prev, Ordering::Relaxed);
    unsafe { mem::redirect_call(frame, frame_hook as *const () as usize) };
    log!(
        "frame hook at {frame:08X}: chained to previous target {prev:08X}; getNativeAddress={:08X} userPause={:08X} scriptPause={:08X}",
        mem::call_target(gna),
        USER_PAUSE.load(Ordering::Relaxed),
        SCRIPT_PAUSE.load(Ordering::Relaxed)
    );
}

/// # Safety
///
/// Only the Windows loader calls this, with the module handle of this DLL in `module`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllMain(module: *mut c_void, reason: u32, _reserved: *mut c_void) -> i32 {
    match reason {
        DLL_PROCESS_ATTACH => install(module),
        DLL_THREAD_ATTACH => focus::thread_started(),
        _ => {}
    }
    1
}
