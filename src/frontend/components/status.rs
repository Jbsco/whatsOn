//! Status panel components for the guide page

use crate::frontend::platform;
use chrono::Local;
use dioxus::prelude::*;

/// Current time display with live updating
#[component]
pub fn TimeDisplay() -> Element {
    let mut current_time = use_signal(Local::now);

    // Update every second
    use_effect(move || {
        spawn(async move {
            loop {
                platform::sleep_secs(1).await;
                current_time.set(Local::now());
            }
        });
    });

    let time_str = {
        use chrono::Timelike;
        let t = *current_time.read();
        crate::frontend::fmt_12h(t.hour(), t.minute())
    };
    let date_str = current_time.read().format("%A, %B %d").to_string();

    rsx! {
        div {
            class: "status-section time-section",
            h3 { "Current Time" }
            div {
                class: "time-display",
                "{time_str}"
            }
            div {
                class: "date-display",
                "{date_str}"
            }
        }
    }
}

/// Weather for the configured place (#305). Renders nothing while the
/// server has weather off.
#[component]
pub fn WeatherDisplay() -> Element {
    let mut status = use_signal(|| Option::<crate::core::weather::WeatherStatus>::None);

    use_effect(move || {
        spawn(async move {
            loop {
                if let Ok(answer) = crate::frontend::api::get_weather().await {
                    status.set(Some(answer));
                }
                platform::sleep_secs(300).await;
            }
        });
    });

    let Some(weather) = status.read().clone().filter(|w| w.enabled) else {
        return rsx! {};
    };
    let (temperature, description, wind, place) = match &weather.reading {
        Some(reading) => (
            reading.temperature_label(),
            reading.description.clone(),
            reading.wind_label().unwrap_or_default(),
            reading.location.clone().unwrap_or_default(),
        ),
        None => (
            "--°".to_string(),
            "No data".to_string(),
            String::new(),
            String::new(),
        ),
    };

    rsx! {
        div {
            class: "status-section weather-section",
            h3 { "Weather" }
            div {
                class: "weather-display",
                span {
                    class: "weather-temp",
                    "{temperature}"
                }
            }
            div {
                class: "weather-desc",
                "{description}"
            }
            if !wind.is_empty() {
                div {
                    class: "weather-desc",
                    "Wind {wind}"
                }
            }
            if !place.is_empty() {
                div {
                    class: "weather-desc",
                    "{place}"
                }
            }
            div {
                class: "weather-credit",
                "{weather.attribution}"
            }
        }
    }
}

/// Channel status panel
#[component]
pub fn ChannelStatus(
    channel_name: Option<String>,
    show_name: Option<String>,
    progress_percent: Option<f64>,
    time_info: Option<String>,
) -> Element {
    let name = channel_name.unwrap_or_else(|| "None selected".to_string());
    let show = show_name.unwrap_or_else(|| "--".to_string());
    let progress = progress_percent.unwrap_or(0.0);
    let time = time_info.unwrap_or_else(|| "--:-- / --:--".to_string());

    rsx! {
        div {
            class: "status-section channel-status",
            h3 { "Channel Info" }
            div {
                class: "current-channel",
                "{name}"
            }
            div {
                class: "current-show",
                "{show}"
            }
            div {
                class: "show-progress",
                div {
                    class: "progress-bar",
                    div {
                        class: "progress-fill",
                        style: "width: {progress}%",
                    }
                }
                span {
                    class: "progress-time",
                    "{time}"
                }
            }
        }
    }
}

/// System status panel
#[component]
pub fn SystemStatus(channel_count: usize) -> Element {
    rsx! {
        div {
            class: "status-section system-status",
            h3 { "System" }
            div {
                class: "status-item",
                span {
                    class: "status-label",
                    "Status:"
                }
                span {
                    class: "status-value",
                    "Ready"
                }
            }
            div {
                class: "status-item",
                span {
                    class: "status-label",
                    "Channels:"
                }
                span {
                    class: "status-value",
                    "{channel_count}"
                }
            }
        }
    }
}

/// Complete status frame containing all status panels
#[component]
pub fn StatusFrame(
    channel_count: usize,
    selected_channel: Option<String>,
    current_show: Option<String>,
    progress: Option<f64>,
    time_info: Option<String>,
) -> Element {
    rsx! {
        div {
            class: "status-frame",
            TimeDisplay {}
            WeatherDisplay {}
            ChannelStatus {
                channel_name: selected_channel,
                show_name: current_show,
                progress_percent: progress,
                time_info: time_info,
            }
            SystemStatus {
                channel_count: channel_count,
            }
        }
    }
}
