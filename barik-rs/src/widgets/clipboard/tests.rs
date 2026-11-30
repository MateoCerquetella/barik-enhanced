//! Ports of ClipboardManagerTests, ClipboardPresentationTests,
//! ClipboardPrivacyTests and ClipboardRenderingTests.

use super::manager::*;
use super::*;
use crate::ui::tests::FakeMeasure;

#[derive(Default)]
struct Recording {
    change_count: i64,
    stored: Option<String>,
    writes: Vec<String>,
}

impl Recording {
    fn replace(&mut self, t: Option<&str>) {
        self.stored = t.map(str::to_owned);
        self.change_count += 1;
    }
}

impl Pasteboard for Recording {
    fn change_count(&self) -> i64 {
        self.change_count
    }
    fn plain_text(&self) -> Option<String> {
        self.stored.clone()
    }
    fn write(&mut self, text: &str) {
        self.writes.push(text.to_owned());
        self.stored = Some(text.to_owned());
        self.change_count += 1;
    }
}

/// Lets a test change the pasteboard the manager owns between checks.
struct Handle(std::rc::Rc<std::cell::RefCell<Recording>>);

impl Pasteboard for Handle {
    fn change_count(&self) -> i64 {
        self.0.borrow().change_count()
    }
    fn plain_text(&self) -> Option<String> {
        self.0.borrow().plain_text()
    }
    fn write(&mut self, text: &str) {
        self.0.borrow_mut().write(text)
    }
}

fn setup() -> (Manager<Handle>, std::rc::Rc<std::cell::RefCell<Recording>>) {
    let pb = std::rc::Rc::new(std::cell::RefCell::new(Recording::default()));
    (Manager::new(Handle(pb.clone())), pb)
}

fn texts<P: Pasteboard>(m: &Manager<P>) -> Vec<&str> {
    m.entries().iter().map(|e| e.text.as_str()).collect()
}

#[test]
fn monitoring_uses_one_timer_until_last_client_deactivates() {
    let (mut m, _) = setup();
    assert!(m.activate(1, 5));
    assert!(m.is_monitoring());
    assert_eq!(m.active_client_count(), 1);
    assert!(!m.activate(2, 10));
    assert!(m.is_monitoring());
    assert_eq!(m.active_client_count(), 2);
    assert!(!m.deactivate(1));
    assert!(m.is_monitoring());
    assert!(m.deactivate(2));
    assert!(!m.is_monitoring());
    assert_eq!(m.active_client_count(), 0);
    assert!(!m.deactivate(2));
}

#[test]
fn capture_ignores_unusable_values_deduplicates_and_drops_oldest() {
    let (mut m, pb) = setup();
    m.activate(1, 2);
    for v in [Some("first"), Some("first"), Some("  \n\t  "), None] {
        pb.borrow_mut().replace(v);
        m.check_for_changes();
    }
    assert_eq!(texts(&m), vec!["first"]);
    assert!(!m.check_for_changes());
    for v in ["second", "third"] {
        pb.borrow_mut().replace(Some(v));
        assert!(m.check_for_changes());
    }
    assert_eq!(texts(&m), vec!["third", "second"]);
}

#[test]
fn largest_active_limit_is_retained_and_then_trimmed() {
    let (mut m, pb) = setup();
    m.activate(1, 1);
    m.activate(2, 3);
    for v in ["first", "second", "third"] {
        pb.borrow_mut().replace(Some(v));
        m.check_for_changes();
    }
    assert_eq!(m.entries().len(), 3);
    m.deactivate(2);
    assert_eq!(texts(&m), vec!["third"]);
}

#[test]
fn copy_writes_exact_text_and_clear_does_not_erase_pasteboard() {
    let (mut m, pb) = setup();
    m.activate(1, 5);
    let exact = "  original line\nsecond line  ";
    pb.borrow_mut().replace(Some(exact));
    m.check_for_changes();
    let id = m.entries()[0].id;
    assert!(m.copy(id));
    assert_eq!(pb.borrow().writes, vec![exact]);
    assert_eq!(pb.borrow().plain_text().as_deref(), Some(exact));
    assert_eq!(m.entries().len(), 1);
    // The write bumped the change count; it must not be re-recorded.
    assert!(!m.check_for_changes());
    m.clear_history();
    assert!(m.entries().is_empty());
    assert_eq!(pb.borrow().plain_text().as_deref(), Some(exact));
    assert_eq!(pb.borrow().writes, vec![exact]);
    assert!(!m.copy(id));
}

#[test]
fn settings_default_and_clamp_configured_values() {
    assert_eq!(Settings::from(&Table::new()), Settings { max_items: 10, preview_max_length: 40 });
    let min: Table = "max-items = -2\npreview-max-length = 0".parse().unwrap();
    assert_eq!(Settings::from(&min), Settings { max_items: 1, preview_max_length: 8 });
    let max: Table = "max-items = 200\npreview-max-length = 500".parse().unwrap();
    assert_eq!(Settings::from(&max), Settings { max_items: 20, preview_max_length: 120 });
}

#[test]
fn preview_normalizes_whitespace_without_changing_source() {
    let source = "  one\n two\tthree  ";
    assert_eq!(preview(source, usize::MAX), "one two three");
    assert_eq!(preview(source, 8), "one two…");
    assert_eq!(preview(source, 1), "…");
    assert_eq!(preview(source, 13), "one two three");
    assert_eq!(source, "  one\n two\tthree  ");
}

#[test]
fn stored_preview_matches_preview_of_full_text() {
    let (mut m, pb) = setup();
    m.activate(1, 5);
    let long = format!("  head\n\n{}  tail", "word ".repeat(100_000));
    pb.borrow_mut().replace(Some(&long));
    m.check_for_changes();
    let e = &m.entries()[0];
    assert_eq!(e.text, long);
    assert_eq!(e.preview.chars().count(), ROW_PREVIEW_LENGTH);
    for n in [1, 8, 40, 120, ROW_PREVIEW_LENGTH] {
        assert_eq!(preview(&e.preview, n), preview(&long, n), "n = {n}");
    }
    assert_eq!(preview(&long, 12), "head word w…");
    let short = "  a\tb  ";
    for n in [1, 2, 3, 4] {
        assert_eq!(preview(&preview(short, ROW_PREVIEW_LENGTH), n), preview(short, n));
    }
    assert_eq!(preview(short, 3), "a b");
    assert_eq!(preview(short, 2), "a…");
}

#[test]
fn last_deactivation_forgets_history() {
    let (mut m, pb) = setup();
    m.activate(1, 5);
    m.activate(2, 5);
    pb.borrow_mut().replace(Some("secret"));
    m.check_for_changes();
    assert!(!m.deactivate(1));
    assert_eq!(texts(&m), vec!["secret"]);
    assert!(m.deactivate(2));
    assert!(m.entries().is_empty());
}

#[test]
fn relative_time_matches_named_short_formatter() {
    assert_eq!(relative_time(0), "now");
    assert_eq!(relative_time(45), "45 sec. ago");
    assert_eq!(relative_time(240), "4 min. ago");
    assert_eq!(relative_time(7_200), "2 hr. ago");
    assert_eq!(relative_time(86_400), "yesterday");
    assert_eq!(relative_time(3 * 86_400), "3 days ago");
    assert_eq!(relative_time(8 * 86_400), "last wk.");
    assert_eq!(relative_time(40 * 86_400), "last mo.");
    assert_eq!(relative_time(800 * 86_400), "2 yr. ago");
}

/// Production clipboard sources must not persist, transmit or log clipboard text.
#[test]
fn production_clipboard_sources_contain_no_persistence_network_or_logging() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/widgets/clipboard");
    let forbidden = [
        "std::fs",
        "File::",
        "OpenOptions",
        "std::net",
        "TcpStream",
        "UdpSocket",
        "ureq",
        "rusqlite",
        "cmd::",
        "Command::",
        "defaults_set",
        "NSUserDefaults",
        "NSUbiquitousKeyValueStore",
        "edit_value",
        "notify(",
        "write_all",
        "print!",
        "println!",
        "eprint",
        "dbg!",
        "log::",
    ];
    let mut sources = 0;
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if !name.ends_with(".rs") || name == "tests.rs" {
            continue;
        }
        sources += 1;
        let contents = std::fs::read_to_string(&path).unwrap();
        for api in forbidden {
            assert!(!contents.contains(api), "{name} unexpectedly uses {api}");
        }
    }
    assert_eq!(sources, 3);
}

fn go(node: &Node) -> Scene {
    render(node, &FakeMeasure, Size::new(INF, INF), &ScrollOffsets::new(), Color::WHITE)
}

fn texts_of(scene: &Scene) -> Vec<String> {
    scene.draws.iter().filter_map(|d| if let Draw::Text { text, .. } = d { Some(text.clone()) } else { None }).collect()
}

#[test]
fn populated_and_empty_fixtures_render() {
    let bar = go(&bar_content(Some("npm run test && npm run build"), 24));
    assert_eq!(texts_of(&bar), vec!["npm run test && npm run…"]);
    // 11 icon + 6 + 24 chars * 7
    assert_eq!(bar.size.w, 11.0 + 6.0 + 168.0);
    assert_eq!(bar.tooltips[0].text, "Open clipboard history");

    let empty_bar = go(&bar_content(None, 24));
    assert_eq!(texts_of(&empty_bar), vec!["Clipboard empty"]);
    assert!(empty_bar.draws.iter().any(
        |d| matches!(d, Draw::Symbol { name, color, .. } if name == "doc.on.clipboard" && *color == ACCENT.opacity(0.6))
    ));

    let rows = vec![
        (1, "npm run test && npm run build".to_owned(), 45),
        (2, "A multiline note\nwith useful project context".to_owned(), 240),
    ];
    let popup = go(&popup_content(&rows));
    assert_eq!(popup.size.w, 360.0 + 44.0);
    let t = texts_of(&popup);
    assert_eq!(
        t,
        vec![
            "Clipboard",
            "Memory-only history",
            "Clear",
            "1",
            "npm run test && npm run build",
            "45 sec. ago",
            "2",
            "A multiline note with useful project context",
            "4 min. ago",
        ]
    );
    let actions: Vec<_> = popup.hits.iter().map(|h| h.action.clone()).collect();
    assert_eq!(
        actions,
        vec![Action::Msg("clear", Arg::None), Action::Msg("copy", Arg::Num(1.0)), Action::Msg("copy", Arg::Num(2.0)),]
    );
    assert!(popup.scrolls.is_empty());

    let empty = go(&popup_content(&[]));
    assert_eq!(empty.size.w, 404.0);
    assert_eq!(
        texts_of(&empty),
        vec![
            "Clipboard",
            "Memory-only history",
            "Clipboard history is empty",
            "Copy text while this widget is visible to keep it here temporarily.",
        ]
    );
    assert!(empty.hits.is_empty());
}

#[test]
fn more_than_five_entries_scroll_in_a_340pt_area() {
    let five: Vec<_> = (1..=5).map(|i| (i, format!("entry {i}"), 5)).collect();
    assert!(go(&popup_content(&five)).scrolls.is_empty());
    let rows: Vec<_> = (1..=10).map(|i| (i, format!("entry {i}"), 5)).collect();
    let popup = go(&popup_content(&rows));
    assert_eq!(popup.scrolls.len(), 1);
    assert_eq!(popup.scrolls[0].rect.h, 340.0);
    assert!(popup.scrolls[0].max_offset > 0.0);
}
