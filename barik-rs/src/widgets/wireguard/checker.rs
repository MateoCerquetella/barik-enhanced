//! Tunnel status, ICMP probes and tunnel control (Swift `WireGuardCommandRunner`).
//!
//! Everything here blocks and runs on the widget's poller thread only, so a
//! status query, a probe and a connect/disconnect can never overlap.

use super::model::*;
use crate::cmd;
use std::time::{Duration, SystemTime};

/// Swift `ProcessWireGuardCommandRunner` default timeout.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(4);
const SCUTIL: &str = "/usr/sbin/scutil";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CmdResult {
    pub status: i32,
    pub stdout: String,
}

pub trait Runner {
    /// `None` when the program could not start or timed out.
    fn run(&self, exe: &str, args: &[&str]) -> Option<CmdResult>;
}

pub struct SystemRunner;

impl Runner for SystemRunner {
    fn run(&self, exe: &str, args: &[&str]) -> Option<CmdResult> {
        let out = cmd::run(exe, args, COMMAND_TIMEOUT).ok()?;
        Some(CmdResult { status: out.status, stdout: out.stdout_str() })
    }
}

pub trait StatusProvider {
    fn status(&self, tunnel_name: &str) -> TunnelState;
}

pub trait Probe {
    fn probe(&self, address: &str) -> ProbeState;
}

/// First non-empty line of `scutil --nc status <name>`.
pub fn parse_scutil_status(result: Option<&CmdResult>) -> TunnelState {
    let Some(r) = result.filter(|r| r.status == 0) else {
        return TunnelState::Unknown;
    };
    let first = r.stdout.lines().map(str::trim).find(|l| !l.is_empty()).map(str::to_lowercase);
    match first.as_deref() {
        Some("connected") => TunnelState::Connected,
        Some("connecting") => TunnelState::Connecting,
        Some("disconnecting") => TunnelState::Disconnecting,
        Some("disconnected") => TunnelState::Disconnected,
        _ => TunnelState::Unknown,
    }
}

/// SystemConfiguration first (the official WireGuard NetworkExtension
/// service), `scutil --nc status` when the service cannot be enumerated.
pub struct SystemStatus<'a>(pub &'a dyn Runner);

impl StatusProvider for SystemStatus<'_> {
    fn status(&self, tunnel_name: &str) -> TunnelState {
        if let Some(s) = sc::status(tunnel_name) {
            return s;
        }
        parse_scutil_status(self.0.run(SCUTIL, &["--nc", "status", tunnel_name]).as_ref())
    }
}

pub struct SystemProbe<'a>(pub &'a dyn Runner);

impl Probe for SystemProbe<'_> {
    fn probe(&self, address: &str) -> ProbeState {
        if !is_valid_ip(address) {
            return ProbeState::Unknown;
        }
        let result = if is_ipv6(address) {
            self.0.run("/sbin/ping6", &["-n", "-c", "1", address])
        } else {
            self.0.run("/sbin/ping", &["-n", "-c", "1", "-W", "1000", address])
        };
        match result {
            None => ProbeState::Unknown,
            Some(r) if r.status == 0 => ProbeState::Reachable,
            Some(_) => ProbeState::Unreachable,
        }
    }
}

/// Queries every profile, then probes only the selected one, and only when
/// it is connected. The first connected profile wins, then `preferred`,
/// then the first profile.
pub fn check(
    settings: &Settings,
    preferred: Option<&Profile>,
    status: &dyn StatusProvider,
    probe: &dyn Probe,
    now: SystemTime,
) -> Snapshot {
    let profile_states: Vec<ProfileState> = settings
        .profiles
        .iter()
        .map(|p| ProfileState { profile: p.clone(), state: status.status(&p.tunnel_name) })
        .collect();
    let selected = profile_states
        .iter()
        .find(|s| s.state == TunnelState::Connected)
        .or_else(|| profile_states.iter().find(|s| Some(s.profile.id()) == preferred.map(Profile::id)))
        .unwrap_or(&profile_states[0]);
    let profile = selected.profile.clone();

    if selected.state != TunnelState::Connected {
        let peer_probes =
            profile.peers.iter().map(|p| PeerProbe { peer: p.clone(), state: ProbeState::Unknown }).collect();
        return Snapshot {
            active_profile: Some(profile),
            profile_states,
            gateway_probe: ProbeState::Unknown,
            peer_probes,
            checked_at: Some(now),
        };
    }

    let gateway_probe = probe.probe(&profile.gateway);
    let peer_probes = profile
        .peers
        .iter()
        .map(|p| PeerProbe {
            peer: p.clone(),
            state: if p.address == profile.gateway { gateway_probe } else { probe.probe(&p.address) },
        })
        .collect();
    Snapshot { active_profile: Some(profile), profile_states, gateway_probe, peer_probes, checked_at: Some(now) }
}

/// Swift `SystemWireGuardTunnelController`.
pub struct Controller<'a> {
    pub runner: &'a dyn Runner,
    pub status: &'a dyn StatusProvider,
    pub attempts: usize,
    pub delay: Duration,
    pub sleep: &'a dyn Fn(Duration),
}

impl<'a> Controller<'a> {
    pub fn new(runner: &'a dyn Runner, status: &'a dyn StatusProvider, sleep: &'a dyn Fn(Duration)) -> Self {
        Controller { runner, status, attempts: 8, delay: Duration::from_millis(250), sleep }
    }

    /// Stops every other active configured profile first, so at most one
    /// tunnel is up. Refuses to start anything if any other state is unknown.
    pub fn connect(&self, profile: &Profile, profiles: &[Profile]) -> bool {
        let others: Vec<(&Profile, TunnelState)> = profiles
            .iter()
            .filter(|p| p.id() != profile.id())
            .map(|p| (p, self.status.status(&p.tunnel_name)))
            .collect();
        if others.iter().any(|(_, s)| *s == TunnelState::Unknown) {
            return false;
        }
        for (other, state) in others {
            let ok = match state {
                TunnelState::Connected | TunnelState::Connecting => {
                    self.disconnect(other) && self.wait_until_disconnected(other)
                }
                TunnelState::Disconnecting => self.wait_until_disconnected(other),
                TunnelState::Disconnected | TunnelState::Unknown => true,
            };
            if !ok {
                return false;
            }
        }
        self.run("start", &profile.tunnel_name)
    }

    pub fn disconnect(&self, profile: &Profile) -> bool {
        self.run("stop", &profile.tunnel_name)
    }

    fn wait_until_disconnected(&self, profile: &Profile) -> bool {
        for attempt in 0..self.attempts {
            match self.status.status(&profile.tunnel_name) {
                TunnelState::Disconnected => return true,
                TunnelState::Unknown => return false,
                _ if attempt + 1 < self.attempts => (self.sleep)(self.delay),
                _ => {}
            }
        }
        false
    }

    fn run(&self, action: &str, tunnel_name: &str) -> bool {
        self.runner.run(SCUTIL, &["--nc", action, tunnel_name]).is_some_and(|r| r.status == 0)
    }
}

#[cfg(target_os = "macos")]
mod sc {
    use super::TunnelState;
    use objc2_core_foundation::{CFArray, CFRetained, CFString};
    use objc2_system_configuration::{
        SCNetworkConnection, SCNetworkConnectionStatus, SCNetworkInterface, SCNetworkService, SCPreferences,
    };

    const WIREGUARD_SUBTYPE: &str = "com.wireguard.macos";

    /// `None` when no WireGuard service with that name is configured.
    pub fn status(tunnel_name: &str) -> Option<TunnelState> {
        let prefs = SCPreferences::new(None, &CFString::from_static_str("BarikEnhanced.WireGuard"), None)?;
        let services = SCNetworkService::all(&prefs)?;
        // SAFETY: SCNetworkServiceCopyAll returns an array of SCNetworkService.
        let services = unsafe { CFRetained::cast_unchecked::<CFArray<SCNetworkService>>(services) };
        for service in services.iter() {
            if service.name().is_none_or(|n| n.to_string() != tunnel_name) || !is_wireguard(&service) {
                continue;
            }
            if !service.enabled() {
                return Some(TunnelState::Disconnected);
            }
            let Some(id) = service.service_id() else {
                return Some(TunnelState::Unknown);
            };
            // SAFETY: no callout, so a null context is valid.
            let Some(conn) = (unsafe { SCNetworkConnection::with_service_id(None, &id, None, std::ptr::null_mut()) })
            else {
                return Some(TunnelState::Unknown);
            };
            return Some(match conn.status() {
                SCNetworkConnectionStatus::Connected => TunnelState::Connected,
                SCNetworkConnectionStatus::Connecting => TunnelState::Connecting,
                SCNetworkConnectionStatus::Disconnecting => TunnelState::Disconnecting,
                SCNetworkConnectionStatus::Disconnected => TunnelState::Disconnected,
                _ => TunnelState::Unknown,
            });
        }
        None
    }

    fn is_wireguard(service: &SCNetworkService) -> bool {
        let mut interface: Option<CFRetained<SCNetworkInterface>> = service.interface();
        while let Some(i) = interface {
            if i.interface_type().is_some_and(|t| t.to_string() == WIREGUARD_SUBTYPE) {
                return true;
            }
            interface = i.interface();
        }
        false
    }
}

#[cfg(not(target_os = "macos"))]
mod sc {
    use super::TunnelState;

    pub fn status(_tunnel_name: &str) -> Option<TunnelState> {
        None
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;

    pub struct RecordingRunner {
        pub result: RefCell<Option<CmdResult>>,
        pub calls: RefCell<Vec<(String, Vec<String>)>>,
    }

    impl RecordingRunner {
        pub fn ok() -> Self {
            Self::with(Some(CmdResult { status: 0, stdout: String::new() }))
        }
        pub fn with(result: Option<CmdResult>) -> Self {
            RecordingRunner { result: RefCell::new(result), calls: RefCell::new(vec![]) }
        }
        pub fn args(&self) -> Vec<Vec<String>> {
            self.calls.borrow().iter().map(|c| c.1.clone()).collect()
        }
    }

    impl Runner for RecordingRunner {
        fn run(&self, exe: &str, args: &[&str]) -> Option<CmdResult> {
            self.calls.borrow_mut().push((exe.into(), args.iter().map(|s| s.to_string()).collect()));
            self.result.borrow().clone()
        }
    }

    /// Each query pops the next scripted state; exhausted or missing is unknown.
    pub struct Scripted {
        states: RefCell<HashMap<String, Vec<TunnelState>>>,
        pub queries: RefCell<Vec<String>>,
    }

    impl Scripted {
        pub fn new(states: &[(&str, &[TunnelState])]) -> Self {
            Scripted {
                states: RefCell::new(states.iter().map(|(k, v)| (k.to_string(), v.to_vec())).collect()),
                queries: RefCell::new(vec![]),
            }
        }
    }

    impl StatusProvider for Scripted {
        fn status(&self, tunnel_name: &str) -> TunnelState {
            self.queries.borrow_mut().push(tunnel_name.into());
            let mut states = self.states.borrow_mut();
            match states.get_mut(tunnel_name) {
                Some(v) if !v.is_empty() => v.remove(0),
                _ => TunnelState::Unknown,
            }
        }
    }

    struct Fixed(TunnelState);

    impl StatusProvider for Fixed {
        fn status(&self, _: &str) -> TunnelState {
            self.0
        }
    }

    struct RecordingStatus {
        states: HashMap<&'static str, TunnelState>,
        tunnels: RefCell<Vec<String>>,
    }

    impl StatusProvider for RecordingStatus {
        fn status(&self, tunnel_name: &str) -> TunnelState {
            self.tunnels.borrow_mut().push(tunnel_name.into());
            self.states.get(tunnel_name).copied().unwrap_or(TunnelState::Unknown)
        }
    }

    struct RecordingProbe {
        states: HashMap<&'static str, ProbeState>,
        addresses: RefCell<Vec<String>>,
    }

    impl RecordingProbe {
        fn new(states: &[(&'static str, ProbeState)]) -> Self {
            RecordingProbe { states: states.iter().copied().collect(), addresses: RefCell::new(vec![]) }
        }
        fn addresses(&self) -> Vec<String> {
            self.addresses.borrow().clone()
        }
    }

    impl Probe for RecordingProbe {
        fn probe(&self, address: &str) -> ProbeState {
            self.addresses.borrow_mut().push(address.into());
            self.states.get(address).copied().unwrap_or(ProbeState::Unknown)
        }
    }

    use ProbeState::{Reachable, Unreachable};
    use TunnelState::{Connected, Connecting, Disconnected, Disconnecting};

    fn test_profiles() -> Vec<Profile> {
        vec![
            Profile::new("Office", "office-tunnel", "192.0.2.1", vec![Peer::new("Node", "192.0.2.2")]),
            Profile::new("Backup", "backup-tunnel", "198.51.100.1", vec![Peer::new("Phone", "198.51.100.2")]),
        ]
    }

    fn single(peer: Peer) -> Settings {
        Settings::new(vec![Profile::new("Example WireGuard", "Example WireGuard", "192.0.2.1", vec![peer])], 30)
    }

    fn at(secs: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(secs)
    }

    #[test]
    fn scutil_status_parser_uses_the_first_status_line() {
        let r = |status, out: &str| Some(CmdResult { status, stdout: out.into() });
        assert_eq!(parse_scutil_status(r(0, "Connected\nExtended Status <dictionary> { }\n").as_ref()), Connected);
        assert_eq!(parse_scutil_status(r(0, "Disconnected\n").as_ref()), Disconnected);
        assert_eq!(parse_scutil_status(r(0, "Disconnecting\n").as_ref()), Disconnecting);
        assert_eq!(parse_scutil_status(r(0, "\n  connecting  \n").as_ref()), Connecting);
        assert_eq!(parse_scutil_status(r(1, "Connected\n").as_ref()), TunnelState::Unknown);
        assert_eq!(parse_scutil_status(None), TunnelState::Unknown);
    }

    #[test]
    fn probe_uses_ping_or_ping6_and_maps_exit_status() {
        let runner = RecordingRunner::ok();
        assert_eq!(SystemProbe(&runner).probe("192.0.2.1"), Reachable);
        assert_eq!(SystemProbe(&runner).probe("2001:db8::1"), Reachable);
        assert_eq!(SystemProbe(&runner).probe("not-an-ip"), ProbeState::Unknown);
        assert_eq!(
            *runner.calls.borrow(),
            vec![
                (
                    "/sbin/ping".to_string(),
                    ["-n", "-c", "1", "-W", "1000", "192.0.2.1"].iter().map(|s| s.to_string()).collect()
                ),
                ("/sbin/ping6".to_string(), ["-n", "-c", "1", "2001:db8::1"].iter().map(|s| s.to_string()).collect()),
            ]
        );
        *runner.result.borrow_mut() = Some(CmdResult { status: 2, stdout: String::new() });
        assert_eq!(SystemProbe(&runner).probe("192.0.2.1"), Unreachable);
        *runner.result.borrow_mut() = None;
        assert_eq!(SystemProbe(&runner).probe("192.0.2.1"), ProbeState::Unknown);
    }

    #[test]
    fn connected_tunnel_probes_gateway_and_every_peer() {
        let peer = Peer::new("Example Node", "198.51.100.10");
        let probe = RecordingProbe::new(&[("192.0.2.1", Reachable), ("198.51.100.10", Unreachable)]);
        let snap = check(&single(peer.clone()), None, &Fixed(Connected), &probe, at(123));
        assert_eq!(snap.tunnel_state(), Connected);
        assert_eq!(snap.gateway_probe, Reachable);
        assert_eq!(snap.peer_probe(&peer), Unreachable);
        assert_eq!(snap.checked_at, Some(at(123)));
        assert_eq!(probe.addresses(), vec!["192.0.2.1", "198.51.100.10"]);
    }

    #[test]
    fn disconnected_tunnel_skips_all_probes() {
        let peer = Peer::new("Example Node", "198.51.100.10");
        let probe = RecordingProbe::new(&[]);
        let snap = check(&single(peer.clone()), None, &Fixed(Disconnected), &probe, at(1));
        assert_eq!(snap.gateway_probe, ProbeState::Unknown);
        assert_eq!(snap.peer_probe(&peer), ProbeState::Unknown);
        assert!(probe.addresses().is_empty());
    }

    #[test]
    fn peer_matching_gateway_reuses_gateway_probe() {
        let peer = Peer::new("Example Router", "192.0.2.1");
        let probe = RecordingProbe::new(&[("192.0.2.1", Reachable)]);
        let snap = check(&single(peer.clone()), None, &Fixed(Connected), &probe, at(1));
        assert_eq!(snap.gateway_probe, Reachable);
        assert_eq!(snap.peer_probe(&peer), Reachable);
        assert_eq!(probe.addresses(), vec!["192.0.2.1"]);
    }

    #[test]
    fn only_connected_profile_is_probed_and_every_tunnel_is_queried() {
        let profiles = test_profiles();
        let status = RecordingStatus {
            states: [("office-tunnel", Disconnected), ("backup-tunnel", Connected)].into_iter().collect(),
            tunnels: RefCell::new(vec![]),
        };
        let probe = RecordingProbe::new(&[("198.51.100.1", Reachable), ("198.51.100.2", Unreachable)]);
        let snap = check(&Settings::new(profiles.clone(), 30), Some(&profiles[0]), &status, &probe, at(1));
        assert_eq!(*status.tunnels.borrow(), vec!["office-tunnel", "backup-tunnel"]);
        assert_eq!(snap.active_profile.as_ref(), Some(&profiles[1]));
        assert_eq!(
            snap.profile_states,
            vec![
                ProfileState { profile: profiles[0].clone(), state: Disconnected },
                ProfileState { profile: profiles[1].clone(), state: Connected },
            ]
        );
        assert_eq!(snap.tunnel_state(), Connected);
        assert_eq!(snap.gateway_probe, Reachable);
        assert_eq!(snap.peer_probes, vec![PeerProbe { peer: profiles[1].peers[0].clone(), state: Unreachable }]);
        assert_eq!(probe.addresses(), vec!["198.51.100.1", "198.51.100.2"]);
        assert_eq!(snap.health().compact_label(), "UP");
    }

    #[test]
    fn first_connected_profile_wins_over_preferred_profile() {
        let profiles = test_profiles();
        let probe = RecordingProbe::new(&[]);
        let snap = check(&Settings::new(profiles.clone(), 30), Some(&profiles[1]), &Fixed(Connected), &probe, at(1));
        assert_eq!(snap.active_profile.as_ref(), Some(&profiles[0]));
        assert_eq!(probe.addresses(), vec!["192.0.2.1", "192.0.2.2"]);
    }

    #[test]
    fn no_connected_profile_retains_preferred_profile_without_probing() {
        let profiles = test_profiles();
        let probe = RecordingProbe::new(&[]);
        let snap = check(&Settings::new(profiles.clone(), 30), Some(&profiles[1]), &Fixed(Disconnected), &probe, at(1));
        assert_eq!(snap.active_profile.as_ref(), Some(&profiles[1]));
        assert_eq!(snap.tunnel_state(), Disconnected);
        assert_eq!(snap.gateway_probe, ProbeState::Unknown);
        assert_eq!(
            snap.peer_probes,
            vec![PeerProbe { peer: profiles[1].peers[0].clone(), state: ProbeState::Unknown }]
        );
        assert_eq!(snap.health().compact_label(), "OFF");
        assert!(probe.addresses().is_empty());
    }

    #[test]
    fn no_connected_profile_defaults_to_first_when_preferred_is_missing() {
        let profiles = test_profiles();
        let probe = RecordingProbe::new(&[]);
        let removed = Profile::new("Removed", "removed", "203.0.113.1", vec![]);
        for preferred in [None, Some(&removed)] {
            let snap = check(&Settings::new(profiles.clone(), 30), preferred, &Fixed(Disconnected), &probe, at(1));
            assert_eq!(snap.active_profile.as_ref(), Some(&profiles[0]));
        }
        assert!(probe.addresses().is_empty());
    }

    fn profile(name: &str, tunnel: &str) -> Profile {
        Profile::new(name, tunnel, "192.0.2.1", vec![])
    }

    fn no_sleep(_: Duration) {}

    fn strs(v: &[&[&str]]) -> Vec<Vec<String>> {
        v.iter().map(|a| a.iter().map(|s| s.to_string()).collect()).collect()
    }

    #[test]
    fn controller_passes_exact_tunnel_name_as_one_argument() {
        let runner = RecordingRunner::ok();
        let status = Scripted::new(&[("Office Tunnel", &[Disconnected])]);
        let c = Controller::new(&runner, &status, &no_sleep);
        let office = profile("Office", "Office Tunnel");
        let backup = profile("Backup", "Backup; Tunnel");
        assert!(c.connect(&backup, &[office, backup.clone()]));
        assert!(c.disconnect(&backup));
        let exes: Vec<String> = runner.calls.borrow().iter().map(|c| c.0.clone()).collect();
        assert_eq!(exes, vec!["/usr/sbin/scutil", "/usr/sbin/scutil"]);
        assert_eq!(runner.args(), strs(&[&["--nc", "start", "Backup; Tunnel"], &["--nc", "stop", "Backup; Tunnel"]]));
    }

    #[test]
    fn controller_preserves_command_failure() {
        let runner = RecordingRunner::with(None);
        let status = Scripted::new(&[]);
        assert!(!Controller::new(&runner, &status, &no_sleep).disconnect(&profile("Office", "Office Tunnel")));
    }

    #[test]
    fn switch_stops_connected_profile_before_starting_target() {
        let runner = RecordingRunner::ok();
        let status = Scripted::new(&[("office-tunnel", &[Connected, Connecting, Disconnected])]);
        let mut c = Controller::new(&runner, &status, &no_sleep);
        c.delay = Duration::ZERO;
        let (office, backup) = (profile("Office", "office-tunnel"), profile("Backup", "backup-tunnel"));
        assert!(c.connect(&backup, &[office, backup.clone()]));
        assert_eq!(runner.args(), strs(&[&["--nc", "stop", "office-tunnel"], &["--nc", "start", "backup-tunnel"]]));
        assert_eq!(*status.queries.borrow(), vec!["office-tunnel", "office-tunnel", "office-tunnel"]);
    }

    #[test]
    fn switch_stops_every_configured_active_profile_and_leaves_others_untouched() {
        let runner = RecordingRunner::ok();
        let status = Scripted::new(&[
            ("office-tunnel", &[Connected, Disconnected]),
            ("secondary-tunnel", &[Connecting, Disconnected]),
            ("inactive-tunnel", &[Disconnected]),
            ("unconfigured-tunnel", &[Connected]),
        ]);
        let c = Controller::new(&runner, &status, &no_sleep);
        let backup = profile("Backup", "backup-tunnel");
        let all = [
            profile("Office", "office-tunnel"),
            profile("Secondary", "secondary-tunnel"),
            profile("Inactive", "inactive-tunnel"),
            backup.clone(),
        ];
        assert!(c.connect(&backup, &all));
        assert_eq!(
            runner.args(),
            strs(&[
                &["--nc", "stop", "office-tunnel"],
                &["--nc", "stop", "secondary-tunnel"],
                &["--nc", "start", "backup-tunnel"],
            ])
        );
        assert!(!status.queries.borrow().iter().any(|q| q == "unconfigured-tunnel"));
    }

    #[test]
    fn switch_does_not_start_when_stop_command_fails() {
        let runner = RecordingRunner::with(Some(CmdResult { status: 1, stdout: String::new() }));
        let status = Scripted::new(&[("office-tunnel", &[Connected])]);
        let c = Controller::new(&runner, &status, &no_sleep);
        let (office, backup) = (profile("Office", "office-tunnel"), profile("Backup", "backup-tunnel"));
        assert!(!c.connect(&backup, &[office, backup.clone()]));
        assert_eq!(runner.args(), strs(&[&["--nc", "stop", "office-tunnel"]]));
    }

    #[test]
    fn switch_does_not_start_when_disconnect_times_out() {
        let runner = RecordingRunner::ok();
        let status = Scripted::new(&[("office-tunnel", &[Connected, Connecting, Connecting])]);
        let slept = RefCell::new(0);
        let sleep = |_: Duration| *slept.borrow_mut() += 1;
        let mut c = Controller::new(&runner, &status, &sleep);
        c.attempts = 2;
        c.delay = Duration::ZERO;
        let (office, backup) = (profile("Office", "office-tunnel"), profile("Backup", "backup-tunnel"));
        assert!(!c.connect(&backup, &[office, backup.clone()]));
        assert_eq!(runner.args(), strs(&[&["--nc", "stop", "office-tunnel"]]));
        assert_eq!(*slept.borrow(), 1);
    }

    #[test]
    fn switch_does_not_start_when_stopped_profile_becomes_unknown() {
        let runner = RecordingRunner::ok();
        let status = Scripted::new(&[("office-tunnel", &[Connected, TunnelState::Unknown])]);
        let c = Controller::new(&runner, &status, &no_sleep);
        let (office, backup) = (profile("Office", "office-tunnel"), profile("Backup", "backup-tunnel"));
        assert!(!c.connect(&backup, &[office, backup.clone()]));
        assert_eq!(runner.args(), strs(&[&["--nc", "stop", "office-tunnel"]]));
    }

    #[test]
    fn switch_waits_for_already_disconnecting_profile_without_stopping_again() {
        let runner = RecordingRunner::ok();
        let status = Scripted::new(&[("office-tunnel", &[Disconnecting, Disconnecting, Disconnected])]);
        let c = Controller::new(&runner, &status, &no_sleep);
        let (office, backup) = (profile("Office", "office-tunnel"), profile("Backup", "backup-tunnel"));
        assert!(c.connect(&backup, &[office, backup.clone()]));
        assert_eq!(runner.args(), strs(&[&["--nc", "start", "backup-tunnel"]]));
    }

    #[test]
    fn switch_does_not_start_when_other_profile_state_is_unknown() {
        let runner = RecordingRunner::ok();
        let status = Scripted::new(&[("office-tunnel", &[TunnelState::Unknown])]);
        let c = Controller::new(&runner, &status, &no_sleep);
        let (office, backup) = (profile("Office", "office-tunnel"), profile("Backup", "backup-tunnel"));
        assert!(!c.connect(&backup, &[office, backup.clone()]));
        assert!(runner.args().is_empty());
    }

    #[test]
    fn unknown_profile_prevents_partial_switch() {
        let runner = RecordingRunner::ok();
        let status = Scripted::new(&[("office-tunnel", &[Connected]), ("unknown-tunnel", &[TunnelState::Unknown])]);
        let c = Controller::new(&runner, &status, &no_sleep);
        let backup = profile("Backup", "backup-tunnel");
        let all = [profile("Office", "office-tunnel"), profile("Unknown", "unknown-tunnel"), backup.clone()];
        assert!(!c.connect(&backup, &all));
        assert!(runner.args().is_empty());
    }

    #[test]
    fn connect_skips_stop_when_other_profiles_are_disconnected() {
        let runner = RecordingRunner::ok();
        let status = Scripted::new(&[("office-tunnel", &[Disconnected])]);
        let c = Controller::new(&runner, &status, &no_sleep);
        let (office, backup) = (profile("Office", "office-tunnel"), profile("Backup", "backup-tunnel"));
        assert!(c.connect(&backup, &[office, backup.clone()]));
        assert_eq!(runner.args(), strs(&[&["--nc", "start", "backup-tunnel"]]));
    }
}
