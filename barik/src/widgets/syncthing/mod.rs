//! Syncthing folder status from the local REST API.

mod client;
mod model;

use super::*;
use crate::poll::Poller;
use model::{format_bytes, format_time, Settings, Snapshot, SyncState};
use std::time::{Duration, SystemTime};

const SECONDARY: f64 = 0.55;
const TERTIARY: f64 = 0.25;

#[derive(Clone, Debug, PartialEq)]
struct State {
    snapshot: Snapshot,
    refreshing: bool,
}

pub fn create(cfg: &Table, _root: &Config) -> Box<dyn Widget> {
    let settings = Settings::from_config(cfg);
    let state = Shared::new(State { snapshot: Snapshot::initial(), refreshing: false });
    let s = state.clone();
    let job_settings = settings.clone();
    let transport = client::HttpTransport::new();
    let interval = Duration::from_secs(settings.refresh_interval as u64);
    let poller = Poller::spawn(
        "syncthing",
        move || interval,
        move || {
            s.update(|st| st.refreshing = true);
            let snapshot = client::fetch(&transport, &job_settings, SystemTime::now());
            s.set(State { snapshot, refreshing: false });
        },
    );
    Box::new(SyncthingWidget { state, settings, poller })
}

struct SyncthingWidget {
    state: Shared<State>,
    settings: Settings,
    poller: Poller,
}

impl Widget for SyncthingWidget {
    fn view(&self, cx: &Ctx) -> Node {
        let snap = &self.state.lock().snapshot;
        bar_item(bar_content(snap.state, snap.progress()), cx).fg(cx.theme.foreground_outside).popup_on_tap()
    }

    fn popup(&self, _cx: &Ctx) -> Option<Node> {
        let st = self.state.lock();
        Some(popup_content(&self.settings, &st.snapshot, st.refreshing))
    }

    fn on_action(&mut self, name: &str, _arg: &Arg) {
        if name == "refresh" {
            // Coalesces like Swift's `refreshPending`: a poke during a fetch runs once more after it.
            self.poller.poke();
        }
    }
}

fn mono(s: impl Into<String>, size: f64, weight: Weight) -> Node {
    text(s).size(size).weight(weight).mono()
}

fn secondary() -> Color {
    Color::WHITE.opacity(SECONDARY)
}

fn tertiary() -> Color {
    Color::WHITE.opacity(TERTIARY)
}

fn percent(progress: f64) -> String {
    format!("{}%", (progress * 100.0) as i64)
}

fn bar_content(state: SyncState, progress: f64) -> Node {
    let c = state.color();
    let show_pct = matches!(state, SyncState::Syncing | SyncState::Scanning);
    hstack(
        6.0,
        vec![
            symbol("arrow.triangle.2.circlepath").size(12.0).weight(Weight::Semibold).color(c),
            vstack(
                2.0,
                vec![
                    hstack(
                        4.0,
                        vec![
                            mono(state.compact_label(), 8.0, Weight::Bold),
                            mono(percent(progress), 8.0, Weight::Medium).when(show_pct),
                        ],
                    )
                    .color(c),
                    progress_bar(progress, Some(48.0), 3.0, c, Color::WHITE.opacity(0.2)),
                ],
            )
            .align(Align::Start),
        ],
    )
    .tooltip(format!("Syncthing: {}", state.display_name()))
}

fn progress_bar(value: f64, w: Option<f64>, h: f64, fill: Color, track: Color) -> Node {
    crate::ui::progress(value.clamp(0.0, 1.0), w, h, fill, track)
}

fn popup_content(settings: &Settings, snap: &Snapshot, refreshing: bool) -> Node {
    let state = snap.state;
    let notice_node = if let Some(err) = snap.error_message.as_deref().filter(|_| snap.is_current()) {
        notice(err, "exclamationmark.triangle", state, refreshing, true)
    } else if state == SyncState::Paused {
        notice(
            "A machine has this folder paused. It resumes automatically when that machine unpauses it.",
            "pause.circle",
            state,
            refreshing,
            true,
        )
    } else {
        notice(
            &format!(
                "RAM is reported by {}'s Syncthing process. Query the other machine's API to see its RAM.",
                settings.local_name
            ),
            "info.circle",
            state,
            refreshing,
            false,
        )
    };
    let body = if snap.is_current() && !snap.peers.is_empty() { peer_sections(snap) } else { progress_section(snap) };
    vstack(
        15.0,
        vec![
            header(settings, snap, refreshing),
            body,
            detail_panel(settings, snap),
            notice_node,
            footer(snap, refreshing),
        ],
    )
    .align(Align::Start)
    .fill_w(Align::Start)
    .width(370.0)
    .pad(20.0)
    .fg(Color::WHITE)
}

fn header(settings: &Settings, snap: &Snapshot, refreshing: bool) -> Node {
    let c = snap.state.color();
    let subtitle = if snap.is_locally_paused() {
        format!("{} / {}", settings.local_name, settings.folder_id)
    } else {
        format!("{} ↔ {} machines", settings.local_name, snap.peers.len())
    };
    let mut refresh = symbol("arrow.clockwise").size(12.0).weight(Weight::Semibold).color(secondary());
    if !refreshing {
        refresh = refresh.msg("refresh", Arg::None);
    }
    hstack(
        10.0,
        vec![
            zstack(vec![
                Node::Shape {
                    shape: Shape::Rounded(7.0),
                    fill: c.opacity(0.15),
                    stroke: None,
                    w: Some(32.0),
                    h: Some(32.0),
                },
                symbol("arrow.triangle.2.circlepath").size(15.0).weight(Weight::Semibold).color(c),
            ])
            .frame(32.0, 32.0),
            vstack(
                1.0,
                vec![
                    text("Syncthing").size(14.0).weight(Weight::Semibold),
                    text(subtitle).size(10.0).mono().color(secondary()),
                ],
            )
            .align(Align::Start),
            Node::Spacer(12.0),
            refresh.tooltip("Refresh Syncthing status"),
        ],
    )
}

fn displayed_bytes(snap: &Snapshot, bytes: i64) -> String {
    if !snap.is_current() || snap.state == SyncState::Unavailable {
        return "-".into();
    }
    format_bytes(bytes.max(0))
}

fn displayed_memory(snap: &Snapshot, bytes: i64) -> String {
    if !snap.is_current() || bytes <= 0 {
        return "-".into();
    }
    format_bytes(bytes)
}

fn progress_section(snap: &Snapshot) -> Node {
    let c = snap.state.color();
    let paused = snap.is_locally_paused();
    let progress = snap.progress();
    let small = |s: String| text(s).size(10.0).mono().color(secondary());
    vstack(
        8.0,
        vec![
            hstack(
                8.0,
                vec![
                    text(snap.state.display_name()).size(12.0).weight(Weight::Semibold).color(c),
                    spacer(),
                    mono(if paused { "-".into() } else { percent(progress) }, 20.0, Weight::Semibold),
                ],
            ),
            progress_bar(progress, None, 7.0, c, Color::WHITE.opacity(0.15)),
            hstack(
                8.0,
                vec![
                    small(if paused {
                        "Sync paused".into()
                    } else {
                        format!("{} synced", displayed_bytes(snap, snap.synced_bytes()))
                    }),
                    spacer(),
                    small(if paused {
                        "Progress unavailable".into()
                    } else {
                        format!("{} remaining", displayed_bytes(snap, snap.need_bytes))
                    }),
                ],
            ),
        ],
    )
    .align(Align::Start)
}

fn peer_sections(snap: &Snapshot) -> Node {
    let rows = snap
        .peers
        .iter()
        .map(|peer| {
            let c = peer.state.color();
            let small = |s: String| text(s).size(9.0).mono().color(secondary());
            let remaining = if peer.need_bytes > 0 {
                format!("{} remaining", displayed_bytes(snap, peer.need_bytes))
            } else {
                "Up to date".into()
            };
            vstack(
                6.0,
                vec![
                    hstack(
                        8.0,
                        vec![
                            mono(peer.name.clone(), 11.0, Weight::Semibold),
                            spacer(),
                            mono(format!("{}%", peer.completion as i64), 12.0, Weight::Bold).color(c),
                        ],
                    ),
                    progress_bar(peer.completion / 100.0, None, 6.0, c, Color::WHITE.opacity(0.15)),
                    hstack(8.0, vec![small(peer.state.display_name().into()), spacer(), small(remaining)]),
                ],
            )
            .align(Align::Start)
        })
        .collect();
    vstack(10.0, rows).align(Align::Start)
}

fn detail_row(label: &str, value: &str, trailing: String) -> Node {
    hstack(
        10.0,
        vec![
            mono(label, 9.0, Weight::Bold).color(tertiary()).frame_spec(FrameSpec {
                w: Some(48.0),
                align_h: Align::Start,
                ..Default::default()
            }),
            mono(value, 11.0, Weight::Medium),
            Node::Spacer(8.0),
            mono(trailing, 9.0, Weight::Bold).color(secondary()),
        ],
    )
    .pad_h(11.0)
    .pad_v(9.0)
}

fn detail_panel(settings: &Settings, snap: &Snapshot) -> Node {
    let paused = snap.is_locally_paused();
    let line = || divider(Color::WHITE.opacity(0.08));
    let mut rows = vec![detail_row(
        "FOLDER",
        &settings.folder_id,
        snap.folder_state.as_deref().map_or("UNKNOWN".into(), str::to_uppercase),
    )];
    if !paused {
        rows.push(line());
        rows.push(detail_row(
            "HOSTS",
            &format!("{} machines", snap.peers.len()),
            if snap.peer_connected { "ONLINE" } else { "CHECK PEERS" }.into(),
        ));
    }
    rows.push(line());
    rows.push(detail_row("ITEMS", "Pending changes", if paused { "-".into() } else { snap.need_items.to_string() }));
    rows.push(line());
    rows.push(detail_row("RAM", "Runtime reserved", displayed_memory(snap, snap.process_memory_bytes)));
    rows.push(line());
    rows.push(detail_row("HEAP", "Allocated", displayed_memory(snap, snap.heap_memory_bytes)));
    vstack(0.0, rows)
        .bg(Color::WHITE.opacity(0.055), Shape::Rounded(8.0))
        .border(Color::WHITE.opacity(0.08), 1.0, Shape::Rounded(8.0))
        .clip()
}

fn notice(message: &str, icon: &str, state: SyncState, refreshing: bool, retryable: bool) -> Node {
    let c = state.color();
    let mut children = vec![
        symbol(icon).size(10.0).weight(Weight::Semibold).color(c).pad_edges(1.0, 0.0, 0.0, 0.0),
        text(message).size(10.0).color(secondary()).lines(0),
    ];
    if retryable {
        let mut retry = hstack(
            3.0,
            vec![symbol("arrow.clockwise").size(9.0).weight(Weight::Bold), mono("RETRY", 9.0, Weight::Bold)],
        )
        .color(c);
        if !refreshing {
            retry = retry.msg("refresh", Arg::None);
        }
        children.push(Node::Spacer(6.0));
        children.push(retry.tooltip("Check Syncthing again now"));
    }
    hstack(8.0, children).align(Align::Start).pad_h(10.0).pad_v(8.0).bg(c.opacity(0.08), Shape::Rounded(7.0))
}

fn footer(snap: &Snapshot, refreshing: bool) -> Node {
    let last = match snap.checked_at {
        Some(t) => format_time(t),
        None if refreshing => "CHECKING...".into(),
        None => "NEVER".into(),
    };
    hstack(
        8.0,
        vec![
            mono("LAST CHECK", 9.0, Weight::Bold).color(tertiary()),
            spacer(),
            mono(last, 10.0, Weight::Medium).color(secondary()),
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::model::Peer;
    use super::*;
    use crate::ui::tests::FakeMeasure;

    fn render_popup(snap: &Snapshot, refreshing: bool) -> Scene {
        let settings = Settings { api_key: "test".into(), ..Settings::from_config(&Table::new()) };
        let node = popup_content(&settings, snap, refreshing);
        render(&node, &FakeMeasure, Size::new(INF, INF), &ScrollOffsets::new(), Color::WHITE)
    }

    fn texts(scene: &Scene) -> Vec<String> {
        scene
            .draws
            .iter()
            .filter_map(|d| if let Draw::Text { text, .. } = d { Some(text.clone()) } else { None })
            .collect()
    }

    fn paused_peer_snapshot() -> Snapshot {
        let peer = |id: &str, name: &str, state, completion, need_bytes, need_items| Peer {
            id: id.into(),
            name: name.into(),
            connected: true,
            state,
            completion,
            need_bytes,
            need_items,
        };
        Snapshot {
            state: SyncState::Paused,
            folder_state: Some("idle".into()),
            peer_connected: true,
            completion: 97.76,
            global_bytes: 46_915_167_712,
            need_bytes: 1_050_866_299,
            need_items: 39_562,
            process_memory_bytes: 29_686_024,
            heap_memory_bytes: 7_141_816,
            peer_device_id: Some("REMOTE".into()),
            error_message: None,
            checked_at: Some(SystemTime::now()),
            peers: vec![
                peer("local", "Saturn", SyncState::Synced, 100.0, 0, 0),
                peer("REMOTE", "Jupiter", SyncState::Paused, 97.76, 1_050_866_299, 39_562),
            ],
        }
    }

    #[test]
    fn paused_peer_popup_renders_retry_affordance() {
        let scene = render_popup(&paused_peer_snapshot(), false);
        assert!(scene.size.w > 300.0 && scene.size.h > 300.0, "{:?}", scene.size);
        assert_eq!(scene.size.w, 410.0);
        let t = texts(&scene);
        for expected in
            ["RETRY", "Saturn ↔ 2 machines", "97%", "1,002.2 MB remaining", "Up to date", "IDLE", "39562", "28.3 MB"]
        {
            assert!(t.iter().any(|s| s == expected), "missing {expected:?} in {t:?}");
        }
        let retry_hits = scene.hits.iter().filter(|h| h.action == Action::Msg("refresh", Arg::None)).count();
        assert_eq!(retry_hits, 2);
    }

    #[test]
    fn refreshing_disables_refresh_buttons() {
        let scene = render_popup(&paused_peer_snapshot(), true);
        assert!(scene.hits.is_empty());
    }

    #[test]
    fn initial_popup_shows_placeholders() {
        let scene = render_popup(&Snapshot::initial(), true);
        let t = texts(&scene);
        for expected in ["Checking", "0%", "- synced", "- remaining", "UNKNOWN", "CHECK PEERS", "CHECKING..."] {
            assert!(t.iter().any(|s| s == expected), "missing {expected:?} in {t:?}");
        }
        assert!(t.iter().any(|s| s.starts_with("RAM is reported by Saturn's")));
    }

    #[test]
    fn locally_paused_popup_hides_hosts() {
        let snap = Snapshot {
            state: SyncState::Paused,
            folder_state: Some("paused".into()),
            error_message: Some("The developer folder is paused on Saturn.".into()),
            checked_at: Some(SystemTime::now()),
            ..Snapshot::initial()
        };
        let t = texts(&render_popup(&snap, false));
        assert!(t.iter().any(|s| s == "Saturn / developer"));
        assert!(t.iter().any(|s| s == "Progress unavailable"));
        assert!(t.iter().any(|s| s == "PAUSED"));
        assert!(!t.iter().any(|s| s == "HOSTS"));
    }

    #[test]
    fn bar_shows_percentage_only_while_syncing() {
        let go = |state, p| {
            let s =
                render(&bar_content(state, p), &FakeMeasure, Size::new(INF, INF), &ScrollOffsets::new(), Color::WHITE);
            texts(&s)
        };
        assert_eq!(go(SyncState::Syncing, 0.426), ["SYNCING", "42%"]);
        assert_eq!(go(SyncState::Synced, 1.0), ["SYNC"]);
        assert_eq!(go(SyncState::Unavailable, 0.0), ["ERROR"]);
    }
}
