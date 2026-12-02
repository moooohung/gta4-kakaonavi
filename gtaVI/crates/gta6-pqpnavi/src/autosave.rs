//! Test runs only: autosave off for the run, and the save flow's state logged whenever it changes, since command
//! 84760FFBBA83E5AF queues a save that ignores the setting (evidence 7.7). Normal play never touches the byte.

use crate::mem::{self, Image};
use crate::natives::{OnScriptThread, RunError};
use crate::offsets::save;
use pqpnavi_core::log;

/// The autosave byte, once the settings object exists.
fn setting(img: &Image) -> Option<usize> {
    let holder = mem::ptr(img.at(save::SETTINGS))?;
    Some(mem::ptr(holder + save::SETTINGS_INNER)? + save::SETTINGS_OBJECT + save::AUTOSAVE)
}

fn shown<T: std::fmt::Display>(v: Option<T>) -> String {
    v.map_or("?".to_owned(), |v| v.to_string())
}

/// What the autosave job read, and what it did.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Check {
    NoSettings,
    /// `IS_AUTOSAVE_ON` and the byte disagree, so the chain does not lead to the setting the game reads; nothing
    /// was written.
    Mismatch {
        on: bool,
        byte: Option<u8>,
    },
    /// Both read off; nothing was written.
    Off,
    /// Both read on, writing 0 was tried (`written` when the write went through), and this is what they read after.
    Wrote {
        written: bool,
        on: bool,
        byte: Option<u8>,
    },
}

impl Check {
    /// Whether autosave is confirmed off: `IS_AUTOSAVE_ON` and the byte both read off.
    pub fn off(self) -> bool {
        matches!(self, Check::Off | Check::Wrote { on: false, byte: Some(0), .. })
    }
}

/// The setting when `IS_AUTOSAVE_ON` and the byte agree on it; the byte is written only when both read on.
fn agreed(on: bool, byte: Option<u8>) -> Option<bool> {
    match (on, byte) {
        (true, Some(1)) => Some(true),
        (false, Some(0)) => Some(false),
        _ => None,
    }
}

/// The script-thread job that turns autosave off: reads `IS_AUTOSAVE_ON` and the byte, writes 0 only when both
/// read on, then reads both again.
pub fn turn_off(img: Image) -> impl FnOnce(&OnScriptThread) -> Check + Send + Clone + 'static {
    move |t| {
        let Some(byte) = setting(&img) else { return Check::NoSettings };
        let (on, read) = (t.is_autosave_on(), mem::read::<u8>(byte));
        match agreed(on, read) {
            None => Check::Mismatch { on, byte: read },
            Some(false) => Check::Off,
            Some(true) => {
                let written = mem::write(byte, 0u8);
                Check::Wrote { written, on: t.is_autosave_on(), byte: mem::read::<u8>(byte) }
            }
        }
    }
}

/// Logs what the `turn_off` job found as `AUTOSAVE {when} …`; true when autosave is confirmed off.
pub fn confirmed_off(when: &str, r: Result<Check, RunError>) -> bool {
    match r {
        Ok(Check::NoSettings) => log!("AUTOSAVE {when}: the settings object is not there; nothing read or written"),
        Ok(Check::Mismatch { on, byte }) => log!(
            "AUTOSAVE {when}: IS_AUTOSAVE_ON {on} but the byte reads {}: the settings chain leads elsewhere; nothing written",
            shown(byte)
        ),
        Ok(Check::Off) => log!("AUTOSAVE {when}: IS_AUTOSAVE_ON false, byte 0: off; nothing written"),
        Ok(Check::Wrote { written, on, byte }) => {
            let wrote = if written { "wrote 0" } else { "writing 0 failed" };
            log!("AUTOSAVE {when}: IS_AUTOSAVE_ON true, byte 1; {wrote} -> IS_AUTOSAVE_ON {on}, byte {}", shown(byte))
        }
        Err(e) => log!("AUTOSAVE {when}: the job failed: {e}"),
    }
    r.is_ok_and(Check::off)
}

/// The save message number, the slot save flow's state, the type-0x10 save job's state and the autosave byte, as
/// last logged.
#[derive(Default)]
pub struct Watch(Option<([Option<u32>; 3], Option<u8>)>);

impl Watch {
    pub fn tick(&mut self, img: &Image, now: u32) {
        let words = [save::MESSAGE, save::FLOW_STATE, save::JOB10_STATE].map(|rva| mem::read::<u32>(img.at(rva)));
        let seen = (words, setting(img).and_then(mem::read::<u8>));
        if self.0 != Some(seen) {
            let [message, flow, job10] = words;
            log!(
                "SAVE gt={now} message={} flow={} job10={} autosave={}",
                shown(message),
                shown(flow),
                shown(job10),
                shown(seen.1)
            );
            self.0 = Some(seen);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_byte_is_written_only_when_it_and_the_native_read_on_and_counts_as_off_only_when_both_then_read_off() {
        assert_eq!(agreed(true, Some(1)), Some(true));
        assert_eq!(agreed(false, Some(0)), Some(false));
        for (on, byte) in [(true, Some(0)), (false, Some(1)), (true, Some(2)), (true, None), (false, None)] {
            assert_eq!(agreed(on, byte), None, "IS_AUTOSAVE_ON {on}, byte {byte:?}");
        }
        assert!(Check::Off.off());
        assert!(Check::Wrote { written: true, on: false, byte: Some(0) }.off());
        assert!(!Check::Wrote { written: true, on: true, byte: Some(0) }.off());
        assert!(!Check::Wrote { written: true, on: false, byte: Some(1) }.off());
        assert!(!Check::Wrote { written: false, on: true, byte: Some(1) }.off());
        assert!(!Check::Mismatch { on: false, byte: Some(1) }.off());
        assert!(!Check::NoSettings.off());
    }
}
