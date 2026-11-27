//! Shared layout components for Dioxus frontend

use crate::frontend::{IsAdmin, Route};
use dioxus::prelude::*;

/// Router-level app shell: header, routed page content, footer, and the
/// PERSISTENT player. Because this is a `#[layout]` component, it (and the
/// player's video element) survives navigation — pages render inside the
/// Outlet and the player just changes size/position around them.
#[component]
pub fn AppShell() -> Element {
    rsx! {
        div {
            class: "app-container",
            // Chromeless window: thin edge/corner zones drive the window
            // manager's drag-resize (#142; decorations are off).
            if cfg!(all(feature = "desktop", not(target_arch = "wasm32"))) {
                for (class, dir) in RESIZE_ZONES {
                    div {
                        class: "rz {class}",
                        onmousedown: move |_| {
                            let _ = dir;
                            #[cfg(all(feature = "desktop", not(target_arch = "wasm32")))]
                            {
                                let _ = dioxus::desktop::window()
                                    .drag_resize_window(*dir);
                            }
                        },
                    }
                }
            }
            Header {}
            Outlet::<Route> {}
            Footer {}
            crate::frontend::components::ShellPlayer {}
        }
    }
}

/// Legacy per-page wrapper (pre-shell). Pages now render bare content under
/// the router layout; this remains only for any straggler usage.
#[component]
pub fn Layout(children: Element) -> Element {
    rsx! {
        {children}
    }
}

#[cfg(all(feature = "desktop", not(target_arch = "wasm32")))]
use dioxus::desktop::tao::window::ResizeDirection;
#[cfg(all(feature = "desktop", not(target_arch = "wasm32")))]
const RESIZE_ZONES: &[(&str, ResizeDirection)] = &[
    ("rz-n", ResizeDirection::North),
    ("rz-s", ResizeDirection::South),
    ("rz-e", ResizeDirection::East),
    ("rz-w", ResizeDirection::West),
    ("rz-ne", ResizeDirection::NorthEast),
    ("rz-nw", ResizeDirection::NorthWest),
    ("rz-se", ResizeDirection::SouthEast),
    ("rz-sw", ResizeDirection::SouthWest),
];
#[cfg(not(all(feature = "desktop", not(target_arch = "wasm32"))))]
const RESIZE_ZONES: &[(&str, ())] = &[];

/// Header with navigation - matches existing HTML structure
#[component]
pub fn Header() -> Element {
    let current_route = use_route::<Route>();
    // #66: admin tabs are hidden off-network — a reflection of the server's
    // 403 on the mutating API, not the enforcement itself.
    let is_admin = use_context::<Signal<IsAdmin>>()().0;
    // #166: update-availability asterisk on the brand, visible from any
    // screen (the home page carries the details and the update button).
    // #239: pink means an update the client installs with its button; cyan
    // means a browser tab that needs a manual refresh.
    let update = use_context::<Signal<crate::frontend::UpdateAvailable>>()().0;

    rsx! {
        header {
            Link { to: Route::Home {}, class: "brand",
                h1 {
                    "whatsOn"
                    if update && cfg!(target_arch = "wasm32") {
                        span {
                            class: "brand-refresh",
                            title: "A newer build is live on the server: refresh this page",
                            "*"
                        }
                    } else if update {
                        span { class: "brand-update", title: "Update available", "*" }
                    }
                }
            }
            // The blank space between the brand and the nav doubles as the
            // window drag region on the native client (#142).
            div {
                class: "header-drag",
                onmousedown: move |_| {
                    #[cfg(all(feature = "desktop", not(target_arch = "wasm32")))]
                    {
                        let _ = dioxus::desktop::window().drag_window();
                    }
                },
            }
            nav {
                NavLink {
                    to: Route::Guide {},
                    label: "Channel Guide",
                    active: matches!(current_route, Route::Guide {}),
                }
                NavLink {
                    to: Route::Player { channel: String::new() },
                    label: "Player",
                    active: matches!(current_route, Route::Player { .. }),
                }
                if is_admin {
                    NavLink {
                        to: Route::Queue {},
                        label: "Queue",
                        active: matches!(current_route, Route::Queue {}),
                    }
                    NavLink {
                        to: Route::Config {},
                        label: "Config",
                        active: matches!(current_route, Route::Config {}),
                    }
                }
                // Native window controls (the system title bar is gone, #142)
                if cfg!(all(feature = "desktop", not(target_arch = "wasm32"))) {
                    span { class: "window-controls",
                        button {
                            title: "Minimize",
                            onclick: move |_| {
                                #[cfg(all(feature = "desktop", not(target_arch = "wasm32")))]
                                dioxus::desktop::window().set_minimized(true);
                            },
                            "–"
                        }
                        button {
                            title: "Maximize / restore",
                            onclick: move |_| {
                                #[cfg(all(feature = "desktop", not(target_arch = "wasm32")))]
                                {
                                    let w = dioxus::desktop::window();
                                    let m = w.is_maximized();
                                    w.set_maximized(!m);
                                }
                            },
                            "▢"
                        }
                        button {
                            title: "Close",
                            onclick: move |_| {
                                #[cfg(all(feature = "desktop", not(target_arch = "wasm32")))]
                                dioxus::desktop::window().close();
                            },
                            "✕"
                        }
                    }
                }
            }
        }
    }
}

/// Navigation link component
#[component]
fn NavLink(to: Route, label: String, active: bool) -> Element {
    let class = if active { "active" } else { "" };
    rsx! {
        Link {
            to: to,
            class: "{class}",
            "{label}"
        }
    }
}

/// Footer component
#[component]
pub fn Footer() -> Element {
    rsx! {
        footer {
            p { "whatsOn - TV Scheduler · {crate::BUILD_VERSION}" }
        }
    }
}
