//! Starts GTA IV for a PqpNavi test run, minimized and without activation, and records every foreground change
//! and keyboard event from launch to exit in `_pqpnavi-test/last-focus.log`. Fails when any window of the game or
//! of a process it started became the foreground, or a key went down while one was.

use std::cell::RefCell;
use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::Diagnostics::ToolHelp::*;
use windows_sys::Win32::System::JobObjects::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::Accessibility::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

struct Monitor {
    log: BufWriter<File>,
    /// Holds the game and every process it starts; closing it ends them.
    job: Handle,
    focus_hits: u32,
    key_events: u32,
    key_hits: u32,
    write_error: Option<io::Error>,
}

thread_local! {
    static MONITOR: RefCell<Option<Monitor>> = const { RefCell::new(None) };
}

fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain([0]).collect()
}

fn checked(ok: bool, action: &str) -> io::Result<()> {
    if ok { Ok(()) } else { Err(io::Error::other(format!("{action}: {}", io::Error::last_os_error()))) }
}

fn name(buf: &[u16]) -> String {
    String::from_utf16_lossy(buf.split(|&c| c == 0).next().unwrap_or_default())
}

fn engine_running() -> io::Result<Option<String>> {
    let list = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    checked(list != INVALID_HANDLE_VALUE, "list running processes")?;
    let list = Handle(list);
    let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
    checked(unsafe { Process32FirstW(list.0, &mut entry) } != 0, "read first process")?;
    loop {
        let image = name(&entry.szExeFile);
        if [
            "leonida.exe",
            "leonida_sm.exe",
            "victory.exe",
            "Foxhound.exe",
            "Leila.exe",
            "darner.exe",
            "game_scarlett_master.exe",
        ]
        .iter()
        .any(|p| image.eq_ignore_ascii_case(p))
        {
            return Ok(Some(image));
        }
        if unsafe { Process32NextW(list.0, &mut entry) } == 0 {
            let error = io::Error::last_os_error();
            return if error.raw_os_error() == Some(ERROR_NO_MORE_FILES as i32) { Ok(None) } else { Err(error) };
        }
    }
}

/// Whether a test runner holds the lock both games' `PqpNavi-test.bat` take for a whole run: cmd keeps the file open
/// for writing with read sharing only, so opening it for writing fails while it is held.
fn run_lock_held() -> io::Result<bool> {
    let dir = std::env::var_os("ProgramData").ok_or_else(|| io::Error::other("ProgramData is not set"))?;
    let path = wide(Path::new(&dir).join(r"PqpNavi\test-run.lock"));
    let file = unsafe {
        CreateFileW(
            path.as_ptr(),
            FILE_GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            null(),
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            null_mut(),
        )
    };
    if file != INVALID_HANDLE_VALUE {
        drop(Handle(file));
        return Ok(false);
    }
    let error = io::Error::last_os_error();
    match error.raw_os_error() {
        Some(e) if e == ERROR_SHARING_VIOLATION as i32 => Ok(true),
        Some(e) if e == ERROR_FILE_NOT_FOUND as i32 || e == ERROR_PATH_NOT_FOUND as i32 => Ok(false),
        _ => Err(error),
    }
}

/// The process of `window`, or of `thread` once the window is gone.
fn owner(window: HWND, thread: u32) -> (u32, String, Handle) {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(window, &mut pid) };
    if pid == 0 && thread != 0 {
        let thread = Handle(unsafe { OpenThread(THREAD_QUERY_LIMITED_INFORMATION, 0, thread) });
        pid = unsafe { GetProcessIdOfThread(thread.0) };
    }
    let process = Handle(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) });
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    let found = unsafe { QueryFullProcessImageNameW(process.0, 0, buf.as_mut_ptr(), &mut len) } != 0;
    (pid, if found { name(&buf[..len as usize]) } else { "-".to_owned() }, process)
}

impl Monitor {
    fn line(&mut self, args: std::fmt::Arguments<'_>) {
        let result = writeln!(self.log, "{args}").and_then(|()| self.log.flush());
        if let Err(e) = result {
            self.write_error = Some(e);
        }
    }

    fn is_game(&self, process: HANDLE, image: &str) -> bool {
        let mut member = 0;
        unsafe { IsProcessInJob(process, self.job.0, &mut member) };
        member != 0
            || Path::new(image).file_name().is_some_and(|n| {
                [
                    "GTAIV.exe",
                    "PlayGTAIV.exe",
                    "LaunchGTAIV.exe",
                    "Launcher.exe",
                    "LauncherPatcher.exe",
                    "RockstarService.exe",
                ]
                .iter()
                .any(|p| n.eq_ignore_ascii_case(p))
            })
    }

    /// Counts the foreground as the game's when it is, or when its owner can't be told.
    fn foreground(&mut self, reason: &str, window: HWND, thread: u32, ms: u32) {
        let (pid, image, process) = owner(window, thread);
        let mut class = [0u16; 256];
        let len = unsafe { GetClassNameW(window, class.as_mut_ptr(), class.len() as i32) } as usize;
        let class = String::from_utf16_lossy(&class[..len]);
        let game = (!window.is_null() && image == "-") || self.is_game(process.0, &image);
        self.focus_hits += u32::from(game);
        self.line(format_args!(
            "{reason} tick={ms} hwnd={window:p} class={class} thread={thread} pid={pid} game={game} image={image}"
        ));
    }
}

unsafe extern "system" fn foreground_changed(
    _: HWINEVENTHOOK,
    _: u32,
    window: HWND,
    _: i32,
    _: i32,
    thread: u32,
    ms: u32,
) {
    MONITOR.with_borrow_mut(|m| {
        if let Some(m) = m {
            m.foreground("foreground", window, thread, ms);
        }
    });
}

unsafe extern "system" fn keyboard(code: i32, message: WPARAM, data: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        MONITOR.with_borrow_mut(|m| {
            let Some(m) = m else { return };
            m.key_events += 1;
            let (_, image, process) = owner(unsafe { GetForegroundWindow() }, 0);
            m.key_hits += u32::from(m.is_game(process.0, &image));
        });
    }
    unsafe { CallNextHookEx(null_mut(), code, message, data) }
}

struct Hooks(HWINEVENTHOOK, HHOOK);

impl Drop for Hooks {
    fn drop(&mut self) {
        unsafe {
            UnhookWinEvent(self.0);
            UnhookWindowsHookEx(self.1);
        }
    }
}

fn monitor(log: File) -> io::Result<Hooks> {
    let job = unsafe { CreateJobObjectW(null(), null()) };
    checked(!job.is_null(), "create test process job")?;
    let job = Handle(job);
    let limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION {
        BasicLimitInformation: JOBOBJECT_BASIC_LIMIT_INFORMATION {
            LimitFlags: JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            ..Default::default()
        },
        ..Default::default()
    };
    checked(
        unsafe {
            SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of_val(&limits) as u32,
            )
        } != 0,
        "set test process job limits",
    )?;
    MONITOR.with_borrow_mut(|m| {
        *m = Some(Monitor {
            log: BufWriter::new(log),
            job,
            focus_hits: 0,
            key_events: 0,
            key_hits: 0,
            write_error: None,
        });
    });
    let hooks = Hooks(
        unsafe {
            SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                null_mut(),
                Some(foreground_changed),
                0,
                0,
                WINEVENT_OUTOFCONTEXT,
            )
        },
        unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard), GetModuleHandleW(null()), 0) },
    );
    checked(!hooks.0.is_null() && !hooks.1.is_null(), "install focus and input monitor")?;
    Ok(hooks)
}

fn drain_messages() {
    let mut message = MSG::default();
    while unsafe { PeekMessageW(&mut message, null_mut(), 0, 0, PM_REMOVE) } != 0 {
        unsafe { DispatchMessageW(&message) };
    }
}

fn launch(game: &Path) -> io::Result<u32> {
    let app = wide(game);
    let dir = wide(game.parent().expect("absolute game path"));
    let startup = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        dwFlags: STARTF_USESHOWWINDOW,
        wShowWindow: SW_SHOWMINNOACTIVE as u16,
        ..Default::default()
    };
    let mut info = PROCESS_INFORMATION::default();
    // Inherited handles carry PqpNavi-test.bat's run lock into the game.
    checked(
        unsafe {
            CreateProcessW(
                app.as_ptr(),
                null_mut(),
                null(),
                null(),
                1,
                CREATE_SUSPENDED,
                null(),
                dir.as_ptr(),
                &startup,
                &mut info,
            )
        } != 0,
        "launch GTA IV",
    )?;
    let (process, thread) = (Handle(info.hProcess), Handle(info.hThread));
    let job = MONITOR.with_borrow(|m| m.as_ref().unwrap().job.0);
    if let Err(e) = checked(unsafe { AssignProcessToJobObject(job, process.0) } != 0, "assign GTA IV to test job") {
        unsafe { TerminateProcess(process.0, 1) };
        return Err(e);
    }
    MONITOR.with_borrow_mut(|m| m.as_mut().unwrap().line(format_args!("launch pid={}", info.dwProcessId)));
    checked(unsafe { ResumeThread(thread.0) } != u32::MAX, "resume GTA IV")?;
    loop {
        match unsafe { MsgWaitForMultipleObjects(1, &process.0, 0, INFINITE, QS_ALLINPUT) } {
            WAIT_OBJECT_0 => break,
            result if result == WAIT_OBJECT_0 + 1 => drain_messages(),
            _ => return Err(io::Error::last_os_error()),
        }
    }
    unsafe { TerminateJobObject(job, 1) };
    drain_messages();
    let mut code = 0;
    checked(unsafe { GetExitCodeProcess(process.0, &mut code) } != 0, "read GTA IV exit code")?;
    Ok(code)
}

fn run() -> io::Result<u32> {
    // The GTA 6 runner takes the same lock, so the lock alone does not show this runner holds it.
    if std::env::var_os("PQPNAVI_GTAIV_RUN").is_none_or(|v| v != "1") || !run_lock_held()? {
        return Err(io::Error::other(
            "GTA IV's PqpNavi-test.bat does not hold the test run lock: start GTA IV for a test through it; GTA IV was \
             not started",
        ));
    }
    let game = std::env::current_dir()?.join("GTAIV.exe");
    let log = File::create("_pqpnavi-test/last-focus.log")?;
    let hooks = monitor(log)?;
    if let Some(engine) = engine_running()? {
        return Err(io::Error::other(format!("GTA 6 engine active: {engine}; GTA IV was not started")));
    }
    MONITOR.with_borrow_mut(|m| {
        let m = m.as_mut().unwrap();
        m.line(format_args!("monitor-ready gta6-engines=none"));
        m.foreground("initial", unsafe { GetForegroundWindow() }, 0, 0);
    });
    let code = launch(&game)?;
    drop(hooks);
    MONITOR.with_borrow_mut(|m| {
        let mut m = m.take().unwrap();
        m.foreground("final", unsafe { GetForegroundWindow() }, 0, 0);
        let (focus, keys, game_keys) = (m.focus_hits, m.key_events, m.key_hits);
        m.line(format_args!("exit={code} game-focus={focus} key-events={keys} game-key-events={game_keys}"));
        if let Some(e) = m.write_error {
            return Err(e);
        }
        if focus != 0 || game_keys != 0 {
            return Err(io::Error::other("the game took the foreground or keyboard; see last-focus.log"));
        }
        Ok(code)
    })
}

fn main() {
    match run() {
        Ok(code) => std::process::exit(code as i32),
        Err(e) => {
            eprintln!("PqpNavi test launch: {e}");
            std::process::exit(1);
        }
    }
}
