//! PqpNavi for GTA 6 under victory.exe: an `xinput1_4.dll` proxy whose worker thread reads the GPS route,
//! the car and the roads from the title image and speaks KakaoNavi-style Korean guidance with the shared
//! `pqpnavi-core` guide.

mod autodrive;
mod autosave;
mod course;
mod game;
pub mod gps;
mod guidance;
mod input;
pub mod map;
mod mem;
pub mod natives;
pub mod navi;
mod offsets;
mod probe;
pub mod profile;
mod proxy;
pub mod replay;
pub mod roads;
mod testpad;
mod world;
