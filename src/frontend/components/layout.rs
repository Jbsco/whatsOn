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

/// Header with navigation - matches existing HTML structure
#[component]
pub fn Header() -> Element {
    let current_route = use_route::<Route>();
    // #66: admin tabs are hidden off-network — a reflection of the server's
    // 403 on the mutating API, not the enforcement itself.
    let is_admin = use_context::<Signal<IsAdmin>>()().0;

    rsx! {
        header {
            h1 { "whatsOn" }
            nav {
                NavLink {
                    to: Route::Home {},
                    label: "Home",
                    active: matches!(current_route, Route::Home {}),
                }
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
            p { "whatsOn v2.0 - TV Scheduler · {crate::BUILD_VERSION}" }
        }
    }
}
