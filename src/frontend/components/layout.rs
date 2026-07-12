//! Shared layout components for Dioxus frontend

use crate::frontend::Route;
use dioxus::prelude::*;

/// Main layout wrapper with header and navigation
#[component]
pub fn Layout(children: Element) -> Element {
    rsx! {
        div {
            class: "app-container",
            Header {}
            {children}
            Footer {}
        }
    }
}

/// Header with navigation - matches existing HTML structure
#[component]
pub fn Header() -> Element {
    let current_route = use_route::<Route>();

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
            p { "whatsOn v2.0 - TV Scheduler" }
        }
    }
}
