//! Spaces: one chip per workspace with the app icons of its windows, backed
//! by yabai, AeroSpace or OmniWM, whichever is running.
//!
//! A single poller owns the provider: it detects the window manager, runs
//! queued focus requests and fetches spaces, so fetches never overlap and the
//! provider is never touched from two threads.

mod aerospace;
mod omniwm;
mod runner;
mod yabai;

use super::*;
use crate::config::{get_bool, get_i64, get_str_list};
use crate::perf::{self, Source};
use crate::poll::Poller;
use runner::{Breaker, Cli};
use std::collections::HashMap;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::Duration;

#[derive(Clone, Debug, PartialEq)]
pub struct Window {
    pub id: i64,
    pub title: String,
    pub app_name: Option<String>,
    pub is_focused: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Space {
    pub id: String,
    pub is_focused: bool,
    pub windows: Vec<Window>,
}

/// Appends each `(space id, window)` to its space, keeping window order, and
/// drops spaces left without windows. Unknown space ids are ignored.
fn group_windows(mut spaces: Vec<Space>, windows: impl IntoIterator<Item = (String, Window)>) -> Vec<Space> {
    let mut index: HashMap<String, usize> = HashMap::new();
    for (i, s) in spaces.iter().enumerate() {
        index.entry(s.id.clone()).or_insert(i);
    }
    for (space_id, w) in windows {
        if let Some(&i) = index.get(&space_id) {
            spaces[i].windows.push(w);
        }
    }
    spaces.retain(|s| !s.windows.is_empty());
    spaces
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Yabai,
    Aerospace,
    OmniWM,
}

/// yabai wins over OmniWM, which wins over AeroSpace.
fn detect_kind<S: AsRef<str>>(running_lowercased: &[S]) -> Option<Kind> {
    let has = |name: &str| running_lowercased.iter().any(|n| n.as_ref() == name);
    if has("yabai") {
        Some(Kind::Yabai)
    } else if has("omniwm") {
        Some(Kind::OmniWM)
    } else if has("aerospace") {
        Some(Kind::Aerospace)
    } else {
        None
    }
}

#[cfg(target_os = "macos")]
fn running_app_names() -> Vec<String> {
    use objc2_app_kit::NSWorkspace;
    // Documented as thread-safe; the pool drains autoreleased names on this
    // poller thread, which has no pool of its own.
    objc2::rc::autoreleasepool(|_| {
        NSWorkspace::sharedWorkspace()
            .runningApplications()
            .iter()
            .filter_map(|app| app.localizedName())
            .map(|name| name.to_string().to_lowercase())
            .collect()
    })
}

#[cfg(not(target_os = "macos"))]
fn running_app_names() -> Vec<String> {
    Vec::new()
}

struct Paths {
    yabai: String,
    aerospace: String,
    omniwm: String,
}

enum Provider {
    Yabai(yabai::Yabai),
    Aerospace(aerospace::Aerospace),
    OmniWM(omniwm::OmniWM),
}

impl Provider {
    fn new(kind: Kind, paths: &Paths) -> Provider {
        match kind {
            Kind::Yabai => Provider::Yabai(yabai::Yabai { run: Box::new(Cli { path: paths.yabai.clone() }) }),
            Kind::Aerospace => Provider::Aerospace(aerospace::Aerospace {
                run: Box::new(Cli { path: paths.aerospace.clone() }),
                breaker: Breaker::default(),
            }),
            Kind::OmniWM => Provider::OmniWM(omniwm::OmniWM {
                run: Box::new(Cli { path: paths.omniwm.clone() }),
                breaker: Breaker::default(),
                opaque_ids: HashMap::new(),
            }),
        }
    }

    fn kind(&self) -> Kind {
        match self {
            Provider::Yabai(_) => Kind::Yabai,
            Provider::Aerospace(_) => Kind::Aerospace,
            Provider::OmniWM(_) => Kind::OmniWM,
        }
    }

    fn spaces(&mut self) -> Option<Vec<Space>> {
        match self {
            Provider::Yabai(p) => p.spaces(),
            Provider::Aerospace(p) => p.spaces(),
            Provider::OmniWM(p) => p.spaces(),
        }
    }

    fn focus_space(&mut self, id: &str, need_window_focus: bool) {
        match self {
            Provider::Yabai(p) => p.focus_space(id, need_window_focus),
            Provider::Aerospace(p) => p.focus_space(id),
            Provider::OmniWM(p) => p.focus_space(id),
        }
    }

    fn focus_window(&mut self, id: i64) {
        match self {
            Provider::Yabai(p) => p.focus_window(id),
            Provider::Aerospace(p) => p.focus_window(id),
            Provider::OmniWM(p) => p.focus_window(id),
        }
    }

    fn handle(&mut self, req: Request) {
        match req {
            Request::Space(id) => self.focus_space(&id, true),
            Request::Window { space_id, window_id } => {
                self.focus_space(&space_id, false);
                std::thread::sleep(Duration::from_millis(100));
                self.focus_window(window_id);
            }
        }
    }
}

#[derive(Debug, PartialEq)]
enum Request {
    Space(String),
    Window { space_id: String, window_id: i64 },
}

/// Window tap argument: `"<window id>:<space id>"` (space ids may hold colons).
fn parse_window_arg(arg: &str) -> Option<Request> {
    let (wid, space_id) = arg.split_once(':')?;
    Some(Request::Window { space_id: space_id.to_owned(), window_id: wid.parse().ok()? })
}

struct Engine {
    paths: Paths,
    provider: Option<Provider>,
    requests: Receiver<Request>,
    state: Shared<Vec<Space>>,
}

impl Engine {
    fn tick(&mut self) {
        let kind = detect_kind(&running_app_names());
        if self.provider.as_ref().map(Provider::kind) != kind {
            self.provider = kind.map(|k| Provider::new(k, &self.paths));
        }
        let Some(provider) = self.provider.as_mut() else {
            while self.requests.try_recv().is_ok() {}
            self.state.set(Vec::new());
            return;
        };
        while let Ok(req) = self.requests.try_recv() {
            provider.handle(req);
        }
        // On failure the last good spaces stay visible, as in the Swift app.
        if let Some(mut spaces) = provider.spaces() {
            spaces.sort_by(|a, b| a.id.cmp(&b.id));
            self.state.set(spaces);
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Settings {
    show_key: bool,
    show_title: bool,
    title_max_length: i64,
    always_display_app_name_for: Vec<String>,
}

impl Settings {
    fn from(cfg: &Table) -> Settings {
        Settings {
            show_key: get_bool(cfg, "space.show-key").unwrap_or(true),
            show_title: get_bool(cfg, "window.show-title").unwrap_or(true),
            title_max_length: get_i64(cfg, "window.title.max-length").unwrap_or(50),
            always_display_app_name_for: get_str_list(cfg, "window.title.always-display-app-name-for"),
        }
    }
}

/// Title next to the focused window's icon: the window title when the space
/// holds several windows of the same app (unless that app is listed in
/// `always-display-app-name-for`), the app name otherwise.
fn window_label(space: &Space, window: &Window, settings: &Settings) -> String {
    let same_app = space.windows.iter().filter(|w| w.app_name == window.app_name).count();
    let always_app =
        window.app_name.as_ref().is_some_and(|a| settings.always_display_app_name_for.iter().any(|x| x == a));
    let title =
        if same_app > 1 && !always_app { window.title.clone() } else { window.app_name.clone().unwrap_or_default() };
    let max = if space.windows.len() > 3 { settings.title_max_length.min(20) } else { settings.title_max_length };
    truncate(&title, max.max(0) as usize)
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() > max {
        format!("{}...", s.chars().take(max).collect::<String>())
    } else {
        s.to_owned()
    }
}

fn gap(w: f64) -> Node {
    Node::Empty.width(w)
}

fn window_view(space: &Space, window: &Window, settings: &Settings, cx: &Ctx) -> Node {
    let space_focused = space.windows.iter().any(|w| w.is_focused);
    let dimmed = space_focused && !window.is_focused;
    let icon = match &window.app_name {
        // shortcut: no image opacity in the view tree, so unfocused icons in the focused space are not dimmed.
        Some(app) => image(ImageSrc::AppIcon(app.clone()), 21.0, 21.0),
        None => symbol("questionmark.circle")
            .size(19.0)
            .color(cx.theme.foreground.opacity(if dimmed { 0.5 } else { 1.0 }))
            .frame(21.0, 21.0),
    };
    let title = window_label(space, window, settings);
    let title_view = if window.is_focused && !title.is_empty() && settings.show_title {
        hstack(8.0, vec![text(title).weight(Weight::Semibold), gap(5.0)])
    } else {
        Node::Empty
    };
    let selected = !settings.show_title && window.is_focused;
    hstack(8.0, vec![icon, title_view])
        .pad(2.0)
        .bg(if selected { cx.theme.selected } else { Color::CLEAR }, Shape::Rounded(8.0))
        .height(30.0)
        .msg("window", Arg::Str(format!("{}:{}", window.id, space.id)))
}

fn space_view(space: &Space, settings: &Settings, cx: &Ctx) -> Node {
    let focused = space.is_focused || space.windows.iter().any(|w| w.is_focused);
    let compact = cx.bar_height() < 30.0;
    let mut row = vec![gap(10.0)];
    if settings.show_key {
        row.push(text(space.id.clone()).weight(Weight::Semibold).min_w(15.0));
        row.push(gap(5.0));
    }
    row.push(hstack(2.0, space.windows.iter().map(|w| window_view(space, w, settings, cx)).collect()));
    row.push(gap(10.0));
    let (fill, shape) = if compact {
        (if focused { cx.theme.no_active } else { Color::CLEAR }, Shape::Rect)
    } else {
        (if focused { cx.theme.active } else { cx.theme.no_active }, Shape::Rounded(8.0))
    };
    hstack(0.0, row).height(30.0).bg(fill, shape).msg("space", Arg::Str(space.id.clone()))
}

struct SpacesWidget {
    state: Shared<Vec<Space>>,
    settings: Settings,
    requests: Sender<Request>,
    poller: Poller,
}

pub fn create(cfg: &Table, root: &Config) -> Box<dyn Widget> {
    let state = Shared::new(Vec::new());
    let (tx, rx) = channel();
    let mut engine = Engine {
        paths: Paths {
            yabai: root.yabai_path.clone(),
            aerospace: root.aerospace_path.clone(),
            omniwm: root.omniwm_path.clone(),
        },
        provider: None,
        requests: rx,
        state: state.clone(),
    };
    let poller = Poller::spawn("spaces", || perf::interval(Source::Spaces), move || engine.tick());
    Box::new(SpacesWidget { state, settings: Settings::from(cfg), requests: tx, poller })
}

impl Widget for SpacesWidget {
    fn view(&self, cx: &Ctx) -> Node {
        let spaces = self.state.lock();
        let items = spaces.iter().map(|s| space_view(s, &self.settings, cx)).collect();
        let content = hstack(if cx.bar_height() < 30.0 { 0.0 } else { 8.0 }, items);
        bar_item_padded(content, cx, 5.0).fg(cx.theme.foreground)
    }

    fn on_action(&mut self, name: &str, arg: &Arg) {
        let req = match name {
            "space" => Request::Space(arg.str().to_owned()),
            "window" => match parse_window_arg(arg.str()) {
                Some(r) => r,
                None => return,
            },
            _ => return,
        };
        if self.requests.send(req).is_ok() {
            self.poller.poke();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Theme;
    use crate::ui::tests::FakeMeasure;

    fn win(id: i64, app: Option<&str>, title: &str, focused: bool) -> Window {
        Window { id, title: title.into(), app_name: app.map(Into::into), is_focused: focused }
    }

    fn settings() -> Settings {
        Settings::from(&Table::new())
    }

    #[test]
    fn settings_defaults_and_config_keys() {
        assert_eq!(
            settings(),
            Settings { show_key: true, show_title: true, title_max_length: 50, always_display_app_name_for: vec![] }
        );
        let cfg: Table = r#"
            space.show-key = false
            window.show-title = false
            window.title.max-length = 12
            window.title.always-display-app-name-for = ["Safari", 3]
        "#
        .parse()
        .unwrap();
        assert_eq!(
            Settings::from(&cfg),
            Settings {
                show_key: false,
                show_title: false,
                title_max_length: 12,
                always_display_app_name_for: vec!["Safari".into()]
            }
        );
    }

    #[test]
    fn detection_priority_is_yabai_then_omniwm_then_aerospace() {
        assert_eq!(detect_kind(&["aerospace", "omniwm", "yabai"]), Some(Kind::Yabai));
        assert_eq!(detect_kind(&["aerospace", "omniwm"]), Some(Kind::OmniWM));
        assert_eq!(detect_kind(&["finder", "aerospace"]), Some(Kind::Aerospace));
        assert_eq!(detect_kind(&["finder", "AeroSpace"]), None);
        assert_eq!(detect_kind::<&str>(&[]), None);
    }

    #[test]
    fn label_prefers_app_name_unless_app_repeats() {
        let s = settings();
        let space = Space {
            id: "1".into(),
            is_focused: false,
            windows: vec![
                win(1, Some("Safari"), "Docs", true),
                win(2, Some("Safari"), "Mail web", false),
                win(3, Some("Mail"), "Inbox", false),
            ],
        };
        assert_eq!(window_label(&space, &space.windows[0], &s), "Docs");
        assert_eq!(window_label(&space, &space.windows[2], &s), "Mail");
        let always = Settings { always_display_app_name_for: vec!["Safari".into()], ..s.clone() };
        assert_eq!(window_label(&space, &space.windows[0], &always), "Safari");
        let none = Space { id: "2".into(), is_focused: false, windows: vec![win(4, None, "x", true)] };
        assert_eq!(window_label(&none, &none.windows[0], &s), "");
    }

    #[test]
    fn label_truncates_and_caps_at_20_with_more_than_3_windows() {
        let s = Settings { title_max_length: 5, ..settings() };
        let one = Space { id: "1".into(), is_focused: false, windows: vec![win(1, Some("Terminal"), "t", true)] };
        assert_eq!(window_label(&one, &one.windows[0], &s), "Termi...");
        let long = "A".repeat(30);
        let many = Space {
            id: "1".into(),
            is_focused: false,
            windows: (0..4).map(|i| win(i, Some(&long), "t", i == 0)).collect(),
        };
        let mut s50 = settings();
        s50.always_display_app_name_for = vec![long.clone()];
        assert_eq!(window_label(&many, &many.windows[0], &s50), format!("{}...", "A".repeat(20)));
        assert_eq!(truncate("héllo", 5), "héllo");
    }

    #[test]
    fn grouping_keeps_order_and_drops_empty_and_unknown() {
        let spaces = vec![
            Space { id: "a".into(), is_focused: false, windows: vec![] },
            Space { id: "b".into(), is_focused: true, windows: vec![] },
        ];
        let out = group_windows(
            spaces,
            vec![
                ("b".into(), win(2, None, "x", false)),
                ("z".into(), win(3, None, "y", false)),
                ("b".into(), win(1, None, "w", false)),
            ],
        );
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].windows.iter().map(|w| w.id).collect::<Vec<_>>(), vec![2, 1]);
    }

    #[test]
    fn window_arg_round_trips_space_ids_with_colons() {
        assert_eq!(parse_window_arg("-37:dev:2"), Some(Request::Window { space_id: "dev:2".into(), window_id: -37 }));
        assert_eq!(parse_window_arg("x:1"), None);
        assert_eq!(parse_window_arg("12"), None);
    }

    #[test]
    fn space_chip_layout_and_taps() {
        let theme = Theme::new(true);
        let config = Config::default();
        let cx = Ctx { theme: &theme, config: &config };
        let space = Space {
            id: "2".into(),
            is_focused: false,
            windows: vec![win(7, Some("Safari"), "Docs", true), win(8, Some("Mail"), "Inbox", false)],
        };
        let node = space_view(&space, &settings(), &cx);
        let scene = render(&node, &FakeMeasure, Size::new(INF, 30.0), &ScrollOffsets::new(), Color::WHITE);
        // 10 + key 15 (min) + 5 + [2+21+8+(Safari 42 + 8 + 5)+2] + 2 + [2+21+2] + 10
        assert_eq!(scene.size, Size::new(10.0 + 15.0 + 5.0 + 88.0 + 2.0 + 25.0 + 10.0, 30.0));
        let actions: Vec<_> = scene.hits.iter().map(|h| h.action.clone()).collect();
        assert_eq!(
            actions,
            vec![
                Action::Msg("space", Arg::Str("2".into())),
                Action::Msg("window", Arg::Str("7:2".into())),
                Action::Msg("window", Arg::Str("8:2".into())),
            ]
        );
        assert!(scene.draws.iter().any(|d| matches!(d, Draw::Shape { fill, .. } if *fill == theme.active)));
        assert!(scene.draws.iter().any(|d| matches!(d, Draw::Text { text, .. } if text == "Safari")));
        assert!(!scene.draws.iter().any(|d| matches!(d, Draw::Text { text, .. } if text == "Mail")));
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn engine_without_window_manager_clears_spaces_and_drains_requests() {
        let state = Shared::new(vec![Space { id: "1".into(), is_focused: true, windows: vec![] }]);
        let (tx, rx) = channel();
        tx.send(Request::Space("1".into())).unwrap();
        let mut engine = Engine {
            paths: Paths { yabai: String::new(), aerospace: String::new(), omniwm: String::new() },
            provider: None,
            requests: rx,
            state: state.clone(),
        };
        engine.tick();
        assert!(state.lock().is_empty());
        assert!(engine.requests.try_recv().is_err());
    }
}
