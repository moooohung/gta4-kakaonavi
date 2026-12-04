//! PqpNavi for GTA 6. `gta6-install` puts it in the game folder as `PqpNavi6.dll`, beside the title proxy it installs
//! as `libHttpClient.GDK.dll`, and every engine's host process loads the proxy with the title and the proxy loads
//! `PqpNavi6.dll`. A test run (`tools/PqpNavi-test.bat`) moves that copy aside and puts its build beside the host as
//! the host's own `xinput1_4.dll`, whose XInput exports (`proxy.rs`) carry the test pad; either way one PqpNavi runs in
//! a process. Its worker thread reads the GPS route, the car and the roads from the title image and speaks
//! KakaoNavi-style Korean guidance with the shared `pqpnavi-core` guide.

mod autodrive;
mod car_diag;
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
