//! WireGuard tunnel health (Swift `WireGuardWidget`, `WireGuardPopup`, `WireGuardManager`).
//!
//! One poller per widget runs, in order: a queued connect/disconnect, the
//! tunnel status queries, then the ICMP probes. Status checks, probes and
//! tunnel actions therefore never overlap, and a manual refresh only pokes
//! the same poller.

mod checker;
mod model;

use super::*;
use crate::poll::Poller;
use crate::theme::rgba;
use checker::{check, Controller, SystemProbe, SystemRunner, SystemStatus};
use model::*;
use std::time::{Duration, SystemTime};

const SECONDARY: Color = rgba(1.0, 1.0, 1.0, 0.55);
const TERTIARY: Color = rgba(1.0, 1.0, 1.0, 0.25);

#[derive(Clone, Debug, PartialEq, Eq)]
struct Pending {
    connect: bool,
    tunnel_name: String,
}

#[derive(Debug, Default)]
struct State {
    snapshot: Snapshot,
    refreshing: bool,
    changing_tunnel: bool,
    action_error: Option<String>,
    pending: Option<Pending>,
}

/// One poller cycle: the queued tunnel action (if any), then a fresh check
/// that prefers the previously active profile.
fn cycle(
    settings: &Settings,
    state: &Shared<State>,
    check: &mut dyn FnMut(Option<&Profile>) -> Snapshot,
    control: &mut dyn FnMut(bool, &Profile) -> bool,
) {
    let pending = state.lock().pending.take();
    if let Some(p) = pending {
        let profile = settings.profile(&p.tunnel_name);
        let ok = profile.is_none_or(|profile| control(p.connect, profile));
        state.update(|s| {
            s.changing_tunnel = false;
            if let (false, Some(profile)) = (ok, profile) {
                let verb = if p.connect { "connect" } else { "disconnect" };
                s.action_error = Some(format!("Could not {verb} {}.", profile.name));
            }
        });
    }
    let preferred = {
        let mut s = state.lock();
        s.refreshing = true;
        s.snapshot.active_profile.clone()
    };
    crate::sys::invalidate();
    let snapshot = check(preferred.as_ref());
    state.update(|s| {
        s.snapshot = snapshot;
        s.refreshing = false;
    });
}

pub fn create(cfg: &Table, _root: &Config) -> Box<dyn Widget> {
    let settings = Settings::from_config(cfg);
    let state = Shared::new(State::default());
    let (s, job_settings) = (state.clone(), settings.clone());
    let interval = Duration::from_secs(settings.refresh_interval as u64);
    let poller = Poller::spawn(
        "wireguard",
        move || interval,
        move || {
            let settings = &job_settings;
            let runner = SystemRunner;
            let status = SystemStatus(&runner);
            let probe = SystemProbe(&runner);
            let sleep = std::thread::sleep;
            let controller = Controller::new(&runner, &status, &sleep);
            cycle(
                settings,
                &s,
                &mut |preferred| check(settings, preferred, &status, &probe, SystemTime::now()),
                &mut |connect, profile| {
                    if connect {
                        controller.connect(profile, &settings.profiles)
                    } else {
                        controller.disconnect(profile)
                    }
                },
            );
        },
    );
    Box::new(WireGuardWidget { state, settings, poller })
}

struct WireGuardWidget {
    state: Shared<State>,
    settings: Settings,
    poller: Poller,
}

impl Widget for WireGuardWidget {
    fn view(&self, cx: &Ctx) -> Node {
        let s = self.state.lock();
        let status = s.snapshot.health();
        let profile = s.snapshot.active_or_first(&self.settings);
        bar_item(bar_content(status, &profile.name), cx).popup_on_tap()
    }

    fn popup(&self, _cx: &Ctx) -> Option<Node> {
        Some(popup_content(&self.settings, &self.state.lock()))
    }

    fn on_action(&mut self, name: &str, arg: &Arg) {
        match name {
            "wg.refresh" => self.poller.poke(),
            "wg.connect" | "wg.disconnect" => {
                let mut s = self.state.lock();
                if s.changing_tunnel || self.settings.profile(arg.str()).is_none() {
                    return;
                }
                s.changing_tunnel = true;
                s.action_error = None;
                s.pending = Some(Pending { connect: name == "wg.connect", tunnel_name: arg.str().to_owned() });
                drop(s);
                crate::sys::invalidate();
                self.poller.poke();
            }
            _ => {}
        }
    }
}

fn bar_content(status: HealthStatus, profile_name: &str) -> Node {
    let color = status.color();
    // Negative trailing/bottom insets stand in for SwiftUI `.offset(x: 2, y: 1)`.
    let dot = circle(5.0, color).stroke(Color::BLACK.opacity(0.7), 1.0).pad_edges(0.0, 0.0, -1.0, -2.0);
    let icon = Node::ZStack {
        align_h: Align::End,
        align_v: Align::End,
        children: vec![symbol("shield.lefthalf.filled").size(12.0).weight(Weight::Semibold), dot],
    };
    hstack(5.0, vec![icon, text(status.compact_label()).size(9.0).weight(Weight::Bold).mono().color(color)])
        .tooltip(format!("WireGuard {profile_name}: {}", status.display_name()))
}

fn label(icon: &str, title: &str) -> Node {
    hstack(4.0, vec![symbol(icon).size(11.0).weight(Weight::Semibold), text(title).size(11.0).weight(Weight::Semibold)])
}

fn caps(s: &str, size: f64, color: Color) -> Node {
    text(s).size(size).weight(Weight::Bold).mono().color(color)
}

fn badge(s: &str, color: Color) -> Node {
    caps(&s.to_uppercase(), 8.0, color).pad_edges(3.0, 6.0, 3.0, 6.0).bg(color.opacity(0.12), Shape::Rounded(4.0))
}

fn popup_content(settings: &Settings, s: &State) -> Node {
    let snap = &s.snapshot;
    let status = snap.health();
    let active = snap.active_or_first(settings);
    let mut rows = vec![
        header(status, s.refreshing),
        vstack(6.0, settings.profiles.iter().map(|p| profile_row(p, active, s)).collect()),
        connection_panel(active, snap),
        peer_section(active, snap),
    ];
    if let Some(err) = &s.action_error {
        rows.push(text(err.as_str()).size(11.0).color(Color::ORANGE).lines(0));
    }
    rows.push(probe_notice());
    rows.push(hstack(
        8.0,
        vec![
            caps("LAST CHECK", 9.0, TERTIARY),
            spacer(),
            text(last_check_text(snap.checked_at, s.refreshing))
                .size(10.0)
                .weight(Weight::Medium)
                .mono()
                .color(SECONDARY),
        ],
    ));
    vstack(15.0, rows).align(Align::Start).width(370.0).pad(20.0)
}

fn header(status: HealthStatus, refreshing: bool) -> Node {
    let color = status.color();
    let mut refresh = label("arrow.clockwise", if refreshing { "Checking" } else { "Refresh" })
        .color(SECONDARY)
        .tooltip("Refresh system state and ICMP probes");
    if !refreshing {
        refresh = refresh.msg("wg.refresh", Arg::None);
    }
    hstack(
        10.0,
        vec![
            zstack(vec![
                shape(Shape::Rounded(7.0), color.opacity(0.15)),
                symbol("shield.lefthalf.filled").size(14.0).weight(Weight::Semibold).color(color),
            ])
            .frame(32.0, 32.0),
            vstack(
                1.0,
                vec![
                    text("WireGuard").size(14.0).weight(Weight::Semibold),
                    caps(&status.display_name().to_uppercase(), 9.0, color),
                ],
            )
            .align(Align::Start),
            Node::Spacer(12.0),
            refresh,
        ],
    )
}

fn profile_row(profile: &Profile, active: &Profile, s: &State) -> Node {
    let state = s.snapshot.state_of(Some(profile.id()));
    let active_connected = state == TunnelState::Connected && profile.id() == active.id();
    let action = ProfileAction::resolve(profile, state, &s.snapshot.profile_states);
    let mut button = label(action.system_image(), action.title());
    if s.changing_tunnel {
        button = button.color(TERTIARY);
    } else {
        let msg = if action == ProfileAction::Disconnect { "wg.disconnect" } else { "wg.connect" };
        button = button.msg(msg, Arg::Str(profile.tunnel_name.clone()));
    }
    hstack(
        10.0,
        vec![
            symbol(if active_connected { "checkmark.circle.fill" } else { "circle" }).color(if active_connected {
                Color::GREEN
            } else {
                Color::GRAY
            }),
            vstack(
                2.0,
                vec![
                    text(profile.name.as_str())
                        .size(12.0)
                        .weight(Weight::Semibold)
                        .tooltip(profile.tunnel_name.as_str()),
                    text(state.display_name()).size(10.0).color(SECONDARY),
                ],
            )
            .align(Align::Start),
            Node::Spacer(8.0),
            button,
        ],
    )
    .pad(10.0)
    .bg(if active_connected { Color::GREEN.opacity(0.1) } else { Color::CLEAR }, Shape::Rounded(7.0))
}

fn tunnel_color(state: TunnelState) -> Color {
    match state {
        TunnelState::Connected => Color::GREEN,
        TunnelState::Connecting | TunnelState::Disconnecting => Color::YELLOW,
        TunnelState::Disconnected | TunnelState::Unknown => Color::GRAY,
    }
}

fn connection_panel(active: &Profile, snap: &Snapshot) -> Node {
    let tunnel = snap.tunnel_state();
    let gateway = snap.gateway_probe;
    vstack(
        0.0,
        vec![
            detail_row("TUNNEL", &active.tunnel_name, tunnel.display_name(), tunnel_color(tunnel)),
            divider(Color::WHITE.opacity(0.08)),
            detail_row("GATEWAY", &active.gateway, gateway.display_name(), gateway.color()),
        ],
    )
    .bg(Color::WHITE.opacity(0.055), Shape::Rounded(8.0))
    .border(Color::WHITE.opacity(0.08), 1.0, Shape::Rounded(8.0))
}

fn detail_row(label: &str, value: &str, trailing: &str, trailing_color: Color) -> Node {
    hstack(
        10.0,
        vec![
            caps(label, 9.0, TERTIARY).frame_spec(FrameSpec {
                w: Some(58.0),
                align_h: Align::Start,
                ..Default::default()
            }),
            text(value).size(11.0).weight(Weight::Medium).mono(),
            Node::Spacer(8.0),
            badge(trailing, trailing_color),
        ],
    )
    .pad_edges(10.0, 11.0, 10.0, 11.0)
}

fn peer_section(active: &Profile, snap: &Snapshot) -> Node {
    let title = hstack(
        8.0,
        vec![caps("PEER ICMP PROBES", 9.0, SECONDARY), spacer(), caps(&active.peers.len().to_string(), 9.0, TERTIARY)],
    );
    let body = if active.peers.is_empty() {
        text("No peer probes configured").size(11.0).mono().color(TERTIARY).fill_w(Align::Start).pad_v(10.0)
    } else {
        vstack(6.0, active.peers.iter().map(|p| peer_row(p, snap.peer_probe(p))).collect())
    };
    vstack(8.0, vec![title, body]).align(Align::Start)
}

fn peer_row(peer: &Peer, state: ProbeState) -> Node {
    hstack(
        10.0,
        vec![
            circle(6.0, state.color()),
            vstack(
                2.0,
                vec![
                    text(peer.name.as_str()).size(12.0).weight(Weight::Semibold),
                    text(peer.address.as_str()).size(10.0).mono().color(TERTIARY),
                ],
            )
            .align(Align::Start),
            Node::Spacer(8.0),
            badge(state.display_name(), state.color()),
        ],
    )
    .pad_edges(8.0, 11.0, 8.0, 11.0)
    .bg(Color::WHITE.opacity(0.045), Shape::Rounded(7.0))
}

fn probe_notice() -> Node {
    Node::Stack {
        axis: Axis::H,
        spacing: 8.0,
        align: Align::Start,
        children: vec![
            symbol("info.circle").size(10.0).weight(Weight::Semibold).color(ACCENT).pad_edges(1.0, 0.0, 0.0, 0.0),
            text("ICMP reachability probes only — not an authoritative WireGuard or RouterOS handshake.")
                .size(10.0)
                .color(SECONDARY)
                .lines(0),
        ],
    }
    .pad_edges(8.0, 10.0, 8.0, 10.0)
    .bg(ACCENT.opacity(0.08), Shape::Rounded(7.0))
}

fn last_check_text(checked_at: Option<SystemTime>, refreshing: bool) -> String {
    match checked_at {
        None if refreshing => "CHECKING…".into(),
        None => "NEVER".into(),
        Some(t) => local_hms(t).map_or_else(String::new, |(h, m, s)| clock_text(h, m, s)),
    }
}

/// `DateFormatter` `.medium` time style in the en_US form, e.g. `3:04:05 PM`.
fn clock_text(hour: u32, minute: u32, second: u32) -> String {
    let h12 = if hour.is_multiple_of(12) { 12 } else { hour % 12 };
    let ampm = if hour < 12 { "AM" } else { "PM" };
    format!("{h12}:{minute:02}:{second:02}\u{202f}{ampm}")
}

fn local_hms(t: SystemTime) -> Option<(u32, u32, u32)> {
    let secs = t.duration_since(SystemTime::UNIX_EPOCH).ok()?.as_secs() as libc::time_t;
    // SAFETY: localtime_r writes only into the provided struct.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    if unsafe { libc::localtime_r(&secs, &mut tm) }.is_null() {
        return None;
    }
    Some((tm.tm_hour as u32, tm.tm_min as u32, tm.tm_sec as u32))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::tests::FakeMeasure;
    use crate::ui::{render, Draw, ScrollOffsets, Size};
    use std::cell::RefCell;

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

    fn two_profiles() -> Settings {
        Settings::new(
            vec![
                Profile::new("Office", "office-tunnel", "192.0.2.1", vec![]),
                Profile::new("Backup", "backup-tunnel", "198.51.100.1", vec![]),
            ],
            30,
        )
    }

    /// Port of Swift `ActionAwareWireGuardChecker`: a tunnel is connected iff
    /// the last successful command started it.
    fn action_aware(settings: &Settings, preferred: Option<&Profile>, last: Option<&(bool, String, bool)>) -> Snapshot {
        let connected = last.filter(|(connect, _, ok)| *connect && *ok).map(|(_, t, _)| t.clone());
        let states: Vec<ProfileState> = settings
            .profiles
            .iter()
            .map(|p| ProfileState {
                profile: p.clone(),
                state: if Some(&p.tunnel_name) == connected.as_ref() {
                    TunnelState::Connected
                } else {
                    TunnelState::Disconnected
                },
            })
            .collect();
        let active = states
            .iter()
            .find(|s| s.state == TunnelState::Connected)
            .map(|s| s.profile.clone())
            .or_else(|| preferred.cloned())
            .unwrap_or_else(|| settings.profiles[0].clone());
        Snapshot {
            active_profile: Some(active),
            profile_states: states,
            gateway_probe: if connected.is_some() { ProbeState::Reachable } else { ProbeState::Unknown },
            peer_probes: vec![],
            checked_at: Some(SystemTime::UNIX_EPOCH),
        }
    }

    fn queue(state: &Shared<State>, connect: bool, tunnel: &str) {
        let mut s = state.lock();
        s.changing_tunnel = true;
        s.pending = Some(Pending { connect, tunnel_name: tunnel.into() });
    }

    #[test]
    fn connect_refreshes_snapshot_and_retains_selection_after_disconnect() {
        let settings = two_profiles();
        let state = Shared::new(State::default());
        let preferred_names = RefCell::new(Vec::<Option<String>>::new());
        let last = RefCell::new(None::<(bool, String, bool)>);
        let commands = RefCell::new(Vec::<String>::new());
        let run = |state: &Shared<State>| {
            cycle(
                &settings,
                state,
                &mut |pref| {
                    preferred_names.borrow_mut().push(pref.map(|p| p.name.clone()));
                    action_aware(&settings, pref, last.borrow().as_ref())
                },
                &mut |connect, profile| {
                    commands.borrow_mut().push(format!(
                        "{} {}",
                        if connect { "start" } else { "stop" },
                        profile.tunnel_name
                    ));
                    *last.borrow_mut() = Some((connect, profile.tunnel_name.clone(), true));
                    true
                },
            )
        };

        run(&state);
        queue(&state, true, "backup-tunnel");
        run(&state);
        {
            let s = state.lock();
            assert_eq!(s.snapshot.active_profile.as_ref(), Some(&settings.profiles[1]));
            assert_eq!(s.snapshot.health(), HealthStatus::Healthy);
            assert!(!s.changing_tunnel);
            assert_eq!(s.action_error, None);
        }
        queue(&state, false, "backup-tunnel");
        run(&state);
        let s = state.lock();
        assert_eq!(s.snapshot.active_profile.as_ref(), Some(&settings.profiles[1]));
        assert_eq!(s.snapshot.health(), HealthStatus::Disconnected);
        assert!(!s.refreshing);
        assert_eq!(*preferred_names.borrow(), vec![None, Some("Office".to_string()), Some("Backup".to_string())]);
        assert_eq!(*commands.borrow(), vec!["start backup-tunnel", "stop backup-tunnel"]);
    }

    #[test]
    fn failed_action_still_refreshes_and_reports_error() {
        let settings = two_profiles();
        let state = Shared::new(State::default());
        let checks = RefCell::new(0);
        let run = |state: &Shared<State>| {
            cycle(
                &settings,
                state,
                &mut |pref| {
                    *checks.borrow_mut() += 1;
                    action_aware(&settings, pref, None)
                },
                &mut |_, _| false,
            )
        };
        run(&state);
        queue(&state, true, "backup-tunnel");
        run(&state);
        let s = state.lock();
        assert_eq!(*checks.borrow(), 2);
        assert!(!s.changing_tunnel);
        assert_eq!(s.action_error.as_deref(), Some("Could not connect Backup."));
        assert_eq!(s.snapshot.health(), HealthStatus::Disconnected);
    }

    #[test]
    fn on_action_queues_one_change_at_a_time() {
        let mut w = WireGuardWidget {
            state: Shared::new(State::default()),
            settings: two_profiles(),
            poller: Poller::spawn("wg-test", || Duration::from_secs(3600), || {}),
        };
        w.on_action("wg.connect", &Arg::Str("unknown".into()));
        assert_eq!(w.state.lock().pending, None);
        w.on_action("wg.connect", &Arg::Str("backup-tunnel".into()));
        w.on_action("wg.disconnect", &Arg::Str("office-tunnel".into()));
        let s = w.state.lock();
        assert!(s.changing_tunnel);
        assert_eq!(s.pending, Some(Pending { connect: true, tunnel_name: "backup-tunnel".into() }));
    }

    #[test]
    fn connected_profile_widget_and_popup_render() {
        let settings = Settings::new(
            vec![
                Profile::new("Office", "office-tunnel", "192.0.2.1", vec![Peer::new("Laptop", "192.0.2.2")]),
                Profile::new("Backup", "backup-tunnel", "198.51.100.1", vec![Peer::new("Phone", "198.51.100.2")]),
            ],
            30,
        );
        let active = settings.profiles[1].clone();
        let state = State {
            snapshot: Snapshot {
                active_profile: Some(active.clone()),
                profile_states: vec![
                    ProfileState { profile: settings.profiles[0].clone(), state: TunnelState::Disconnected },
                    ProfileState { profile: active.clone(), state: TunnelState::Connected },
                ],
                gateway_probe: ProbeState::Reachable,
                peer_probes: vec![PeerProbe { peer: active.peers[0].clone(), state: ProbeState::Reachable }],
                checked_at: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(2_000_000_000)),
            },
            ..Default::default()
        };

        assert_eq!(state.snapshot.health(), HealthStatus::Healthy);
        assert_eq!(texts(&bar_content(HealthStatus::Healthy, "Backup")), vec!["shield.lefthalf.filled", "UP"]);

        let t = texts(&popup_content(&settings, &state));
        for expected in [
            "WireGuard",
            "HEALTHY",
            "Refresh",
            "Office",
            "Disconnected",
            "Switch",
            "checkmark.circle.fill",
            "Backup",
            "Disconnect",
            "stop.circle",
            "TUNNEL",
            "backup-tunnel",
            "CONNECTED",
            "GATEWAY",
            "198.51.100.1",
            "REACHABLE",
            "PEER ICMP PROBES",
            "1",
            "Phone",
            "198.51.100.2",
            "LAST CHECK",
        ] {
            assert!(t.iter().any(|x| x == expected), "missing {expected:?} in {t:?}");
        }
        assert!(!t.iter().any(|x| x == "Laptop"));
        assert!(!t.iter().any(|x| x == "NEVER"));
    }

    #[test]
    fn popup_before_first_check_shows_defaults() {
        let settings = Settings::from_config(&Table::new());
        let t = texts(&popup_content(&settings, &State { refreshing: true, ..Default::default() }));
        for expected in [
            "CHECKING",
            "Checking",
            "Example WireGuard",
            "192.0.2.1",
            "UNKNOWN",
            "No peer probes configured",
            "0",
            "CHECKING…",
            "Connect",
        ] {
            assert!(t.iter().any(|x| x == expected), "missing {expected:?} in {t:?}");
        }
    }

    #[test]
    fn status_dot_overhangs_the_shield_like_swift_offset() {
        let scene = render(
            &bar_content(HealthStatus::Healthy, "A"),
            &FakeMeasure,
            Size::new(INF, INF),
            &ScrollOffsets::new(),
            Color::WHITE,
        );
        let shield = scene.draws.iter().find_map(|d| match d {
            Draw::Symbol { rect, .. } => Some(*rect),
            _ => None,
        });
        let dot = scene.draws.iter().find_map(|d| match d {
            Draw::Shape { rect, shape: Shape::Circle, .. } => Some(*rect),
            _ => None,
        });
        let (shield, dot) = (shield.unwrap(), dot.unwrap());
        assert_eq!((dot.w, dot.h), (5.0, 5.0));
        assert_eq!(dot.x + dot.w, shield.x + shield.w + 2.0);
        assert_eq!(dot.y + dot.h, shield.y + shield.h + 1.0);
    }

    #[test]
    fn clock_text_matches_medium_time_style() {
        assert_eq!(clock_text(0, 5, 9), "12:05:09\u{202f}AM");
        assert_eq!(clock_text(15, 4, 5), "3:04:05\u{202f}PM");
        assert_eq!(clock_text(12, 0, 0), "12:00:00\u{202f}PM");
        assert_eq!(last_check_text(None, false), "NEVER");
        assert_eq!(last_check_text(None, true), "CHECKING…");
    }
}
