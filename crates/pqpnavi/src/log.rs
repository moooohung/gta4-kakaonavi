use std::fs::{File, OpenOptions};
use std::io::{LineWriter, Write};
use std::path::Path;
use std::sync::Mutex;

static LOG: Mutex<Option<LineWriter<File>>> = Mutex::new(None);

pub fn open(path: &Path) {
    if let Ok(f) = OpenOptions::new().create(true).append(true).open(path) {
        *LOG.lock().unwrap() = Some(LineWriter::new(f));
    }
}

pub fn write(args: std::fmt::Arguments) {
    if let Some(w) = LOG.lock().unwrap().as_mut() {
        let _ = writeln!(w, "{args}");
    }
}

#[macro_export]
macro_rules! log {
    ($($t:tt)*) => { $crate::log::write(format_args!($($t)*)) };
}
