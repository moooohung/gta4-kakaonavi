//! What makes the shared guide fit Leonida: its distance stages, its freeways, and no speed cameras.

use pqpnavi_core::guide::{CameraMode, GuideConfig, Limits, Stages, is_highway_with};

/// KakaoNavi's own stages, each just above a distance the voices can say ("2km", "1km", "500m", "300m"):
/// Leonida's interchanges are miles apart, unlike Liberty City's, so the app's highway lead time fits again.
pub const STAGES_GTA6: Stages =
    Stages { fast: &[2_100, 1_100, 550, 330], city: &[1_100, 550, 330], context: &[330], curve: &[250] };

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
