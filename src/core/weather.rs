/*******************************************************************************
 *  Weather - what the server answers and the guide page shows (#305)
 ******************************************************************************/

use crate::core::config::TemperatureUnits;
use serde::{Deserialize, Serialize};

/// Shown wherever a reading is, as Open-Meteo's terms ask.
pub const ATTRIBUTION: &str = "Weather data by Open-Meteo.com";

/// One reading for the configured place.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WeatherReading {
    pub temperature: f64,
    pub units: TemperatureUnits,
    /// WMO weather interpretation code.
    pub code: u16,
    pub description: String,
    pub is_day: bool,
    /// Wind at 10 m, in km/h with Celsius and in mph with Fahrenheit.
    #[serde(default)]
    pub wind_speed: Option<f64>,
    /// Where that wind comes from, in degrees from north.
    #[serde(default)]
    pub wind_direction: Option<f64>,
    pub location: Option<String>,
    /// When the server fetched this reading (RFC 3339).
    pub fetched_at: String,
}

impl WeatherReading {
    /// Temperature for display, such as "12°C".
    pub fn temperature_label(&self) -> String {
        let unit = match self.units {
            TemperatureUnits::Celsius => "C",
            TemperatureUnits::Fahrenheit => "F",
        };
        format!("{}°{unit}", self.temperature.round() as i64)
    }

    /// Wind for display, such as "NW 12 km/h". None without a wind speed.
    pub fn wind_label(&self) -> Option<String> {
        let speed = self.wind_speed?;
        let unit = match self.units {
            TemperatureUnits::Celsius => "km/h",
            TemperatureUnits::Fahrenheit => "mph",
        };
        let speed = format!("{} {unit}", speed.round() as i64);
        Some(match self.wind_direction {
            Some(degrees) => format!("{} {speed}", compass(degrees)),
            None => speed,
        })
    }
}

/// Eight-point compass name for a bearing in degrees from north.
pub fn compass(degrees: f64) -> &'static str {
    const POINTS: [&str; 8] = ["N", "NE", "E", "SE", "S", "SW", "W", "NW"];
    POINTS[((degrees.rem_euclid(360.0) + 22.5) / 45.0) as usize % 8]
}

/// What GET /api/weather answers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WeatherStatus {
    pub enabled: bool,
    pub reading: Option<WeatherReading>,
    pub attribution: String,
}

/// One match of a place search.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Place {
    pub name: String,
    pub region: Option<String>,
    pub country: Option<String>,
    pub latitude: f64,
    pub longitude: f64,
}

impl Place {
    /// Name with region and country, such as "Greenwich, England, United Kingdom".
    pub fn label(&self) -> String {
        let mut parts = vec![self.name.as_str()];
        for part in [self.region.as_deref(), self.country.as_deref()]
            .into_iter()
            .flatten()
        {
            if !part.is_empty() && !parts.contains(&part) {
                parts.push(part);
            }
        }
        parts.join(", ")
    }
}

/// Words for a WMO weather interpretation code, as Open-Meteo documents them.
pub fn describe(code: u16) -> &'static str {
    match code {
        0 => "Clear sky",
        1 => "Mainly clear",
        2 => "Partly cloudy",
        3 => "Overcast",
        45 | 48 => "Fog",
        51 | 53 | 55 => "Drizzle",
        56 | 57 => "Freezing drizzle",
        61 | 63 | 65 => "Rain",
        66 | 67 => "Freezing rain",
        71 | 73 | 75 => "Snow",
        77 => "Snow grains",
        80..=82 => "Rain showers",
        85 | 86 => "Snow showers",
        95 => "Thunderstorm",
        96 | 99 => "Thunderstorm with hail",
        _ => "Unknown",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_place_label_skips_missing_and_repeated_parts() {
        let mut place = Place {
            name: "Greenwich".into(),
            region: Some("England".into()),
            country: Some("United Kingdom".into()),
            latitude: 51.48,
            longitude: 0.0,
        };
        assert_eq!(place.label(), "Greenwich, England, United Kingdom");
        place.region = None;
        assert_eq!(place.label(), "Greenwich, United Kingdom");
        place.region = Some("Greenwich".into());
        assert_eq!(place.label(), "Greenwich, United Kingdom");
    }

    #[test]
    fn test_temperature_label_rounds_and_names_its_unit() {
        let mut reading = WeatherReading {
            temperature: 9.6,
            units: TemperatureUnits::Celsius,
            code: 53,
            description: describe(53).into(),
            is_day: false,
            wind_speed: None,
            wind_direction: None,
            location: None,
            fetched_at: "2026-11-29T01:30:00Z".into(),
        };
        assert_eq!(reading.temperature_label(), "10°C");
        assert_eq!(reading.wind_label(), None);
        reading.wind_speed = Some(11.6);
        assert_eq!(reading.wind_label().as_deref(), Some("12 km/h"));
        reading.wind_direction = Some(315.0);
        assert_eq!(reading.wind_label().as_deref(), Some("NW 12 km/h"));
        reading.units = TemperatureUnits::Fahrenheit;
        reading.temperature = -0.4;
        assert_eq!(reading.temperature_label(), "0°F");
        assert_eq!(reading.wind_label().as_deref(), Some("NW 12 mph"));
    }

    #[test]
    fn test_compass_names_eight_points_and_wraps() {
        assert_eq!(compass(0.0), "N");
        assert_eq!(compass(22.4), "N");
        assert_eq!(compass(22.5), "NE");
        assert_eq!(compass(184.0), "S");
        assert_eq!(compass(337.5), "N");
        assert_eq!(compass(360.0), "N");
        assert_eq!(compass(-45.0), "NW");
    }

    #[test]
    fn test_describe_covers_documented_codes() {
        assert_eq!(describe(0), "Clear sky");
        assert_eq!(describe(53), "Drizzle");
        assert_eq!(describe(81), "Rain showers");
        assert_eq!(describe(99), "Thunderstorm with hail");
        assert_eq!(describe(4), "Unknown");
    }
}
