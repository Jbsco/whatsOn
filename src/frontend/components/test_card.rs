//! Test card component for demo mode - matches existing HTML/CSS exactly

use dioxus::prelude::*;

/// SMPTE Test Card - matches the existing test card from templates
#[component]
pub fn TestCard(
    channel_name: String,
    program_name: Option<String>,
    time_info: Option<String>,
    #[props(default = false)] is_pip: bool,
) -> Element {
    let program = program_name.unwrap_or_else(|| "Loading...".to_string());
    let time = time_info.unwrap_or_default();

    let card_class = if is_pip {
        "test-card test-card-pip"
    } else {
        "test-card"
    };

    rsx! {
        div {
            class: "{card_class}",

            // SMPTE color bars
            div {
                class: "test-card-bars",
                div { class: "bar bar-white" }
                div { class: "bar bar-yellow" }
                div { class: "bar bar-cyan" }
                div { class: "bar bar-green" }
                div { class: "bar bar-magenta" }
                div { class: "bar bar-red" }
                div { class: "bar bar-blue" }
            }

            // Overlay with channel info
            div {
                class: "test-card-overlay",
                div {
                    class: "test-card-channel",
                    "{channel_name}"
                }
                div {
                    class: "test-card-program",
                    "{program}"
                }
                if !time.is_empty() {
                    div {
                        class: "test-card-time",
                        "{time}"
                    }
                }
            }
        }
    }
}
