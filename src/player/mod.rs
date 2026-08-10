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

/// The vendored mpv OSC script (`assets/osc/osc.lua`, adapted per content
/// type for #139), embedded so the client ships no loose files. mpv's script
/// loader needs a filesystem path, so callers materialize it at startup.
const OSC_LUA: &str = include_str!("../../assets/osc/osc.lua");

/// Write the vendored OSC script to a temp file and return its path, or None
/// if it could not be written (callers then fall back to mpv's built-in OSC).
/// A fixed name, overwritten each run with identical bytes, keeps the client
/// tidy (no per-run litter).
/// #186: this run's viewing identity. Tags both players' HTTP requests (so
/// the server's raw handler does not double-count lease-holding viewers) and
/// keys the viewing-lease heartbeat.
pub fn viewing_uid() -> &'static str {
    static UID: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    UID.get_or_init(|| uuid::Uuid::new_v4().to_string())
}

pub(crate) fn write_vendored_osc() -> Option<std::path::PathBuf> {
    let path = std::env::temp_dir().join("whatson-osc.lua");
    match std::fs::write(&path, OSC_LUA) {
        Ok(()) => Some(path),
        Err(e) => {
            tracing::warn!("player: could not write vendored OSC ({e}); using built-in");
            None
        }
    }
}
