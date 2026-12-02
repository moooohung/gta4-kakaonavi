//! The user's own input, which the test pad (testpad.rs) steps aside for: every key and mouse event, seen through
//! low-level hooks, and every report of a HID game pad XInput does not see (a DualSense, say) that shows a button,
//! or an axis or the hat moved off where it rested. The session's last-input time (`GetLastInputInfo`) cannot
//! serve: while a DualSense is plugged in and some program listens to it, each of its reports, motion sensors
//! included, renews that time many times a second, so the user never looks idle.

use pqpnavi_core::log;
use std::collections::HashSet;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, Once};
use std::time::Duration;
use windows_sys::Win32::Devices::HumanInterfaceDevice::{
    HIDP_CAPS, HIDP_STATUS_SUCCESS, HIDP_VALUE_CAPS, HidD_FreePreparsedData, HidD_GetPreparsedData, HidP_GetCaps,
    HidP_GetUsageValue, HidP_GetUsages, HidP_GetValueCaps, HidP_Input,
};
use windows_sys::Win32::Foundation::{
    CloseHandle, GENERIC_READ, HANDLE, INVALID_HANDLE_VALUE, LPARAM, LRESULT, WPARAM,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, ReadFile,
};
use windows_sys::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleHandleExW,
};
use windows_sys::Win32::UI::Input::{
    GetRawInputDeviceInfoW, GetRawInputDeviceList, RAWINPUTDEVICELIST, RID_DEVICE_INFO, RIDI_DEVICEINFO,
    RIDI_DEVICENAME, RIM_TYPEHID,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetMessageW, MSG, SetWindowsHookExW, WH_KEYBOARD_LL, WH_MOUSE_LL,
};

/// `GetTickCount` of the user's last input; 0 before any.
static LAST_AT: AtomicU32 = AtomicU32::new(0);

pub fn tick() -> u32 {
    unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount() }
}

/// Records input of the user's own, now.
pub fn touched() {
    LAST_AT.store(tick().max(1), Ordering::Release);
}

/// The tick of the user's last input, once any was seen.
pub fn last() -> Option<u32> {
    Some(LAST_AT.load(Ordering::Acquire)).filter(|&t| t != 0)
}

/// Starts the hooks and the pad readers, once.
pub fn watch() {
    static STARTED: Once = Once::new();
    STARTED.call_once(|| {
        std::thread::spawn(hooks);
        std::thread::spawn(pads);
    });
}

unsafe extern "system" fn on_key_or_mouse(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        touched();
    }
    unsafe { CallNextHookEx(core::ptr::null_mut(), code, wparam, lparam) }
}

/// Holds the keyboard and mouse hooks; their thread must keep reading messages for them to be called.
fn hooks() {
    let mut module = core::ptr::null_mut();
    let flags = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
    unsafe { GetModuleHandleExW(flags, on_key_or_mouse as *const u16, &mut module) };
    let hooked = [WH_KEYBOARD_LL, WH_MOUSE_LL]
        .map(|id| !unsafe { SetWindowsHookExW(id, Some(on_key_or_mouse), module, 0) }.is_null());
    log!("INPUT keyboard hook={} mouse hook={}", hooked[0], hooked[1]);
    let mut msg: MSG = unsafe { core::mem::zeroed() };
    while unsafe { GetMessageW(&mut msg, core::ptr::null_mut(), 0, 0) } > 0 {}
}

/// Opens every HID game pad XInput does not see, and any plugged in later, each read on a thread of its own.
fn pads() {
    let open: Arc<Mutex<HashSet<Vec<u16>>>> = Arc::default();
    loop {
        for path in hid_pads() {
            if !open.lock().unwrap().insert(path.clone()) {
                continue;
            }
            let open = open.clone();
            std::thread::spawn(move || {
                read_pad(&path);
                open.lock().unwrap().remove(&path);
            });
        }
        std::thread::sleep(Duration::from_secs(5));
    }
}

/// The paths of the HID joysticks, game pads and multi-axis controllers, without XInput's own (`IG_` in the path):
/// the proxy sees those.
fn hid_pads() -> Vec<Vec<u16>> {
    let size = size_of::<RAWINPUTDEVICELIST>() as u32;
    let mut n = 0;
    unsafe { GetRawInputDeviceList(core::ptr::null_mut(), &mut n, size) };
    let mut list = vec![RAWINPUTDEVICELIST::default(); n as usize];
    let got = unsafe { GetRawInputDeviceList(list.as_mut_ptr(), &mut n, size) };
    list.truncate(if got == u32::MAX { 0 } else { got as usize });
    list.iter()
        .filter(|d| d.dwType == RIM_TYPEHID)
        .filter(|d| {
            let mut info = RID_DEVICE_INFO { cbSize: size_of::<RID_DEVICE_INFO>() as u32, ..Default::default() };
            let mut len = info.cbSize;
            let ok = unsafe { GetRawInputDeviceInfoW(d.hDevice, RIDI_DEVICEINFO, (&raw mut info).cast(), &mut len) };
            let hid = unsafe { info.Anonymous.hid };
            ok != u32::MAX && hid.usUsagePage == 1 && matches!(hid.usUsage, 4 | 5 | 8)
        })
        .filter_map(|d| {
            let mut len = 0;
            unsafe { GetRawInputDeviceInfoW(d.hDevice, RIDI_DEVICENAME, core::ptr::null_mut(), &mut len) };
            let mut name = vec![0u16; len as usize];
            let got = unsafe { GetRawInputDeviceInfoW(d.hDevice, RIDI_DEVICENAME, name.as_mut_ptr().cast(), &mut len) };
            name.truncate(if got == u32::MAX { 0 } else { got as usize });
            while name.last() == Some(&0) {
                name.pop();
            }
            let xinput = String::from_utf16_lossy(&name).to_ascii_uppercase().contains("IG_");
            (!name.is_empty() && !xinput).then_some(name)
        })
        .collect()
}

/// An axis or the hat switch of a pad (`HID_DESKTOP` usages X through the hat).
struct Axis {
    usage: u16,
    link: u16,
    bits: u16,
    min: i32,
    max: i32,
    /// Its value in the pad's first report.
    rest: Option<i64>,
}

const BUTTON_PAGE: u16 = 9;

/// An axis counts as moved off its rest by more than this share of its range: about XInput's stick dead zone
/// (7,849 of 32,767 each way) and trigger threshold (30 of 255).
const MOVED_PERCENT: i64 = 12;

impl Axis {
    /// Whether `raw` from a report shows the axis moved off where it rested, which is its value in the first report.
    fn moved(&mut self, raw: u32) -> bool {
        let value = match self.min < 0 && (1..32).contains(&self.bits) {
            true => {
                let shift = 32 - self.bits as u32;
                ((raw << shift) as i32 >> shift) as i64
            }
            false => raw as i64,
        };
        let rest = *self.rest.get_or_insert(value);
        let range = (self.max as i64 - self.min as i64).abs().max(1);
        (value - rest).abs() * 100 > range * MOVED_PERCENT
    }
}

fn read_pad(path: &[u16]) {
    let name = String::from_utf16_lossy(path);
    let wide: Vec<u16> = path.iter().copied().chain([0]).collect();
    let share = FILE_SHARE_READ | FILE_SHARE_WRITE;
    let null = core::ptr::null();
    let file =
        unsafe { CreateFileW(wide.as_ptr(), GENERIC_READ, share, null, OPEN_EXISTING, 0, core::ptr::null_mut()) };
    if file == INVALID_HANDLE_VALUE {
        return log!("INPUT pad {name} could not be opened");
    }
    let mut data = 0;
    if unsafe { HidD_GetPreparsedData(file, &mut data) } != 0 {
        read_reports(file, data, &name);
        unsafe { HidD_FreePreparsedData(data) };
    }
    unsafe { CloseHandle(file) };
}

fn read_reports(file: HANDLE, data: isize, name: &str) {
    let mut caps: HIDP_CAPS = unsafe { core::mem::zeroed() };
    if unsafe { HidP_GetCaps(data, &mut caps) } != HIDP_STATUS_SUCCESS {
        return;
    }
    let mut value_caps: Vec<HIDP_VALUE_CAPS> = vec![unsafe { core::mem::zeroed() }; caps.NumberInputValueCaps as usize];
    let mut n = caps.NumberInputValueCaps;
    if unsafe { HidP_GetValueCaps(HidP_Input, value_caps.as_mut_ptr(), &mut n, data) } != HIDP_STATUS_SUCCESS {
        n = 0;
    }
    let mut axes: Vec<Axis> = value_caps[..n as usize]
        .iter()
        .filter(|c| c.UsagePage == 1 && c.IsRange == 0)
        .map(|c| Axis {
            usage: unsafe { c.Anonymous.NotRange.Usage },
            link: c.LinkCollection,
            bits: c.BitSize,
            min: c.LogicalMin,
            max: c.LogicalMax,
            rest: None,
        })
        .filter(|a| (0x30..=0x39).contains(&a.usage))
        .collect();
    let usages: Vec<String> = axes.iter().map(|a| format!("{:02X}", a.usage)).collect();
    log!("INPUT reading pad {name} axes=[{}]", usages.join(","));
    let len = caps.InputReportByteLength as u32;
    let mut report = vec![0u8; len as usize];
    let mut buttons = [0u16; 128];
    loop {
        let mut read = 0;
        if unsafe { ReadFile(file, report.as_mut_ptr(), len, &mut read, core::ptr::null_mut()) } == 0 {
            return log!("INPUT pad {name} gone");
        }
        let mut pressed = buttons.len() as u32;
        let ok = unsafe {
            HidP_GetUsages(
                HidP_Input,
                BUTTON_PAGE,
                0,
                buttons.as_mut_ptr(),
                &mut pressed,
                data,
                report.as_mut_ptr(),
                len,
            )
        };
        let mut active = ok == HIDP_STATUS_SUCCESS && pressed > 0;
        for a in &mut axes {
            let mut raw = 0;
            let ok =
                unsafe { HidP_GetUsageValue(HidP_Input, 1, a.link, a.usage, &mut raw, data, report.as_ptr(), len) };
            active |= ok == HIDP_STATUS_SUCCESS && a.moved(raw);
        }
        if active {
            touched();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn axis(bits: u16, min: i32, max: i32) -> Axis {
        Axis { usage: 0x30, link: 0, bits, min, max, rest: None }
    }

    #[test]
    fn an_axis_counts_as_moved_only_past_12_percent_of_its_range_off_its_first_value() {
        // A DualSense stick, 0..255, resting a little off centre and drifting.
        let mut stick = axis(8, 0, 255);
        assert!(!stick.moved(126));
        assert!(!stick.moved(150));
        assert!(stick.moved(157));
        assert!(stick.moved(90));
        // Its trigger rests at 0: a little travel counts.
        let mut trigger = axis(8, 0, 255);
        assert!(!trigger.moved(0));
        assert!(trigger.moved(31));
        // The hat rests at its null value 8 past 0..7: any direction counts.
        let mut hat = axis(4, 0, 7);
        assert!(!hat.moved(8));
        assert!(hat.moved(4));
        // A signed 16-bit stick: raw words read as negative.
        let mut signed = axis(16, -32_768, 32_767);
        assert!(!signed.moved(0));
        assert!(!signed.moved((-7_000i32 as u32) & 0xFFFF));
        assert!(signed.moved((-8_000i32 as u32) & 0xFFFF));
    }
}
