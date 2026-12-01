use serde::Deserialize;
use std::path::{Path, PathBuf};

#[derive(Deserialize, Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[serde(rename_all = "snake_case")]
pub enum Event {
    Start,
    Destination,
    Arrive,
    Recompute,
    TurnLeft,
    TurnRight,
    KeepLeft,
    KeepRight,
    GoStraight,
    UTurn,
    ExitLeft,
    ExitRight,
    Roundabout,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct Cue {
    pub event: Event,
    /// Remaining distance in metres at which the clip is spoken; `None` means at the maneuver itself.
    pub at_m: Option<u32>,
    pub files: Vec<String>,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct Pack {
    pub id: String,
    pub name: String,
    #[serde(rename = "cue")]
    pub cues: Vec<Cue>,
}

#[derive(Debug)]
pub enum PackError {
    Io(PathBuf, std::io::Error),
    Parse(PathBuf, toml::de::Error),
    Invalid(PathBuf, String),
}

impl std::fmt::Display for PackError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PackError::Io(p, e) => write!(f, "{}: {e}", p.display()),
            PackError::Parse(p, e) => write!(f, "{}: {e}", p.display()),
            PackError::Invalid(p, m) => write!(f, "{}: {m}", p.display()),
        }
    }
}

impl Pack {
    /// Loads `<dir>/pack.toml` and checks that every referenced clip exists in `dir`.
    pub fn load(dir: &Path) -> Result<Pack, PackError> {
        let path = dir.join("pack.toml");
        let text = std::fs::read_to_string(&path).map_err(|e| PackError::Io(path.clone(), e))?;
        let pack: Pack = toml::from_str(&text).map_err(|e| PackError::Parse(path.clone(), e))?;
        for cue in &pack.cues {
            if cue.files.is_empty() {
                return Err(PackError::Invalid(path, format!("{:?} at {:?} has no files", cue.event, cue.at_m)));
            }
            if let Some(missing) = cue.files.iter().find(|f| !dir.join(f).is_file()) {
                return Err(PackError::Invalid(path, format!("missing clip {missing}")));
            }
        }
        Ok(pack)
    }

    /// Cues for one event, farthest first, with the at-maneuver cue last.
    pub fn cues_for(&self, event: Event) -> Vec<&Cue> {
        let mut cues: Vec<&Cue> = self.cues.iter().filter(|c| c.event == event).collect();
        cues.sort_by_key(|c| std::cmp::Reverse(c.at_m.map_or(0, |m| m + 1)));
        cues
    }
}
