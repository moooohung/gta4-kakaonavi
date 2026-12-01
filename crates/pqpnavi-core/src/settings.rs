//! PqpNavi.ini: the voice of the player's own car, the volume, the voice switch key and the speed limits.

use std::path::{Path, PathBuf};

pub struct Settings {
    path: PathBuf,
    /// Voice pack directory used in a car the player owns.
    pub owned_voice: String,
    /// 0 to 100.
    pub volume: u32,
    /// Virtual-key code of the key that switches the current car to the next voice.
    pub switch_key: i32,
    /// Limits of city and highway streets (see `guide::is_highway`).
    pub speed_limit_kmh: u32,
    pub highway_speed_limit_kmh: u32,
}

const VK_F10: i32 = 0x79;
/// The app's 뽀로로 voice.
const OWNED_VOICE: &str = "20150514-00033";

impl Settings {
    pub fn load(path: &Path) -> Settings {
        let mut s = Settings {
            path: path.to_owned(),
            owned_voice: OWNED_VOICE.into(),
            volume: 100,
            switch_key: VK_F10,
            speed_limit_kmh: crate::guide::DEFAULT_SPEED_LIMIT_KMH,
            highway_speed_limit_kmh: crate::guide::DEFAULT_HIGHWAY_SPEED_LIMIT_KMH,
        };
        let text = std::fs::read_to_string(path).unwrap_or_default();
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            let v = v.trim();
            match k.trim() {
                "owned_voice" => s.owned_voice = v.to_owned(),
                "volume" => s.volume = v.parse::<u32>().map_or(s.volume, |n| n.min(100)),
                "speed_limit_kmh" => s.speed_limit_kmh = v.parse().unwrap_or(s.speed_limit_kmh),
                "highway_speed_limit_kmh" => s.highway_speed_limit_kmh = v.parse().unwrap_or(s.highway_speed_limit_kmh),
                "switch_key" => {
                    let hex = v.strip_prefix("0x").or_else(|| v.strip_prefix("0X"));
                    let parsed = match hex {
                        Some(h) => i32::from_str_radix(h, 16).ok(),
                        None => v.parse().ok(),
                    };
                    s.switch_key = parsed.unwrap_or(s.switch_key);
                }
                _ => {}
            }
        }
        s.save();
        s
    }

    pub fn gain(&self) -> f32 {
        self.volume as f32 / 100.0
    }

    pub fn limits(&self) -> crate::guide::Limits {
        crate::guide::Limits::from_kmh(self.speed_limit_kmh, self.highway_speed_limit_kmh)
    }

    fn save(&self) {
        let text = format!(
            "owned_voice={}\nvolume={}\nswitch_key=0x{:02X}\nspeed_limit_kmh={}\nhighway_speed_limit_kmh={}\n",
            self.owned_voice, self.volume, self.switch_key, self.speed_limit_kmh, self.highway_speed_limit_kmh
        );
        if let Err(e) = std::fs::write(&self.path, text) {
            crate::log!("settings: cannot write {}: {e}", self.path.display());
        }
    }
}
