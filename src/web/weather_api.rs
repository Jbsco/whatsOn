/*******************************************************************************
 *  Weather - readings and place search from Open-Meteo (#305)
 *
 *  GET /api/weather            → the last reading, when weather is enabled
 *  GET /api/weather/places?q=  → places that match a name (config surface)
 *
 *  The server is the only party that contacts the weather service, and only
 *  while weather is enabled or a place is searched for.
 ******************************************************************************/

use crate::core::config::{TemperatureUnits, WeatherSettings};
use crate::core::weather::{describe, Place, WeatherReading, WeatherStatus, ATTRIBUTION};
use crate::web::AppState;
use axum::{
    extract::{Query, State},
    http::StatusCode,
    Json,
};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::RwLock;
use tracing::{info, warn};

/// The last reading, shared between the fetch task and the API.
pub type WeatherCache = Arc<RwLock<Option<WeatherReading>>>;

const RETRY: Duration = Duration::from_secs(2 * 60);
const TIMEOUT: Duration = Duration::from_secs(15);
/// A reading older than this is no longer shown.
const STALE_AFTER_HOURS: i64 = 3;
const PLACE_MATCHES: usize = 8;

fn client() -> reqwest::Result<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(TIMEOUT)
        .user_agent(concat!("whatsOn/", env!("CARGO_PKG_VERSION")))
        .build()
}

fn forecast_url(settings: &WeatherSettings, latitude: f64, longitude: f64) -> String {
    let (temperature, wind) = match settings.units {
        TemperatureUnits::Celsius => ("celsius", "kmh"),
        TemperatureUnits::Fahrenheit => ("fahrenheit", "mph"),
    };
    format!(
        "{}/v1/forecast?latitude={latitude}&longitude={longitude}\
         &current=temperature_2m,weather_code,is_day,wind_speed_10m,wind_direction_10m\
         &temperature_unit={temperature}&wind_speed_unit={wind}",
        settings.endpoint.trim_end_matches('/')
    )
}

#[derive(Deserialize)]
struct Forecast {
    current: Current,
}

#[derive(Deserialize)]
struct Current {
    temperature_2m: f64,
    weather_code: u16,
    #[serde(default)]
    is_day: u8,
    #[serde(default)]
    wind_speed_10m: Option<f64>,
    #[serde(default)]
    wind_direction_10m: Option<f64>,
}

fn parse_forecast(
    body: &str,
    units: TemperatureUnits,
    location: Option<String>,
    fetched_at: DateTime<Utc>,
) -> Result<WeatherReading, String> {
    let forecast: Forecast =
        serde_json::from_str(body).map_err(|e| format!("unexpected forecast answer: {e}"))?;
    Ok(WeatherReading {
        temperature: forecast.current.temperature_2m,
        units,
        code: forecast.current.weather_code,
        description: describe(forecast.current.weather_code).to_string(),
        is_day: forecast.current.is_day != 0,
        wind_speed: forecast.current.wind_speed_10m,
        wind_direction: forecast.current.wind_direction_10m,
        location,
        fetched_at: fetched_at.to_rfc3339(),
    })
}

#[derive(Deserialize)]
struct Geocoding {
    #[serde(default)]
    results: Vec<GeocodingMatch>,
}

#[derive(Deserialize)]
struct GeocodingMatch {
    name: String,
    #[serde(default)]
    admin1: Option<String>,
    #[serde(default)]
    country: Option<String>,
    latitude: f64,
    longitude: f64,
}

fn parse_places(body: &str) -> Result<Vec<Place>, String> {
    let answer: Geocoding =
        serde_json::from_str(body).map_err(|e| format!("unexpected place search answer: {e}"))?;
    Ok(answer
        .results
        .into_iter()
        .map(|m| Place {
            name: m.name,
            region: m.admin1,
            country: m.country,
            latitude: m.latitude,
            longitude: m.longitude,
        })
        .collect())
}

async fn get_text(client: &reqwest::Client, url: reqwest::Url) -> Result<String, String> {
    let response = client.get(url).send().await.map_err(|e| e.to_string())?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("status {status}"));
    }
    response.text().await.map_err(|e| e.to_string())
}

async fn fetch_reading(
    client: &reqwest::Client,
    settings: &WeatherSettings,
    latitude: f64,
    longitude: f64,
    location: Option<String>,
) -> Result<WeatherReading, String> {
    let url = reqwest::Url::parse(&forecast_url(settings, latitude, longitude))
        .map_err(|e| format!("weather endpoint: {e}"))?;
    let body = get_text(client, url).await?;
    parse_forecast(&body, settings.units, location, Utc::now())
}

async fn search_places(
    client: &reqwest::Client,
    geocoding_endpoint: &str,
    name: &str,
) -> Result<Vec<Place>, String> {
    let base = format!("{}/v1/search", geocoding_endpoint.trim_end_matches('/'));
    let count = PLACE_MATCHES.to_string();
    let url = reqwest::Url::parse_with_params(
        &base,
        &[
            ("name", name),
            ("count", count.as_str()),
            ("language", "en"),
            ("format", "json"),
        ],
    )
    .map_err(|e| format!("geocoding endpoint: {e}"))?;
    parse_places(&get_text(client, url).await?)
}

/// Start the fetch task when weather is enabled and its settings hold up.
/// Settings change only through a restart, so they are read once.
pub fn spawn(settings: Option<WeatherSettings>, cache: WeatherCache) {
    let Some(settings) = settings.filter(|w| w.enabled) else {
        return;
    };
    if let Some(problem) = settings.problem() {
        warn!("Weather stays off: {problem}");
        return;
    }
    let refresh = Duration::from_secs(u64::from(settings.refresh_minutes) * 60);
    tokio::spawn(async move {
        let client = match client() {
            Ok(client) => client,
            Err(e) => {
                warn!("Weather stays off: HTTP client: {e}");
                return;
            }
        };
        let mut place = settings.coordinates().map(|(latitude, longitude)| {
            (
                latitude,
                longitude,
                settings.place_name().map(str::to_string),
            )
        });
        loop {
            if place.is_none() {
                let name = settings.place_name().unwrap_or_default();
                match search_places(&client, &settings.geocoding_endpoint, name).await {
                    Ok(matches) => match matches.first() {
                        Some(first) => {
                            info!(
                                "Weather: \"{name}\" resolved to {} ({}, {})",
                                first.label(),
                                first.latitude,
                                first.longitude
                            );
                            place = Some((first.latitude, first.longitude, Some(first.label())));
                        }
                        None => warn!("Weather: no place is named \"{name}\""),
                    },
                    Err(e) => warn!("Weather: place search failed: {e}"),
                }
            }
            let wait = match &place {
                Some((latitude, longitude, label)) => {
                    match fetch_reading(&client, &settings, *latitude, *longitude, label.clone())
                        .await
                    {
                        Ok(reading) => {
                            *cache.write().await = Some(reading);
                            refresh
                        }
                        Err(e) => {
                            warn!("Weather: fetch failed: {e}");
                            RETRY
                        }
                    }
                }
                None => refresh,
            };
            tokio::time::sleep(wait).await;
        }
    });
}

fn is_fresh(reading: &WeatherReading, now: DateTime<Utc>) -> bool {
    DateTime::parse_from_rfc3339(&reading.fetched_at)
        .map(|t| now.signed_duration_since(t).num_hours() < STALE_AFTER_HOURS)
        .unwrap_or(false)
}

/// GET /api/weather
pub async fn get_weather(State(state): State<AppState>) -> Json<WeatherStatus> {
    let enabled = state
        .config
        .app
        .weather
        .as_ref()
        .is_some_and(|w| w.enabled && w.problem().is_none());
    let reading = if enabled {
        let now = Utc::now();
        state
            .weather
            .read()
            .await
            .clone()
            .filter(|r| is_fresh(r, now))
    } else {
        None
    };
    Json(WeatherStatus {
        enabled,
        reading,
        attribution: ATTRIBUTION.to_string(),
    })
}

#[derive(Deserialize)]
pub struct PlaceQuery {
    q: String,
}

/// GET /api/weather/places?q= — the config page's place search.
pub async fn find_places(
    State(state): State<AppState>,
    Query(query): Query<PlaceQuery>,
) -> Result<Json<Vec<Place>>, (StatusCode, String)> {
    let name = query.q.trim();
    if name.chars().count() < 2 {
        return Ok(Json(Vec::new()));
    }
    let endpoint = state
        .config
        .app
        .weather
        .as_ref()
        .map(|w| w.geocoding_endpoint.clone())
        .unwrap_or_else(|| WeatherSettings::default().geocoding_endpoint);
    let client = client().map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    search_places(&client, &endpoint, name)
        .await
        .map(Json)
        .map_err(|e| (StatusCode::BAD_GATEWAY, format!("place search failed: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FORECAST: &str = r#"{"latitude":51.472404,"longitude":0.011566162,"timezone":"GMT",
        "current_units":{"time":"iso8601","interval":"seconds","temperature_2m":"°C","weather_code":"wmo code","is_day":""},
        "current":{"time":"2026-11-29T01:30","interval":900,"temperature_2m":10.0,"weather_code":53,"is_day":0,"wind_speed_10m":11.6,"wind_direction_10m":315}}"#;

    const PLACES: &str = r#"{"results":[
        {"id":1,"name":"Greenwich","latitude":51.47785,"longitude":-0.01176,"admin1":"England","country":"United Kingdom","country_code":"GB","timezone":"Europe/London"},
        {"id":2,"name":"Greenwich","latitude":41.02649,"longitude":-73.62846,"country":"United States"}],
        "generationtime_ms":0.6}"#;

    #[test]
    fn test_forecast_answer_becomes_a_reading() {
        let at = DateTime::parse_from_rfc3339("2026-11-29T01:31:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let reading = parse_forecast(
            FORECAST,
            TemperatureUnits::Celsius,
            Some("Greenwich".into()),
            at,
        )
        .unwrap();
        assert_eq!(reading.temperature, 10.0);
        assert_eq!(reading.code, 53);
        assert_eq!(reading.description, "Drizzle");
        assert!(!reading.is_day);
        assert_eq!(reading.location.as_deref(), Some("Greenwich"));
        assert_eq!(reading.temperature_label(), "10°C");
        assert_eq!(reading.wind_label().as_deref(), Some("NW 12 km/h"));
    }

    #[test]
    fn test_forecast_answer_without_wind_still_reads() {
        let body = r#"{"current":{"temperature_2m":3.5,"weather_code":0,"is_day":1}}"#;
        let reading = parse_forecast(body, TemperatureUnits::Celsius, None, Utc::now()).unwrap();
        assert!(reading.is_day);
        assert_eq!(reading.wind_label(), None);
    }

    #[test]
    fn test_forecast_answer_without_current_is_an_error() {
        let err = parse_forecast(
            r#"{"error":true,"reason":"Latitude must be in range of -90 to 90"}"#,
            TemperatureUnits::Celsius,
            None,
            Utc::now(),
        )
        .unwrap_err();
        assert!(err.contains("unexpected forecast answer"), "{err}");
    }

    #[test]
    fn test_place_search_answer_becomes_places() {
        let places = parse_places(PLACES).unwrap();
        assert_eq!(places.len(), 2);
        assert_eq!(places[0].label(), "Greenwich, England, United Kingdom");
        assert_eq!(places[1].label(), "Greenwich, United States");
        assert_eq!(places[1].latitude, 41.02649);
    }

    #[test]
    fn test_place_search_answer_with_no_match_is_empty() {
        assert!(parse_places(r#"{"generationtime_ms":0.3}"#)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn test_forecast_url_names_units_and_trims_its_endpoint() {
        let settings = WeatherSettings {
            enabled: true,
            units: TemperatureUnits::Fahrenheit,
            endpoint: "http://127.0.0.1:9/".into(),
            ..WeatherSettings::default()
        };
        assert_eq!(
            forecast_url(&settings, 51.48, 0.0),
            "http://127.0.0.1:9/v1/forecast?latitude=51.48&longitude=0\
             &current=temperature_2m,weather_code,is_day,wind_speed_10m,wind_direction_10m\
             &temperature_unit=fahrenheit&wind_speed_unit=mph"
        );
    }

    #[test]
    fn test_reading_goes_stale_after_three_hours() {
        let fetched = DateTime::parse_from_rfc3339("2026-11-29T01:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let reading = parse_forecast(FORECAST, TemperatureUnits::Celsius, None, fetched).unwrap();
        assert!(is_fresh(&reading, fetched + chrono::Duration::minutes(179)));
        assert!(!is_fresh(&reading, fetched + chrono::Duration::hours(3)));
    }
}
