//! What makes the shared guide fit Leonida: its distance stages, its freeways, and no speed cameras.

use pqpnavi_core::guide::{CameraMode, GuideConfig, Limits, Stage, Stages, is_highway_with};

/// KakaoNavi's own stages (2100/1100/650 m on fast roads, 1100/550/350 m on others, 350 m for road warnings, each
/// then named "2km", "1km", "600m", "500m" or "300m"); its last stage, 250 or 150 m, is the cue timed by the car's
/// speed. Leonida's interchanges are miles apart, unlike Liberty City's, so the app's lead times fit as they are.
pub const STAGES_GTA6: Stages = Stages {
    fast: &[(2_100, Stage::Far), (1_100, Stage::Middle), (650, Stage::Near)],
    city: &[(1_100, Stage::Far), (550, Stage::Middle), (350, Stage::Near)],
    context: &[(350, Stage::Near)],
    curve: &[(250, Stage::Near)],
};

/// Leonida's freeways by their names in the game's English text (data.rpf/#24) that carry no highway word.
pub const LEONIDA_FREEWAYS: &[&str] = &[
    "Interstate 27",
    "Interstate 35",
    "Interstate 45",
    "Interstate 97",
    "Interstate 97 East",
    "Interstate 97 West",
    "Interstate 297",
    "Interstate 404",
    "US Route 82",
    "US Route 628",
    "County Route 62",
    "Atlantic Causeway",
    "Keylime Causeway",
    "Lento Causeway",
    "MacAlister Causeway",
    "Permit Causeway",
    "Admiral Cswy",
    "Emeline Cswy",
    "Milano Cswy",
    "Rialto Cswy",
];

pub fn is_highway(name: &str) -> bool {
    is_highway_with(name, LEONIDA_FREEWAYS)
}

/// GTA 6 has no red-light or speed cameras (no text, no world entity names them), so only explicit
/// landmarks could warn, and the connector never gives any.
pub fn config(limits: Limits) -> GuideConfig {
    GuideConfig { limits, stages: STAGES_GTA6, camera_mode: CameraMode::ExplicitOnly }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leonida_freeways_and_highway_words_get_the_highway_limit_and_streets_do_not() {
        for name in ["Interstate 97 East", "US Route 628", "Sunbelt Hwy - A", "Flamingo Pkwy North", "Rialto Cswy"] {
            assert!(is_highway(name), "{name}");
        }
        for name in ["Ocean Drive", "Washington Avenue", "Port Vice City Lane", ""] {
            assert!(!is_highway(name), "{name}");
        }
    }
}
