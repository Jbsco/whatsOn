/*******************************************************************************
 *  Windows video surface — a child window inside the app window, tracked to
 *  the page's #player-slot rectangle over the WebView2 webview. The mpv
 *  subprocess embeds into it via --wid and renders (and handles its own
 *  input/OSC) there; this module only owns the rectangle: position from slot
 *  reports, hide on slotless/suspend, cover the client area in fullscreen.
 *
 *  Signal surface (EOF / fullscreen / position) comes from the mpv backend's
 *  observed properties; this module re-exports it so the UI facade matches
 *  the Linux embedded player's API.
 ******************************************************************************/

use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::Mutex;

use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, GetClientRect, GetWindowRect, SetWindowPos, ShowWindow, HWND_NOTOPMOST,
    HWND_TOP, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOSENDCHANGING, SWP_SHOWWINDOW, SW_HIDE, WS_CHILD,
    WS_CLIPSIBLINGS, WS_DISABLED, WS_EX_TRANSPARENT,
};

pub use crate::player::mpv::{position_secs, take_eof};

/// App-owned fullscreen state (#148 field round 2). mpv is kept out of the
/// fullscreen business entirely: its own --wid fullscreen attempt wedged the
/// shared input queue of the window tree (whole window unresponsive, video
/// still playing). The UI toggles this on double-click / f over the video
/// and applies a maximize-based fullscreen to the host window; the apply
/// loop below covers the client area while it is set.
static FS_UI: AtomicBool = AtomicBool::new(false);

/// Whether app-owned fullscreen is active.
pub fn fs_active() -> bool {
    FS_UI.load(Ordering::Acquire)
}

/// Set app-owned fullscreen.
pub fn set_fullscreen_ui(v: bool) {
    FS_UI.store(v, Ordering::Release);
}

/// Saved window rect for restoring out of fullscreen.
static SAVED_RECT: Mutex<Option<(i32, i32, i32, i32)>> = Mutex::new(None);

/// Apply true borderless fullscreen to the host window: size it exactly to
/// its monitor (the shell drops the taskbar beneath monitor-sized windows),
/// restore the saved rect on exit. A plain SetWindowPos, deliberately not a
/// toolkit fullscreen transition (#170: unproven in this cross-process
/// window tree) and never mpv's (it wedged the shared input queue).
pub fn apply_host_fullscreen(fs: bool) {
    let parent = PARENT.load(Ordering::Acquire);
    if parent == 0 {
        return;
    }
    if fs {
        let mut r = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        if unsafe { GetWindowRect(parent, &mut r) } != 0 {
            *SAVED_RECT.lock().unwrap() = Some((r.left, r.top, r.right - r.left, r.bottom - r.top));
        }
        let mon = unsafe { MonitorFromWindow(parent, MONITOR_DEFAULTTONEAREST) };
        let mut mi: MONITORINFO = unsafe { std::mem::zeroed() };
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if unsafe { GetMonitorInfoW(mon, &mut mi) } != 0 {
            let m = mi.rcMonitor;
            // Topmost while fullscreen covers the taskbar; NOSENDCHANGING
            // bypasses the toolkit's position-changing handler, which
            // otherwise clamps a borderless window to the work area (the
            // field signature of both prior rounds: the window never
            // actually covered the taskbar's strip). Exiting restores
            // normal z-order and the saved rect.
            unsafe {
                SetWindowPos(
                    parent,
                    HWND_TOPMOST,
                    m.left,
                    m.top,
                    m.right - m.left,
                    m.bottom - m.top,
                    SWP_SHOWWINDOW | SWP_NOSENDCHANGING,
                );
            }
        }
    } else if let Some((x, y, w, h)) = SAVED_RECT.lock().unwrap().take() {
        unsafe {
            SetWindowPos(
                parent,
                HWND_NOTOPMOST,
                x,
                y,
                w,
                h,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
    }
}

static ATTACHED: AtomicBool = AtomicBool::new(false);
static PARENT: AtomicIsize = AtomicIsize::new(0);
static CHILD: AtomicIsize = AtomicIsize::new(0);
/// Slot rectangle in CSS/logical px (viewport coords), reported by the UI;
/// None = no slot on the current page.
static SLOT: Mutex<Option<(i32, i32, i32, i32)>> = Mutex::new(None);
/// Window scale factor captured at attach (CSS px → physical px).
static SCALE: Mutex<f64> = Mutex::new(1.0);
/// #165: playback suspended for a slotless page (the UI's watcher owns it).
static SUSPENDED: AtomicBool = AtomicBool::new(false);
/// Whether the last forwarded pointer position mapped inside the video
/// rectangle; buttons/scroll forward only then.
static POINTER_INSIDE: AtomicBool = AtomicBool::new(false);

/// The child window handle mpv should embed into (--wid), once attached.
pub fn wid() -> Option<isize> {
    match CHILD.load(Ordering::Acquire) {
        0 => None,
        h => Some(h),
    }
}

/// Update the video slot rectangle (from the UI's #player-slot observer).
pub fn set_slot(rect: Option<(i32, i32, i32, i32)>) {
    *SLOT.lock().unwrap() = rect;
}

/// Whether the current page reports a video slot.
pub fn slot_present() -> bool {
    SLOT.lock().unwrap().is_some()
}

/// #165: mark playback suspended for a slotless page (or clear it).
pub fn set_suspended(v: bool) {
    SUSPENDED.store(v, Ordering::Release);
}

/// #165: whether playback is suspended for a slotless page.
pub fn suspended() -> bool {
    SUSPENDED.load(Ordering::Acquire)
}

/// SS_BLACKRECT: the static control fills itself black, so the surface reads
/// as a video pane (not a grey flash) before mpv's first frame.
const SS_BLACKRECT: u32 = 0x0000_0004;

/// Record whether the pointer currently maps inside the video rectangle.
pub fn set_pointer_inside(v: bool) {
    POINTER_INSIDE.store(v, Ordering::Release);
}

/// Whether the last forwarded pointer position was inside the video.
pub fn pointer_inside() -> bool {
    POINTER_INSIDE.load(Ordering::Acquire)
}

/// Map a viewport CSS point to physical coords inside the video child.
/// None when the point is outside the active video rectangle (that input
/// belongs to the UI, not the player).
pub fn map_point(vx: f64, vy: f64) -> Option<(i32, i32)> {
    if SUSPENDED.load(Ordering::Acquire) {
        return None;
    }
    let scale = *SCALE.lock().unwrap();
    if fs_active() {
        let parent = PARENT.load(Ordering::Acquire);
        if parent == 0 {
            return None;
        }
        let mut rc = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        if unsafe { GetClientRect(parent, &mut rc) } == 0 {
            return None;
        }
        let (px, py) = ((vx * scale) as i32, (vy * scale) as i32);
        if px >= 0 && py >= 0 && px < rc.right - rc.left && py < rc.bottom - rc.top {
            return Some((px, py));
        }
        return None;
    }
    let (sx, sy, sw, sh) = (*SLOT.lock().unwrap())?;
    if vx < sx as f64 || vy < sy as f64 || vx >= (sx + sw) as f64 || vy >= (sy + sh) as f64 {
        return None;
    }
    Some((
        ((vx - sx as f64) * scale) as i32,
        ((vy - sy as f64) * scale) as i32,
    ))
}

/// Attach the video child window to the app window (idempotent). Must run on
/// the thread that owns the window (the Dioxus main thread).
pub fn attach(window: &dioxus::desktop::tao::window::Window) {
    use dioxus::desktop::tao::platform::windows::WindowExtWindows;
    if ATTACHED.swap(true, Ordering::SeqCst) {
        return;
    }
    let parent = window.hwnd();
    *SCALE.lock().unwrap() = window.scale_factor();
    let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
    // Input-transparent by construction (#148 field round 1): mpv under
    // --wid received button events but not motion (no OSC), and in
    // fullscreen its window swallowed every click (unresponsive UI). The
    // child is disabled and hit-test transparent, so ALL input reaches the
    // webview; the UI forwards it to mpv over IPC, the same model the Linux
    // embed proved.
    let child = unsafe {
        CreateWindowExW(
            WS_EX_TRANSPARENT,
            class.as_ptr(),
            std::ptr::null(),
            WS_CHILD | WS_CLIPSIBLINGS | WS_DISABLED | SS_BLACKRECT,
            0,
            0,
            1,
            1,
            parent,
            0,
            0,
            std::ptr::null(),
        )
    };
    if child == 0 {
        tracing::warn!("win surface: CreateWindowExW failed; video stays unembedded");
        return;
    }
    PARENT.store(parent, Ordering::Release);
    CHILD.store(child, Ordering::Release);

    // Apply loop: position/show/hide the child from the tracked state. The
    // window belongs to the main thread; SetWindowPos from a worker posts
    // through the system, which is sufficient at this cadence.
    tokio::spawn(async move {
        let mut last: Option<(i32, i32, i32, i32)> = Some((0, 0, 1, 1));
        loop {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            let child = CHILD.load(Ordering::Acquire);
            if child == 0 {
                return;
            }
            let desired: Option<(i32, i32, i32, i32)> = if SUSPENDED.load(Ordering::Acquire) {
                None
            } else if fs_active() {
                // Fullscreen: cover the whole client area (the UI puts the
                // host window into real fullscreen alongside).
                let mut rc = RECT {
                    left: 0,
                    top: 0,
                    right: 0,
                    bottom: 0,
                };
                let parent = PARENT.load(Ordering::Acquire);
                if unsafe { GetClientRect(parent, &mut rc) } != 0 {
                    Some((0, 0, rc.right - rc.left, rc.bottom - rc.top))
                } else {
                    None
                }
            } else {
                let scale = *SCALE.lock().unwrap();
                SLOT.lock().unwrap().map(|(x, y, w, h)| {
                    (
                        (x as f64 * scale) as i32,
                        (y as f64 * scale) as i32,
                        (w as f64 * scale).max(1.0) as i32,
                        (h as f64 * scale).max(1.0) as i32,
                    )
                })
            };
            if desired == last {
                continue;
            }
            last = desired;
            match desired {
                Some((x, y, w, h)) if w > 0 && h > 0 => unsafe {
                    SetWindowPos(child, HWND_TOP, x, y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
                },
                _ => unsafe {
                    ShowWindow(child, SW_HIDE);
                },
            }
        }
    });
}
