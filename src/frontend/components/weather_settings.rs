//! Weather settings on the config page (#305)

use crate::core::config::{AppConfig, TemperatureUnits, WeatherSettings};
use crate::core::weather::{Place, ATTRIBUTION};
use crate::frontend::api;
use crate::frontend::components::TypedField;
use crate::frontend::config_fields;
use dioxus::prelude::*;

fn update(mut cfg: Signal<Option<AppConfig>>, change: impl FnOnce(&mut WeatherSettings)) {
    if let Some(config) = cfg.write().as_mut() {
        change(
            config
                .app
                .weather
                .get_or_insert_with(WeatherSettings::default),
        );
    }
}

/// Minutes between readings when that field is empty or not a number.
const REFRESH_DEFAULT: u32 = 15;

fn read_coordinate(text: String) -> (String, bool) {
    let parsed = config_fields::parse_coordinate(&text);
    (
        config_fields::coordinate_text(parsed.unwrap_or(None)),
        parsed.is_ok(),
    )
}

/// Switch, place search, coordinates and units. Edits go into the config
/// draft, and the page's Apply button takes them to the server.
#[component]
pub fn WeatherSettingsCard(cfg: Signal<Option<AppConfig>>) -> Element {
    let mut query = use_signal(String::new);
    let mut matches = use_signal(Vec::<Place>::new);
    let mut note = use_signal(String::new);

    let weather = cfg
        .read()
        .as_ref()
        .and_then(|c| c.app.weather.clone())
        .unwrap_or_default();
    let problem = weather.problem();
    let latitude = config_fields::coordinate_text(weather.latitude);
    let longitude = config_fields::coordinate_text(weather.longitude);
    let location = weather.location.clone().unwrap_or_default();
    let fahrenheit = weather.units == TemperatureUnits::Fahrenheit;
    let refresh = weather.refresh_minutes;

    let search = move |_| {
        spawn(async move {
            let name = query.read().trim().to_string();
            if name.chars().count() < 2 {
                note.set("Type at least two letters of a place name.".to_string());
                return;
            }
            note.set("Searching…".to_string());
            match api::find_places(&name).await {
                Ok(found) if found.is_empty() => {
                    matches.set(Vec::new());
                    note.set(format!("No place is named \"{name}\"."));
                }
                Ok(found) => {
                    matches.set(found);
                    note.set(String::new());
                }
                Err(e) => {
                    matches.set(Vec::new());
                    note.set(format!("Place search failed: {e}"));
                }
            }
        });
    };

    rsx! {
        div {
            class: "builder-weather",
            div {
                class: "cc-row",
                label {
                    class: "builder-weather-switch",
                    input {
                        r#type: "checkbox",
                        checked: weather.enabled,
                        onchange: move |e| {
                            let on = e.checked();
                            update(cfg, |w| w.enabled = on);
                        },
                    }
                    " Show weather on the guide page"
                }
            }
            div {
                class: "cc-row",
                label { "Find place" }
                input {
                    r#type: "text",
                    placeholder: "Place name (e.g. Greenwich)…",
                    value: "{query}",
                    oninput: move |e| query.set(e.value()),
                }
                button { class: "btn btn-small", onclick: search, "Search" }
            }
            if !note.read().is_empty() {
                div { class: "builder-preview", "{note}" }
            }
            for place in matches.read().iter().cloned() {
                div {
                    class: "cc-row builder-weather-match",
                    button {
                        class: "btn btn-small btn-ghost",
                        onclick: {
                            let place = place.clone();
                            move |_| {
                                let place = place.clone();
                                update(cfg, |w| {
                                    w.location = Some(place.label());
                                    w.latitude = Some(place.latitude);
                                    w.longitude = Some(place.longitude);
                                });
                                matches.set(Vec::new());
                            }
                        },
                        "Use"
                    }
                    span { "{place.label()} ({place.latitude}, {place.longitude})" }
                }
            }
            div {
                class: "cc-row",
                label { "Shown as" }
                input {
                    r#type: "text",
                    placeholder: "Name shown with the reading",
                    value: "{location}",
                    oninput: move |e| {
                        let text = e.value();
                        update(cfg, |w| {
                            w.location = Some(text).filter(|t| !t.trim().is_empty());
                        });
                    },
                }
            }
            div {
                class: "cc-row",
                label { "Latitude" }
                TypedField {
                    inputmode: "decimal",
                    model: latitude,
                    read: read_coordinate,
                    on_edit: move |text: String| {
                        let value = config_fields::parse_coordinate(&text).unwrap_or(None);
                        update(cfg, |w| w.latitude = value);
                    },
                }
                label { "Longitude" }
                TypedField {
                    inputmode: "decimal",
                    model: longitude,
                    read: read_coordinate,
                    on_edit: move |text: String| {
                        let value = config_fields::parse_coordinate(&text).unwrap_or(None);
                        update(cfg, |w| w.longitude = value);
                    },
                }
                label { "Units" }
                select {
                    onchange: move |e| {
                        let units = if e.value() == "fahrenheit" {
                            TemperatureUnits::Fahrenheit
                        } else {
                            TemperatureUnits::Celsius
                        };
                        update(cfg, |w| w.units = units);
                    },
                    option { value: "celsius", selected: !fahrenheit, "Celsius, km/h" }
                    option { value: "fahrenheit", selected: fahrenheit, "Fahrenheit, mph" }
                }
                label { "Refresh (min)" }
                TypedField {
                    inputmode: "numeric",
                    model: refresh.to_string(),
                    read: move |text: String| {
                        let (minutes, parsed) = config_fields::parse_count(&text, REFRESH_DEFAULT);
                        (minutes.to_string(), parsed)
                    },
                    on_edit: move |text: String| {
                        let (minutes, _) = config_fields::parse_count(&text, REFRESH_DEFAULT);
                        update(cfg, |w| w.refresh_minutes = minutes);
                    },
                }
            }
            if let Some(problem) = problem {
                div { class: "builder-preview builder-weather-problem", "{problem}" }
            }
            div {
                class: "builder-preview",
                "While this is on, the server sends these coordinates to its weather service every {refresh} minutes. Browsers and clients never contact that service. {ATTRIBUTION}."
            }
        }
    }
}
