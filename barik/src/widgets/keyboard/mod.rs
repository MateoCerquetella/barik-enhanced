//! Keyboard input source indicator and switcher (Swift `Information/KeyboardLayout*`).
//!
//! Text Input Source (TIS) calls are main-thread only, so the poller thread
//! just schedules the read on the main queue.

use super::*;
use crate::poll::Poller;
use crate::sys;
use std::time::Duration;

const REFRESH: Duration = Duration::from_secs(10);
/// TIS reports a new selection a moment after `TISSelectInputSource`
/// (Swift waited 100 ms before re-reading).
const SWITCH_SETTLE: Duration = Duration::from_millis(150);
const SECONDARY: Color = crate::theme::rgba(1.0, 1.0, 1.0, 0.55);

#[derive(Clone, Debug, PartialEq)]
struct State {
    current: String,
    sources: Vec<String>,
}

impl Default for State {
    fn default() -> Self {
        State { current: "EN".into(), sources: Vec::new() }
    }
}

/// Compact label for an input source's localized name.
fn abbreviate(name: &str) -> String {
    const KNOWN: [(&str, &str); 13] = [
        ("english", "EN"),
        ("spanish", "ES"),
        ("french", "FR"),
        ("german", "DE"),
        ("italian", "IT"),
        ("portuguese", "PT"),
        ("russian", "RU"),
        ("chinese", "中文"),
        ("japanese", "日本語"),
        ("korean", "한국어"),
        ("arabic", "العربية"),
        ("emoji", "😀"),
        ("symbol", "⌘"),
    ];
    let lower = name.to_lowercase();
    KNOWN
        .iter()
        .find(|(key, _)| lower.contains(key))
        .map(|(_, abbr)| (*abbr).to_owned())
        .unwrap_or_else(|| name.chars().take(3).collect::<String>().to_uppercase())
}

/// Source after the current one, wrapping; the first when the current one is unknown.
fn next_index(current: Option<usize>, count: usize) -> Option<usize> {
    (count > 0).then(|| (current.unwrap_or(0) + 1) % count)
}

#[cfg(target_os = "macos")]
mod tis {
    use objc2_core_foundation::{CFArray, CFBoolean, CFDictionary, CFRetained, CFString, CFType};
    use std::ffi::c_void;
    use std::ptr::NonNull;

    #[link(name = "Carbon", kind = "framework")]
    extern "C" {
        static kTISPropertyInputSourceCategory: &'static CFString;
        static kTISCategoryKeyboardInputSource: &'static CFString;
        static kTISPropertyInputSourceIsSelectCapable: &'static CFString;
        static kTISPropertyLocalizedName: &'static CFString;
        fn TISCreateInputSourceList(properties: &CFDictionary, include_all_installed: u8) -> Option<NonNull<CFArray>>;
        fn TISCopyCurrentKeyboardInputSource() -> Option<NonNull<CFType>>;
        fn TISGetInputSourceProperty(source: &CFType, key: &CFString) -> *const c_void;
        fn TISSelectInputSource(source: &CFType) -> i32;
    }

    fn name_of(source: &CFType) -> Option<String> {
        // SAFETY: kTISPropertyLocalizedName is a CFString owned by the source (Get rule).
        unsafe {
            let p = TISGetInputSourceProperty(source, kTISPropertyLocalizedName);
            (!p.is_null()).then(|| (*(p as *const CFString)).to_string())
        }
    }

    fn selectable(source: &CFType) -> bool {
        // SAFETY: kTISPropertyInputSourceIsSelectCapable is a CFBoolean (Get rule).
        unsafe {
            let p = TISGetInputSourceProperty(source, kTISPropertyInputSourceIsSelectCapable);
            !p.is_null() && (*(p as *const CFBoolean)).as_bool()
        }
    }

    /// Runs `f` over the enabled keyboard input sources while the list is alive.
    fn with_sources<R>(f: impl FnOnce(&[&CFType]) -> R) -> R {
        // SAFETY: the Create-rule array is owned by `CFRetained`; elements are
        // TISInputSources borrowed for the array's lifetime. Main thread only.
        unsafe {
            let filter = CFDictionary::<CFString, CFString>::from_slices(
                &[kTISPropertyInputSourceCategory],
                &[kTISCategoryKeyboardInputSource],
            );
            let Some(raw) = TISCreateInputSourceList(filter.as_opaque(), 0) else {
                return f(&[]);
            };
            let list: CFRetained<CFArray> = CFRetained::from_raw(raw);
            let sources: Vec<&CFType> = (0..list.count())
                .map(|i| &*(list.value_at_index(i) as *const CFType))
                .filter(|s| selectable(s))
                .collect();
            f(&sources)
        }
    }

    fn current() -> Option<CFRetained<CFType>> {
        // SAFETY: Copy rule: the returned source is owned by `CFRetained`.
        unsafe { TISCopyCurrentKeyboardInputSource().map(|p| CFRetained::from_raw(p)) }
    }

    pub fn source_names() -> Vec<String> {
        with_sources(|sources| sources.iter().filter_map(|s| name_of(s)).collect())
    }

    pub fn current_name() -> Option<String> {
        current().and_then(|c| name_of(&c))
    }

    pub fn select_named(name: &str) {
        with_sources(|sources| {
            if let Some(s) = sources.iter().find(|s| name_of(s).as_deref() == Some(name)) {
                // SAFETY: valid source from the live list.
                unsafe { TISSelectInputSource(s) };
            }
        })
    }

    pub fn select_next() {
        let cur = current();
        with_sources(|sources| {
            let idx = cur.as_deref().and_then(|c| sources.iter().position(|s| *s == c));
            if let Some(next) = super::next_index(idx, sources.len()) {
                // SAFETY: valid source from the live list.
                unsafe { TISSelectInputSource(sources[next]) };
            }
        })
    }
}

#[cfg(not(target_os = "macos"))]
mod tis {
    pub fn source_names() -> Vec<String> {
        Vec::new()
    }

    pub fn current_name() -> Option<String> {
        None
    }

    pub fn select_named(_name: &str) {}

    pub fn select_next() {}
}

fn refresh_current(state: &Shared<State>) {
    if let Some(name) = tis::current_name() {
        let abbr = abbreviate(&name);
        if state.lock().current != abbr {
            state.update(|s| s.current = abbr);
        }
    }
}

fn refresh_sources(state: &Shared<State>) {
    let names = tis::source_names();
    if state.lock().sources != names {
        state.update(|s| s.sources = names);
    }
    refresh_current(state);
}

pub fn create(_cfg: &Table, _root: &Config) -> Box<dyn Widget> {
    let state = Shared::new(State::default());
    let s = state.clone();
    sys::run_on_main(move || refresh_sources(&s));
    let s = state.clone();
    let poller = Poller::spawn(
        "keyboard",
        || REFRESH,
        move || {
            let s = s.clone();
            sys::run_on_main(move || refresh_current(&s));
        },
    );
    Box::new(KeyboardWidget { state, _poller: poller })
}

struct KeyboardWidget {
    state: Shared<State>,
    _poller: Poller,
}

/// Re-reads the current source after [`SWITCH_SETTLE`], waiting off the main thread.
fn refresh_after_switch(state: &Shared<State>) {
    let s = state.clone();
    let spawned =
        std::thread::Builder::new().name("barik-keyboard-settle".into()).stack_size(128 * 1024).spawn(move || {
            std::thread::sleep(SWITCH_SETTLE);
            sys::run_on_main(move || refresh_current(&s));
        });
    if spawned.is_err() {
        let s = state.clone();
        sys::run_on_main(move || refresh_current(&s));
    }
}

fn bar_view(current: &str, color: Color) -> Node {
    text(current).size(10.0).weight(Weight::Semibold).mono().color(color).min_w(20.0)
}

fn popup_view(st: &State) -> Node {
    let header = hstack(
        12.0,
        vec![
            symbol("keyboard").size(24.0).weight(Weight::Medium).frame(30.0, 30.0),
            vstack(
                2.0,
                vec![
                    text("Keyboard Layout").size(13.0).weight(Weight::Semibold),
                    text(format!("Current: {}", st.current)).size(10.0).color(SECONDARY),
                ],
            )
            .align(Align::Start),
            spacer(),
        ],
    );
    let body = if st.sources.is_empty() {
        vec![text("No additional layouts available").color(SECONDARY)]
    } else {
        let rows = st
            .sources
            .iter()
            .map(|source| {
                hstack(
                    8.0,
                    vec![
                        text(source.clone()),
                        spacer(),
                        symbol("checkmark").color(Color::GREEN).when(source.contains(st.current.as_str())),
                    ],
                )
                .pad_edges(8.0, 12.0, 8.0, 12.0)
                .bg(Color::WHITE.opacity(0.1), Shape::Rounded(6.0))
                .msg("select", Arg::Str(source.clone()))
            })
            .collect();
        vec![
            vstack(8.0, rows),
            divider(Color::WHITE.opacity(0.3)),
            text("Switch to Next Layout")
                .pad_edges(8.0, 16.0, 8.0, 16.0)
                .bg(Color::BLUE, Shape::Rounded(8.0))
                .msg("next", Arg::None),
        ]
    };
    let mut children = vec![header];
    children.extend(body);
    vstack(16.0, children).pad(20.0).width(250.0).fg(Color::WHITE)
}

impl Widget for KeyboardWidget {
    fn view(&self, cx: &Ctx) -> Node {
        let current = self.state.lock().current.clone();
        // Swift styles this `.primary` and skips the capsule background.
        bar_view(&current, cx.theme.foreground).popup_on_tap().tooltip(format!("Current keyboard layout: {current}"))
    }

    fn popup(&self, _cx: &Ctx) -> Option<Node> {
        Some(popup_view(&self.state.lock()))
    }

    fn on_action(&mut self, name: &str, arg: &Arg) {
        match name {
            "select" => tis::select_named(arg.str()),
            "next" => tis::select_next(),
            _ => return,
        }
        refresh_after_switch(&self.state);
    }

    fn popup_visibility(&mut self, open: bool) {
        if open {
            let s = self.state.clone();
            sys::run_on_main(move || refresh_sources(&s));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::tests::FakeMeasure;

    fn scene(node: &Node) -> Scene {
        render(node, &FakeMeasure, Size::new(INF, INF), &ScrollOffsets::new(), Color::WHITE)
    }

    #[test]
    fn abbreviations_match_swift() {
        assert_eq!(abbreviate("English"), "EN");
        assert_eq!(abbreviate("Spanish - ISO"), "ES");
        assert_eq!(abbreviate("Pinyin - Simplified Chinese"), "中文");
        assert_eq!(abbreviate("Emoji & Symbols"), "😀");
        assert_eq!(abbreviate("U.S."), "U.S");
        assert_eq!(abbreviate("ABC"), "ABC");
        assert_eq!(abbreviate("Dvorak"), "DVO");
        assert_eq!(abbreviate("Ελληνικά"), "ΕΛΛ");
    }

    #[test]
    fn next_index_wraps() {
        assert_eq!(next_index(Some(0), 3), Some(1));
        assert_eq!(next_index(Some(2), 3), Some(0));
        assert_eq!(next_index(None, 3), Some(1));
        assert_eq!(next_index(None, 0), None);
    }

    #[test]
    fn popup_lists_sources_with_checkmark_and_actions() {
        let st = State { current: "U.S".into(), sources: vec!["U.S.".into(), "Spanish - ISO".into()] };
        let s = scene(&popup_view(&st));
        let checks = s.draws.iter().filter(|d| matches!(d, Draw::Symbol { name, .. } if name == "checkmark")).count();
        assert_eq!(checks, 1);
        let actions: Vec<_> = s.hits.iter().map(|h| h.action.clone()).collect();
        assert_eq!(
            actions,
            [
                Action::Msg("select", Arg::Str("U.S.".into())),
                Action::Msg("select", Arg::Str("Spanish - ISO".into())),
                Action::Msg("next", Arg::None),
            ]
        );
        assert_eq!(s.size.w, 250.0);
    }

    #[test]
    fn popup_without_sources_shows_hint() {
        let s = scene(&popup_view(&State::default()));
        let texts: Vec<_> = s
            .draws
            .iter()
            .filter_map(|d| match d {
                Draw::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(texts, ["Keyboard Layout", "Current: EN", "No additional layouts available"]);
        assert!(s.hits.is_empty());
    }

    #[test]
    fn bar_text_has_min_width() {
        let s = scene(&bar_view("EN", Color::WHITE));
        assert_eq!(s.size.w, 20.0);
    }
}
