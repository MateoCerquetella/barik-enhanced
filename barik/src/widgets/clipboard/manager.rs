//! In-memory clipboard history shared by every clipboard widget instance.
//! Nothing here persists, logs or sends clipboard text anywhere.

use std::collections::HashMap;
use std::time::Instant;

pub const DEFAULT_MAX_ITEMS: i64 = 10;
pub const MAX_ITEMS_RANGE: (i64, i64) = (1, 20);
pub const DEFAULT_PREVIEW_MAX_LENGTH: i64 = 40;
pub const PREVIEW_LENGTH_RANGE: (i64, i64) = (8, 120);
/// Popup row preview length; also the longest preview any view needs.
pub const ROW_PREVIEW_LENGTH: usize = 160;

pub trait Pasteboard {
    fn change_count(&self) -> i64;
    fn plain_text(&self) -> Option<String>;
    fn write(&mut self, text: &str);
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub id: u64,
    pub text: String,
    /// `preview(text, ROW_PREVIEW_LENGTH)`, computed once: views redraw
    /// every second and the text can be megabytes. `preview(&entry.preview, n)`
    /// equals `preview(&entry.text, n)` for any `n <= ROW_PREVIEW_LENGTH`.
    pub preview: String,
    pub copied_at: Instant,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    pub max_items: usize,
    pub preview_max_length: usize,
}

impl Settings {
    pub fn new(max_items: i64, preview_max_length: i64) -> Settings {
        Settings {
            max_items: clamped_max_items(max_items),
            preview_max_length: preview_max_length.clamp(PREVIEW_LENGTH_RANGE.0, PREVIEW_LENGTH_RANGE.1) as usize,
        }
    }

    pub fn from(cfg: &toml::Table) -> Settings {
        Settings::new(
            crate::config::get_i64(cfg, "max-items").unwrap_or(DEFAULT_MAX_ITEMS),
            crate::config::get_i64(cfg, "preview-max-length").unwrap_or(DEFAULT_PREVIEW_MAX_LENGTH),
        )
    }
}

pub fn clamped_max_items(v: i64) -> usize {
    v.clamp(MAX_ITEMS_RANGE.0, MAX_ITEMS_RANGE.1) as usize
}

/// `text` with whitespace runs (including newlines) collapsed to one space,
/// shortened to `max_len` characters with a trailing
/// `…`. Stops reading after `max_len + 1` characters.
pub fn preview(text: &str, max_len: usize) -> String {
    let max_len = max_len.max(1);
    let mut chars =
        text.split_whitespace().enumerate().flat_map(|(i, w)| (i > 0).then_some(' ').into_iter().chain(w.chars()));
    let head: String = chars.by_ref().take(max_len).collect();
    if chars.next().is_none() {
        return head;
    }
    let mut out: String = head.chars().take(max_len - 1).collect();
    out.push('…');
    out
}

/// English `RelativeDateTimeFormatter` output with `.named` / `.short`.
pub fn relative_time(elapsed_secs: u64) -> String {
    const MIN: u64 = 60;
    const HOUR: u64 = 60 * MIN;
    const DAY: u64 = 24 * HOUR;
    let s = elapsed_secs;
    let (n, unit, named) = match s {
        0 => return "now".into(),
        _ if s < MIN => (s, "sec.", None),
        _ if s < HOUR => (s / MIN, "min.", None),
        _ if s < DAY => (s / HOUR, "hr.", None),
        _ if s < 7 * DAY => (s / DAY, "days", Some("yesterday")),
        _ if s < 30 * DAY => (s / (7 * DAY), "wk.", Some("last wk.")),
        _ if s < 365 * DAY => (s / (30 * DAY), "mo.", Some("last mo.")),
        _ => (s / (365 * DAY), "yr.", Some("last yr.")),
    };
    match named {
        Some(name) if n == 1 => name.into(),
        _ => format!("{n} {unit} ago"),
    }
}

pub struct Manager<P> {
    pasteboard: P,
    entries: Vec<Entry>,
    clients: HashMap<u64, usize>,
    last_change_count: Option<i64>,
    next_id: u64,
}

impl<P: Pasteboard> Manager<P> {
    pub fn new(pasteboard: P) -> Self {
        Manager { pasteboard, entries: Vec::new(), clients: HashMap::new(), last_change_count: None, next_id: 1 }
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    #[cfg(test)]
    pub fn is_monitoring(&self) -> bool {
        !self.clients.is_empty()
    }

    #[cfg(test)]
    pub fn active_client_count(&self) -> usize {
        self.clients.len()
    }

    /// Registers a widget. `true` when this starts monitoring.
    pub fn activate(&mut self, client: u64, max_items: i64) -> bool {
        let starts = self.clients.is_empty();
        self.clients.insert(client, clamped_max_items(max_items));
        self.trim();
        starts
    }

    /// Unregisters a widget. `true` when monitoring should stop, which also
    /// forgets the history so copied secrets do not stay in memory.
    pub fn deactivate(&mut self, client: u64) -> bool {
        if self.clients.remove(&client).is_none() {
            return false;
        }
        if self.clients.is_empty() {
            self.entries = Vec::new();
            return true;
        }
        self.trim();
        false
    }

    /// Records new pasteboard text. `true` when the history changed.
    pub fn check_for_changes(&mut self) -> bool {
        let count = self.pasteboard.change_count();
        if Some(count) == self.last_change_count {
            return false;
        }
        self.last_change_count = Some(count);
        match self.pasteboard.plain_text() {
            Some(text) => self.record(text),
            None => false,
        }
    }

    /// Puts an entry's exact text back on the pasteboard.
    pub fn copy(&mut self, id: u64) -> bool {
        let Some(text) = self.entries.iter().find(|e| e.id == id).map(|e| e.text.clone()) else {
            return false;
        };
        self.pasteboard.write(&text);
        self.last_change_count = Some(self.pasteboard.change_count());
        self.record(text);
        true
    }

    /// Forgets the history; the pasteboard itself is left alone.
    pub fn clear_history(&mut self) {
        self.entries.clear();
    }

    fn record(&mut self, text: String) -> bool {
        if text.trim().is_empty() || self.entries.first().is_some_and(|e| e.text == text) {
            return false;
        }
        let preview = preview(&text, ROW_PREVIEW_LENGTH);
        self.entries.insert(0, Entry { id: self.next_id, text, preview, copied_at: Instant::now() });
        self.next_id += 1;
        self.trim();
        true
    }

    fn trim(&mut self) {
        if let Some(&max) = self.clients.values().max() {
            self.entries.truncate(max);
        }
    }
}
