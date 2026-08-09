/*******************************************************************************
 *  Player Module - Native media player backends
 ******************************************************************************/

pub mod backend;
pub mod controller;
#[cfg(all(feature = "native-embed", target_os = "linux"))]
pub mod embed;
pub mod mpv;
#[cfg(native_surface)]
pub mod native;
#[cfg(all(windows, feature = "native-player"))]
pub mod win;
