//! Read-only vehicle identity diagnostics for normal play; no pad, warp, spawn or voice selection.

use crate::mem::Image;
use crate::natives;
use crate::world::{self, Player, Vehicle};
use pqpnavi_core::log;
use std::collections::HashSet;
use std::sync::mpsc;
use std::time::{Duration, Instant};

const GANADO: u64 = 0x65A4_6D35_B8A9_CFAD;
const PERIOD_MS: u32 = 10_000;
const NEARBY_M: f32 = 120.0;
const NATIVE_WAIT: Duration = Duration::from_secs(1);

pub struct CarDiag {
    current: Option<(u32, usize)>,
    next_period: u32,
    ganado_logged: HashSet<u32>,
    street_logged: HashSet<u32>,
    pending: Vec<Pending>,
}

struct Pending {
    phase: &'static str,
    now: u32,
    car: Vehicle,
    plate: Option<String>,
    rx: mpsc::Receiver<Option<natives::VehicleScriptValues>>,
    started: Instant,
}

impl CarDiag {
    pub fn new() -> Self {
        Self { current: None, next_period: 0, ganado_logged: HashSet::new(), street_logged: HashSet::new(), pending: Vec::new() }
    }

    pub fn tick(&mut self, img: &Image, player: &Player, now: u32, sample_streets: bool) {
        self.finish();
        let current = player.vehicle.as_ref().map(|v| (v.guid, v.ptr));
        if current != self.current {
            if let Some(previous) = self.current {
                if let Some(car) = self.find_car(img, previous) {
                    self.sample(img, car, "exit", now);
                }
            }
            if let Some(car) = &player.vehicle {
                self.sample(img, car.clone(), "enter", now);
            }
            self.current = current;
            self.next_period = now.wrapping_add(PERIOD_MS);
        } else if let Some(car) = &player.vehicle {
            if now >= self.next_period {
                self.sample(img, car.clone(), "seated", now);
                self.next_period = now.wrapping_add(PERIOD_MS);
            }
        } else if now >= self.next_period {
            if sample_streets && self.street_logged.len() < 5 {
                for car in world::vehicles_near(img, player.pos, NEARBY_M) {
                    if self.street_logged.len() == 5 { break; }
                    if world::model_key(car.ptr) != Some(GANADO) && self.street_logged.insert(car.guid) {
                        self.sample(img, car, "street_sample", now);
                    }
                }
            }
            for car in world::vehicles_near(img, player.pos, NEARBY_M) {
                if world::model_key(car.ptr) == Some(GANADO) && self.ganado_logged.insert(car.guid) {
                    self.sample(img, car, "ganado_before_entry", now);
                }
            }
            self.next_period = now.wrapping_add(PERIOD_MS);
        }
    }

    fn find_car(&self, img: &Image, (guid, ptr): (u32, usize)) -> Option<Vehicle> {
        let car = world::vehicle(img, ptr)?;
        (car.guid == guid).then_some(car)
    }

    fn sample(&mut self, img: &Image, car: Vehicle, phase: &'static str, now: u32) {
        let (guid, ptr) = (car.guid, car.ptr);
        let rx = natives::vehicle_script_values(guid, ptr);
        let plate = world::plate_text(img, car.guid);
        self.pending.push(Pending { phase, now, car, plate, rx, started: Instant::now() });
    }

    fn finish(&mut self) {
        self.pending.retain(|p| {
            let native = match p.rx.try_recv() {
                Ok(v) => Some(v),
                Err(mpsc::TryRecvError::Empty) if p.started.elapsed() < NATIVE_WAIT => return true,
                Err(_) => None,
            };
            let native = native.flatten();
            log!(
                "CARDIAG gt={} phase={} guid={:08X} model={:016X?} population_flags={:08X?} population_type={:?} mission={:?} script={:08X?} hud={:08X?} plate={:?}",
                p.now, p.phase, p.car.guid, world::model_key(p.car.ptr), p.car.population_flags,
                p.car.population_type, p.car.mission_entity,
                native.as_ref().and_then(|v| v.script), native.as_ref().and_then(|v| v.hud), p.plate
            );
            false
        });
    }
}
