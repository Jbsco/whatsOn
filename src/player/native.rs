/*******************************************************************************
 *  Platform facade over the in-window native video surface.
 *
 *  Built only under cfg(native_surface) — Linux with the libmpv embed, or
 *  Windows with the mpv-subprocess child window (see build.rs). The UI talks
 *  to this one module; the platform impls keep an identical fn surface:
 *  attach / set_slot / slot_present / fs_active / take_eof / position_secs /
 *  set_suspended / suspended.
 ******************************************************************************/

#[cfg(all(feature = "native-embed", target_os = "linux"))]
pub use crate::player::embed::{
    attach, fs_active, position_secs, set_slot, set_suspended, slot_present, suspended, take_eof,
};

#[cfg(all(windows, feature = "native-player"))]
pub use crate::player::win::{
    attach, fs_active, position_secs, set_slot, set_suspended, slot_present, suspended, take_eof,
};
