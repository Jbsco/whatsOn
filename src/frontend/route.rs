//! Application routes. They live in a module of their own so that one lint
//! can be allowed for what `Routable` generates: rustc 1.100 reports an
//! unreachable call in that derive's output.
#![allow(unreachable_code)]

use super::*;

/// Application routes
#[derive(Clone, Routable, Debug, PartialEq)]
pub enum Route {
    #[layout(AppShell)]
    #[route("/")]
    Home {},
    #[route("/guide")]
    Guide {},
    #[route("/channel/:id")]
    Channel { id: String },
    #[route("/player?:channel")]
    Player { channel: String },
    #[route("/queue")]
    Queue {},
    #[route("/config")]
    Config {},
}
