//! WireGuard settings, states and selection rules (Swift `WireGuardModels`).

use crate::config;
use crate::theme::{rgba, Color};
use std::collections::HashSet;
use std::net::{IpAddr, Ipv6Addr};
use std::time::SystemTime;
use toml::{Table, Value};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TunnelState {
    Connected,
    Disconnected,
    Connecting,
    Disconnecting,
    Unknown,
}

impl TunnelState {
    pub fn display_name(self) -> &'static str {
        match self {
            TunnelState::Connected => "Connected",
            TunnelState::Disconnected => "Disconnected",
            TunnelState::Connecting => "Connecting",
            TunnelState::Disconnecting => "Disconnecting",
            TunnelState::Unknown => "Unknown",
        }
    }

    fn is_active(self) -> bool {
        matches!(self, TunnelState::Connected | TunnelState::Connecting | TunnelState::Disconnecting)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ProbeState {
    Reachable,
    Unreachable,
    #[default]
    Unknown,
}

impl ProbeState {
    pub fn display_name(self) -> &'static str {
        match self {
            ProbeState::Reachable => "Reachable",
            ProbeState::Unreachable => "Unreachable",
            ProbeState::Unknown => "Unknown",
        }
    }

    pub fn color(self) -> Color {
        match self {
            ProbeState::Reachable => Color::GREEN,
            ProbeState::Unreachable => Color::ORANGE,
            ProbeState::Unknown => Color::GRAY,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HealthStatus {
    Healthy,
    Degraded,
    Disconnected,
    Checking,
}

impl HealthStatus {
    pub fn resolve(tunnel: TunnelState, gateway: ProbeState, is_checking: bool) -> HealthStatus {
        if is_checking {
            return HealthStatus::Checking;
        }
        match tunnel {
            TunnelState::Connected => match gateway {
                ProbeState::Reachable => HealthStatus::Healthy,
                ProbeState::Unreachable => HealthStatus::Degraded,
                ProbeState::Unknown => HealthStatus::Checking,
            },
            TunnelState::Disconnected => HealthStatus::Disconnected,
            TunnelState::Connecting | TunnelState::Disconnecting | TunnelState::Unknown => HealthStatus::Checking,
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            HealthStatus::Healthy => "Healthy",
            HealthStatus::Degraded => "Degraded",
            HealthStatus::Disconnected => "Disconnected",
            HealthStatus::Checking => "Checking",
        }
    }

    pub fn compact_label(self) -> &'static str {
        match self {
            HealthStatus::Healthy => "UP",
            HealthStatus::Degraded => "PROBE",
            HealthStatus::Disconnected => "OFF",
            HealthStatus::Checking => "CHECK",
        }
    }

    pub fn color(self) -> Color {
        match self {
            HealthStatus::Healthy => Color::GREEN,
            HealthStatus::Degraded => Color::ORANGE,
            HealthStatus::Disconnected => Color::GRAY,
            HealthStatus::Checking => Color::YELLOW,
        }
    }
}

/// Swift `WireGuardPalette.accent`.
pub const ACCENT: Color = rgba(0.30, 0.78, 0.92, 1.0);

/// `inet_pton(AF_INET)` or `inet_pton(AF_INET6)` accepts it.
pub fn is_valid_ip(s: &str) -> bool {
    s.parse::<IpAddr>().is_ok()
}

pub fn is_ipv6(s: &str) -> bool {
    s.parse::<Ipv6Addr>().is_ok()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Peer {
    pub name: String,
    pub address: String,
}

impl Peer {
    pub fn new(name: &str, address: &str) -> Peer {
        Peer { name: name.into(), address: address.into() }
    }

    fn id(&self) -> String {
        format!("{}={}", self.name, self.address)
    }

    /// `"Name=address"`, split at the first `=`.
    pub fn parse(value: &str) -> Option<Peer> {
        let (name, address) = value.split_once('=')?;
        let (name, address) = (name.trim(), address.trim());
        if name.is_empty() || !is_valid_ip(address) {
            return None;
        }
        Some(Peer::new(name, address))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    pub name: String,
    pub tunnel_name: String,
    pub gateway: String,
    pub peers: Vec<Peer>,
}

impl Profile {
    #[cfg(test)]
    pub fn new(name: &str, tunnel_name: &str, gateway: &str, peers: Vec<Peer>) -> Profile {
        Profile { name: name.into(), tunnel_name: tunnel_name.into(), gateway: gateway.into(), peers }
    }

    /// Profiles are identified by tunnel name.
    pub fn id(&self) -> &str {
        &self.tunnel_name
    }

    /// An inline `profiles` entry. Every field is required and every peer must parse.
    pub fn parse(t: &Table) -> Option<Profile> {
        let name = nonempty(t.get("name"))?;
        let tunnel_name = nonempty(t.get("tunnel-name"))?;
        let gateway = nonempty(t.get("gateway")).filter(|g| is_valid_ip(g))?;
        let peers = t.get("peers")?.as_array()?;
        if !peers.iter().all(|v| v.as_str().and_then(Peer::parse).is_some()) {
            return None;
        }
        Some(Profile { name, tunnel_name, gateway, peers: parsed_peers(t.get("peers")) })
    }
}

fn nonempty(v: Option<&Value>) -> Option<String> {
    let s = v?.as_str()?.trim();
    (!s.is_empty()).then(|| s.to_owned())
}

fn parsed_peers(v: Option<&Value>) -> Vec<Peer> {
    let mut seen = HashSet::new();
    v.and_then(Value::as_array)
        .map(|a| a.as_slice())
        .unwrap_or_default()
        .iter()
        .filter_map(Value::as_str)
        .filter_map(Peer::parse)
        .filter(|p| seen.insert(p.id()))
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    /// Never empty.
    pub profiles: Vec<Profile>,
    /// Seconds, clamped to `MIN_REFRESH...MAX_REFRESH`.
    pub refresh_interval: i64,
}

pub const DEFAULT_TUNNEL_NAME: &str = "Example WireGuard";
pub const DEFAULT_GATEWAY: &str = "192.0.2.1";
pub const DEFAULT_REFRESH: i64 = 30;
pub const MIN_REFRESH: i64 = 10;
pub const MAX_REFRESH: i64 = 600;

impl Settings {
    pub fn from_config(cfg: &Table) -> Settings {
        let tunnel_name = nonempty(cfg.get("tunnel-name")).unwrap_or_else(|| DEFAULT_TUNNEL_NAME.into());
        let gateway = nonempty(cfg.get("gateway")).filter(|g| is_valid_ip(g)).unwrap_or_else(|| DEFAULT_GATEWAY.into());

        let mut seen = HashSet::new();
        let configured: Vec<Profile> = cfg
            .get("profiles")
            .and_then(Value::as_array)
            .map(|a| a.as_slice())
            .unwrap_or_default()
            .iter()
            .filter_map(Value::as_table)
            .filter_map(Profile::parse)
            .filter(|p| seen.insert(p.tunnel_name.clone()))
            .collect();

        let profiles = if configured.is_empty() {
            vec![Profile { name: tunnel_name.clone(), tunnel_name, gateway, peers: parsed_peers(cfg.get("peers")) }]
        } else {
            configured
        };
        Settings::new(profiles, config::get_i64(cfg, "refresh-interval").unwrap_or(DEFAULT_REFRESH))
    }

    pub fn new(profiles: Vec<Profile>, refresh_interval: i64) -> Settings {
        assert!(!profiles.is_empty());
        Settings { profiles, refresh_interval: refresh_interval.clamp(MIN_REFRESH, MAX_REFRESH) }
    }

    pub fn profile(&self, tunnel_name: &str) -> Option<&Profile> {
        self.profiles.iter().find(|p| p.tunnel_name == tunnel_name)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeerProbe {
    pub peer: Peer,
    pub state: ProbeState,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileState {
    pub profile: Profile,
    pub state: TunnelState,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub active_profile: Option<Profile>,
    pub profile_states: Vec<ProfileState>,
    pub gateway_probe: ProbeState,
    pub peer_probes: Vec<PeerProbe>,
    pub checked_at: Option<SystemTime>,
}

impl Snapshot {
    pub fn tunnel_state(&self) -> TunnelState {
        let active = self.active_profile.as_ref().map(Profile::id);
        self.state_of(active)
    }

    pub fn state_of(&self, tunnel: Option<&str>) -> TunnelState {
        self.profile_states.iter().find(|s| Some(s.profile.id()) == tunnel).map_or(TunnelState::Unknown, |s| s.state)
    }

    pub fn peer_probe(&self, peer: &Peer) -> ProbeState {
        self.peer_probes.iter().find(|p| &p.peer == peer).map_or(ProbeState::Unknown, |p| p.state)
    }

    /// Swift `WireGuardManager.healthStatus(for:)`.
    pub fn health(&self) -> HealthStatus {
        if self.checked_at.is_none() {
            return HealthStatus::Checking;
        }
        HealthStatus::resolve(self.tunnel_state(), self.gateway_probe, false)
    }

    /// Swift `WireGuardManager.activeProfile(for:)`.
    pub fn active_or_first<'a>(&'a self, settings: &'a Settings) -> &'a Profile {
        self.active_profile.as_ref().unwrap_or(&settings.profiles[0])
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProfileAction {
    Connect,
    Switch,
    Disconnect,
}

impl ProfileAction {
    pub fn resolve(profile: &Profile, state: TunnelState, states: &[ProfileState]) -> ProfileAction {
        if state.is_active() {
            return ProfileAction::Disconnect;
        }
        if states.iter().any(|s| s.profile.id() != profile.id() && s.state.is_active()) {
            ProfileAction::Switch
        } else {
            ProfileAction::Connect
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            ProfileAction::Connect => "Connect",
            ProfileAction::Switch => "Switch",
            ProfileAction::Disconnect => "Disconnect",
        }
    }

    pub fn system_image(self) -> &'static str {
        if self == ProfileAction::Disconnect {
            "stop.circle"
        } else {
            "play.circle"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(src: &str) -> Table {
        src.parse().unwrap()
    }

    #[test]
    fn settings_parse_peers_and_clamp_refresh_interval() {
        let s = Settings::from_config(&cfg(r#"
            tunnel-name = "  Office Tunnel  "
            gateway = " 192.0.2.1 "
            refresh-interval = 2
            peers = [" Router = 198.51.100.10 ", "Node=2001:db8::20", "missing separator",
                     "Bad Address=not-an-ip", "Router=198.51.100.10"]
        "#));
        assert_eq!(s.profiles.len(), 1);
        assert_eq!(s.profiles[0].name, "Office Tunnel");
        assert_eq!(s.profiles[0].tunnel_name, "Office Tunnel");
        assert_eq!(s.profiles[0].gateway, "192.0.2.1");
        assert_eq!(s.refresh_interval, MIN_REFRESH);
        assert_eq!(s.profiles[0].peers, vec![Peer::new("Router", "198.51.100.10"), Peer::new("Node", "2001:db8::20")]);
    }

    #[test]
    fn settings_use_safe_defaults_and_upper_clamp() {
        let s = Settings::from_config(&cfg(r#"
            tunnel-name = "  "
            gateway = "not-an-ip"
            refresh-interval = 50000
        "#));
        assert_eq!(s.profiles[0].tunnel_name, DEFAULT_TUNNEL_NAME);
        assert_eq!(s.profiles[0].gateway, DEFAULT_GATEWAY);
        assert_eq!(s.refresh_interval, MAX_REFRESH);
        assert!(s.profiles[0].peers.is_empty());
    }

    #[test]
    fn empty_config_uses_defaults() {
        let s = Settings::from_config(&Table::new());
        assert_eq!(s.profiles, vec![Profile::new(DEFAULT_TUNNEL_NAME, DEFAULT_TUNNEL_NAME, DEFAULT_GATEWAY, vec![])]);
        assert_eq!(s.refresh_interval, 30);
    }

    #[test]
    fn legacy_config_creates_one_equivalent_profile() {
        let s = Settings::from_config(&cfg(r#"
            tunnel-name = "Office Tunnel"
            gateway = "192.0.2.1"
            refresh-interval = 60
            peers = ["Router=192.0.2.1", "Node=198.51.100.10"]
        "#));
        assert_eq!(
            s.profiles,
            vec![Profile::new(
                "Office Tunnel",
                "Office Tunnel",
                "192.0.2.1",
                vec![Peer::new("Router", "192.0.2.1"), Peer::new("Node", "198.51.100.10")]
            )]
        );
        assert_eq!(s.refresh_interval, 60);
    }

    #[test]
    fn inline_profiles_parse_in_order_and_replace_legacy_values() {
        let s = Settings::from_config(&cfg(r#"
            tunnel-name = "Legacy"
            gateway = "203.0.113.1"
            refresh-interval = 60
            profiles = [
              { name = "Office", tunnel-name = "office-tunnel", gateway = "192.0.2.1", peers = ["Node=192.0.2.2"] },
              { name = "Backup", tunnel-name = "backup-tunnel", gateway = "198.51.100.1", peers = ["Phone=198.51.100.2"] },
            ]
        "#));
        assert_eq!(
            s.profiles,
            vec![
                Profile::new("Office", "office-tunnel", "192.0.2.1", vec![Peer::new("Node", "192.0.2.2")]),
                Profile::new("Backup", "backup-tunnel", "198.51.100.1", vec![Peer::new("Phone", "198.51.100.2")]),
            ]
        );
        assert_eq!(s.refresh_interval, 60);
    }

    #[test]
    fn profiles_trim_validate_and_deduplicate_tunnel_names() {
        let s = Settings::from_config(&cfg(r#"
            profiles = [
              "not a profile",
              { name = " Office ", tunnel-name = " office-tunnel ", gateway = "not-an-ip", peers = [] },
              { name = " Office ", tunnel-name = " office-tunnel ", gateway = " 192.0.2.1 ", peers = "Node=192.0.2.2" },
              { name = " Office ", tunnel-name = " office-tunnel ", gateway = " 192.0.2.1 ", peers = ["Bad=not-an-ip"] },
              { name = " Office ", tunnel-name = " office-tunnel ", gateway = " 192.0.2.1 ", peers = [" Node = 192.0.2.2 ", "Node=192.0.2.2"] },
              { name = "Duplicate", tunnel-name = " office-tunnel ", gateway = " 192.0.2.1 ", peers = [" Node = 192.0.2.2 ", "Node=192.0.2.2"] },
            ]
        "#));
        assert_eq!(
            s.profiles,
            vec![Profile::new("Office", "office-tunnel", "192.0.2.1", vec![Peer::new("Node", "192.0.2.2")])]
        );
    }

    #[test]
    fn unusable_profiles_fall_back_to_legacy_settings() {
        let legacy = r#"
            tunnel-name = "Legacy"
            gateway = "192.0.2.1"
            peers = ["Node=192.0.2.2"]
        "#;
        let expected = Settings::from_config(&cfg(legacy));
        assert_eq!(expected.profiles[0].tunnel_name, "Legacy");
        for profiles in ["profiles = []", "profiles = \"invalid\"", "profiles = [{ name = \"Missing fields\" }]"] {
            assert_eq!(Settings::from_config(&cfg(&format!("{legacy}\n{profiles}"))), expected);
        }
    }

    #[test]
    fn float_refresh_interval_is_ignored_like_swift_int_value() {
        let s = Settings::from_config(&cfg("refresh-interval = 45.0"));
        assert_eq!(s.refresh_interval, DEFAULT_REFRESH);
    }

    #[test]
    fn compact_labels_contain_only_exact_status() {
        assert_eq!(HealthStatus::Healthy.compact_label(), "UP");
        assert_eq!(HealthStatus::Disconnected.compact_label(), "OFF");
        assert_eq!(HealthStatus::Degraded.compact_label(), "PROBE");
        assert_eq!(HealthStatus::Checking.compact_label(), "CHECK");
    }

    #[test]
    fn health_state_matrix() {
        use HealthStatus as H;
        use ProbeState as P;
        use TunnelState as T;
        assert_eq!(H::resolve(T::Connected, P::Reachable, false), H::Healthy);
        assert_eq!(H::resolve(T::Connected, P::Unreachable, false), H::Degraded);
        assert_eq!(H::resolve(T::Disconnected, P::Unknown, false), H::Disconnected);
        assert_eq!(H::resolve(T::Connected, P::Reachable, true), H::Checking);
        assert_eq!(H::resolve(T::Unknown, P::Unknown, false), H::Checking);
        assert_eq!(H::resolve(T::Disconnecting, P::Reachable, false), H::Checking);
        assert_eq!(H::resolve(T::Connected, P::Unknown, false), H::Checking);
    }

    #[test]
    fn peer_parse_and_ip_validation() {
        assert_eq!(Peer::parse("a=b=1.2.3.4"), None);
        assert_eq!(Peer::parse(" =1.2.3.4"), None);
        assert_eq!(Peer::parse("x=::1"), Some(Peer::new("x", "::1")));
        assert!(is_valid_ip("::ffff:192.0.2.1"));
        assert!(!is_valid_ip("192.0.2"));
        assert!(!is_valid_ip("fe80::1%en0"));
        assert!(is_ipv6("2001:db8::20"));
        assert!(!is_ipv6("192.0.2.1"));
    }

    #[test]
    fn popup_action_switches_only_when_another_profile_is_active() {
        let office = Profile::new("Office", "office-tunnel", "192.0.2.1", vec![]);
        let backup = Profile::new("Backup", "backup-tunnel", "192.0.2.1", vec![]);
        let ps = |a, b| {
            vec![ProfileState { profile: office.clone(), state: a }, ProfileState { profile: backup.clone(), state: b }]
        };
        assert_eq!(
            ProfileAction::resolve(
                &backup,
                TunnelState::Disconnected,
                &ps(TunnelState::Connected, TunnelState::Disconnected)
            ),
            ProfileAction::Switch
        );
        assert_eq!(
            ProfileAction::resolve(
                &backup,
                TunnelState::Disconnected,
                &ps(TunnelState::Disconnected, TunnelState::Disconnected)
            ),
            ProfileAction::Connect
        );
        assert_eq!(ProfileAction::resolve(&office, TunnelState::Connected, &[]), ProfileAction::Disconnect);
        assert_eq!(ProfileAction::Disconnect.system_image(), "stop.circle");
        assert_eq!(ProfileAction::Switch.system_image(), "play.circle");
    }

    #[test]
    fn snapshot_health_requires_a_completed_check() {
        let p = Profile::new("A", "a", "192.0.2.1", vec![]);
        let mut snap = Snapshot {
            active_profile: Some(p.clone()),
            profile_states: vec![ProfileState { profile: p, state: TunnelState::Connected }],
            gateway_probe: ProbeState::Reachable,
            ..Default::default()
        };
        assert_eq!(snap.health(), HealthStatus::Checking);
        snap.checked_at = Some(SystemTime::UNIX_EPOCH);
        assert_eq!(snap.health(), HealthStatus::Healthy);
    }
}
