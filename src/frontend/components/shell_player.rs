//! Persistent player shell — SLOT-BASED
//!
//! ONE always-mounted `<video>` element lives in the app shell (router
//! layout), so navigation never kills the stream. Pages that show video
//! render a placeholder `div#player-slot` wherever their layout wants the
//! frame (the guide's preview corner, the player page's main area…); a
//! positioner glues the persistent player onto that slot's rectangle and
//! follows it through resizes and layout changes. The page's frame position
//! is authoritative — there is no floating window. On pages without a slot
//! the player hides and pauses (and resumes when a slot reappears).
//!
//! Channel switching happens by JS `_reload` on the SAME element (stable id),
//! preserving MSE state machinery, the audio-unlock gesture state, and the
//! browser's user-activation — the traditional remount lost all three.

use crate::frontend::api;
use crate::frontend::platform;
use crate::frontend::{Route, ShellPlayerState};
use dioxus::prelude::*;

/// Stable DOM id for the one true video element
pub const SHELL_VIDEO_ID: &str = "shell-video";

/// #165: resume target saved when native playback is suspended on a slotless
/// page — (channel, media id, playhead seconds).
#[cfg(all(feature = "desktop", native_surface))]
static NP_RESUME: std::sync::Mutex<Option<(String, String, f64)>> = std::sync::Mutex::new(None);

/// The persistent player. Rendered once by the AppShell layout.
#[component]
pub fn ShellPlayer() -> Element {
    let mut shell = use_context::<Signal<ShellPlayerState>>();
    let mut retry_count = use_signal(|| 0u32);
    let mut has_error = use_signal(|| false);
    let mut error_streak = use_signal(|| 0u32);
    let mut now_playing = use_signal(String::new);
    // Per-stream track overrides (absolute stream indices). They apply to the
    // CURRENT file only: block transitions rebuild the URL without them, and
    // a media-title change clears them (each file has its own track layout).
    let mut audio_override = use_signal(|| Option::<usize>::None);
    let mut sub_override = use_signal(|| Option::<String>::None);

    let channel = shell.read().channel.clone();

    // #119: a browser tab whose bundle is from another build than the server
    // plays nothing until the page is refreshed. Web only: the native
    // clients update through their own button.
    let update = use_context::<Signal<crate::frontend::UpdateAvailable>>();
    let stale = cfg!(target_arch = "wasm32") && update().0;
    use_effect(move || {
        let stale = cfg!(target_arch = "wasm32") && update().0;
        if stale {
            has_error.set(false);
        }
        document::eval(&format!(
            "var v=document.getElementById('{id}'); if(v&&v._setStale){{v._setStale({stale});}}",
            id = SHELL_VIDEO_ID,
        ));
    });

    // Channels for the full-mode selector
    let channels_resource = use_resource(api::get_channels);
    // #68: kid mode — read the context ONCE at top level (hook discipline:
    // use_context inside a per-item filter closure runs N times per render
    // and corrupts hook state; this exact miss shipped once).
    let kid = use_context::<Signal<crate::frontend::KidMode>>();
    // #132: native player handle (desktop with native-player); absent on web.
    #[cfg(feature = "native-player")]
    let native_player = use_context::<Option<crate::player::controller::PlayerController>>();
    // #132: media id currently playing natively, to detect block boundaries.
    #[cfg(feature = "native-player")]
    let mut np_media_id = use_signal(String::new);

    // #73: while tuned to the queue, poll the head's uid/duration and
    // mirror them onto the video element — the mount script's VOD MSE
    // session declares the duration (native seek bar spans the file) and
    // reports the uid on ended.
    let mut vod_tick = use_signal(|| 0u32);
    use_future(move || async move {
        loop {
            crate::frontend::platform::sleep_secs(3).await;
            vod_tick.set(vod_tick() + 1);
        }
    });
    let queue_head = use_resource(move || {
        let tuned = shell.read().channel.clone();
        let _tick = vod_tick();
        async move {
            if tuned.as_deref() == Some("queue") {
                api::get_queue().await.ok()
            } else {
                None
            }
        }
    });
    use_effect(move || {
        let head = queue_head.read();
        let queue = head.as_ref().and_then(|o| o.as_ref());
        let (uid_js, dur_js) = match queue.and_then(|q| q.current.as_ref()) {
            Some(c) => (c.uid.to_string(), c.duration_seconds.to_string()),
            None => ("null".to_string(), "0".to_string()),
        };
        let playing_js = queue.is_some_and(|q| q.playing && q.current.is_some());
        // #120: on a session that another client drives, this player follows
        // the position that the server gives. As the driver with company, it
        // tells the server where it is.
        if let Some(q) = queue {
            let position = q.current.as_ref().map(|c| c.offset_seconds.max(0));
            if !api::drives(q) {
                follow_driver(q.playing, position);
            } else if q.members.len() > 1 && q.playing {
                if let Some(position) = position {
                    report_as_driver(position);
                }
            }
        }
        document::eval(&format!(
            "var v=document.getElementById('{}'); if(v){{if(v._queueUid!=={} && v._queueUid!==null){{v._vodForce=false;v._stallCount=0;}} v._queueUid={}; if(v._vodEnsureDuration){{v._vodEnsureDuration({});}}else{{v._queueDuration={};}} v._queuePlaying={}; if(v._leaseTick){{v._leaseTick();}}}}",
            SHELL_VIDEO_ID, uid_js, uid_js, dur_js, dur_js, playing_js
        ));
    });

    // Poll the now-playing title for the header strip (Signal is Copy — the
    // same shell handle is captured into the future).
    use_future(move || async move {
        loop {
            let ch = shell.read().channel.clone();
            if let Some(ch) = ch {
                let title = if ch == "queue" {
                    api::get_queue()
                        .await
                        .ok()
                        .and_then(|q| q.current.map(|c| c.title))
                } else {
                    api::get_current_playback(ch.clone())
                        .await
                        .ok()
                        .and_then(|p| p.current_media.map(|m| m.title))
                };
                now_playing.set(title.unwrap_or_default());
            }
            platform::sleep_secs(5).await;
        }
    });

    // Track lists for the dropdowns — refetched when the channel or the
    // playing media changes; overrides reset alongside (fresh file, fresh
    // track layout, defaults apply again).
    let tracks_resource = use_resource(move || {
        let ch = shell.read().channel.clone();
        let _media = now_playing.read().clone();
        async move {
            match ch {
                Some(ch) => api::get_tracks(ch).await.ok().unwrap_or_default(),
                None => Default::default(),
            }
        }
    });
    use_effect(move || {
        let _media = now_playing.read().clone();
        audio_override.set(None);
        sub_override.set(None);
    });

    // Drive playback when the channel changes.
    // Native (mpv): tune by pointing mpv at the Direct Play URL and do NOT load
    // the webview <video> — decoding video in WebKitGTK is what wedges the main
    // thread (#137). Web: reload the persistent <video> element as before.
    // #132: embedded player — attach the in-window video widget once.
    #[cfg(all(feature = "desktop", native_surface))]
    {
        let desktop = dioxus::desktop::window();
        use_effect(move || {
            crate::player::native::attach(&desktop);
        });
        // #178: apply mpv's fullscreen property through the toolkit (Linux).
        // The embed only latches the property now; a single bookkeeper for
        // the window (the same handle the maximize button uses) keeps
        // Wayland's configure dance consistent. Applying gtk fullscreen
        // directly from the render tick put a second bookkeeper on the
        // surface, and window state misbehaved after fullscreen cycles
        // (wrong restore geometry, degrading maximize).
        #[cfg(all(target_os = "linux", feature = "native-embed"))]
        use_future(move || async move {
            let mut last_fs = false;
            loop {
                platform::sleep_millis(250).await;
                let fs = crate::player::native::fs_active();
                if fs != last_fs {
                    last_fs = fs;
                    dioxus::desktop::window().set_fullscreen(fs);
                }
            }
        });
        // Slot reporting is PUSH-based: one persistent script observes
        // #player-slot (ResizeObserver + resize/scroll/mutation + a 500ms
        // backstop) and sends on CHANGE — polling round-trips lagged whole
        // seconds during interactive resize.
        use_future(move || async move {
            loop {
                let mut ev = document::eval(
                    r#"(function(){
    var last='';
    function report(){
        var s=document.getElementById('player-slot');
        var v=null;
        if(s){
            var r=s.getBoundingClientRect();
            // #181: the native video surface is a layer over the webview, so
            // clip the slot to the scroll viewport (main) or it draws over the
            // fixed header when the slot scrolls under it. Report the
            // intersection; null (hide) when nothing is visible.
            var t=r.top, b=r.bottom, l=r.left, rt=r.right;
            var m=document.querySelector('main');
            if(m){var mr=m.getBoundingClientRect();
                t=Math.max(t,mr.top); b=Math.min(b,mr.bottom);
                l=Math.max(l,mr.left); rt=Math.min(rt,mr.right);}
            var w=rt-l, h=b-t;
            if(w>0.5 && h>0.5){v=[l,t,w,h];}
        }
        var k=JSON.stringify(v);
        if(k!==last){last=k;dioxus.send(v);}
    }
    var sched=false;
    function onchange(){ if(sched)return; sched=true;
        requestAnimationFrame(function(){sched=false;report();}); }
    new ResizeObserver(onchange).observe(document.documentElement);
    window.addEventListener('resize', onchange);
    window.addEventListener('scroll', onchange, {passive:true, capture:true});
    if(window.MutationObserver){
        new MutationObserver(onchange).observe(document.body,{childList:true,subtree:true});
    }
    setInterval(report, 500);
    report();
})()"#,
                );
                while let Ok(v) = ev.recv::<serde_json::Value>().await {
                    let rect = v.as_array().and_then(|a| {
                        if a.len() == 4 {
                            Some((
                                a[0].as_f64()? as i32,
                                a[1].as_f64()? as i32,
                                a[2].as_f64()? as i32,
                                a[3].as_f64()? as i32,
                            ))
                        } else {
                            None
                        }
                    });
                    crate::player::native::set_slot(rect);
                }
                // eval channel died (e.g. page reload) — reinstall
                platform::sleep_millis(500).await;
            }
        });
        // #148: input forwarding for the Windows embed. The video child is
        // input-transparent (mpv under --wid saw buttons but never motion, so
        // the OSC never woke, and a fullscreen video swallowed every click).
        // The webview receives ALL input; pointer/button/wheel/keys over the
        // video rectangle forward to mpv over IPC — the same model that
        // drives the Linux embed's OSC. Inside the rectangle the DOM event is
        // stopped so hidden UI can never be clicked through the video
        // (fullscreen covers nav links).
        #[cfg(all(windows, feature = "native-player"))]
        {
            let np_input = native_player.clone();
            use_future(move || {
                let np = np_input.clone();
                async move {
                    loop {
                        let mut ev = document::eval(
                            r#"(function(){
    function inVideo(x, y){
        if(window.__whatsonFs) return true;
        var s=document.getElementById('player-slot');
        if(!s) return false;
        var r=s.getBoundingClientRect();
        return x>=r.x && y>=r.y && x<r.x+r.width && y<r.y+r.height;
    }
    var sched=false, lx=0, ly=0;
    document.addEventListener('mousemove', function(e){
        lx=e.clientX; ly=e.clientY;
        if(sched) return; sched=true;
        requestAnimationFrame(function(){ sched=false; if(inVideo(lx,ly)) dioxus.send(["m", lx, ly]); });
    }, true);
    document.addEventListener('mousedown', function(e){
        if(e.button!==0 || !inVideo(e.clientX, e.clientY)) return;
        e.preventDefault(); e.stopPropagation();
        dioxus.send(["b", 1, e.clientX, e.clientY]);
    }, true);
    document.addEventListener('mouseup', function(e){
        if(e.button!==0 || !inVideo(e.clientX, e.clientY)) return;
        e.preventDefault(); e.stopPropagation();
        dioxus.send(["b", 0, e.clientX, e.clientY]);
    }, true);
    document.addEventListener('wheel', function(e){
        if(!inVideo(e.clientX, e.clientY)) return;
        dioxus.send(["w", e.deltaY<0?1:0, e.clientX, e.clientY]);
    }, {capture:true, passive:true});
    document.addEventListener('dblclick', function(e){
        if(!inVideo(e.clientX, e.clientY)) return;
        e.preventDefault(); e.stopPropagation();
        dioxus.send(["f"]);
    }, true);
    // #191: hide the idle cursor in fullscreen (the cursor over the video
    // belongs to this window, not mpv); motion restores it.
    var curT=null;
    function curWake(){
        if(curT){ clearTimeout(curT); curT=null; }
        if(document.documentElement.style.cursor) document.documentElement.style.cursor='';
        if(window.__whatsonFs){
            curT=setTimeout(function(){ document.documentElement.style.cursor='none'; }, 2000);
        }
    }
    window.__whatsonCurWake = curWake;
    document.addEventListener('mousemove', curWake, true);
    document.addEventListener('keydown', function(e){
        var t=e.target&&e.target.tagName;
        if(t==='INPUT'||t==='TEXTAREA'||t==='SELECT') return;
        if(e.key==='f'){ dioxus.send(["f"]); return; }
        var m={' ':'SPACE','Escape':'ESC','ArrowLeft':'LEFT','ArrowRight':'RIGHT','ArrowUp':'UP','ArrowDown':'DOWN','Enter':'ENTER'}[e.key];
        if(m) dioxus.send(["k", m]);
    }, true);
})()"#,
                        );
                        while let Ok(v) = ev.recv::<serde_json::Value>().await {
                            let Some(p) = np.clone() else { continue };
                            let Some(a) = v.as_array() else { continue };
                            match a.first().and_then(|k| k.as_str()) {
                                Some("m") => {
                                    if let (Some(x), Some(y)) = (
                                        a.get(1).and_then(|v| v.as_f64()),
                                        a.get(2).and_then(|v| v.as_f64()),
                                    ) {
                                        p.pointer(x, y);
                                    }
                                }
                                Some("b") => {
                                    if let (Some(d), Some(x), Some(y)) = (
                                        a.get(1).and_then(|v| v.as_i64()),
                                        a.get(2).and_then(|v| v.as_f64()),
                                        a.get(3).and_then(|v| v.as_f64()),
                                    ) {
                                        p.pointer(x, y);
                                        p.button(d == 1);
                                    }
                                }
                                Some("w") => {
                                    if let (Some(d), Some(x), Some(y)) = (
                                        a.get(1).and_then(|v| v.as_i64()),
                                        a.get(2).and_then(|v| v.as_f64()),
                                        a.get(3).and_then(|v| v.as_f64()),
                                    ) {
                                        p.pointer(x, y);
                                        p.scroll(d == 1);
                                    }
                                }
                                Some("k") => {
                                    if let Some(name) = a.get(1).and_then(|v| v.as_str()) {
                                        // ESC leaves app fullscreen; other keys
                                        // forward to mpv.
                                        if name == "ESC" && crate::player::native::fs_active() {
                                            apply_app_fullscreen(&p, false);
                                        } else {
                                            p.key(name);
                                        }
                                    }
                                }
                                Some("f") => {
                                    // Fullscreen toggles only from the video
                                    // frame itself: the double-click path is
                                    // rect-gated in the script, and f counts
                                    // only while the pointer is over the video
                                    // (or fullscreen is active, where the
                                    // whole window is the frame).
                                    if crate::player::win::pointer_inside()
                                        || crate::player::native::fs_active()
                                    {
                                        apply_app_fullscreen(
                                            &p,
                                            !crate::player::native::fs_active(),
                                        );
                                    }
                                }
                                _ => {}
                            }
                        }
                        platform::sleep_millis(500).await;
                    }
                }
            });

            // #189: the OSC fullscreen button acts inside mpv — it cycles
            // mpv's fullscreen property and nothing else (the child window
            // cannot fullscreen the host). Consume genuine property flips
            // and apply them app-side, the consumption the Linux watcher
            // already does; respawn resets never surface as flips.
            let np_fs = native_player.clone();
            use_future(move || {
                let np = np_fs.clone();
                async move {
                    loop {
                        platform::sleep_millis(150).await;
                        if let Some(want) = crate::player::mpv::take_fs_edge() {
                            if want != crate::player::native::fs_active() {
                                if let Some(p) = np.clone() {
                                    apply_app_fullscreen(&p, want);
                                }
                            }
                        }
                    }
                }
            });
        }
    }
    // #132: end-of-file drives the queue's only forward motion (and a channel
    // re-resolve when a file runs short of its block).
    #[cfg(all(feature = "desktop", native_surface))]
    {
        let np_eof = native_player.clone();
        use_future(move || {
            let np = np_eof.clone();
            async move {
                loop {
                    platform::sleep_millis(500).await;
                    // #165: suspended for a slotless page — a lingering EOF
                    // edge from just before the stop must not retune.
                    if crate::player::native::suspended() {
                        continue;
                    }
                    if crate::player::native::take_eof() {
                        let ch = shell.read().channel.clone();
                        if let (Some(ch), Some(p)) = (ch, np.clone()) {
                            let base = api::api_base_url();
                            if ch == "queue" {
                                if let Ok(q) = api::get_queue().await {
                                    if let Some(c) = q.current {
                                        let _ = api::advance_queue(c.uid).await;
                                    }
                                }
                            }
                            tune_native(&p, &base, &ch, np_media_id, true).await;
                        }
                    }
                }
            }
        });
        // #165: a slotless page (Home, Config) should hold no stream at all.
        // Hiding the surface is not pausing — mpv kept decoding and playing
        // audio, and the Direct Play connection stayed open. After a short
        // grace (route transitions pass through a no-slot instant), save the
        // playhead and stop: the connection closes, so the viewer count
        // drops. When a slot returns, channels rejoin at the wall clock and
        // the queue resumes at the saved position (fresh tune at the server
        // anchor if the head moved while away).
        let np_slot_watch = native_player.clone();
        use_future(move || {
            let np = np_slot_watch.clone();
            async move {
                let mut gone: u32 = 0;
                loop {
                    platform::sleep_millis(500).await;
                    let surface =
                        crate::player::native::slot_present() || crate::player::native::fs_active();
                    let ch = shell.read().channel.clone();
                    let Some(ch) = ch else {
                        gone = 0;
                        crate::player::native::set_suspended(false);
                        NP_RESUME.lock().unwrap().take();
                        continue;
                    };
                    if surface {
                        gone = 0;
                        if crate::player::native::suspended() {
                            crate::player::native::set_suspended(false);
                            let resume = NP_RESUME.lock().unwrap().take();
                            if let Some(p) = np.clone() {
                                let base = api::api_base_url();
                                if let Some((sch, sid, pos)) = resume {
                                    if sch == ch && ch == "queue" {
                                        // Head unchanged → resume the client-
                                        // owned playhead exactly.
                                        let same = api::get_queue()
                                            .await
                                            .ok()
                                            .and_then(|q| q.current)
                                            .map(|c| c.uid.to_string() == sid)
                                            .unwrap_or(false);
                                        if same {
                                            np_media_id.set(sid);
                                            p.play(
                                                api::with_queue_session(format!(
                                                    "{base}/api/raw/queue"
                                                )),
                                                pos,
                                                false,
                                            );
                                            apply_default_tracks(&p, "queue").await;
                                            continue;
                                        }
                                    }
                                }
                                tune_native(&p, &base, &ch, np_media_id, true).await;
                            }
                        }
                        continue;
                    }
                    if crate::player::native::suspended() || np_media_id.read().is_empty() {
                        continue;
                    }
                    gone += 1;
                    if gone >= 3 {
                        gone = 0;
                        *NP_RESUME.lock().unwrap() = Some((
                            ch.clone(),
                            np_media_id.read().clone(),
                            crate::player::native::position_secs(),
                        ));
                        crate::player::native::set_suspended(true);
                        if let Some(p) = np.clone() {
                            p.stop();
                        }
                    }
                }
            }
        });

        // #186: viewing-lease heartbeat. Renew this run's lease every 5s
        // while a video surface is actually on screen (a slot present, or
        // fullscreen) and not suspended, so the status display and deploy
        // guard see the viewer between Direct Play transfers. Gating on the
        // surface, NOT a tuned channel (#195: the channel lingers for resume
        // across a slotless page, so it held the lease alive on Home/Config),
        // ends the lease the moment the slot goes away, independent of the
        // suspend watcher's timing; the active-to-idle edge sends an explicit
        // end so a parked client reads idle within a beat, not a TTL later.
        use_future(move || async move {
            let uid = crate::player::viewing_uid();
            let mut was_active = false;
            loop {
                let active = (crate::player::native::slot_present()
                    || crate::player::native::fs_active())
                    && !crate::player::native::suspended();
                if active {
                    let _ = api::viewing_ping(uid).await;
                } else if was_active {
                    let _ = api::viewing_end(uid).await;
                }
                was_active = active;
                platform::sleep_secs(5).await;
            }
        });
    }
    #[cfg(feature = "native-player")]
    {
        // Tune on channel change: point mpv at the channel's Direct Play URL at
        // the live (clamped) offset. None → stop.
        let np_tune = native_player.clone();
        use_effect(move || {
            let ch = shell.read().channel.clone();
            match ch {
                Some(ch) => {
                    // #165: while suspended on a slotless page the watcher
                    // owns resume — a tune here would restart audio with no
                    // surface. A channel changed while away is picked up by
                    // the watcher's fresh tune on slot return.
                    if native_suspended() {
                        return;
                    }
                    if let Some(p) = np_tune.clone() {
                        let base = api::api_base_url();
                        spawn(async move {
                            tune_native(&p, &base, &ch, np_media_id, false).await;
                        });
                    }
                }
                None => {
                    if let Some(p) = np_tune.clone() {
                        p.stop();
                    }
                    np_media_id.set(String::new());
                }
            }
        });
        // Block-boundary advance: while tuned to a channel, re-tune when the
        // current program changes (each block is a separate file — reopen the
        // new one). Queue has its own semantics and is skipped here.
        let np_boundary = native_player.clone();
        use_future(move || {
            let np_boundary = np_boundary.clone();
            async move {
                loop {
                    platform::sleep_secs(5).await;
                    // #165: no boundary re-tunes while suspended for a
                    // slotless page (a block rollover would restart audio).
                    if native_suspended() {
                        continue;
                    }
                    let ch = shell.read().channel.clone();
                    if let (Some(ch), Some(p)) = (ch, np_boundary.clone()) {
                        if ch == "queue" {
                            // Head watch: skip/remove/reorder/advance from any
                            // client reflects here — and an emptied queue stops.
                            if let Ok(q) = api::get_queue().await {
                                let id = q
                                    .current
                                    .as_ref()
                                    .map(|c| c.uid.to_string())
                                    .unwrap_or_default();
                                if id != *np_media_id.read() {
                                    let base = api::api_base_url();
                                    tune_native(&p, &base, &ch, np_media_id, false).await;
                                }
                            }
                        } else if let Ok(s) = api::get_current_playback(ch.clone()).await {
                            let id = s
                                .current_media
                                .as_ref()
                                .map(|m| m.id.clone())
                                .unwrap_or_default();
                            if !id.is_empty() && id != *np_media_id.read() {
                                let base = api::api_base_url();
                                tune_native(&p, &base, &ch, np_media_id, false).await;
                            }
                        }
                    }
                }
            }
        });
    }
    #[cfg(not(feature = "native-player"))]
    use_effect(move || {
        let ch = shell.read().channel.clone();
        match ch {
            Some(ch) => {
                let url = format!(
                    "{}/api/stream/{}{}",
                    api::api_base_url(),
                    ch,
                    bundle_query()
                );
                document::eval(&format!(
                    "var v=document.getElementById('{id}');\
                     if(v){{v._channelId='{ch}';\
                     if(v._reload){{v._reload('{url}');}}else{{v.src='{url}';}}}}",
                    id = SHELL_VIDEO_ID,
                    ch = ch,
                    url = url,
                ));
            }
            None => {
                document::eval(&format!(
                    "var v=document.getElementById('{id}');\
                     if(v){{v._channelId='';v.pause();v.removeAttribute('src');v.load();}}",
                    id = SHELL_VIDEO_ID,
                ));
            }
        }
    });

    #[cfg(feature = "native-player")]
    let np_audio = native_player.clone();
    #[cfg(feature = "native-player")]
    let np_subs = native_player.clone();
    let error_state = *has_error.read() && *error_streak.read() >= 2;
    let channel_label = channel.clone().unwrap_or_default();

    rsx! {
        div {
            id: "shell-player-box",
            class: "shell-player",

            // ── Control bar (always present; sized into the page's slot) ──
            div {
                class: "shell-bar",

                select {
                    class: "channel-select shell-channel-select",
                    value: "{channel_label}",
                    onchange: move |evt| {
                        let value = evt.value();
                        let mut st = shell.write();
                        st.channel = if value.is_empty() { None } else { Some(value) };
                    },
                    option { value: "", "Select Channel..." }
                    option { value: "queue", "▶ Playlist Queue" }
                    if let Some(Ok(channels)) = channels_resource.read().as_ref() {
                        // #68: kid-mode devices don't list mature channels
                        for ch in channels.iter().filter(|c| !(kid().0 && c.mature)) {
                            option { value: "{ch.id}", "{ch.name}" }
                        }
                    }
                }

                span {
                    class: "shell-now-playing",
                    title: "{now_playing}",
                    "{now_playing}"
                }

                // Track dropdowns — shown whenever the current media has a
                // choice to make (>1 audio, or any subtitles). Selecting
                // reloads the SAME element with ?audio=/?sub= overrides.
                // The embedded-native player has no dropdowns at all — the
                // OSC's audio/subtitle cycle buttons cover selection there,
                // and duplicates are unwanted.
                if let Some(tracks) = tracks_resource.read().as_ref() {
                    if !cfg!(native_surface)
                        && channel.is_some()
                        && tracks.audio.len() > 1
                    {
                        select {
                            class: "shell-track-select",
                            title: "Audio track",
                            value: audio_override.read().as_ref().map(|i| i.to_string()).unwrap_or_default(),
                            onchange: move |evt| {
                                let v = evt.value();
                                audio_override.set(v.parse::<usize>().ok());
                                #[cfg(feature = "native-player")]
                                if let Some(p) = np_audio.clone() {
                                    p.set_audio(audio_override().map(|i| i as i64));
                                    return;
                                }
                                reload_with_overrides(&audio_override, &sub_override);
                            },
                            option { value: "", "Audio: default" }
                            for t in tracks.audio.iter() {
                                option {
                                    value: "{t.index}",
                                    {format_track("♪", t)}
                                }
                            }
                        }
                    }
                    if !cfg!(native_surface)
                        && channel.is_some()
                        && !tracks.subtitles.is_empty()
                    {
                        select {
                            class: "shell-track-select",
                            title: "Subtitles",
                            value: sub_override.read().clone().unwrap_or_default(),
                            onchange: move |evt| {
                                let v = evt.value();
                                sub_override.set(if v.is_empty() { None } else { Some(v) });
                                #[cfg(feature = "native-player")]
                                if let Some(p) = np_subs.clone() {
                                    let sel = match sub_override.read().as_deref() {
                                        None => None,
                                        Some("none") => Some(None),
                                        Some(s) => Some(s.parse::<i64>().ok()),
                                    };
                                    // An unparsable index falls back to default.
                                    p.set_subs(match sel {
                                        Some(Some(i)) => Some(Some(i)),
                                        Some(None) => Some(None),
                                        None => None,
                                    });
                                    return;
                                }
                                reload_with_overrides(&audio_override, &sub_override);
                            },
                            option { value: "", "Subs: default" }
                            option { value: "none", "Subs: off" }
                            for t in tracks.subtitles.iter() {
                                option {
                                    value: "{t.index}",
                                    {format_track("💬", t)}
                                }
                            }
                        }
                    }
                }

                if channel.is_some() {
                    Link {
                        to: Route::Player { channel: channel_label.clone() },
                        class: "btn btn-small",
                        title: "Open in the large player frame",
                        "⤢"
                    }
                }
                if channel.is_some() {
                    button {
                        class: "btn btn-small btn-ghost",
                        title: "Stop",
                        onclick: move |_| shell.write().channel = None,
                        "✕"
                    }
                }
            }

            // ── The one true video element ────────────────────────────────
            div {
                class: "shell-video-wrap",
                if stale && channel.is_some() {
                    div {
                        class: "video-standby",
                        "A newer build is live on the server. Refresh this page to keep watching."
                    }
                } else if error_state {
                    div { class: "video-standby", "Please stand by" }
                }
                if channel.is_none() {
                    div {
                        class: "video-placeholder",
                        "Select a channel to start watching"
                    }
                }
                // #140: on the embedded-native build the video plane is the
                // native surface — the webview <video> (whose built-in
                // controls peeked through during resizes) is not rendered.
                if !cfg!(native_surface) {
                video {
                    id: "{SHELL_VIDEO_ID}",
                    class: if error_state || (stale && channel.is_some()) { "video-element video-hidden" } else { "video-element" },
                    controls: true,
                    autoplay: true,
                    playsinline: true,
                    preload: "auto",
                    onmounted: move |_| {
                        document::eval(&shell_mount_js());
                        if cfg!(target_arch = "wasm32") && update.peek().0 {
                            document::eval(&format!(
                                "var v=document.getElementById('{id}'); if(v&&v._setStale){{v._setStale(true);}}",
                                id = SHELL_VIDEO_ID,
                            ));
                        }
                    },
                    onerror: move |_| {
                        // No channel → an empty src error is expected; ignore.
                        // A stale bundle (#119) waits for a refresh, no retry.
                        if shell.read().channel.is_none()
                            || (cfg!(target_arch = "wasm32") && update.peek().0)
                        {
                            return;
                        }
                        has_error.set(true);
                        error_streak.set(error_streak() + 1);
                        // Retry indefinitely at 5 s — outages self-heal. A
                        // BUILDING queue is not an outage (#110): playing=false
                        // holds the standby card and re-checks at the same
                        // cadence WITHOUT opening sessions — the old
                        // unconditional reload stormed refused session opens
                        // (error UI every 5 s) until Start. Any real reload
                        // (Start kick, channel switch) invalidates waiters
                        // via the _qWait generation.
                        spawn(async move {
                            // #109: queue retries pace at 2 s — the gate below
                            // makes them cheap (a JSON poll unless playing),
                            // and mid-play decode recoveries shouldn't wait
                            // out an outage cadence. Channels keep 5 s.
                            let is_queue =
                                shell.read().channel.as_deref() == Some("queue");
                            platform::sleep_secs(if is_queue { 2 } else { 5 }).await;
                            if shell.read().channel.is_none() {
                                has_error.set(false);
                                return;
                            }
                            // Keep the standby card up through the retry —
                            // clearing it here made it flash every cycle.
                            retry_count.set(retry_count().wrapping_add(1));
                            document::eval(&format!(
                                "(function(){{var v=document.getElementById('{id}');if(!v||!v._reload||!v._channelId||v._slotReleased)return;if(v._channelId==='queue'&&Date.now()-(v._recoveredAt||0)<6000)return;var go=function(){{v._reload('{base}/api/stream/'+v._channelId+'?r='+Date.now()+(v._channelId==='queue'?('&start='+(v.currentTime||0)):''));}};if(v._channelId!=='queue'){{go();return;}}v._qWait=(v._qWait||0)+1;var my=v._qWait;(function check(){{if(v._qWait!==my||v._channelId!=='queue')return;fetch('{base}/api/queue').then(function(r){{return r.json();}}).then(function(j){{if(v._qWait!==my)return;if(j&&j.playing===false){{setTimeout(check,5000);return;}}go();}}).catch(function(){{if(v._qWait===my)go();}});}})();}})();",
                                id = SHELL_VIDEO_ID,
                                base = api::api_base_url(),
                            ));
                        });
                    },
                    onplaying: move |_| {
                        has_error.set(false);
                        error_streak.set(0);
                        retry_count.set(0);
                    },
                }
                }
            }
        }
    }
}

/// #148: apply app-owned fullscreen on Windows through the toolkit's
/// borderless fullscreen (it owns the frame/DPI/shell arcana that raw
/// monitor-rect sizing got wrong in the field: work-area clamping while
/// maximized, a frame-inset gap otherwise). Called at the gesture and from
/// the OSC property bridge (#189), so the host window and the video child
/// change together; mpv's fullscreen property is mirrored afterwards so the
/// OSC icon tracks the real window state whichever path drove the change.
#[cfg(all(windows, feature = "native-player"))]
fn apply_app_fullscreen(p: &crate::player::controller::PlayerController, fs: bool) {
    use std::sync::atomic::{AtomicBool, Ordering};
    // Entering fullscreen FROM a maximized window keeps the maximized style
    // through the transition, and the toolkit's non-client sizing then still
    // insets the bottom strip (field: an app-background bar the height of
    // the taskbar). Leave the maximized state first; restore it on exit.
    static WAS_MAXIMIZED: AtomicBool = AtomicBool::new(false);
    crate::player::win::set_fullscreen_ui(fs);
    let w = dioxus::desktop::window();
    if fs {
        let was = w.is_maximized();
        WAS_MAXIMIZED.store(was, Ordering::Release);
        if was {
            w.set_maximized(false);
        }
        w.set_fullscreen(true);
    } else {
        w.set_fullscreen(false);
        if WAS_MAXIMIZED.load(Ordering::Acquire) {
            w.set_maximized(true);
        }
    }
    // The input-forwarding script gates on this: in fullscreen every point
    // is inside the video, and DOM interaction underneath must be blocked.
    document::eval(&format!(
        "window.__whatsonFs={fs}; window.__whatsonCurWake && window.__whatsonCurWake();"
    ));
    p.set_fs_prop(fs);
}

/// #165: whether native playback is suspended for a slotless page. Always
/// false on the subprocess backend (no slot tracking there).
#[cfg(feature = "native-player")]
fn native_suspended() -> bool {
    #[cfg(native_surface)]
    {
        crate::player::native::suspended()
    }
    #[cfg(not(native_surface))]
    {
        false
    }
}

/// #132: tune the native player to a channel — resolve the current media
/// (clamping the offset just under the media end so mpv never seeks past EOF)
/// and play its Direct Play URL, recording the media id for boundary detection.
#[cfg(feature = "native-player")]
async fn tune_native(
    p: &crate::player::controller::PlayerController,
    base: &str,
    ch: &str,
    mut media_id: Signal<String>,
    force: bool,
) {
    // Dedupe: the tune effect can re-fire without a real change (e.g. the
    // startup double-render); same channel + same media = already playing.
    // `force` bypasses it (EOF re-tune of the same media, e.g. a file that
    // runs short of its block).
    static LAST_TUNE: std::sync::Mutex<Option<(String, String)>> = std::sync::Mutex::new(None);
    let (offset, id) = if ch == "queue" {
        // The queue anchors at the server's rough offset on open; afterwards
        // the client owns the playhead (native seek).
        match api::get_queue().await {
            Ok(q) => q
                .current
                .map(|c| (c.offset_seconds.max(0) as f64, c.uid.to_string()))
                .unwrap_or((0.0, String::new())),
            Err(_) => (0.0, String::new()),
        }
    } else {
        match api::get_current_playback(ch.to_string()).await {
            Ok(s) => {
                let off = if s.duration_seconds > 0.1 {
                    s.position_seconds.clamp(0.0, s.duration_seconds - 0.1)
                } else {
                    s.position_seconds.max(0.0)
                };
                (off, s.current_media.map(|m| m.id).unwrap_or_default())
            }
            Err(_) => (0.0, String::new()),
        }
    };
    if ch == "queue" && id.is_empty() {
        // Empty/building queue: nothing to play.
        p.stop();
        media_id.set(String::new());
        return;
    }
    if !force {
        let mut last = LAST_TUNE.lock().unwrap();
        if last.as_ref() == Some(&(ch.to_string(), id.clone())) && !id.is_empty() {
            return;
        }
        *last = Some((ch.to_string(), id.clone()));
    } else {
        *LAST_TUNE.lock().unwrap() = Some((ch.to_string(), id.clone()));
    }
    media_id.set(id);
    let raw = format!("{base}/api/raw/{ch}");
    let raw = if ch == "queue" {
        api::with_queue_session(raw)
    } else {
        raw
    };
    p.play(raw, offset, ch != "queue");
    apply_default_tracks(p, ch).await;
}

/// #179: apply the server's per-channel default track selection after a
/// native tune. The tracks API reports which audio/subtitle tracks the
/// server's own heuristics would pick (audio_language / subtitle_language,
/// including the Full-vs-Signs subtitle scoring); Direct Play serves raw
/// bytes, so without this mpv applies container defaults instead. No
/// selected subtitle means the server would burn none: explicitly off, or
/// mpv's own preferences may pick one.
#[cfg(feature = "native-player")]
async fn apply_default_tracks(p: &crate::player::controller::PlayerController, ch: &str) {
    let Ok(t) = api::get_tracks(ch.to_string()).await else {
        return;
    };
    if let Some(a) = t.audio.iter().find(|a| a.selected) {
        p.set_audio(Some(a.index as i64));
    }
    let sub = t
        .subtitles
        .iter()
        .find(|s| s.selected)
        .map(|s| s.index as i64);
    p.set_subs(Some(sub));
}

/// #120: keeps a follower's web player on the driver's position. More than
/// six seconds apart, it opens the stream again at that position, at most
/// once in ten seconds. A paused queue pauses it, and a resumed one starts
/// it at the position again.
fn follow_driver(playing: bool, position: Option<i64>) {
    let base = api::api_base_url();
    let want = position.unwrap_or(0);
    document::eval(&format!(
        "(function(){{var v=document.getElementById('{SHELL_VIDEO_ID}'); if(!v||!v._reload||v._channelId!=='queue')return; var now=Date.now(); \
         function go(){{v._followAt=now; v._followPaused=false; v._reload('{base}/api/stream/queue?r='+now+'&start={want}');}} \
         if(!{playing}){{ if(!v.paused){{v._followPaused=true; v.pause();}} return; }} \
         if(v._followPaused){{ go(); return; }} \
         if(now-(v._followAt||0)<10000)return; \
         if(Math.abs((v.currentTime||0)-{want})>6)go(); }})()"
    ));
}

/// #120: the driver's web player says where it is when that is more than
/// three seconds from what the server holds, so a seek or a pause in the
/// player reaches the followers.
fn report_as_driver(server_position: i64) {
    spawn(async move {
        let mut read = document::eval(&format!(
            "(function(){{var v=document.getElementById('{SHELL_VIDEO_ID}'); dioxus.send((v&&v._channelId==='queue'&&!v.paused&&v.readyState>=2)?v.currentTime:-1);}})()"
        ));
        if let Ok(at) = read.recv::<f64>().await {
            if at >= 0.0 && (at - server_position as f64).abs() > 3.0 {
                let _ = api::report_position(at).await;
            }
        }
    });
}

/// The channel-agnostic player runtime: direct-src with MSE fallback,
/// stream-end reload, autoplay with muted fallback + persistent gesture
/// unlock. Reads the CURRENT channel from `v._channelId` at reload time, so
/// the same closures survive channel switches.
/// #119: the query that tags a stream URL with this bundle's build identity,
/// empty off the web (only browser bundles go stale against their server).
#[cfg(not(feature = "native-player"))]
fn bundle_query() -> String {
    if cfg!(target_arch = "wasm32") {
        format!("?b={}", crate::BUILD_VERSION)
    } else {
        String::new()
    }
}

fn shell_mount_js() -> String {
    format!(
        r#"(function() {{
    var v = document.getElementById('{vid}');
    if (!v || v._shellInit) return;
    v._shellInit = true;
    var useMSE = false;
    v._viewUid = 'web-' + Date.now().toString(36) + '-' + Math.floor(Math.random() * 4294967296).toString(36);
    // #119: every stream request names this bundle's build, and a bundle
    // from another build than the server opens no session at all.
    var BUILD = '{build}';
    v._stale = false;
    // #120: the queue channel means this client's session, which the app
    // keeps in window.__whatsonSession. Empty is the queue everyone shares.
    function sessionQuery(first) {{
        var s = window.__whatsonSession;
        var c = window.__whatsonClient;
        return s ? (first ? '?' : '&') + 'session=' + encodeURIComponent(s) + (c ? '&client=' + encodeURIComponent(c) : '') : '';
    }}
    function withSession(url) {{
        if (url.indexOf('/api/stream/queue') === -1 || /[?&]session=/.test(url)) return url;
        return url + sessionQuery(url.indexOf('?') === -1);
    }}
    function withBuild(url) {{
        url = withSession(url);
        if (!BUILD || url.indexOf('/api/stream/') === -1 || /[?&]b=/.test(url)) return url;
        return url + (url.indexOf('?') === -1 ? '?' : '&') + 'b=' + encodeURIComponent(BUILD);
    }}

    // ── Audio intent ────────────────────────────────────────────────
    // Track what the USER wants (via the native controls' volumechange)
    // separately from what autoplay policy forces; our own programmatic
    // mute/unmute is flagged so it never masquerades as user intent.
    v._userWantsAudio = true;
    function setMuted(m) {{ v._progChange = true; v.muted = m; }}
    v.addEventListener('volumechange', function() {{
        if (v._progChange) {{ v._progChange = false; return; }}
        v._userWantsAudio = !v.muted;
        if (!v.muted) v._autoMuted = false;
    }});

    // Every (re)load retries UNMUTED first when the user wants audio — the
    // old fallback muted once and never attempted audio again, so a single
    // rejected autoplay silenced every subsequent program. If the browser
    // still refuses, play muted and let a gesture restore.
    function tryPlay() {{
        if (v._userWantsAudio === false) {{
            setMuted(true);
            v.play().catch(function(){{}});
            return;
        }}
        setMuted(false);
        v.play().catch(function() {{
            v._autoMuted = true;
            setMuted(true);
            v.play().catch(function(){{}});
        }});
    }}

    // Gesture-based audio restore — but the video's NATIVE CONTROLS own
    // their own clicks: intercepting them inverted the mute toggle (our
    // capture-phase unmute fired first, then the control toggled it back).
    var unmuteOnGesture = function(e) {{
        if (e && e.target && (e.target === v || v.contains(e.target))) return;
        if (v._autoMuted && v._userWantsAudio !== false) {{
            v._autoMuted = false;
            setMuted(false);
        }}
    }};
    document.addEventListener('pointerdown', unmuteOnGesture, true);
    document.addEventListener('keydown', unmuteOnGesture, true);

    v._reload = function(newUrl) {{
        if (v._stale) return;
        newUrl = withBuild(newUrl);
        v._stalled = 0;
        v._qWait = (v._qWait || 0) + 1; // a real reload invalidates building-wait loops (#110)
        // #73: queue playback ALWAYS goes through VOD MSE — the real
        // duration is declared to the element, so the NATIVE seek bar is
        // the seek bar (full length, native fade, works in fullscreen).
        if (v._channelId === 'queue' && newUrl.indexOf('/api/stream/queue') !== -1) {{
            var m = newUrl.match(/[?&]start=([0-9.]+)/);
            useMSE = true;
            startVodMSE(m ? parseFloat(m[1]) : 0);
            return;
        }}
        if (vod) {{ stopVod(); useMSE = false; }}
        if (useMSE) {{
            if (v._mseCleanup) {{ try {{ v._mseCleanup(); }} catch(e) {{}} }}
            startMSE(v, newUrl);
        }} else {{
            v.src = newUrl;
            v.load();
            tryPlay();
        }}
    }};

    // ── #73 VOD MSE session (queue only) ────────────────────────────
    // #105: narrate to console AND the server journal — field reports
    // then carry the client's story without a devtools session.
    function diag(m) {{
        try {{
            console.warn('[whatson] ' + m);
            fetch('{base_url}/api/queue/diag', {{
                method: 'POST',
                headers: {{'Content-Type': 'application/json'}},
                body: JSON.stringify({{msg: m}})
            }});
        }} catch(e) {{}}
    }}
    function vodState() {{
        var b = '';
        try {{
            for (var i = 0; i < v.buffered.length; i++) {{
                b += (i ? ',' : '') + v.buffered.start(i).toFixed(1) + '-' + v.buffered.end(i).toFixed(1);
            }}
        }} catch(e) {{ b = '?'; }}
        return 'ct=' + (v.currentTime || 0).toFixed(1) + ' rs=' + v.readyState + ' ns=' + v.networkState + ' paused=' + v.paused + ' buf=[' + b + '] dur=' + (v._queueDuration || 0) + ' force=' + !!v._vodForce;
    }}
    var vod = null;
    // Declare/refresh the live session's duration the moment it's known —
    // the first session raced the queue poll and opened with duration 0,
    // leaving the native bar spanning only the buffered length (field:
    // 'maxes out from playback, cannot skip ahead'). Growing the duration
    // is always legal; retry around append windows where setting throws.
    v._vodEnsureDuration = function(d) {{
        v._queueDuration = d || 0;
        if (!vod || !d) return;
        var tries = 0;
        (function apply() {{
            if (!vod || vod.dead) return;
            if (vod.ms.readyState !== 'open') {{ if (++tries < 20) setTimeout(apply, 250); return; }}
            try {{
                if (!isFinite(vod.ms.duration) || Math.abs(vod.ms.duration - d) > 1) {{
                    vod.ms.duration = d;
                }}
            }} catch(e) {{ if (++tries < 20) setTimeout(apply, 250); }}
        }})();
    }};
    function stopVod() {{
        if (!vod) return;
        vod.dead = true;
        try {{ vod.abort.abort(); }} catch(e) {{}}
        try {{ if (vod.ms.readyState === 'open') vod.ms.endOfStream(); }} catch(e) {{}}
        vod = null;
    }}
    function startVodMSE(startAt, forceTranscode, why) {{
        if (v._stale) return;
        stopVod();
        if (v._mseCleanup) {{ try {{ v._mseCleanup(); }} catch(e) {{}} v._mseCleanup = null; }}
        var mime = 'video/mp4; codecs="avc1.640028,mp4a.40.2"';
        if (!window.MediaSource || !MediaSource.isTypeSupported(mime)) {{
            v.src = withBuild('{base_url}/api/stream/queue?r=' + Date.now() + '&start=' + startAt + '&viewing=' + v._viewUid);
            v.load(); tryPlay();
            return;
        }}
        // #101: dedupe — a same-offset reopen within 2.5 s is the
        // start-kick vs tune-effect race, not a real request.
        if (vod && !vod.dead && vod.startAt === startAt && (Date.now() - vod.born) < 5000) return;
        // #111: attribute every open — seeks printed nothing and their
        // sessions mimicked churn in field windows. With the tag, an
        // un-narrated server session is a burst refill by elimination.
        diag('session open start=' + startAt.toFixed(1) + ' [' + (why || 'reload') + ']' + (forceTranscode || v._vodForce ? ' TRANSCODED' : ' copy'));
        var s = {{ abort: new AbortController(), ms: new MediaSource(), dead: false, settling: false, startAt: startAt, born: Date.now() }};
        vod = s;
        v.src = URL.createObjectURL(s.ms);
        // Self-sufficient head info: don't depend on the 3 s poll having
        // run — fetch uid/duration now and apply to this session.
        fetch('{base_url}/api/queue' + sessionQuery(true)).then(function(r) {{ return r.json(); }}).then(function(q) {{
            if (s.dead || !q) return;
            if (q.current) {{
                v._queueUid = q.current.uid;
                v._vodEnsureDuration(q.current.duration_seconds);
            }}
        }}).catch(function() {{}});
        s.ms.addEventListener('sourceopen', function() {{
            if (s.dead) return;
            var sb;
            try {{ sb = s.ms.addSourceBuffer(mime); }} catch(e) {{ v.dispatchEvent(new Event('error')); return; }}
            if (v._queueDuration) {{ try {{ s.ms.duration = v._queueDuration; }} catch(e) {{}} }}
            try {{ sb.timestampOffset = startAt; }} catch(e) {{}}
            var chunks = [], appending = false, srcDone = false, positioned = false;
            var burstSeq = 0, lastBid = 0;
            var qBytes = 0; // #105: gate reads by BYTES — copy-mode movies
                            // arrive at remux speed (GB in seconds) and 64
                            // huge chunks blew the SourceBuffer quota before
                            // playback ever started, where eviction is
                            // impossible (nothing is behind the playhead).
            s.positionedRef = function() {{ return positioned; }};
            function finishIfDrained() {{
                if (srcDone && !chunks.length && !sb.updating) {{
                    try {{ if (s.ms.readyState === 'open') s.ms.endOfStream(); }} catch(e) {{}}
                }}
            }}
            function pumpAppend() {{
                if (s.dead || appending || !chunks.length || sb.updating) return;
                appending = true;
                var c = chunks.shift();
                qBytes -= c.b.byteLength || 0;
                // A burst TRANSITION first RESETS THE SEGMENT PARSER: the
                // previous burst was cap-cut mid-fragment (deliberate
                // ctrl.abort()), leaving the parser mid-segment — the next
                // burst's bytes then parse as a garbage continuation that
                // mangles/discards a fragment (the ~5 s boundary hole behind
                // the #109/#114 trio; server output probes clean, pts 0),
                // and setting timestampOffset mid-segment throws into a
                // swallowed catch. sb.abort() is the MSE reset for exactly
                // this; buffered data stays. Both calls ride the append
                // queue, where sb.updating is false by construction.
                if (c.bid !== undefined && c.bid !== lastBid) {{
                    lastBid = c.bid;
                    try {{ sb.abort(); }} catch(e) {{}}
                    try {{ if (c.off !== undefined) sb.timestampOffset = c.off; }} catch(e) {{}}
                    diag('burst splice off=' + (c.off !== undefined ? c.off.toFixed(1) : '?'));
                }}
                try {{ sb.appendBuffer(c.b); }}
                catch(e) {{
                    appending = false;
                    if (e.name === 'QuotaExceededError') {{
                        chunks.unshift(c);
                        qBytes += c.b.byteLength || 0;
                        // #101: evict aggressively (anything meaningfully
                        // behind the playhead) and ALWAYS schedule a retry —
                        // the old path could wedge permanently when no
                        // eviction was possible (no updateend ever came).
                        try {{
                            if (v.buffered.length && v.currentTime - v.buffered.start(0) > 6) {{
                                sb.remove(v.buffered.start(0), Math.max(v.buffered.start(0) + 1, v.currentTime - 5));
                            }}
                        }} catch(e2) {{}}
                        setTimeout(pumpAppend, 500);
                    }} else {{ v.dispatchEvent(new Event('error')); }}
                }}
            }}
            sb.addEventListener('error', function() {{
                // Decode/mux rejections surface as EVENTS, not appendBuffer
                // exceptions — without this they were an invisible dead end.
                // Mark the ITEM: every subsequent session for it transcodes
                // (fresh encodes are the config MSE demonstrably plays).
                diag('SourceBuffer error (decode/mux rejected) -> forcing transcode');
                v._vodForce = true;
                v.dispatchEvent(new Event('error'));
            }});
            sb.addEventListener('updateend', function() {{
                appending = false;
                // #105: proactive eviction — trim well-played media BEFORE
                // quota bites (Firefox's video budget is small; reactive
                // quota-eviction churn contributed to falling behind).
                try {{
                    if (!sb.updating && v.buffered.length &&
                        v.currentTime - v.buffered.start(0) > 25) {{
                        sb.remove(v.buffered.start(0), v.currentTime - 10);
                    }}
                }} catch(e) {{}}
                if (!positioned) {{
                    try {{
                        var at = -1;
                        for (var i = 0; i < v.buffered.length; i++) {{
                            if (startAt >= v.buffered.start(i) - 0.5 && startAt < v.buffered.end(i)) {{
                                at = Math.max(v.buffered.start(i), startAt);
                                break;
                            }}
                        }}
                        // #232: a session's stream begins at its first
                        // video frame, and that frame comes one frame
                        // duration after startAt: a full second at 1 fps.
                        // Nothing earlier ever arrives, so a first range
                        // that begins after startAt is where to start.
                        if (at < 0 && v.buffered.length && v.buffered.start(0) > startAt) {{
                            at = v.buffered.start(0);
                        }}
                        if (at >= 0) {{
                            positioned = true;
                            s.settling = true;
                            v.currentTime = at;
                            setTimeout(function() {{ s.settling = false; }}, 500);
                            tryPlay();
                        }}
                    }} catch(e) {{}}
                }}
                finishIfDrained();
                pumpAppend();
            }});
            // #105 round 7: BURST refills — a paused read left the
            // connection idle and something killed it silently (every
            // field stall: buffer pinned at the playhead ~90s+pause after
            // a session start). The connection now never idles: read
            // full-speed to the runway cap, CLOSE the fetch deliberately,
            // and reopen at the buffered edge when runway runs low. The
            // playhead always sits ~90s behind a live refill boundary.
            var burstBusy = false;
            function openBurst(at) {{
                if (s.dead || burstBusy) return;
                burstBusy = true;
                var bid = ++burstSeq;
                var ctrl = new AbortController();
                s.abort = ctrl; // stopVod aborts the CURRENT burst
                var closedByCap = false;
                if (v._stale) return;
                fetch(withBuild('{base_url}/api/stream/queue?r=' + Date.now() + '&start=' + at + '&viewing=' + v._viewUid + ((forceTranscode || v._vodForce) ? '&transcode=force' : '')), {{ signal: ctrl.signal }})
                    .then(function(r) {{
                        if (s.dead) return;
                        // A refused stream (non-OK: building queue, no head)
                        // kills the session outright so the start watchdog
                        // never engages it — the error event owns recovery.
                        if (!r.ok || !r.body) {{ burstBusy = false; s.dead = true; v.dispatchEvent(new Event('error')); return; }}
                        // A burst appends from its own offset. The offset
                        // travels WITH the chunks (see pumpAppend): the old
                        // set-it-here retry loop raced in-flight appends and
                        // misplaced the refill's first fragment (permanent
                        // boundary hole → the #109/#114 field trio), and a
                        // wait-for-idle gate starved and killed refills.
                        var reader = r.body.getReader();
                        function pump() {{
                            if (s.dead) {{ try {{ ctrl.abort(); }} catch(e) {{}} return; }}
                            var edge = 0;
                            try {{ if (v.buffered.length) edge = v.buffered.end(v.buffered.length - 1); }} catch(e) {{}}
                            var ahead = edge - (v.currentTime || 0);
                            if (ahead > 90 || qBytes > 32 * 1024 * 1024) {{
                                // Runway full: END this burst instead of
                                // idling the socket; resume from the edge.
                                closedByCap = true;
                                s.resumeAt = edge > at ? edge : at;
                                try {{ ctrl.abort(); }} catch(e) {{}}
                                burstBusy = false;
                                return;
                            }}
                            reader.read().then(function(res) {{
                                if (s.dead) return;
                                if (res.done) {{
                                    burstBusy = false;
                                    if (!closedByCap) {{ srcDone = true; s.srcEnded = true; finishIfDrained(); }}
                                    return;
                                }}
                                chunks.push({{ b: res.value, off: at, bid: bid }});
                                qBytes += res.value.byteLength || 0;
                                pumpAppend();
                                pump();
                            }}).catch(function() {{ burstBusy = false; }});
                        }}
                        pump();
                    }})
                    .catch(function(e) {{
                        burstBusy = false;
                        if (e.name !== 'AbortError' && !s.dead) v.dispatchEvent(new Event('error'));
                    }});
            }}
            openBurst(startAt);
            // Refill monitor: reopen at the edge when runway drops
            var refill = setInterval(function() {{
                if (s.dead || srcDone) {{ clearInterval(refill); return; }}
                if (burstBusy) return;
                var edge = 0;
                try {{ if (v.buffered.length) edge = v.buffered.end(v.buffered.length - 1); }} catch(e) {{}}
                var ahead = edge - (v.currentTime || 0);
                if (ahead < 45 && s.resumeAt !== undefined) {{
                    var at = s.resumeAt;
                    s.resumeAt = undefined;
                    openBurst(at);
                }}
            }}, 2000);
        }});
    }}
    // #101: the VOD self-heal. A mid-stream wedge (append deadlock,
    // server-side transcode stall, network drop) fires NO error event —
    // the element just waits at the buffered edge forever, which field
    // testing saw as a permanent spinner mid-episode. While playing and
    // not cleanly finished, a playhead pinned at the buffered edge with
    // starved readyState for ~6 s reopens a fresh session at currentTime.
    var stallTicks = 0, noProgTicks = 0, lastCt = -1;
    setInterval(function() {{
        if (!vod || vod.dead || v._channelId !== 'queue' || v.seeking) {{ stallTicks = 0; noProgTicks = 0; return; }}
        // #105: a session that never reached playback is PAUSED — the old
        // paused-skip made a failed start an unrecoverable silent spinner
        // (field: 'queuing a movie just spins'). Give startup a generous
        // grace, then ONE fresh session; a second failure surfaces the
        // error machinery instead of looping ffmpeg sessions forever.
        // Positioned == started. A PAUSED element (user pause, autoplay
        // block) is healthy — the field caught the old check retrying a
        // rs=4 fully-buffered pause as 'never positioned'.
        var started = vod.positionedRef && vod.positionedRef();
        if (!started) {{
            if (v.paused) {{ return; }}
            if (Date.now() - vod.born > 25000) {{
                if (!vod.retried) {{
                    var t = Math.max(0, v.currentTime);
                    // Copy-mode muxes are the observed never-positioned
                    // class (a movie's original bitstream the SourceBuffer
                    // silently rejects); the retry forces a transcode —
                    // freshly encoded output is the config MSE demonstrably
                    // plays. Costs CPU for those files only.
                    diag('start never positioned ' + vodState() + ' -> retry transcoded');
                    startVodMSE(t, true, 'start-retry');
                    if (vod) vod.retried = true; // the retry session carries the mark
                }} else if (!vod.gaveUp) {{
                    vod.gaveUp = true;
                    diag('start failed twice -> surfacing error');
                    v.dispatchEvent(new Event('error'));
                }}
            }}
            return;
        }}
        if (v.paused) {{ stallTicks = 0; noProgTicks = 0; return; }}
        var edge = 0;
        try {{ if (v.buffered.length) edge = v.buffered.end(v.buffered.length - 1); }} catch(e) {{}}
        var starved = v.readyState < 3 && edge - v.currentTime < 0.75;
        var atDeclaredEnd = v._queueDuration && v.currentTime > v._queueDuration - 2;
        if (starved && !atDeclaredEnd) {{
            stallTicks += 1;
            if (stallTicks >= 3) {{
                stallTicks = 0;
                // #105: repeated silent stalls on one item escalate to
                // transcode — sb-error events aren't the only failure mode
                // (field: sessions stayed copy through every stall).
                v._stallCount = (v._stallCount || 0) + 1;
                if (v._stallCount >= 2 && !v._vodForce) {{
                    diag('repeated stalls -> forcing transcode');
                    v._vodForce = true;
                }}
                // Marker distinguishes watchdog recoveries from user seeks
                // in field reports (the server log cannot tell them apart).
                diag('stall self-heal ' + vodState());
                noProgTicks = 0;
                startVodMSE(Math.max(0, v.currentTime), false, 'stall');
                return;
            }}
        }} else {{
            stallTicks = 0;
        }}
        // #114: dead-decoder wedge — currentTime frozen MID-BUFFER with
        // readyState high fires no event and never looks starved (field:
        // total silent hang at a burst-boundary crossing, engine playing).
        // Playback that claims to run but makes no progress across ~8 s is
        // a wedge regardless of buffer state; a fresh attach resets the
        // decoder, sharing the stall path's transcode escalation.
        if (!atDeclaredEnd && Math.abs(v.currentTime - lastCt) < 0.05 && lastCt >= 0) {{
            noProgTicks += 1;
            if (noProgTicks >= 4) {{
                noProgTicks = 0;
                v._stallCount = (v._stallCount || 0) + 1;
                if (v._stallCount >= 2 && !v._vodForce) {{
                    diag('repeated stalls -> forcing transcode');
                    v._vodForce = true;
                }}
                diag('no-progress wedge ' + vodState());
                startVodMSE(Math.max(0, v.currentTime), false, 'wedge-recover');
                return;
            }}
        }} else {{
            noProgTicks = 0;
        }}
        lastCt = v.currentTime;
    }}, 2000);

    // Native-bar seeks: within buffered plays on; outside opens a fresh
    // session at the target (the server fast-seeks; timestampOffset keeps
    // currentTime global, so the native bar position is always true).
    v.addEventListener('seeking', function() {{
        if (v._channelId !== 'queue' || !vod || vod.settling) return;
        var t = v.currentTime;
        try {{
            for (var i = 0; i < v.buffered.length; i++) {{
                if (t >= v.buffered.start(i) - 0.5 && t <= v.buffered.end(i) + 0.5) return;
            }}
        }} catch(e) {{}}
        startVodMSE(Math.max(0, t), false, 'seek');
    }});

    // ── Slot positioner ─────────────────────────────────────────────
    // Pages render div#player-slot where their layout wants the video frame;
    // the persistent box tracks that rectangle (absolute, document coords).
    var box = document.getElementById('shell-player-box');
    function positionToSlot() {{
        if (!box) {{ box = document.getElementById('shell-player-box'); if (!box) return; }}
        var slot = document.getElementById('player-slot');
        if (!slot) {{
            if (box.style.display !== 'none') {{
                box.style.display = 'none';
                if (v._channelId && !v.paused) {{ v._slotPaused = true; v.pause(); }}
                v._slotGoneAt = Date.now();
            }}
            // #165: a slotless page (Home, Config) should hold no stream at
            // all — hidden+paused still keeps the server session open (a
            // paused direct-src holds its transcode slot and the viewer
            // count). After a grace that lets route transitions pass, tear
            // the stream down; the slot's return reopens it below.
            if (v._channelId && !v._slotReleased && v._slotGoneAt &&
                Date.now() - v._slotGoneAt > 1500) {{
                v._slotReleased = true;
                v._resumeAt = v.currentTime || 0;
                try {{ stopVod(); }} catch(e) {{}}
                if (v._mseCleanup) {{ try {{ v._mseCleanup(); }} catch(e) {{}} v._mseCleanup = null; }}
                useMSE = false;
                v.pause();
                v.removeAttribute('src');
                v.load();
            }}
            return;
        }}
        v._slotGoneAt = 0;
        var r = slot.getBoundingClientRect();
        box.style.display = 'flex';
        box.style.top = (r.top + window.scrollY) + 'px';
        box.style.left = (r.left + window.scrollX) + 'px';
        box.style.width = r.width + 'px';
        box.style.height = r.height + 'px';
        if (v._slotReleased && v._channelId) {{
            // Channels rejoin at the wall clock; the queue resumes at the
            // released playhead.
            v._slotReleased = false;
            v._slotPaused = false;
            v._reload('{base_url}/api/stream/' + v._channelId + '?r=' + Date.now() +
                (v._channelId === 'queue' ? ('&start=' + (v._resumeAt || 0)) : ''));
        }} else if (v._slotPaused && v._channelId) {{
            v._slotPaused = false;
            v.play().catch(function(){{}});
        }}
    }}
    // Reposition EVENT-DRIVEN, not just on the old 200 ms poll: during
    // scroll, window resize, or layout reflow (the queue list refreshes
    // every 3 s and grows the page) the absolutely-positioned box otherwise
    // rides a stale rectangle for up to 200 ms and visibly slides over
    // neighboring panels. rAF-throttled so observer storms cost one
    // reposition per frame; the slow poll stays as a backstop for anything
    // no observer covers.
    var posPending = false;
    function schedulePosition() {{
        if (posPending) return;
        posPending = true;
        requestAnimationFrame(function() {{
            posPending = false;
            positionToSlot();
        }});
    }}
    setInterval(positionToSlot, 500);
    window.addEventListener('resize', schedulePosition);
    window.addEventListener('scroll', schedulePosition, {{ passive: true, capture: true }});
    if (window.ResizeObserver) {{
        var ro = new ResizeObserver(schedulePosition);
        ro.observe(document.documentElement);
        var observedSlot = null;
        setInterval(function() {{
            var s = document.getElementById('player-slot');
            if (s !== observedSlot) {{
                if (observedSlot) {{ try {{ ro.unobserve(observedSlot); }} catch (e) {{}} }}
                observedSlot = s;
                if (s) ro.observe(s);
                schedulePosition();
            }}
        }}, 250);
    }}
    if (window.MutationObserver) {{
        new MutationObserver(schedulePosition)
            .observe(document.body, {{ childList: true, subtree: true }});
    }}
    positionToSlot();

    // #73 VOD state: session offset + head identity, pushed from the app
    v._vodOffset = 0;
    v._queueUid = null;
    v._queueDuration = 0;
    v._queuePlaying = false;

    // #113: viewing lease for queue playback. Burst refills leave no stream
    // open between fetches, so a queue viewer holds a lease as the native
    // clients do (#186): renewed every 5 s while a started queue's head is
    // loaded in an on-screen player, paused or not, and ended at once when
    // that stops.
    var leaseHeld = false;
    function leaseSend(method) {{
        try {{
            fetch('{base_url}/api/viewing/' + v._viewUid, {{ method: method, keepalive: true }}).catch(function() {{}});
        }} catch(e) {{}}
    }}
    function leaseTick() {{
        var active = v.isConnected && !v._stale && v._channelId === 'queue' && !v._slotReleased &&
            v._queuePlaying === true && v._queueUid !== null && v._queueUid !== undefined;
        if (active) {{
            leaseHeld = true;
            leaseSend('POST');
        }} else if (leaseHeld) {{
            leaseHeld = false;
            leaseSend('DELETE');
        }}
    }}
    v._leaseTick = leaseTick;
    var leaseTimer = setInterval(function() {{
        leaseTick();
        if (!v.isConnected) clearInterval(leaseTimer);
    }}, 5000);
    window.addEventListener('pagehide', function() {{
        if (leaseHeld) {{ leaseHeld = false; leaseSend('DELETE'); }}
    }});

    // #119: going stale tears the stream down, as a slotless page does, and
    // nothing reopens it. A bundle that matches its server again (a rollback)
    // rejoins: channels at the wall clock, the queue at its playhead.
    v._setStale = function(stale) {{
        if (stale === v._stale) return;
        if (stale) {{
            var at = v.currentTime || 0;
            v._stale = true;
            try {{ stopVod(); }} catch(e) {{}}
            if (v._mseCleanup) {{ try {{ v._mseCleanup(); }} catch(e) {{}} v._mseCleanup = null; }}
            useMSE = false;
            if (!v._slotReleased) v._resumeAt = at;
            v.pause();
            v.removeAttribute('src');
            v.load();
            leaseTick();
            return;
        }}
        v._stale = false;
        if (v._channelId && !v._slotReleased) {{
            v._reload('{base_url}/api/stream/' + v._channelId + '?r=' + Date.now() +
                (v._channelId === 'queue' ? ('&start=' + (v._resumeAt || 0)) : ''));
        }}
    }};

    // #109: burst-splice decode errors. Crossing into a refill's appended
    // region intermittently throws MEDIA_ERR_DECODE (Firefox: 'file is
    // corrupt') even though the bytes appended clean — a fresh MediaSource
    // attach resets the decoder and recovers. Reopen at the playhead
    // IMMEDIATELY for that class (the 2 s retry cadence covers the rest);
    // _recoveredAt swallows the pending rsx retry so recoveries don't
    // double-open. Synthetic error dispatches carry v.error=null (code 0)
    // and refused sessions are already dead — both fall through to the
    // normal retry.
    v.addEventListener('error', function() {{
        if (v._channelId !== 'queue' || !vod || vod.dead) return;
        var code = v.error ? v.error.code : 0;
        diag('element error code=' + code + ' ' + vodState());
        if (code === 3) {{
            v._recoveredAt = Date.now();
            startVodMSE(Math.max(0, v.currentTime), false, 'decode-recover');
        }}
    }});

    v.addEventListener('ended', function() {{
        if (!v._channelId) return;
        if (v._channelId === 'queue') {{
            // #105: a REAL end happens at the declared duration; 'ended'
            // far from it means the session's stream terminated early —
            // a mid-stream failure, not an item transition: mark the item
            // for transcode and resume in place. #117 refinement: index
            // durations come from container metadata and can overshoot the
            // decodable stream (field: 1446 declared, media out at 1420 —
            // the guard hung the transition ~24 s). A NATURAL server EOF
            // sets srcEnded (cap-cut/aborted bursts never do); ended with
            // a naturally-finished source inside a generous margin is the
            // real end of media — advance. Without srcEnded the guard
            // still protects truncations (incl. ffmpeg dying mid-file,
            // which must not skip the rest of the episode).
            var realEnd = vod && vod.srcEnded &&
                (!v._queueDuration || v.currentTime >= v._queueDuration - 60);
            if (v._queueDuration && v.currentTime < v._queueDuration - 5 && !realEnd) {{
                diag('spurious ended ' + vodState() + ' -> resume transcoded');
                v._vodForce = true;
                v._reload('{base_url}/api/stream/queue?r=' + Date.now() + '&start=' + Math.max(0, v.currentTime));
                return;
            }}
            if (realEnd && v._queueDuration && v.currentTime < v._queueDuration - 5) {{
                diag('media ended short of declared duration (natural EOF) -> advance');
            }}
            // #73/#39: the player reports the head ended, THEN reloads —
            // the engine never advances on its own. The uid guard makes a
            // racing duplicate report a no-op server-side.
            var uid = v._queueUid;
            var go = function(j) {{
                if (j && j.next) {{
                    v._queueUid = j.next.uid;
                    v._vodForce = false; // per-item flags — new item, fresh copy attempt
                    v._stallCount = 0;
                    v._vodEnsureDuration(j.next.duration_seconds);
                }} else if (j && j.playing === false) {{
                    v._queueUid = null;
                    v._queueDuration = 0;
                }}
                v._reload('{base_url}/api/stream/queue?r=' + Date.now() + '&start=0');
            }};
            if (uid === null || uid === undefined) {{ go(); return; }}
            fetch('{base_url}/api/queue/advance' + sessionQuery(true), {{
                method: 'POST',
                headers: {{'Content-Type': 'application/json'}},
                body: JSON.stringify({{uid: uid}})
            }}).then(function(r) {{ return r.json(); }}).then(go).catch(go);
            return;
        }}
        setTimeout(function() {{
            if (!v._channelId) return;
            v._reload('{base_url}/api/stream/' + v._channelId + '?r=' + Date.now());
        }}, 400);
    }});

    // Direct-src health check: only while a load is actually in flight, with
    // an 8 s grace (VAAPI warmup + subtitle extraction routinely take a few
    // seconds — a perpetual 3 s counter was hijacking every slow transition
    // into a spurious MSE takeover, causing duplicate loads and errors).
    v._stalled = 0;
    setInterval(function() {{
        // #165: a released (slotless) element has no src by design — the
        // takeover would reopen a stream on a page with no player.
        if (!v._channelId || useMSE || v._slotReleased) return;
        if (v.readyState > 0) {{ v._stalled = 0; return; }}
        v._stalled += 1;
        if (v._stalled >= 16) {{
            v._stalled = -9999; // one shot per load; _reload re-arms
            startMSE(v, '{base_url}/api/stream/' + v._channelId + '?r=' + Date.now());
        }}
    }}, 500);

    function startMSE(v, url) {{
        if (v._stale) return;
        url = withBuild(url);
        if (!window.MediaSource || !MediaSource.isTypeSupported('video/mp4; codecs="avc1.640028,mp4a.40.2"')) {{
            return;
        }}
        useMSE = true;

        var mime = 'video/mp4; codecs="avc1.640028,mp4a.40.2"';
        var ms = new MediaSource();
        var abortCtrl = new AbortController();
        v.src = URL.createObjectURL(ms);

        v._mseCleanup = function() {{
            abortCtrl.abort();
            try {{ if (ms.readyState === 'open') ms.endOfStream(); }} catch(e) {{}}
        }};

        ms.addEventListener('sourceopen', function() {{
            var sb;
            try {{ sb = ms.addSourceBuffer(mime); }} catch(e) {{ v.dispatchEvent(new Event('error')); return; }}

            var started = false;
            var queue = [];
            var appending = false;

            function tryAppend() {{
                if (appending || queue.length === 0) return;
                if (ms.readyState !== 'open') return;
                appending = true;
                try {{ sb.appendBuffer(queue.shift()); }} catch(e) {{ appending = false; v.dispatchEvent(new Event('error')); }}
            }}

            var poll = setInterval(function() {{
                if (started) {{ clearInterval(poll); return; }}
                if (v.buffered.length > 0 && v.buffered.end(0) > 0.1) {{
                    started = true;
                    clearInterval(poll);
                    try {{ v.currentTime = 0; }} catch(e) {{}}
                    tryPlay();
                }}
            }}, 200);

            sb.addEventListener('updateend', function() {{
                appending = false;
                if (!started && v.buffered.length > 0 && v.buffered.end(0) > 0.1) {{
                    started = true;
                    clearInterval(poll);
                    tryPlay();
                }}
                tryAppend();
            }});

            fetch(url, {{ signal: abortCtrl.signal }}).then(function(r) {{
                if (!r.ok || !r.body) {{
                    v.dispatchEvent(new Event('error'));
                    return;
                }}
                var reader = r.body.getReader();
                function pump() {{
                    reader.read().then(function(result) {{
                        if (result.done) {{
                            var fin = setInterval(function() {{
                                if (!sb.updating && queue.length === 0) {{
                                    clearInterval(fin);
                                    try {{ if (ms.readyState === 'open') ms.endOfStream(); }} catch(e) {{}}
                                }}
                            }}, 100);
                            return;
                        }}
                        queue.push(result.value);
                        tryAppend();
                        pump();
                    }}).catch(function() {{}});
                }}
                pump();
            }}).catch(function(e) {{
                if (e.name !== 'AbortError') v.dispatchEvent(new Event('error'));
            }});
        }});
    }}
}})()"#,
        vid = SHELL_VIDEO_ID,
        base_url = api::api_base_url(),
        build = if cfg!(target_arch = "wasm32") {
            crate::BUILD_VERSION
        } else {
            ""
        },
    )
}

/// Compact display label for a track option
fn format_track(icon: &str, t: &crate::frontend::types::TrackInfo) -> String {
    let mut label = format!("{} ", icon);
    if !t.language.is_empty() {
        label.push_str(&t.language);
    }
    if !t.title.is_empty() {
        if !t.language.is_empty() {
            label.push_str(" · ");
        }
        label.push_str(&t.title);
    }
    if t.language.is_empty() && t.title.is_empty() {
        label.push_str(&format!("#{} {}", t.index, t.codec));
    }
    if t.selected {
        label.push_str(" (default)");
    }
    label
}

/// Reload the shell video with the current track overrides appended
fn reload_with_overrides(
    audio_override: &Signal<Option<usize>>,
    sub_override: &Signal<Option<String>>,
) {
    let mut extra = String::new();
    if let Some(a) = *audio_override.read() {
        extra.push_str(&format!("&audio={}", a));
    }
    if let Some(sv) = sub_override.read().as_ref() {
        extra.push_str(&format!("&sub={}", sv));
    }
    document::eval(&format!(
        "var v=document.getElementById('{id}');         if(v&&v._reload&&v._channelId)         v._reload('{base}/api/stream/'+v._channelId+'?r='+Date.now()+'{extra}');",
        id = SHELL_VIDEO_ID,
        base = api::api_base_url(),
        extra = extra,
    ));
}
