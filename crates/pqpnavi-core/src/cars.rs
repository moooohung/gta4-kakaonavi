//! Which voice each car speaks in: the player's own cars use the owned-car voice, any other car gets a random
//! installed pack the first time the player gets in and keeps it while the car exists.

use std::collections::{HashMap, HashSet};

/// KakaoNavi's packs in other languages (Japanese, and the default English voices): no car gets one at random.
const NOT_KOREAN: [&str; 3] = ["20131030-00009", "snd_default_man_eng", "snd_default_woman_eng"];

struct Entry {
    /// Handles are reused once a car is gone, so the model tells a new car in an old handle apart.
    model: u32,
    voice: String,
    owned: bool,
}

/// A car keeps its entry, and its place among the player's own, for as long as it exists: only `retain` drops
/// them, once the car is gone. A handle never names another car while its car exists.
#[derive(Default)]
pub struct Cars {
    cars: HashMap<u32, Entry>,
    owned: HashSet<u32>,
}

impl Cars {
    /// Marks `car` as one of the player's own, whenever the game shows it is, so it stays one wherever it goes.
    pub fn note_owned(&mut self, car: u32) {
        self.owned.insert(car);
    }

    /// The voice of `car` the player just got into, and whether it is the player's own. A car seen for the first
    /// time gets `owned_voice` when it was noted as the player's own and that pack is installed, else a random
    /// installed Korean pack, or any installed pack where none is Korean; None when no pack is installed.
    pub fn enter(
        &mut self,
        car: u32,
        model: u32,
        owned_voice: &str,
        installed: &[String],
        random: impl FnOnce(usize) -> usize,
    ) -> Option<(&str, bool)> {
        if self.cars.get(&car).is_none_or(|e| e.model != model) {
            let owned = self.owned.contains(&car);
            let korean: Vec<&String> = installed.iter().filter(|i| !NOT_KOREAN.contains(&i.as_str())).collect();
            let pool = if korean.is_empty() { installed.iter().collect() } else { korean };
            let voice = match owned && installed.iter().any(|i| i == owned_voice) {
                true => owned_voice.to_owned(),
                false if pool.is_empty() => return None,
                false => pool[random(pool.len())].clone(),
            };
            self.cars.insert(car, Entry { model, voice, owned });
        }
        self.cars.get(&car).map(|e| (e.voice.as_str(), e.owned))
    }

    pub fn voice(&self, car: u32) -> Option<&str> {
        self.cars.get(&car).map(|e| e.voice.as_str())
    }

    /// Gives `car`, and only `car`, another voice; true when it is the player's own.
    pub fn set_voice(&mut self, car: u32, voice: &str) -> bool {
        self.cars.get_mut(&car).is_some_and(|e| {
            e.voice = voice.to_owned();
            e.owned
        })
    }

    /// Forgets `car`'s voice, so it gets a new one.
    pub fn forget(&mut self, car: u32) {
        self.cars.remove(&car);
    }

    /// Forgets cars that no longer exist.
    pub fn retain(&mut self, exists: impl Fn(u32) -> bool) {
        self.cars.retain(|car, _| exists(*car));
        self.owned.retain(|car| exists(*car));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn installed() -> Vec<String> {
        ["kakao", "pororo"].map(String::from).to_vec()
    }

    fn voice_of(cars: &mut Cars, car: u32, model: u32, owned_voice: &str, pick: usize) -> Option<(String, bool)> {
        cars.enter(car, model, owned_voice, &installed(), |_| pick).map(|(v, o)| (v.to_owned(), o))
    }

    #[test]
    fn owned_car_speaks_the_owned_voice_and_a_switch_changes_only_that_car() {
        let mut cars = Cars::default();
        cars.note_owned(7);
        cars.note_owned(8);
        assert_eq!(voice_of(&mut cars, 7, 1, "pororo", 0), Some(("pororo".into(), true)));
        assert!(cars.set_voice(7, "kakao"));
        assert_eq!(voice_of(&mut cars, 7, 1, "pororo", 0), Some(("kakao".into(), true)));
        assert_eq!(voice_of(&mut cars, 8, 1, "pororo", 0), Some(("pororo".into(), true)));
    }

    #[test]
    fn owned_car_stays_owned_until_it_is_gone() {
        let mut cars = Cars::default();
        cars.note_owned(7);
        // Kept however long the player leaves it, wherever it was driven.
        cars.retain(|_| true);
        assert_eq!(voice_of(&mut cars, 7, 1, "pororo", 0), Some(("pororo".into(), true)));
        cars.retain(|c| c != 7);
        assert_eq!(voice_of(&mut cars, 7, 1, "pororo", 0), Some(("kakao".into(), false)));
    }

    #[test]
    fn other_car_keeps_its_random_voice_until_its_handle_holds_another_car() {
        let mut cars = Cars::default();
        let first = voice_of(&mut cars, 9, 1, "pororo", 1);
        assert_eq!(first, Some(("pororo".into(), false)));
        assert_eq!(voice_of(&mut cars, 9, 1, "pororo", 0), first);
        assert!(!cars.set_voice(9, "kakao"));
        assert_eq!(cars.voice(9), Some("kakao"));
        assert_eq!(voice_of(&mut cars, 9, 2, "pororo", 1), Some(("pororo".into(), false)));
    }

    #[test]
    fn owned_car_without_the_owned_pack_gets_an_installed_one() {
        let mut cars = Cars::default();
        cars.note_owned(3);
        assert_eq!(voice_of(&mut cars, 3, 1, "missing", 0), Some(("kakao".into(), true)));
        assert!(Cars::default().enter(3, 1, "pororo", &[], |_| 0).is_none());
    }

    #[test]
    fn a_random_voice_is_korean_while_a_korean_pack_is_installed() {
        // A test drive got the Japanese pack at random and was guided in Japanese.
        let installed: Vec<String> =
            ["20131030-00009", "snd_default_man_eng", "kakao", "snd_default_woman_eng"].map(String::from).to_vec();
        for pick in 0..4 {
            let mut cars = Cars::default();
            let voice = cars.enter(1, 1, "pororo", &installed, |n| pick % n).map(|(v, _)| v.to_owned());
            assert_eq!(voice.as_deref(), Some("kakao"));
        }
        let english: Vec<String> = ["snd_default_man_eng"].map(String::from).to_vec();
        assert_eq!(Cars::default().enter(1, 1, "pororo", &english, |_| 0).map(|(v, _)| v), Some("snd_default_man_eng"));
    }

    #[test]
    fn gone_cars_are_forgotten() {
        let mut cars = Cars::default();
        voice_of(&mut cars, 1, 1, "pororo", 0);
        voice_of(&mut cars, 2, 1, "pororo", 0);
        cars.retain(|c| c == 2);
        assert_eq!((cars.voice(1), cars.voice(2)), (None, Some("kakao")));
    }
}
