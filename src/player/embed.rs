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
    Play { url: String, offset_secs: f64 },
    Stop,
}

static COMMANDS: Mutex<VecDeque<Cmd>> = Mutex::new(VecDeque::new());
static NEEDS_REDRAW: AtomicBool = AtomicBool::new(false);
static ATTACHED: AtomicBool = AtomicBool::new(false);

/// Queue a play; applied on the GTK thread.
pub fn play(url: String, offset_secs: f64) {
    COMMANDS
        .lock()
        .unwrap()
        .push_back(Cmd::Play { url, offset_secs });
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

/// Attach the video widget to the app window (idempotent). Interim placement:
/// a fixed-height strip at the top of the window's box; slot-rect tracking is
/// the follow-on step.
#[cfg(feature = "desktop")]
pub fn attach(window: &dioxus::desktop::tao::window::Window) {
    use dioxus::desktop::tao::platform::unix::WindowExtUnix;
    if ATTACHED.swap(true, Ordering::SeqCst) {
        return;
    }
    let Some(vbox) = window.default_vbox() else {
        tracing::warn!("embed: window has no gtk box; cannot attach");
        return;
    };

    let area = gtk::GLArea::new();
    area.set_size_request(-1, 360);

    let state: MpvState = Rc::new(RefCell::new(None));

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
    area.add_tick_callback(move |area, _clock| {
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
        gtk::glib::ControlFlow::Continue
    });

    // Pack + show LAST: the parent is already realized, so the GLArea realizes
    // the moment it is shown — handlers must be connected before that.
    vbox.pack_start(&area, false, false, 0);
    vbox.reorder_child(&area, 0);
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
    Ok((mpv, rc))
}

fn apply(mpv: &mut libmpv2::Mpv, cmd: Cmd) {
    match cmd {
        Cmd::Play { url, offset_secs } => {
            // `start` applies to the next load — avoids loadfile's
            // version-sensitive positional-options argument.
            let _ = mpv.set_property("start", format!("{:.3}", offset_secs));
            match mpv.command("loadfile", &[&url, "replace"]) {
                Ok(()) => tracing::info!("embed: playing {url} @ {offset_secs:.1}s"),
                Err(e) => tracing::warn!("embed: loadfile failed: {e}"),
            }
        }
        Cmd::Stop => {
            let _ = mpv.command("stop", &[]);
        }
    }
}
