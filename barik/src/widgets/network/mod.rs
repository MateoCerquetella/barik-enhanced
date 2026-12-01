//! Wi-Fi and Ethernet status (Swift `NetworkWidget`, `NetworkPopup`, `NetworkStatusViewModel`).
//!
//! Swift used `NWPathMonitor`, which has no objc2 binding. The path is
//! rebuilt from SystemConfiguration (primary interface, interface kinds) and
//! `getifaddrs` (links that are up with an address), then fed through the
//! same state rules. Wi-Fi details come from CoreWLAN at the Swift 15 s cadence.

mod sample;

use super::*;
use crate::perf::{self, Source};
use crate::poll::Poller;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const WIFI_DETAILS_INTERVAL: Duration = Duration::from_secs(15);
pub const NOT_CONNECTED: &str = "Not connected";
pub const NO_INTERFACE: &str = "No interface";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetState {
    Connected,
    ConnectedWithoutInternet,
    Disconnected,
    NotSupported,
}

impl NetState {
    pub fn label(self) -> &'static str {
        match self {
            NetState::Connected => "Connected",
            NetState::ConnectedWithoutInternet => "No Internet",
            NetState::Disconnected => "Disconnected",
            NetState::NotSupported => "Not Supported",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathStatus {
    Satisfied,
    Unsatisfied,
}

/// The parts of an `NWPath` the Swift view model read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Path {
    pub status: PathStatus,
    pub wifi_available: bool,
    pub ethernet_available: bool,
    pub uses_wifi: bool,
    pub uses_ethernet: bool,
}

pub fn wifi_state(p: &Path) -> NetState {
    if !p.wifi_available {
        return NetState::NotSupported;
    }
    if !p.uses_wifi {
        return NetState::Disconnected;
    }
    match p.status {
        PathStatus::Satisfied => NetState::Connected,
        PathStatus::Unsatisfied => NetState::ConnectedWithoutInternet,
    }
}

pub fn ethernet_state(p: &Path) -> NetState {
    if !p.ethernet_available {
        return NetState::NotSupported;
    }
    if !p.uses_ethernet {
        return NetState::Disconnected;
    }
    match p.status {
        PathStatus::Satisfied => NetState::Connected,
        PathStatus::Unsatisfied => NetState::Disconnected,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WifiInfo {
    pub ssid: String,
    pub rssi: i64,
    pub noise: i64,
    pub channel: String,
}

impl WifiInfo {
    /// Swift initial values, before the first CoreWLAN read.
    fn initial() -> WifiInfo {
        WifiInfo { ssid: NOT_CONNECTED.into(), rssi: 0, noise: 0, channel: "N/A".into() }
    }

    /// The Wi-Fi interface is missing (Wi-Fi off or no hardware).
    pub fn no_interface() -> WifiInfo {
        WifiInfo { ssid: NO_INTERFACE.into(), rssi: 0, noise: 0, channel: "N/A".into() }
    }

    fn has_link(&self) -> bool {
        self.ssid != NOT_CONNECTED && self.ssid != NO_INTERFACE
    }

    pub fn signal_strength(&self) -> &'static str {
        if !self.has_link() {
            "Unknown"
        } else if self.rssi >= -50 {
            "High"
        } else if self.rssi >= -70 {
            "Medium"
        } else {
            "Low"
        }
    }
}

/// `CWChannelBand` raw value to the Swift label.
pub fn channel_text(number: i64, band: i64) -> String {
    let band = match band {
        1 => "2GHz",
        2 => "5GHz",
        3 => "6GHz",
        _ => "unknown",
    };
    format!("{number} ({band})")
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Tint {
    /// Theme `foreground_outside`.
    Outside,
    /// SwiftUI `.primary`.
    Primary,
    Fixed(Color),
}

fn wifi_bar_icon(state: NetState, ssid: &str) -> (&'static str, Tint) {
    if ssid == NOT_CONNECTED {
        return ("wifi.slash", Tint::Fixed(Color::RED));
    }
    match state {
        NetState::Connected => ("wifi", Tint::Outside),
        NetState::ConnectedWithoutInternet => ("wifi.exclamationmark", Tint::Fixed(Color::YELLOW)),
        NetState::Disconnected => ("wifi.slash", Tint::Fixed(Color::GRAY)),
        NetState::NotSupported => ("wifi.exclamationmark", Tint::Fixed(Color::GRAY)),
    }
}

fn ethernet_bar_icon(state: NetState) -> (&'static str, Tint) {
    match state {
        NetState::Connected => ("network", Tint::Primary),
        NetState::ConnectedWithoutInternet => ("network", Tint::Fixed(Color::YELLOW)),
        NetState::Disconnected => ("network.slash", Tint::Fixed(Color::RED)),
        NetState::NotSupported => ("questionmark.circle", Tint::Fixed(Color::GRAY)),
    }
}

/// Symbol and circle color (at 0.8 opacity) for the popup.
fn wifi_popup_icon(state: NetState, ssid: &str) -> (&'static str, Color) {
    if ssid == NOT_CONNECTED {
        return ("wifi.slash", Color::RED);
    }
    match state {
        NetState::Connected => ("wifi", Color::BLUE),
        NetState::ConnectedWithoutInternet => ("wifi.exclamationmark", Color::YELLOW),
        NetState::Disconnected => ("wifi.slash", Color::GRAY),
        NetState::NotSupported => ("wifi.exclamationmark", Color::GRAY),
    }
}

fn ethernet_popup_icon(state: NetState) -> (&'static str, Color) {
    match state {
        NetState::Connected => ("network", Color::BLUE),
        NetState::ConnectedWithoutInternet => ("network", Color::YELLOW),
        NetState::Disconnected => ("network.slash", Color::GRAY),
        NetState::NotSupported => ("questionmark.circle", Color::GRAY),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Status {
    wifi: NetState,
    ethernet: NetState,
    info: WifiInfo,
}

impl Default for Status {
    fn default() -> Self {
        Status { wifi: NetState::Disconnected, ethernet: NetState::Disconnected, info: WifiInfo::initial() }
    }
}

pub fn create(_cfg: &Table, _root: &Config) -> Box<dyn Widget> {
    sample::request_location_access();
    let state = Shared::new(Status::default());
    let force_wifi = Arc::new(AtomicBool::new(true));
    let (s, force) = (state.clone(), force_wifi.clone());
    let mut last_wifi: Option<Instant> = None;
    let poller = Poller::spawn(
        "network",
        || perf::interval(Source::Network),
        move || {
            let path = sample::path();
            let (wifi, ethernet) = (wifi_state(&path), ethernet_state(&path));
            let changed = {
                let cur = s.lock();
                cur.wifi != wifi || cur.ethernet != ethernet
            };
            // A path change usually means a new SSID, so refresh details right away.
            let refresh_wifi = force.swap(false, Ordering::AcqRel)
                || changed
                || last_wifi.is_none_or(|t| t.elapsed() >= WIFI_DETAILS_INTERVAL);
            let info = if refresh_wifi {
                last_wifi = Some(Instant::now());
                sample::wifi_info()
            } else {
                s.lock().info.clone()
            };
            s.set(Status { wifi, ethernet, info });
        },
    );
    Box::new(NetworkWidget { state, force_wifi, poller })
}

struct NetworkWidget {
    state: Shared<Status>,
    force_wifi: Arc<AtomicBool>,
    poller: Poller,
}

impl Widget for NetworkWidget {
    fn view(&self, cx: &Ctx) -> Node {
        let s = self.state.lock();
        let tint = |t: Tint| match t {
            Tint::Outside => cx.theme.foreground_outside,
            Tint::Primary => cx.theme.foreground,
            Tint::Fixed(c) => c,
        };
        let mut icons = Vec::new();
        if s.wifi != NetState::NotSupported {
            let (name, t) = wifi_bar_icon(s.wifi, &s.info.ssid);
            icons.push(symbol(name).size(15.0).color(tint(t)));
        }
        if s.ethernet != NetState::NotSupported {
            let (name, t) = ethernet_bar_icon(s.ethernet);
            icons.push(symbol(name).size(15.0).color(tint(t)));
        }
        bar_item(hstack(15.0, icons), cx).popup_on_tap()
    }

    fn popup(&self, _cx: &Ctx) -> Option<Node> {
        Some(popup_content(&self.state.lock()))
    }

    fn popup_visibility(&mut self, open: bool) {
        if open {
            self.force_wifi.store(true, Ordering::Release);
            self.poller.poke();
        }
    }
}

fn badge_icon(name: &str, bg: Color) -> Node {
    symbol(name).pad(8.0).bg(bg.opacity(0.8), Shape::Circle)
}

fn popup_content(s: &Status) -> Node {
    let mut rows = Vec::new();
    if s.wifi != NetState::NotSupported {
        let (name, bg) = wifi_popup_icon(s.wifi, &s.info.ssid);
        rows.push(hstack(
            8.0,
            vec![
                badge_icon(name, bg).color(Color::WHITE),
                text(s.info.ssid.as_str()).size(13.0).weight(Weight::Semibold).color(Color::WHITE),
            ],
        ));
        if s.info.has_link() {
            rows.push(
                vstack(
                    4.0,
                    vec![
                        text(format!("Signal strength: {}", s.info.signal_strength())).size(11.0),
                        text(format!("RSSI: {}", s.info.rssi)).size(11.0),
                        text(format!("Noise: {}", s.info.noise)).size(11.0),
                        text(format!("Channel: {}", s.info.channel)).size(11.0),
                    ],
                )
                .align(Align::Start),
            );
        }
    }
    if s.ethernet != NetState::NotSupported {
        let (name, bg) = ethernet_popup_icon(s.ethernet);
        rows.push(hstack(
            8.0,
            vec![
                badge_icon(name, bg),
                text(format!("Ethernet: {}", s.ethernet.label()))
                    .size(13.0)
                    .weight(Weight::Semibold)
                    .color(Color::WHITE),
            ],
        ));
    }
    vstack(16.0, rows).align(Align::Start).pad(25.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::tests::FakeMeasure;
    use crate::ui::{render, Draw, ScrollOffsets, Size};

    fn path(status: PathStatus, wifi: (bool, bool), eth: (bool, bool)) -> Path {
        Path { status, wifi_available: wifi.0, uses_wifi: wifi.1, ethernet_available: eth.0, uses_ethernet: eth.1 }
    }

    #[test]
    fn wifi_state_follows_path_rules() {
        use PathStatus::*;
        assert_eq!(wifi_state(&path(Satisfied, (false, false), (true, true))), NetState::NotSupported);
        assert_eq!(wifi_state(&path(Satisfied, (true, false), (true, true))), NetState::Disconnected);
        assert_eq!(wifi_state(&path(Satisfied, (true, true), (false, false))), NetState::Connected);
        assert_eq!(wifi_state(&path(Unsatisfied, (true, true), (false, false))), NetState::ConnectedWithoutInternet);
    }

    #[test]
    fn ethernet_state_follows_path_rules() {
        use PathStatus::*;
        assert_eq!(ethernet_state(&path(Satisfied, (true, true), (false, false))), NetState::NotSupported);
        assert_eq!(ethernet_state(&path(Satisfied, (true, true), (true, false))), NetState::Disconnected);
        assert_eq!(ethernet_state(&path(Satisfied, (false, false), (true, true))), NetState::Connected);
        assert_eq!(ethernet_state(&path(Unsatisfied, (false, false), (true, true))), NetState::Disconnected);
    }

    #[test]
    fn signal_strength_thresholds() {
        let info = |ssid: &str, rssi| WifiInfo { ssid: ssid.into(), rssi, noise: -90, channel: "N/A".into() };
        assert_eq!(info("Home", -50).signal_strength(), "High");
        assert_eq!(info("Home", -51).signal_strength(), "Medium");
        assert_eq!(info("Home", -70).signal_strength(), "Medium");
        assert_eq!(info("Home", -71).signal_strength(), "Low");
        assert_eq!(info(NOT_CONNECTED, -40).signal_strength(), "Unknown");
        assert_eq!(info(NO_INTERFACE, -40).signal_strength(), "Unknown");
    }

    #[test]
    fn channel_labels() {
        assert_eq!(channel_text(36, 2), "36 (5GHz)");
        assert_eq!(channel_text(6, 1), "6 (2GHz)");
        assert_eq!(channel_text(37, 3), "37 (6GHz)");
        assert_eq!(channel_text(1, 0), "1 (unknown)");
        assert_eq!(channel_text(1, 9), "1 (unknown)");
    }

    #[test]
    fn bar_icons_match_swift() {
        assert_eq!(wifi_bar_icon(NetState::Connected, "Home"), ("wifi", Tint::Outside));
        assert_eq!(wifi_bar_icon(NetState::Connected, NOT_CONNECTED), ("wifi.slash", Tint::Fixed(Color::RED)));
        assert_eq!(
            wifi_bar_icon(NetState::ConnectedWithoutInternet, "Home"),
            ("wifi.exclamationmark", Tint::Fixed(Color::YELLOW))
        );
        assert_eq!(wifi_bar_icon(NetState::Disconnected, NO_INTERFACE), ("wifi.slash", Tint::Fixed(Color::GRAY)));
        assert_eq!(ethernet_bar_icon(NetState::Connected), ("network", Tint::Primary));
        assert_eq!(ethernet_bar_icon(NetState::Disconnected), ("network.slash", Tint::Fixed(Color::RED)));
        assert_eq!(ethernet_popup_icon(NetState::Disconnected), ("network.slash", Color::GRAY));
        assert_eq!(wifi_popup_icon(NetState::Connected, "Home"), ("wifi", Color::BLUE));
    }

    fn texts(node: &Node) -> Vec<String> {
        let scene = render(node, &FakeMeasure, Size::new(INF, INF), &ScrollOffsets::new(), Color::WHITE);
        scene
            .draws
            .iter()
            .filter_map(|d| match d {
                Draw::Text { text, .. } | Draw::Symbol { name: text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn popup_shows_details_only_with_a_link() {
        let connected = Status {
            wifi: NetState::Connected,
            ethernet: NetState::Disconnected,
            info: WifiInfo { ssid: "Home".into(), rssi: -60, noise: -92, channel: channel_text(36, 2) },
        };
        assert_eq!(
            texts(&popup_content(&connected)),
            vec![
                "wifi",
                "Home",
                "Signal strength: Medium",
                "RSSI: -60",
                "Noise: -92",
                "Channel: 36 (5GHz)",
                "network.slash",
                "Ethernet: Disconnected",
            ]
        );
        let off = Status { wifi: NetState::Disconnected, ethernet: NetState::NotSupported, info: WifiInfo::initial() };
        assert_eq!(texts(&popup_content(&off)), vec!["wifi.slash", NOT_CONNECTED]);
    }
}
