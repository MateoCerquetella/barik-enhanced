//! Clipboard: the latest copied text in the bar and a memory-only history
//! popup. All widget instances share one history and one 1 s poller, which
//! runs only while at least one clipboard widget is displayed.

mod manager;
mod pasteboard;
#[cfg(test)]
mod tests;

use super::*;
use crate::poll::Poller;
use crate::sys;
use crate::theme::rgba;
use manager::{preview, relative_time, Manager, Settings, ROW_PREVIEW_LENGTH};
use pasteboard::SystemPasteboard;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

const ACCENT: Color = rgba(0.27, 0.82, 0.66, 1.0);
const SECONDARY: Color = rgba(1.0, 1.0, 1.0, 0.55);
const TERTIARY: Color = rgba(1.0, 1.0, 1.0, 0.25);
const POLL_INTERVAL: Duration = Duration::from_secs(1);

struct Global {
    manager: Manager<SystemPasteboard>,
    poller: Option<Poller>,
}

static GLOBAL: Mutex<Option<Global>> = Mutex::new(None);
static NEXT_CLIENT: AtomicU64 = AtomicU64::new(1);
static CHECK_QUEUED: AtomicBool = AtomicBool::new(false);

fn with_global<R>(f: impl FnOnce(&mut Global) -> R) -> R {
    let mut g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(|| Global { manager: Manager::new(SystemPasteboard), poller: None }))
}

/// Poller tick: hop to the main thread for the pasteboard read, at most one
/// hop in flight so a busy main thread cannot pile them up.
fn queue_check() {
    if CHECK_QUEUED.swap(true, Ordering::AcqRel) {
        return;
    }
    sys::run_on_main(|| {
        CHECK_QUEUED.store(false, Ordering::Release);
        if with_global(|g| g.manager.check_for_changes()) {
            sys::invalidate();
        }
    });
}

struct ClipboardWidget {
    client: u64,
    settings: Settings,
}

pub fn create(cfg: &Table, _root: &Config) -> Box<dyn Widget> {
    let settings = Settings::from(cfg);
    let client = NEXT_CLIENT.fetch_add(1, Ordering::Relaxed);
    with_global(|g| {
        if g.manager.activate(client, settings.max_items as i64) {
            g.poller = Some(Poller::spawn("clipboard", || POLL_INTERVAL, queue_check));
        }
    });
    Box::new(ClipboardWidget { client, settings })
}

impl Drop for ClipboardWidget {
    fn drop(&mut self) {
        let stopped = with_global(|g| if g.manager.deactivate(self.client) { g.poller.take() } else { None });
        drop(stopped);
    }
}

impl Widget for ClipboardWidget {
    fn view(&self, cx: &Ctx) -> Node {
        // Entries carry a short precomputed preview; never touch the full text here.
        let latest = with_global(|g| g.manager.entries().first().map(|e| e.preview.clone()));
        bar_item(bar_content(latest.as_deref(), self.settings.preview_max_length), cx).popup_on_tap()
    }

    fn popup(&self, _cx: &Ctx) -> Option<Node> {
        let now = Instant::now();
        let rows: Vec<(u64, String, u64)> = with_global(|g| {
            g.manager
                .entries()
                .iter()
                .take(self.settings.max_items)
                .map(|e| (e.id, e.preview.clone(), now.saturating_duration_since(e.copied_at).as_secs()))
                .collect()
        });
        Some(popup_content(&rows))
    }

    fn on_action(&mut self, name: &str, arg: &Arg) {
        let changed = match name {
            "copy" => with_global(|g| g.manager.copy(arg.num() as u64)),
            "clear" => {
                with_global(|g| g.manager.clear_history());
                true
            }
            _ => false,
        };
        if changed {
            sys::invalidate();
        }
    }
}

fn bar_content(latest: Option<&str>, preview_max_length: usize) -> Node {
    let label = latest.map_or_else(|| "Clipboard empty".to_owned(), |t| preview(t, preview_max_length));
    hstack(
        6.0,
        vec![
            symbol("doc.on.clipboard").size(11.0).weight(Weight::Semibold).color(ACCENT.opacity(if latest.is_none() {
                0.6
            } else {
                1.0
            })),
            text(label).weight(Weight::Semibold),
        ],
    )
    .tooltip("Open clipboard history")
}

/// `rows`: (entry id, text, seconds since copied), newest first.
fn popup_content(rows: &[(u64, String, u64)]) -> Node {
    let content = if rows.is_empty() {
        empty_state()
    } else {
        let list =
            vstack(8.0, rows.iter().enumerate().map(|(i, (id, t, age))| history_row(i + 1, *id, t, *age)).collect());
        if rows.len() <= 5 {
            list
        } else {
            list.scroll("clipboard-history", 340.0).height(340.0)
        }
    };
    vstack(16.0, vec![header(!rows.is_empty()), content]).align(Align::Start).width(360.0).pad(22.0).fg(Color::WHITE)
}

fn header(has_entries: bool) -> Node {
    let badge = zstack(vec![
        shape(Shape::Rounded(8.0), ACCENT.opacity(0.16)),
        symbol("doc.on.clipboard").size(13.0).weight(Weight::Semibold).color(ACCENT),
    ])
    .frame(30.0, 30.0);
    let titles = vstack(
        1.0,
        vec![text("Clipboard").weight(Weight::Semibold), text("Memory-only history").size(10.0).color(SECONDARY)],
    )
    .align(Align::Start);
    let clear = if has_entries {
        hstack(
            4.0,
            vec![symbol("trash").size(10.0).weight(Weight::Medium), text("Clear").size(10.0).weight(Weight::Medium)],
        )
        .color(SECONDARY)
        .tooltip("Clear in-memory clipboard history")
        .msg("clear", Arg::None)
    } else {
        Node::Empty
    };
    hstack(10.0, vec![badge, titles, Node::Spacer(12.0), clear])
}

fn history_row(position: usize, id: u64, text_value: &str, age_secs: u64) -> Node {
    let number = text(position.to_string())
        .size(10.0)
        .weight(Weight::Bold)
        .mono()
        .color(ACCENT)
        .frame(20.0, 20.0)
        .bg(ACCENT.opacity(0.13), Shape::Rounded(6.0));
    let body = vstack(
        4.0,
        vec![
            text(preview(text_value, ROW_PREVIEW_LENGTH)).size(12.0).weight(Weight::Medium).lines(2),
            text(relative_time(age_secs)).size(10.0).color(TERTIARY),
        ],
    )
    .align(Align::Start);
    let icon = symbol("doc.on.doc").size(11.0).weight(Weight::Medium).color(SECONDARY).pad_edges(2.0, 0.0, 0.0, 0.0);
    hstack(11.0, vec![number, body, Node::Spacer(8.0), icon])
        .align(Align::Start)
        .pad_h(11.0)
        .pad_v(9.0)
        .fill_w(Align::Start)
        .bg(Color::WHITE.opacity(0.065), Shape::Rounded(9.0))
        .border(Color::WHITE.opacity(0.08), 1.0, Shape::Rounded(9.0))
        .tooltip("Copy this entry")
        .msg("copy", Arg::Num(id as f64))
}

fn empty_state() -> Node {
    vstack(
        9.0,
        vec![
            symbol("clipboard").size(24.0).weight(Weight::Light).color(ACCENT.opacity(0.8)),
            text("Clipboard history is empty").weight(Weight::Semibold),
            text("Copy text while this widget is visible to keep it here temporarily.")
                .size(12.0)
                .color(SECONDARY)
                .lines(0)
                .text_align(Align::Center),
        ],
    )
    .fill_w(Align::Center)
    .pad_h(26.0)
    .pad_v(28.0)
}
