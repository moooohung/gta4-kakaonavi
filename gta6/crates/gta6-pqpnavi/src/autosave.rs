//! Test runs only: autosave off for the run, and the save flow's state logged whenever it changes, since command
//! 84760FFBBA83E5AF queues a save that ignores the setting (evidence 7.7). Normal play never touches the byte.

use crate::mem::{self, Image};
use crate::natives;
use crate::offsets::save;
use pqpnavi_core::log;
use std::time::Duration;

/// The autosave byte, once the settings object exists.
fn setting(img: &Image) -> Option<usize> {
    let holder = mem::ptr(img.at(save::SETTINGS))?;
    Some(mem::ptr(holder + save::SETTINGS_INNER)? + save::SETTINGS_OBJECT + save::AUTOSAVE)
}

fn shown<T: std::fmt::Display>(v: Option<T>) -> String {
    v.map_or("?".to_owned(), |v| v.to_string())
}

/// In a script-thread job: reads the setting through `IS_AUTOSAVE_ON`, writes 0 to its byte when it is on, and
/// reads it again. Logs both reads with the byte itself as `AUTOSAVE {when} …`.
pub fn turn_off(img: &Image, when: &str, timeout: Duration) {
    let job_img = img.clone();
    let r = natives::run(
        move |t| {
            let byte = setting(&job_img)?;
            let before = (t.is_autosave_on(), mem::read::<u8>(byte));
            let wrote = before.0 && mem::write(byte, 0u8);
            Some((before, wrote, (t.is_autosave_on(), mem::read::<u8>(byte))))
        },
        timeout,
    );
    match r {
        Ok(Some(((on, byte), wrote, (on_after, byte_after)))) => log!(
            "AUTOSAVE {when}: IS_AUTOSAVE_ON {on} (byte {}){} -> IS_AUTOSAVE_ON {on_after} (byte {})",
            shown(byte),
            if wrote { ", wrote 0" } else { "" },
            shown(byte_after)
        ),
        Ok(None) => log!("AUTOSAVE {when}: the settings object is not there; nothing read or written"),
        Err(e) => log!("AUTOSAVE {when}: the job failed: {e}"),
    }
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
