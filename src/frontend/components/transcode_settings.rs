//! Transcode capacity on the config page (#324)

use crate::core::config::{AppConfig, TranscodeSettings};
use crate::frontend::api;
use crate::frontend::components::TypedField;
use crate::frontend::{config_fields, platform};
use dioxus::prelude::*;

/// Hardware encodes a self-test tries at once when the field is empty.
const HARDWARE_MOST_DEFAULT: u32 = 2;

fn update(mut cfg: Signal<Option<AppConfig>>, change: impl FnOnce(&mut TranscodeSettings)) {
    if let Some(config) = cfg.write().as_mut() {
        let settings = config.app.transcode.get_or_insert_with(Default::default);
        change(settings);
        // Nothing asked for is written as nothing at all.
        if *settings == TranscodeSettings::default() {
            config.app.transcode = None;
        }
    }
}

/// An optional count as text: empty for none.
fn count_text(value: Option<u32>) -> String {
    value.map(|n| n.to_string()).unwrap_or_default()
}

/// Reads an optional count: empty is none, and so is text that is no count.
fn read_count(text: String) -> (String, bool) {
    if text.trim().is_empty() {
        return (String::new(), true);
    }
    match config_fields::parse_count(&text, 0) {
        (n, true) => (n.to_string(), true),
        _ => (String::new(), false),
    }
}

fn parse_optional_count(text: &str) -> Option<u32> {
    match config_fields::parse_count(text, 0) {
        (n, true) => Some(n),
        _ => None,
    }
}

/// How many transcoded streams the server should carry, and what its
/// self-test found. The numbers go into the config draft, and the page's
/// Apply button takes them to the server, which then tests itself.
#[component]
pub fn TranscodeSettingsCard(cfg: Signal<Option<AppConfig>>) -> Element {
    let mut status = use_signal(|| Option::<api::CapacityInfo>::None);
    let mut note = use_signal(String::new);
    let mut busy = use_signal(|| false);

    // The server tests itself a few seconds after a restart, so keep asking
    // while a test runs or a wanted number has no result yet.
    use_future(move || async move {
        loop {
            if let Ok(info) = api::get_capacity().await {
                status.set(Some(info));
            }
            let settled = status
                .read()
                .as_ref()
                .is_some_and(|s| !s.testing && (s.wanted.is_none() || s.report.is_some()));
            platform::sleep_secs(if settled { 30 } else { 3 }).await;
        }
    });

    let settings = cfg
        .read()
        .as_ref()
        .and_then(|c| c.app.transcode.clone())
        .unwrap_or_default();

    let now = match status.read().as_ref() {
        None => "Reading what the server runs with…".to_string(),
        Some(s) => {
            let mut text = format!(
                "The server now allows {} hardware and {} software encodes, {} at once.",
                s.slots.hardware, s.slots.software, s.slots.total
            );
            if s.testing {
                text.push_str(" It is testing itself right now.");
            } else if let Some(report) = &s.report {
                text.push_str(&format!(" Last test: {}", report.summary));
            } else if s.wanted.is_some() {
                text.push_str(" Its self-test has not run yet.");
            }
            text
        }
    };
    let short = status
        .read()
        .as_ref()
        .and_then(|s| s.report.as_ref())
        .is_some_and(|r| !r.enough);

    rsx! {
        div {
            class: "builder-weather builder-transcode",
            div {
                class: "cc-row",
                label {
                    title: "How many viewers the server should be able to transcode for at once. Streams that are copied as they are do not count.",
                    "Streams wanted"
                }
                TypedField {
                    inputmode: "numeric",
                    model: count_text(settings.streams),
                    placeholder: "empty = 2 hardware and 3 software, as built in",
                    title: "How many viewers the server should be able to transcode for at once. After Apply the server tests itself for this number and sets its limits from what it measures.",
                    read: read_count,
                    on_edit: move |text: String| {
                        let value = parse_optional_count(&text);
                        update(cfg, |t| t.streams = value);
                    },
                }
                label {
                    title: "Most encodes the self-test starts on the hardware encoder at once",
                    "Hardware at most"
                }
                TypedField {
                    inputmode: "numeric",
                    model: count_text(settings.hardware_most),
                    placeholder: "empty = {HARDWARE_MOST_DEFAULT}",
                    title: "Most encodes the self-test starts on the hardware encoder at once. Some GPU drivers fail or crash past their session limit, so raise this only for a GPU that is known to take more.",
                    read: read_count,
                    on_edit: move |text: String| {
                        let value = parse_optional_count(&text);
                        update(cfg, |t| t.hardware_most = value);
                    },
                }
                button {
                    class: "btn btn-small",
                    disabled: busy(),
                    title: "Run the self-test again for the configuration that is running. It loads the server for up to a minute or two, and does not run while someone is watching.",
                    onclick: move |_| {
                        spawn(async move {
                            busy.set(true);
                            note.set("Testing. This takes up to a minute or two…".to_string());
                            match api::run_capacity_test().await {
                                Ok(summary) => note.set(summary),
                                Err(e) => note.set(e),
                            }
                            if let Ok(info) = api::get_capacity().await {
                                status.set(Some(info));
                            }
                            busy.set(false);
                        });
                    },
                    "Test now"
                }
            }
            div {
                class: "cc-row",
                label {
                    class: "builder-weather-switch",
                    title: "Viewers of one channel watch the same program at the same moment, so one encode can serve them all and take one encoder slot. A viewer who picks another audio track, other subtitles or another height still gets an encode of their own. The queue is never shared.",
                    input {
                        r#type: "checkbox",
                        checked: settings.share_channel_encodes,
                        onchange: move |e| {
                            let on = e.checked();
                            update(cfg, |t| t.share_channel_encodes = on);
                        },
                    }
                    " One encode for all viewers of a channel"
                }
            }
            div {
                class: if short { "builder-preview builder-weather-problem" } else { "builder-preview" },
                "{now}"
            }
            if !note.read().is_empty() {
                div { class: "builder-preview", "{note}" }
            }
            div {
                class: "builder-preview",
                "Apply saves these numbers. The server then encodes a test clip several times at once, takes what it measures as its limits, and shows the result here."
            }
        }
    }
}
