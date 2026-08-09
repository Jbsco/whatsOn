/*******************************************************************************
 *  Embedded native player (Linux) — libmpv render API into a GtkGLArea that
 *  lives inside the app's own GTK window (the same window wry's webview is
 *  in). Wayland-native and in-process: no child window, no transparency.
 *
 *  Threading: mpv + the render context are owned by the GTK main thread (GL
 *  work must happen there). Other threads (the player controller) enqueue
 *  commands into COMMANDS; a per-frame tick callback drains them and repaints
 *  when mpv reports new frames.
 ******************************************************************************/

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use gtk::prelude::*;

/// Commands applied to the embedded player on the GTK main thread.
enum Cmd {
    Play {
        url: String,
        offset_secs: f64,
        live: bool,
    },
    Stop,
    Mouse {
        x: i32,
        y: i32,
    },
    Button {
        down: bool,
    },
    Scroll {
        up: bool,
    },
    /// Select the audio track by ffmpeg stream index (None = default).
    Audio {
        ff: Option<i64>,
    },
    /// Subtitle selection: None = default, Some(None) = off, Some(idx) = track.
    Subs {
        sel: Option<Option<i64>>,
    },
    /// A keyboard key, in mpv key-name form.
    Key {
        name: String,
    },
}

static COMMANDS: Mutex<VecDeque<Cmd>> = Mutex::new(VecDeque::new());
static NEEDS_REDRAW: AtomicBool = AtomicBool::new(false);
static ATTACHED: AtomicBool = AtomicBool::new(false);
/// Slot rectangle (x, y, w, h in CSS/logical px, relative to the webview
/// viewport) reported by the UI; None = no slot on the current page.
static SLOT: Mutex<SlotReport> = Mutex::new(None);
/// Current overlay allocation, updated natively on size-allocate — lets the
/// tick scale the last reported slot rect DURING an interactive resize (the
/// webview reports the new rect late; native scaling keeps the video glued,
/// and the next report settle-corrects it).
static OVERLAY_NOW: Mutex<(i32, i32)> = Mutex::new((0, 0));
/// Whether mpv requested fullscreen (OSC button / double-click). The host owns
/// the window under the render API, so we observe the property and act.
static FS_ACTIVE: AtomicBool = AtomicBool::new(false);
/// Rising-edge end-of-file flag; the UI consumes it to drive queue advance
/// (and channel re-resolve when a file runs short of its block).
static EOF_SEEN: AtomicBool = AtomicBool::new(false);
/// #165: playback suspended because the current page has no video slot
/// (Home, Config). The UI's watcher sets this before stopping and clears it
/// on resume; the EOF/boundary drivers hold off while it is set.
static SUSPENDED: AtomicBool = AtomicBool::new(false);
/// Last observed playback position (seconds), polled with the property batch
/// in the tick — the resume path reopens the queue at this offset.
static TIME_POS: Mutex<f64> = Mutex::new(0.0);

/// Update the video slot rectangle (from the UI's #player-slot observer).
pub fn set_slot(rect: Option<(i32, i32, i32, i32)>) {
    let at = *OVERLAY_NOW.lock().unwrap();
    *SLOT.lock().unwrap() = rect.map(|r| (r, at));
}

/// Queue a play; applied on the GTK thread. `live` marks broadcast content
/// (a channel): the on-screen controller is hidden for it — pause/seek/
/// prev/next would break wall-clock semantics — and shown for VOD (queue).
pub fn play(url: String, offset_secs: f64, live: bool) {
    COMMANDS.lock().unwrap().push_back(Cmd::Play {
        url,
        offset_secs,
        live,
    });
}

/// Select the audio track by ffmpeg stream index (None restores default).
pub fn set_audio(ff: Option<i64>) {
    COMMANDS.lock().unwrap().push_back(Cmd::Audio { ff });
}

/// Subtitle selection: None = default, Some(None) = off, Some(Some(i)) = track i.
pub fn set_subs(sel: Option<Option<i64>>) {
    COMMANDS.lock().unwrap().push_back(Cmd::Subs { sel });
}

/// Consume the end-of-file edge, if one occurred since the last call.
pub fn take_eof() -> bool {
    EOF_SEEN.swap(false, Ordering::AcqRel)
}

/// Whether the current page reports a video slot.
pub fn slot_present() -> bool {
    SLOT.lock().unwrap().is_some()
}

/// Whether mpv-requested fullscreen is active (the surface covers the window
/// regardless of slot reports).
pub fn fs_active() -> bool {
    FS_ACTIVE.load(Ordering::Acquire)
}

/// #165: mark playback suspended for a slotless page (or clear it).
pub fn set_suspended(v: bool) {
    SUSPENDED.store(v, Ordering::Release);
}

/// #165: whether playback is suspended for a slotless page.
pub fn suspended() -> bool {
    SUSPENDED.load(Ordering::Acquire)
}

/// Last observed playback position in seconds (frozen across a stop, so the
/// suspend path can snapshot it).
pub fn position_secs() -> f64 {
    *TIME_POS.lock().unwrap()
}

/// Queue a stop.
pub fn stop() {
    COMMANDS.lock().unwrap().push_back(Cmd::Stop);
}

/// GL proc resolution, the way GTK apps embed mpv: eglGetProcAddress first
/// (GTK is EGL-backed on Wayland; EGL 1.5 resolves core + extensions), then a
/// process-global dlsym fallback (GTK already links the GL stack).
type EglGpa = unsafe extern "C" fn(*const std::os::raw::c_char) -> *mut std::ffi::c_void;
static EGL_GPA: std::sync::OnceLock<Option<(libloading::os::unix::Library, EglGpa)>> =
    std::sync::OnceLock::new();
static THIS_PROC: std::sync::OnceLock<libloading::os::unix::Library> = std::sync::OnceLock::new();

fn resolve_gl(name: &str) -> *mut std::ffi::c_void {
    let cname = match std::ffi::CString::new(name) {
        Ok(c) => c,
        Err(_) => return std::ptr::null_mut(),
    };
    let egl = EGL_GPA.get_or_init(|| {
        let lib = unsafe { libloading::os::unix::Library::new("libEGL.so.1") }.ok()?;
        let gpa: EglGpa = unsafe { *lib.get::<EglGpa>(b"eglGetProcAddress\0").ok()? };
        Some((lib, gpa))
    });
    if let Some((_, gpa)) = egl {
        let p = unsafe { gpa(cname.as_ptr()) };
        if !p.is_null() {
            return p;
        }
    }
    let this = THIS_PROC.get_or_init(libloading::os::unix::Library::this);
    unsafe { this.get::<unsafe extern "C" fn()>(cname.as_bytes_with_nul()) }
        .map(|sym| sym.into_raw() as *mut _)
        .unwrap_or(std::ptr::null_mut())
}

fn get_proc_address(_ctx: &(), name: &str) -> *mut std::ffi::c_void {
    resolve_gl(name)
}

type MpvState = Rc<RefCell<Option<(libmpv2::Mpv, libmpv2::render::RenderContext)>>>;
type SlotRect = Option<(i32, i32, i32, i32)>;
/// A reported slot rect plus the overlay size at report time (scaling base).
type SlotReport = Option<((i32, i32, i32, i32), (i32, i32))>;

/// Attach the video widget to the app window (idempotent). Interim placement:
/// a fixed-height strip at the top of the window's box; slot-rect tracking is
/// the follow-on step.
#[cfg(feature = "desktop")]
pub fn attach(window: &dioxus::desktop::tao::window::Window) {
    use dioxus::desktop::tao::platform::unix::WindowExtUnix;
    if ATTACHED.swap(true, Ordering::SeqCst) {
        return;
    }
    let gtk_win = window.gtk_window().clone();
    // Window/taskbar icon from the embedded PNG (the launcher icon comes from
    // the .desktop entry the installer writes).
    {
        static ICON: &[u8] = include_bytes!("../../assets/icon/whatson-128.png");
        let loader = gtk::gdk_pixbuf::PixbufLoader::new();
        if loader.write(ICON).is_ok() && loader.close().is_ok() {
            if let Some(pixbuf) = loader.pixbuf() {
                gtk_win.set_icon(Some(&pixbuf));
            }
        }
    }
    let Some(vbox) = window.default_vbox() else {
        tracing::warn!("embed: window has no gtk box; cannot attach");
        return;
    };

    // The stock Window/Edit/Help menu bar is unused in this app — hide it
    // (it otherwise shows in both windowed and fullscreen modes).
    for ch in vbox.children() {
        if ch.type_().name() == "GtkMenuBar" {
            ch.hide();
        }
    }

    let area = gtk::GLArea::new();
    area.set_halign(gtk::Align::Start);
    area.set_valign(gtk::Align::Start);
    area.set_size_request(1, 1);
    // Pointer input → mpv (the OSC appears on pointer activity).
    area.add_events(
        gtk::gdk::EventMask::POINTER_MOTION_MASK
            | gtk::gdk::EventMask::BUTTON_PRESS_MASK
            | gtk::gdk::EventMask::BUTTON_RELEASE_MASK
            | gtk::gdk::EventMask::SCROLL_MASK
            | gtk::gdk::EventMask::KEY_PRESS_MASK,
    );
    area.set_can_focus(true);
    // Keyboard → mpv (mpv's default bindings: space = pause, ESC = leave
    // fullscreen, arrows = seek on VOD…). The widget takes focus on click;
    // clicking back into the page returns focus to the webview.
    area.connect_key_press_event(|_, ev| {
        let name = ev
            .keyval()
            .name()
            .map(|n| match n.as_str() {
                "space" => "SPACE".to_string(),
                "Escape" => "ESC".to_string(),
                "Return" => "ENTER".to_string(),
                "Left" => "LEFT".to_string(),
                "Right" => "RIGHT".to_string(),
                "Up" => "UP".to_string(),
                "Down" => "DOWN".to_string(),
                other => other.to_string(),
            })
            .unwrap_or_default();
        if !name.is_empty() {
            COMMANDS.lock().unwrap().push_back(Cmd::Key { name });
        }
        gtk::glib::Propagation::Stop
    });
    area.connect_motion_notify_event(|area, ev| {
        let (x, y) = ev.position();
        let sc = area.scale_factor() as f64;
        COMMANDS.lock().unwrap().push_back(Cmd::Mouse {
            x: (x * sc) as i32,
            y: (y * sc) as i32,
        });
        gtk::glib::Propagation::Proceed
    });
    area.connect_button_press_event(|area, _| {
        area.grab_focus();
        COMMANDS
            .lock()
            .unwrap()
            .push_back(Cmd::Button { down: true });
        gtk::glib::Propagation::Proceed
    });
    area.connect_button_release_event(|_, _| {
        COMMANDS
            .lock()
            .unwrap()
            .push_back(Cmd::Button { down: false });
        gtk::glib::Propagation::Proceed
    });
    area.connect_scroll_event(|_, ev| {
        let up = matches!(ev.direction(), gtk::gdk::ScrollDirection::Up);
        COMMANDS.lock().unwrap().push_back(Cmd::Scroll { up });
        gtk::glib::Propagation::Proceed
    });

    // Repaint on allocation changes: during a resize the compositor scales
    // the previous frame until the next mpv update, which reads as the video
    // lagging the surface rectangle. A forced render at the new size closes
    // that window to one frame.
    area.connect_size_allocate(|_, _| {
        NEEDS_REDRAW.store(true, Ordering::Release);
    });

    let state: MpvState = Rc::new(RefCell::new(None));

    // Teardown ORDER MATTERS: the render context must be freed (with the GL
    // context current) before the mpv core is destroyed; letting the closure
    // Rcs drop the (Mpv, RenderContext) tuple in field order on window
    // destruction aborted inside libmpv, which is what made closing the
    // window die after a ~2s hang instead of exiting cleanly.
    let s = state.clone();
    area.connect_unrealize(move |area| {
        area.make_current();
        if let Some((mpv, rc)) = s.borrow_mut().take() {
            drop(rc);
            drop(mpv);
        }
    });

    let s = state.clone();
    area.connect_realize(move |area| {
        area.make_current();
        gl::load_with(|name| resolve_gl(name) as *const _);
        match init_mpv() {
            Ok(pair) => *s.borrow_mut() = Some(pair),
            Err(e) => tracing::error!("embed: mpv init failed: {e}"),
        }
    });

    let s = state.clone();
    area.connect_render(move |area, _gl_ctx| {
        if let Some((_, rc)) = s.borrow_mut().as_mut() {
            let mut fbo: gl::types::GLint = 0;
            unsafe { gl::GetIntegerv(gl::DRAW_FRAMEBUFFER_BINDING, &mut fbo) };
            let scale = area.scale_factor();
            let w = area.allocated_width() * scale;
            let h = area.allocated_height() * scale;
            if let Err(e) = rc.render::<()>(fbo, w, h, true) {
                tracing::warn!("embed: render failed: {e}");
            }
        }
        gtk::glib::Propagation::Proceed
    });

    // Per-frame: drain queued commands, repaint when mpv has a new frame.
    let s = state.clone();
    let last_applied: Rc<std::cell::Cell<SlotRect>> = Rc::new(std::cell::Cell::new(None));
    let fs_tick = Rc::new(std::cell::Cell::new(0u32));
    let last_eof = Rc::new(std::cell::Cell::new(false));
    area.add_tick_callback(move |area, _clock| {
        // Fullscreen: mpv flips its `fullscreen` property (OSC / double-click);
        // the tick only LATCHES it. The UI applies it through the toolkit's
        // own window handle (#178): applying gtk fullscreen directly from
        // this tick put a second bookkeeper on the surface, and after one
        // fullscreen cycle the toolkit's next state change (maximize) never
        // completed its configure dance — unresponsive window ops, then a
        // stalled frame clock freezing the video.
        {
            let n = fs_tick.get().wrapping_add(1);
            fs_tick.set(n);
            if n.is_multiple_of(15) {
                if let Some((mpv, _)) = s.borrow_mut().as_mut() {
                    let want = mpv.get_property::<bool>("fullscreen").unwrap_or(false);
                    FS_ACTIVE.store(want, Ordering::Release);
                    // EOF rising edge → flag for the UI (advance / re-resolve).
                    let eof = mpv.get_property::<bool>("eof-reached").unwrap_or(false);
                    if eof && !last_eof.get() {
                        EOF_SEEN.store(true, Ordering::Release);
                    }
                    last_eof.set(eof);
                    // Playback position for the suspend/resume path (#165);
                    // unavailable (stopped/idle) keeps the last snapshot.
                    if let Ok(t) = mpv.get_property::<f64>("time-pos") {
                        *TIME_POS.lock().unwrap() = t;
                    }
                }
            }
        }
        {
            let mut q = COMMANDS.lock().unwrap();
            if !q.is_empty() {
                if let Some((mpv, _)) = s.borrow_mut().as_mut() {
                    while let Some(cmd) = q.pop_front() {
                        apply(mpv, cmd);
                    }
                }
            }
        }
        if NEEDS_REDRAW.swap(false, Ordering::AcqRel) {
            area.queue_render();
        }
        // Track the slot rectangle — apply ONLY when the reported rect
        // changes. (Comparing against the ALLOCATED size re-requested layout
        // every frame when GTK allocated differently — a layout storm that
        // made resizes churn and could saturate the main thread.)
        {
            let slot = if FS_ACTIVE.load(Ordering::Acquire) {
                // Fullscreen: the video covers the whole overlay.
                let (w, h) = *OVERLAY_NOW.lock().unwrap();
                if w > 0 && h > 0 {
                    Some(((0, 0, w, h), (w, h)))
                } else {
                    None
                }
            } else {
                *SLOT.lock().unwrap()
            };
            // Scale the reported rect by how much the overlay has resized
            // since the report — native, per-frame, no webview round-trip.
            let now = *OVERLAY_NOW.lock().unwrap();
            let slot = slot.map(|((x, y, w, h), (bw, bh))| {
                if bw > 0 && bh > 0 && now.0 > 0 && now.1 > 0 && (bw, bh) != now {
                    let sx = now.0 as f64 / bw as f64;
                    let sy = now.1 as f64 / bh as f64;
                    (
                        (x as f64 * sx) as i32,
                        (y as f64 * sy) as i32,
                        (w as f64 * sx) as i32,
                        (h as f64 * sy) as i32,
                    )
                } else {
                    (x, y, w, h)
                }
            });
            if last_applied.get() != slot {
                last_applied.set(slot);
                match slot {
                    Some((x, y, w, h)) if w > 0 && h > 0 => {
                        area.set_margin_start(x.max(0));
                        area.set_margin_top(y.max(0));
                        area.set_size_request(w, h);
                        if !area.is_visible() {
                            area.show();
                        }
                    }
                    _ => {
                        if area.is_visible() {
                            area.hide();
                        }
                    }
                }
            }
        }
        gtk::glib::ControlFlow::Continue
    });

    // Wrap the webview in a gtk::Overlay and float the video over it at the
    // slot rectangle (the UI reports #player-slot's rect; coordinates inside
    // the overlay == CSS viewport coordinates). Pack + show LAST: the parent
    // is realized, so the GLArea realizes the moment it is shown — handlers
    // must be connected before that.
    let webview = vbox
        .children()
        .into_iter()
        .find(|c| c.type_().name() == "WebKitWebView");
    match webview {
        Some(wv) => {
            let overlay = gtk::Overlay::new();
            vbox.remove(&wv);
            overlay.add(&wv);
            overlay.add_overlay(&area);
            overlay.connect_size_allocate(|_, alloc| {
                *OVERLAY_NOW.lock().unwrap() = (alloc.width(), alloc.height());
            });
            vbox.pack_start(&overlay, true, true, 0);
            overlay.show();
        }
        None => {
            tracing::warn!("embed: webview child not found; using top strip");
            area.set_size_request(-1, 360);
            vbox.pack_start(&area, false, false, 0);
            vbox.reorder_child(&area, 0);
        }
    }
    area.show();
}

fn init_mpv() -> Result<(libmpv2::Mpv, libmpv2::render::RenderContext), Box<dyn std::error::Error>>
{
    use libmpv2::render::{OpenGLInitParams, RenderContext, RenderParam, RenderParamApiType};
    // mpv_create refuses to run under a non-C numeric locale, and GTK's init
    // sets the process locale from the environment — force it back.
    extern "C" {
        fn setlocale(
            category: i32,
            locale: *const std::os::raw::c_char,
        ) -> *mut std::os::raw::c_char;
    }
    const LC_NUMERIC: i32 = 1; // glibc
    unsafe { setlocale(LC_NUMERIC, c"C".as_ptr()) };
    let mut mpv = libmpv2::Mpv::with_initializer(|init| {
        // The render API requires the libmpv video output.
        init.set_property("vo", "libmpv")?;
        // On-screen controller: mpv renders it into the frame; it appears on
        // pointer activity, which attach() forwards from the widget.
        init.set_property("osc", true)?;
        // Hold the last frame at EOF (instead of unloading) so eof-reached is
        // observable and the video does not blank before the next item opens.
        init.set_property("keep-open", true)?;
        // Hardware decode where safe (parity with the subprocess player);
        // libmpv also defaults to software decoding otherwise.
        init.set_property("hwdec", "auto-safe")?;
        // Click-to-pause via the canonical config mechanism.
        init.set_property("input-conf", "memory://MBTN_LEFT cycle pause\n")?;
        init.set_property("input-default-bindings", true)?;
        Ok(())
    })?;
    let mut rc = RenderContext::new(
        unsafe { mpv.ctx.as_mut() },
        vec![
            RenderParam::ApiType(RenderParamApiType::OpenGl),
            RenderParam::InitParams(OpenGLInitParams {
                get_proc_address,
                ctx: (),
            }),
        ],
    )?;
    rc.set_update_callback(|| NEEDS_REDRAW.store(true, Ordering::Release));
    // Click-to-pause is bound via input-conf at init (the canonical
    // mechanism; runtime keybind/define-section did not take effect here).
    Ok((mpv, rc))
}

fn apply(mpv: &mut libmpv2::Mpv, cmd: Cmd) {
    match cmd {
        Cmd::Play {
            url,
            offset_secs,
            live,
        } => {
            // `start` applies to the next load — avoids loadfile's
            // version-sensitive positional-options argument.
            let _ = mpv.set_property("start", format!("{:.3}", offset_secs));
            // keep-open pauses at EOF; without this the NEXT item inherits
            // that pause and auto-advance opens frozen.
            let _ = mpv.set_property("pause", false);
            // The OSC shows for both content types for now. Channels want
            // pause/seek suppressed ELEMENT-wise, which the stock OSC cannot
            // do (#139); prev/next are already inert there (single-entry
            // playlist). The live flag stays threaded for that follow-up.
            let _ = live;
            match mpv.command("loadfile", &[&url, "replace"]) {
                Ok(()) => tracing::info!("embed: playing {url} @ {offset_secs:.1}s (live={live})"),
                Err(e) => tracing::warn!("embed: loadfile failed: {e}"),
            }
        }
        Cmd::Stop => {
            let _ = mpv.command("stop", &[]);
        }
        Cmd::Mouse { x, y } => {
            let _ = mpv.command("mouse", &[&x.to_string(), &y.to_string()]);
        }
        Cmd::Button { down } => {
            let _ = mpv.command(if down { "keydown" } else { "keyup" }, &["MBTN_LEFT"]);
        }
        Cmd::Scroll { up } => {
            let _ = mpv.command("keypress", &[if up { "WHEEL_UP" } else { "WHEEL_DOWN" }]);
        }
        Cmd::Audio { ff } => match ff {
            Some(i) => {
                if let Some(id) = mpv_track_id(mpv, "audio", i) {
                    let _ = mpv.set_property("aid", id);
                }
            }
            None => {
                let _ = mpv.set_property("aid", "auto");
            }
        },
        Cmd::Key { name } => {
            let _ = mpv.command("keypress", &[&name]);
        }
        Cmd::Subs { sel } => match sel {
            None => {
                let _ = mpv.set_property("sid", "auto");
            }
            Some(None) => {
                let _ = mpv.set_property("sid", "no");
            }
            Some(Some(i)) => {
                if let Some(id) = mpv_track_id(mpv, "sub", i) {
                    let _ = mpv.set_property("sid", id);
                }
            }
        },
    }
}

/// Map an ffmpeg stream index (what the server's track API reports) to mpv's
/// own track id, via track-list's ff-index field.
fn mpv_track_id(mpv: &libmpv2::Mpv, kind: &str, ff_index: i64) -> Option<i64> {
    let json = mpv.get_property::<String>("track-list").ok()?;
    let list: serde_json::Value = serde_json::from_str(&json).ok()?;
    list.as_array()?.iter().find_map(|t| {
        (t["type"].as_str() == Some(kind) && t["ff-index"].as_i64() == Some(ff_index))
            .then(|| t["id"].as_i64())
            .flatten()
    })
}
