//! CSS styles embedded for Dioxus frontend
//!
//! This ensures CSS is always available in both web and desktop builds

/// Main CSS styles as a string constant
pub const CSS_STYLES: &str = include_str!("../../assets/css/dioxus.css");
