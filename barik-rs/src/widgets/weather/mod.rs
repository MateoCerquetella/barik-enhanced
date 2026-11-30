//! Current weather from Open-Meteo for the CoreLocation position.

#[cfg(target_os = "macos")]
mod location;

use super::*;
use crate::poll::Poller;
use serde_json::Value;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Swift refetched every 15 minutes.
const REFRESH: Duration = Duration::from_secs(900);
#[cfg(target_os = "macos")]
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone, Debug, PartialEq)]
pub struct WeatherData {
    pub temperature: f64,
    pub weather_code: i64,
    pub humidity: i64,
    pub wind_speed: f64,
    pub hourly_temps: Vec<f64>,
    pub hourly_codes: Vec<i64>,
    pub hourly_times: Vec<String>,
    pub precipitation_probability: i64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    pub weather: Option<WeatherData>,
    /// Reverse-geocoded locality; `None` until geocoding finished or failed.
    pub place: Option<String>,
    pub loading: bool,
    pub error: Option<String>,
}

pub type Coords = Arc<Mutex<Option<(f64, f64)>>>;

pub fn create(_cfg: &Table, _root: &Config) -> Box<dyn Widget> {
    let state = Shared::new(State::default());
    let coords: Coords = Arc::new(Mutex::new(None));
    let (s, c) = (state.clone(), coords.clone());
    let poller = Arc::new(Poller::spawn(
        "weather",
        || REFRESH,
        move || {
            let Some((lat, lon)) = *c.lock().unwrap_or_else(|e| e.into_inner()) else { return };
            s.update(|st| st.loading = true);
            #[cfg(target_os = "macos")]
            let body = crate::http::agent()
                .get(&forecast_url(lat, lon))
                .timeout(REQUEST_TIMEOUT)
                .call()
                .ok()
                .and_then(|r| r.into_string().ok());
            #[cfg(not(target_os = "macos"))]
            let body: Option<String> = {
                let _ = forecast_url(lat, lon);
                None
            };
            let result = match body {
                None => Err("Fetch failed"),
                Some(b) => parse_forecast(&b).ok_or("Parse error"),
            };
            s.update(|st| {
                st.loading = false;
                match result {
                    Ok(w) => {
                        st.weather = Some(w);
                        st.error = None;
                    }
                    Err(e) => st.error = Some(e.into()),
                }
            });
        },
    ));
    #[cfg(target_os = "macos")]
    let location_id = location::start(location::Sink { state: state.clone(), coords, poller: Arc::downgrade(&poller) });
    #[cfg(not(target_os = "macos"))]
    drop(coords);
    Box::new(WeatherWidget {
        state,
        _poller: poller,
        #[cfg(target_os = "macos")]
        location_id,
    })
}

struct WeatherWidget {
    state: Shared<State>,
    _poller: Arc<Poller>,
    #[cfg(target_os = "macos")]
    location_id: u64,
}

impl Drop for WeatherWidget {
    fn drop(&mut self) {
        #[cfg(target_os = "macos")]
        location::stop(self.location_id);
    }
}

impl Widget for WeatherWidget {
    fn view(&self, cx: &Ctx) -> Node {
        bar_item(bar_content(&self.state.lock(), cx.theme), cx).popup_on_tap()
    }

    fn popup(&self, _cx: &Ctx) -> Option<Node> {
        Some(popup_content(&self.state.lock()))
    }
}

pub fn forecast_url(lat: f64, lon: f64) -> String {
    format!(
        "https://api.open-meteo.com/v1/forecast?latitude={lat}&longitude={lon}\
         &current=temperature_2m,weather_code,relative_humidity_2m,wind_speed_10m,precipitation_probability\
         &hourly=temperature_2m,weather_code&timezone=auto&forecast_hours=6"
    )
}

/// Swift `as? Int` on a JSON number: integral values only.
fn as_int(v: &Value) -> Option<i64> {
    v.as_i64().or_else(|| v.as_f64().filter(|f| f.fract() == 0.0).map(|f| f as i64))
}

/// Mirrors the Swift `JSONSerialization` casts: missing current fields read as
/// 0 and an hourly array with any non-matching element reads as empty.
pub fn parse_forecast(body: &str) -> Option<WeatherData> {
    let json: Value = serde_json::from_str(body).ok()?;
    let current = json.get("current")?.as_object()?;
    let f = |k: &str| current.get(k).and_then(Value::as_f64).unwrap_or(0.0);
    let i = |k: &str| current.get(k).and_then(as_int).unwrap_or(0);
    let hourly = json.get("hourly");
    let list = |k: &str| hourly.and_then(|h| h.get(k)).and_then(Value::as_array);
    let hourly_temps = list("temperature_2m")
        .and_then(|a| a.iter().map(Value::as_f64).collect::<Option<Vec<_>>>())
        .unwrap_or_default();
    let hourly_codes =
        list("weather_code").and_then(|a| a.iter().map(as_int).collect::<Option<Vec<_>>>()).unwrap_or_default();
    let hourly_times = list("time")
        .and_then(|a| a.iter().map(|v| v.as_str().map(str::to_owned)).collect::<Option<Vec<_>>>())
        .unwrap_or_default();
    Some(WeatherData {
        temperature: f("temperature_2m"),
        weather_code: i("weather_code"),
        humidity: i("relative_humidity_2m"),
        wind_speed: f("wind_speed_10m"),
        hourly_temps,
        hourly_codes,
        hourly_times,
        precipitation_probability: i("precipitation_probability"),
    })
}

pub fn weather_icon(code: i64) -> &'static str {
    match code {
        0 => "sun.max.fill",
        1 | 2 => "cloud.sun.fill",
        3 => "cloud.fill",
        45 | 48 => "cloud.fog.fill",
        51 | 53 | 55 => "cloud.drizzle.fill",
        56 | 57 => "cloud.sleet.fill",
        61 | 63 | 65 => "cloud.rain.fill",
        66 | 67 => "cloud.sleet.fill",
        71 | 73 | 75 => "cloud.snow.fill",
        77 => "snowflake",
        80..=82 => "cloud.heavyrain.fill",
        85 | 86 => "cloud.snow.fill",
        95 => "cloud.bolt.fill",
        96 | 99 => "cloud.bolt.rain.fill",
        _ => "cloud.fill",
    }
}

pub fn weather_description(code: i64) -> &'static str {
    match code {
        0 => "Clear sky",
        1 => "Mainly clear",
        2 => "Partly cloudy",
        3 => "Overcast",
        45 | 48 => "Foggy",
        51 | 53 | 55 => "Drizzle",
        56 | 57 => "Freezing drizzle",
        61 | 63 | 65 => "Rain",
        66 | 67 => "Freezing rain",
        71 | 73 | 75 => "Snow",
        77 => "Snow grains",
        80..=82 => "Rain showers",
        85 | 86 => "Snow showers",
        95 => "Thunderstorm",
        96 | 99 => "Thunderstorm w/ hail",
        _ => "Unknown",
    }
}

/// "2026-03-21T14:00" -> "2PM".
pub fn format_hour(iso: &str) -> String {
    let parts: Vec<&str> = iso.split('T').collect();
    if parts.len() != 2 {
        return String::new();
    }
    let Ok(hour) = parts[1].split(':').next().unwrap_or("").parse::<i64>() else { return String::new() };
    match hour {
        0 => "12AM".into(),
        h if h < 12 => format!("{h}AM"),
        12 => "12PM".into(),
        h => format!("{}PM", h - 12),
    }
}

/// Swift `Int(temperature)` truncates toward zero.
pub fn degrees(t: f64) -> String {
    format!("{}°", t as i64)
}

/// Stand-in for SwiftUI's `ProgressView`; the host has no spinner.
fn busy_indicator(size: f64) -> Node {
    symbol("ellipsis").size(size)
}

fn bar_content(st: &State, theme: &Theme) -> Node {
    if let Some(w) = &st.weather {
        hstack(
            4.0,
            vec![
                symbol(weather_icon(w.weather_code)).size(14.0).weight(Weight::Medium).color(theme.foreground_outside),
                text(degrees(w.temperature)).size(11.0).weight(Weight::Medium).mono().color(theme.foreground_outside),
            ],
        )
    } else if st.loading {
        busy_indicator(8.0).frame(14.0, 14.0)
    } else {
        symbol("cloud.fill").size(14.0).weight(Weight::Medium).color(theme.icon)
    }
}

fn weather_detail(icon: &str, label: &str, value: String) -> Node {
    vstack(
        4.0,
        vec![
            symbol(icon).size(16.0).color(Color::WHITE.opacity(0.6)),
            text(value).size(13.0).weight(Weight::Medium),
            text(label).size(10.0).color(Color::WHITE.opacity(0.5)),
        ],
    )
    .fill_w(Align::Center)
}

fn popup_content(st: &State) -> Node {
    let dim = Color::WHITE.opacity(0.5);
    let children = if let Some(w) = &st.weather {
        let header = hstack(
            12.0,
            vec![
                symbol(weather_icon(w.weather_code))
                    .size(28.0)
                    .weight(Weight::Medium)
                    .color(Color::WHITE)
                    .frame(36.0, 36.0),
                vstack(
                    2.0,
                    vec![
                        text(st.place.as_deref().unwrap_or("Unknown")).size(13.0).weight(Weight::Semibold),
                        text(weather_description(w.weather_code)).size(11.0).color(Color::WHITE.opacity(0.7)),
                    ],
                )
                .align(Align::Start),
                spacer(),
                text(degrees(w.temperature)).size(36.0).weight(Weight::Light).design(Design::Rounded),
            ],
        );
        let details = hstack(
            20.0,
            vec![
                weather_detail("humidity.fill", "Humidity", format!("{}%", w.humidity)),
                weather_detail("wind", "Wind", format!("{:.0} km/h", w.wind_speed)),
                weather_detail("umbrella.fill", "Precip", format!("{}%", w.precipitation_probability)),
            ],
        );
        let mut v = vec![header, details];
        if !w.hourly_temps.is_empty() {
            let hours = (0..w.hourly_temps.len().min(6))
                .map(|i| {
                    vstack(
                        6.0,
                        vec![
                            text(format_hour(w.hourly_times.get(i).map_or("", String::as_str))).size(10.0).color(dim),
                            symbol(weather_icon(w.hourly_codes.get(i).copied().unwrap_or(0))).size(14.0),
                            text(degrees(w.hourly_temps[i])).size(12.0).weight(Weight::Medium).mono(),
                        ],
                    )
                    .fill_w(Align::Center)
                })
                .collect();
            v.push(vstack(8.0, vec![text("Next Hours").size(11.0).color(dim), hstack(0.0, hours)]).align(Align::Start));
        }
        v
    } else if let Some(err) = &st.error {
        vec![vstack(8.0, vec![symbol("exclamationmark.triangle").size(24.0), text(err.clone()).size(11.0)]).color(dim)]
    } else {
        vec![busy_indicator(13.0).color(dim), text("Loading weather...").size(11.0).color(dim)]
    };
    vstack(20.0, children).pad(25.0).width(300.0).fg(Color::WHITE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::tests::FakeMeasure;

    const SAMPLE: &str = r#"{
        "current": {"temperature_2m": -3.7, "weather_code": 61, "relative_humidity_2m": 82,
                    "wind_speed_10m": 12.4, "precipitation_probability": 40},
        "hourly": {"time": ["2026-03-21T00:00", "2026-03-21T13:00"],
                   "temperature_2m": [-3.2, 4.9], "weather_code": [3, 95]}
    }"#;

    #[test]
    fn parses_open_meteo_response() {
        let w = parse_forecast(SAMPLE).unwrap();
        assert_eq!(w.temperature, -3.7);
        assert_eq!(w.weather_code, 61);
        assert_eq!(w.humidity, 82);
        assert_eq!(w.wind_speed, 12.4);
        assert_eq!(w.precipitation_probability, 40);
        assert_eq!(w.hourly_temps, [-3.2, 4.9]);
        assert_eq!(w.hourly_codes, [3, 95]);
        assert_eq!(w.hourly_times, ["2026-03-21T00:00", "2026-03-21T13:00"]);
    }

    #[test]
    fn missing_fields_default_like_swift_casts() {
        let w =
            parse_forecast(r#"{"current":{"precipitation_probability":null},"hourly":{"temperature_2m":[1.0,null]}}"#)
                .unwrap();
        assert_eq!(w.temperature, 0.0);
        assert_eq!(w.precipitation_probability, 0);
        assert!(w.hourly_temps.is_empty());
        assert!(parse_forecast(r#"{"error":true}"#).is_none());
        assert!(parse_forecast("not json").is_none());
    }

    #[test]
    fn icons_and_descriptions() {
        assert_eq!(weather_icon(0), "sun.max.fill");
        assert_eq!(weather_icon(81), "cloud.heavyrain.fill");
        assert_eq!(weather_icon(99), "cloud.bolt.rain.fill");
        assert_eq!(weather_icon(42), "cloud.fill");
        assert_eq!(weather_description(2), "Partly cloudy");
        assert_eq!(weather_description(67), "Freezing rain");
        assert_eq!(weather_description(42), "Unknown");
    }

    #[test]
    fn hour_and_temperature_formatting() {
        assert_eq!(format_hour("2026-03-21T00:00"), "12AM");
        assert_eq!(format_hour("2026-03-21T09:00"), "9AM");
        assert_eq!(format_hour("2026-03-21T12:00"), "12PM");
        assert_eq!(format_hour("2026-03-21T14:00"), "2PM");
        assert_eq!(format_hour("garbage"), "");
        assert_eq!(degrees(-3.7), "-3°");
        assert_eq!(degrees(-0.4), "0°");
        assert_eq!(degrees(21.9), "21°");
    }

    #[test]
    fn url_carries_coordinates() {
        let u = forecast_url(37.5, -122.25);
        assert!(u.starts_with("https://api.open-meteo.com/v1/forecast?latitude=37.5&longitude=-122.25&current="));
        assert!(u.ends_with("&timezone=auto&forecast_hours=6"));
    }

    fn texts(node: &Node) -> Vec<String> {
        let s = render(node, &FakeMeasure, Size::new(INF, INF), &ScrollOffsets::new(), Color::WHITE);
        s.draws.iter().filter_map(|d| if let Draw::Text { text, .. } = d { Some(text.clone()) } else { None }).collect()
    }

    #[test]
    fn popup_states() {
        let loaded = State { weather: parse_forecast(SAMPLE), place: Some("Paris".into()), ..Default::default() };
        assert_eq!(
            texts(&popup_content(&loaded)),
            [
                "Paris",
                "Rain",
                "-3°",
                "82%",
                "Humidity",
                "12 km/h",
                "Wind",
                "40%",
                "Precip",
                "Next Hours",
                "12AM",
                "-3°",
                "1PM",
                "4°"
            ]
        );
        let failed = State { error: Some("Location unavailable".into()), ..Default::default() };
        assert_eq!(texts(&popup_content(&failed)), ["Location unavailable"]);
        assert_eq!(texts(&popup_content(&State::default())), ["Loading weather..."]);
    }

    #[test]
    fn bar_states() {
        let theme = Theme::new(true);
        let loaded = State { weather: parse_forecast(SAMPLE), ..Default::default() };
        assert_eq!(texts(&bar_content(&loaded, &theme)), ["-3°"]);
        assert!(texts(&bar_content(&State::default(), &theme)).is_empty());
    }
}
