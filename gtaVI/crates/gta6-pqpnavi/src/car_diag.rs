//! Normal car and ownership logging. Reads the player's current vehicle only.

use crate::world::Player;
use pqpnavi_core::log;

pub struct CarDiag {
    current: Option<u32>,
}

impl CarDiag {
    pub fn new() -> Self {
        Self { current: None }
    }

    pub fn tick(&mut self, player: &Player, now: u32) {
        let current = player.vehicle.as_ref().map(|car| car.guid);
        if current == self.current {
            return;
        }
        if let Some(car) = &player.vehicle {
            log!(
                "CAR gt={now} guid={:08X} own={:?} flags={:08X?}",
                car.guid,
                car.personal,
                car.population_flags
            );
        }
        self.current = current;
    }
}
