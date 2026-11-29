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
    /// `tries` is the #179 retry budget: the ff-index mapping needs mpv's
    /// track list, which is empty until file-loaded; unapplied selections
    /// requeue once per tick until it populates or the budget runs out.
    Audio {
        ff: Option<i64>,
        tries: u16,
    },
    /// Subtitle selection: None = default, Some(None) = off, Some(idx) =
    /// track. Same retry budget as Audio.
    Subs {
        sel: Option<Option<i64>>,
        tries: u16,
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
    COMMANDS
        .lock()
        .unwrap()
        .push_back(Cmd::Audio { ff, tries: 180 });
}

/// Subtitle selection: None = default, Some(None) = off, Some(Some(i)) = track i.
pub fn set_subs(sel: Option<Option<i64>>) {
    COMMANDS
        .lock()
        .unwrap()
        .push_back(Cmd::Subs { sel, tries: 180 });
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

type MpvState = Rc<RefCell<Option<(libmpv2::Mpv, RenderCtx)>>>;
type SlotRect = Option<(i32, i32, i32, i32)>;

/// Owned mpv render context (raw libmpv), so the render call can pass
/// `MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME = 0`. The safe crate's `render()`
/// hardcodes only FBO + FlipY and leaves target-time blocking on (the
/// default), which blocks the GTK main thread up to a frame per draw. That is
/// invisible at the frame-clock cadence but stalls event dispatch when GTK
/// fires a storm of synchronous draws during a resize/maximize (core: the
/// main thread sat in mpv_render_context_render -> pthread_cond_wait inside
/// gtk_main_do_event, so the maximize's configure could not be serviced, for
/// up to minutes). Our update callback already drives redraws, so blocking
/// for target time is unnecessary here.
struct RenderCtx(*mut libmpv2_sys::mpv_render_context);

/// libmpv resolves GL functions through this (reuses `resolve_gl`).
unsafe extern "C" fn mpv_get_proc_address(
    _ctx: *mut std::os::raw::c_void,
    name: *const std::os::raw::c_char,
) -> *mut std::os::raw::c_void {
    match std::ffi::CStr::from_ptr(name).to_str() {
        Ok(n) => resolve_gl(n),
        Err(_) => std::ptr::null_mut(),
    }
}

/// mpv signals a new frame (or a needed redraw) here; the tick repaints.
unsafe extern "C" fn mpv_on_update(_ctx: *mut std::os::raw::c_void) {
    NEEDS_REDRAW.store(true, Ordering::Release);
}

impl RenderCtx {
    /// Create the render context on the current GL surface for `mpv`.
    unsafe fn new(mpv: *mut libmpv2_sys::mpv_handle) -> Result<Self, String> {
        use std::os::raw::c_void;
        let mut init = libmpv2_sys::mpv_opengl_init_params {
            get_proc_address: Some(mpv_get_proc_address),
            get_proc_address_ctx: std::ptr::null_mut(),
        };
        let mut params = [
            libmpv2_sys::mpv_render_param {
                type_: libmpv2_sys::mpv_render_param_type_MPV_RENDER_PARAM_API_TYPE,
                data: libmpv2_sys::MPV_RENDER_API_TYPE_OPENGL.as_ptr() as *mut c_void,
            },
            libmpv2_sys::mpv_render_param {
                type_: libmpv2_sys::mpv_render_param_type_MPV_RENDER_PARAM_OPENGL_INIT_PARAMS,
                data: &mut init as *mut _ as *mut c_void,
            },
            libmpv2_sys::mpv_render_param {
                type_: 0,
                data: std::ptr::null_mut(),
            },
        ];
        let mut ctx: *mut libmpv2_sys::mpv_render_context = std::ptr::null_mut();
        let err = libmpv2_sys::mpv_render_context_create(&mut ctx, mpv, params.as_mut_ptr());
        if err < 0 || ctx.is_null() {
            return Err(format!("mpv_render_context_create failed: {err}"));
        }
        libmpv2_sys::mpv_render_context_set_update_callback(
            ctx,
            Some(mpv_on_update),
            std::ptr::null_mut(),
        );
        Ok(RenderCtx(ctx))
    }

    /// Render one frame into `fbo` at the given size, WITHOUT blocking for the
    /// frame's target presentation time (the fix; see the struct doc).
    fn render(&self, fbo: i32, w: i32, h: i32) {
        use std::os::raw::{c_int, c_void};
        // FBO param type = 3 (bindgen omits the named constant; FLIP_Y=4,
        // DEPTH=5 bracket it, matching mpv's render.h).
        const MPV_RENDER_PARAM_FBO: libmpv2_sys::mpv_render_param_type = 3;
        let mut fbo_p = libmpv2_sys::mpv_opengl_fbo {
            fbo,
            w,
            h,
            internal_format: 0,
        };
        let mut flip: c_int = 1;
        let mut block: c_int = 0;
        let mut params = [
            libmpv2_sys::mpv_render_param {
                type_: MPV_RENDER_PARAM_FBO,
                data: &mut fbo_p as *mut _ as *mut c_void,
            },
            libmpv2_sys::mpv_render_param {
                type_: libmpv2_sys::mpv_render_param_type_MPV_RENDER_PARAM_FLIP_Y,
                data: &mut flip as *mut _ as *mut c_void,
            },
            libmpv2_sys::mpv_render_param {
                type_: libmpv2_sys::mpv_render_param_type_MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME,
                data: &mut block as *mut _ as *mut c_void,
            },
            libmpv2_sys::mpv_render_param {
                type_: 0,
                data: std::ptr::null_mut(),
            },
        ];
        unsafe {
            libmpv2_sys::mpv_render_context_render(self.0, params.as_mut_ptr());
        }
    }

    /// Report that the frame was presented. With target-time blocking off
    /// (see the struct doc), this is how libmpv learns the real display
    /// timing it otherwise inferred from the blocking wait: without it mpv
    /// has no feedback on when frames actually appear, so its pacing drifts
    /// and playback judders during redraw-heavy transitions (a maximize).
    /// Called right after render; the GLArea's buffer swap follows this
    /// callback by microseconds, which is within tolerance for the estimate.
    fn report_swap(&self) {
        unsafe { libmpv2_sys::mpv_render_context_report_swap(self.0) };
    }
}

impl Drop for RenderCtx {
    fn drop(&mut self) {
        // Freed with the GL context current and BEFORE the mpv core (the
        // teardown order the connect_unrealize handler enforces).
        unsafe { libmpv2_sys::mpv_render_context_free(self.0) };
    }
}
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
    // #191: idle-cursor state for fullscreen: when the pointer last moved,
    // and whether the widget cursor is currently blanked.
    let cursor_moved: Rc<std::cell::Cell<std::time::Instant>> =
        Rc::new(std::cell::Cell::new(std::time::Instant::now()));
    let cursor_hidden: Rc<std::cell::Cell<bool>> = Rc::new(std::cell::Cell::new(false));
    let cm = cursor_moved.clone();
    let ch = cursor_hidden.clone();
    area.connect_motion_notify_event(move |area, ev| {
        // #191: any motion restores the cursor and re-arms the idle window.
        cm.set(std::time::Instant::now());
        if ch.get() {
            if let Some(win) = area.window() {
                win.set_cursor(None);
            }
            ch.set(false);
        }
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
            rc.render(fbo, w, h);
            rc.report_swap();
        }
        gtk::glib::Propagation::Proceed
    });

    // Per-frame: drain queued commands, repaint when mpv has a new frame.
    let s = state.clone();
    let cm = cursor_moved.clone();
    let ch = cursor_hidden.clone();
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
                    // #179: a command that cannot apply yet (track list not
                    // loaded) comes back as a deferred retry, requeued after
                    // the drain so it runs next tick rather than spinning.
                    let mut deferred = Vec::new();
                    while let Some(cmd) = q.pop_front() {
                        if let Some(retry) = apply(mpv, cmd) {
                            deferred.push(retry);
                        }
                    }
                    q.extend(deferred);
                }
            }
        }
        // #191: hide the idle cursor over fullscreen video. mpv's own
        // cursor-autohide cannot act here (the host owns the surface, mpv
        // has no window), so the widget blanks its cursor after the idle
        // window; motion or leaving fullscreen restores it.
        {
            let fs = FS_ACTIVE.load(Ordering::Acquire);
            if fs && !ch.get() && cm.get().elapsed() >= std::time::Duration::from_secs(2) {
                if let Some(win) = area.window() {
                    win.set_cursor(gtk::gdk::Cursor::from_name(&area.display(), "none").as_ref());
                    ch.set(true);
                }
            } else if !fs && ch.get() {
                if let Some(win) = area.window() {
                    win.set_cursor(None);
                }
                ch.set(false);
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

fn init_mpv() -> Result<(libmpv2::Mpv, RenderCtx), Box<dyn std::error::Error>> {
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
    // Materialize the vendored OSC (see write_vendored_osc); loaded below in
    // place of mpv's built-in so it can be adapted per content type (#139).
    let osc_script = crate::player::write_vendored_osc();
    let mpv = libmpv2::Mpv::with_initializer(|init| {
        // The render API requires the libmpv video output.
        init.set_property("vo", "libmpv")?;
        // On-screen controller: load the vendored osc.lua in place of the
        // built-in so it can be adapted per content type (#139); it renders
        // into the frame and appears on the pointer activity attach()
        // forwards. The option is `scripts` (the suffixed CLI form
        // `scripts-append` is not a pre-init property name; setting it fails
        // with PROPERTY_NOT_FOUND, and an initializer error tears down the
        // whole core, which shipped as no video at all). Any script-load
        // failure falls back to the built-in OSC instead of propagating.
        let vendored = osc_script.as_ref().and_then(|p| {
            init.set_property("scripts", p.to_string_lossy().to_string())
                .map_err(|e| {
                    tracing::warn!("embed: vendored OSC load failed ({e}); using built-in")
                })
                .ok()
        });
        init.set_property("osc", vendored.is_none())?;
        // Hold the last frame at EOF (instead of unloading) so eof-reached is
        // observable and the video does not blank before the next item opens.
        init.set_property("keep-open", true)?;
        // No pause at EOF: the next item could inherit it and open frozen (#340).
        let _ = init.set_property("keep-open-pause", false);
        // Hardware decode where safe (parity with the subprocess player);
        // libmpv also defaults to software decoding otherwise.
        init.set_property("hwdec", "auto-safe")?;
        // #186: tag every HTTP request with this run's viewing identity so
        // the server counts this client by its lease, not its transfers.
        init.set_property(
            "http-header-fields",
            format!("X-Whatson-Viewing: {}", crate::player::viewing_uid()),
        )?;
        // Click-to-pause via the canonical config mechanism.
        init.set_property("input-conf", "memory://MBTN_LEFT cycle pause\n")?;
        init.set_property("input-default-bindings", true)?;
        Ok(())
    })?;
    // Own the render context (raw libmpv) so the per-frame render can disable
    // target-time blocking; see RenderCtx. The update callback drives redraws.
    let rc = unsafe { RenderCtx::new(mpv.ctx.as_ptr())? };
    // Click-to-pause is bound via input-conf at init (the canonical
    // mechanism; runtime keybind/define-section did not take effect here).
    Ok((mpv, rc))
}

/// Apply one command; Some(retry) defers a not-yet-applicable command to
/// the next tick (#179: track selection before mpv has loaded the file).
fn apply(mpv: &mut libmpv2::Mpv, cmd: Cmd) -> Option<Cmd> {
    match cmd {
        Cmd::Play {
            url,
            offset_secs,
            live,
        } => {
            // `start` applies to the next load, avoiding loadfile's
            // version-sensitive positional-options argument.
            let _ = mpv.set_property("start", format!("{:.3}", offset_secs));
            match mpv.command("loadfile", &[&url, "replace"]) {
                Ok(()) => tracing::info!("embed: playing {url} @ {offset_secs:.1}s (live={live})"),
                Err(e) => tracing::warn!("embed: loadfile failed: {e}"),
            }
            // After the load: cleared before it, a pause at the old item's
            // EOF can come back, and the new item opens frozen (#340).
            let _ = mpv.set_property("pause", false);
            // Tell the vendored OSC whether this is broadcast (channel)
            // content: it then subtracts the transport controls that would
            // desync wall-clock playback (#139). VOD (queue) keeps them all.
            let _ = mpv.command(
                "script-message",
                &["whatson-osc-live", if live { "yes" } else { "no" }],
            );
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
        Cmd::Audio { ff, tries } => match ff {
            Some(i) => {
                if let Some(id) = mpv_track_id(mpv, "audio", i) {
                    let _ = mpv.set_property("aid", id);
                } else if tries > 0 && track_list_empty(mpv) {
                    return Some(Cmd::Audio {
                        ff,
                        tries: tries - 1,
                    });
                }
            }
            None => {
                let _ = mpv.set_property("aid", "auto");
            }
        },
        Cmd::Key { name } => {
            let _ = mpv.command("keypress", &[&name]);
        }
        Cmd::Subs { sel, tries } => match sel {
            None => {
                let _ = mpv.set_property("sid", "auto");
            }
            Some(None) => {
                let _ = mpv.set_property("sid", "no");
            }
            Some(Some(i)) => {
                if let Some(id) = mpv_track_id(mpv, "sub", i) {
                    let _ = mpv.set_property("sid", id);
                } else if tries > 0 && track_list_empty(mpv) {
                    return Some(Cmd::Subs {
                        sel,
                        tries: tries - 1,
                    });
                }
            }
        },
    }
    None
}

/// #179: whether mpv's track list is still empty (file not loaded yet).
fn track_list_empty(mpv: &libmpv2::Mpv) -> bool {
    mpv.get_property::<String>("track-list")
        .ok()
        .and_then(|j| serde_json::from_str::<serde_json::Value>(&j).ok())
        .and_then(|v| v.as_array().map(|a| a.is_empty()))
        .unwrap_or(true)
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
