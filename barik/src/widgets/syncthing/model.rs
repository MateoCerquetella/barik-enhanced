use crate::config::{get_i64, get_str};
use crate::theme::Color;
use std::time::SystemTime;
use toml::Table;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncState {
    Synced,
    Syncing,
    Scanning,
    Disconnected,
    Paused,
    Unavailable,
    Checking,
}

impl SyncState {
    pub fn display_name(self) -> &'static str {
        match self {
            SyncState::Synced => "In Sync",
            SyncState::Syncing => "Syncing",
            SyncState::Scanning => "Scanning",
            SyncState::Disconnected => "Peer Offline",
            SyncState::Paused => "Paused",
            SyncState::Unavailable => "Unavailable",
            SyncState::Checking => "Checking",
        }
    }

    pub fn compact_label(self) -> &'static str {
        match self {
            SyncState::Synced => "SYNC",
            SyncState::Syncing => "SYNCING",
            SyncState::Scanning => "SCAN",
            SyncState::Disconnected => "OFFLINE",
            SyncState::Paused => "PAUSED",
            SyncState::Unavailable => "ERROR",
            SyncState::Checking => "CHECK",
        }
    }

    /// Swift `SyncthingPalette.color(for:)`.
    pub fn color(self) -> Color {
        match self {
            SyncState::Synced => Color::GREEN,
            SyncState::Syncing => Color::BLUE,
            SyncState::Scanning | SyncState::Paused => Color::YELLOW,
            SyncState::Disconnected => Color::ORANGE,
            SyncState::Unavailable => Color::RED,
            SyncState::Checking => Color::GRAY,
        }
    }

    fn priority(self) -> u8 {
        match self {
            SyncState::Unavailable | SyncState::Paused => 0,
            SyncState::Disconnected => 1,
            SyncState::Syncing => 2,
            SyncState::Scanning => 3,
            SyncState::Checking => 4,
            SyncState::Synced => 5,
        }
    }
}

pub const DEFAULT_API_URL: &str = "http://127.0.0.1:8384";
pub const DEFAULT_FOLDER_ID: &str = "developer";
pub const DEFAULT_LOCAL_NAME: &str = "Saturn";
pub const DEFAULT_PEER_NAME: &str = "Jupiter";
pub const DEFAULT_REFRESH_INTERVAL: i64 = 15;
pub const MIN_REFRESH_INTERVAL: i64 = 5;
pub const MAX_REFRESH_INTERVAL: i64 = 600;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub api_url: String,
    pub api_key: String,
    pub folder_id: String,
    pub local_name: String,
    pub peer_name: String,
    pub peer_device_id: Option<String>,
    pub refresh_interval: i64,
}

impl Settings {
    pub fn from_config(cfg: &Table) -> Settings {
        let trimmed = |k: &str| get_str(cfg, k).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
        Settings {
            api_url: get_str(cfg, "api-url")
                .map(str::trim)
                .filter(|u| valid_api_url(u))
                .unwrap_or(DEFAULT_API_URL)
                .to_owned(),
            api_key: get_str(cfg, "api-key").map(str::trim).unwrap_or("").to_owned(),
            folder_id: trimmed("folder-id").unwrap_or_else(|| DEFAULT_FOLDER_ID.into()),
            local_name: trimmed("local-name").unwrap_or_else(|| DEFAULT_LOCAL_NAME.into()),
            peer_name: trimmed("peer-name").unwrap_or_else(|| DEFAULT_PEER_NAME.into()),
            peer_device_id: trimmed("peer-device-id"),
            refresh_interval: get_i64(cfg, "refresh-interval")
                .unwrap_or(DEFAULT_REFRESH_INTERVAL)
                .clamp(MIN_REFRESH_INTERVAL, MAX_REFRESH_INTERVAL),
        }
    }

    pub fn is_configured(&self) -> bool {
        !self.api_key.is_empty()
    }
}

/// An http(s) URL with a host, like Swift's `validAPIURL`.
fn valid_api_url(s: &str) -> bool {
    let Some((scheme, rest)) = s.split_once("://") else { return false };
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return false;
    }
    if s.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return false;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = if host_port.starts_with('[') {
        host_port.split_once(']').map_or("", |(h, _)| h.trim_start_matches('['))
    } else {
        host_port.split(':').next().unwrap_or("")
    };
    !host.is_empty()
}

#[derive(Clone, Debug, PartialEq)]
pub struct Peer {
    pub id: String,
    pub name: String,
    pub connected: bool,
    pub state: SyncState,
    pub completion: f64,
    pub need_bytes: i64,
    pub need_items: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    pub state: SyncState,
    pub folder_state: Option<String>,
    pub peer_connected: bool,
    pub completion: f64,
    pub global_bytes: i64,
    pub need_bytes: i64,
    pub need_items: i64,
    pub process_memory_bytes: i64,
    pub heap_memory_bytes: i64,
    pub peer_device_id: Option<String>,
    pub error_message: Option<String>,
    /// `None` until the first fetch finished (Swift `settings == nil`).
    pub checked_at: Option<SystemTime>,
    pub peers: Vec<Peer>,
}

impl Snapshot {
    pub fn initial() -> Snapshot {
        Snapshot {
            state: SyncState::Checking,
            folder_state: None,
            peer_connected: false,
            completion: 0.0,
            global_bytes: 0,
            need_bytes: 0,
            need_items: 0,
            process_memory_bytes: 0,
            heap_memory_bytes: 0,
            peer_device_id: None,
            error_message: None,
            checked_at: None,
            peers: Vec::new(),
        }
    }

    pub fn failure(message: impl Into<String>, now: SystemTime) -> Snapshot {
        Snapshot {
            state: SyncState::Unavailable,
            error_message: Some(message.into()),
            checked_at: Some(now),
            ..Snapshot::initial()
        }
    }

    pub fn is_current(&self) -> bool {
        self.checked_at.is_some()
    }

    pub fn synced_bytes(&self) -> i64 {
        (self.global_bytes - self.need_bytes).max(0)
    }

    /// Only the local folder itself being paused; a paused remote peer still
    /// has hosts and item counts to show.
    pub fn is_locally_paused(&self) -> bool {
        self.is_current() && self.folder_state.as_deref() == Some("paused") && self.peers.is_empty()
    }

    /// Completion in 0...1 as shown in the bar and popup.
    pub fn progress(&self) -> f64 {
        if self.is_current() {
            self.completion / 100.0
        } else {
            0.0
        }
    }
}

pub fn local_completion(global_bytes: i64, need_bytes: i64) -> f64 {
    if global_bytes <= 0 {
        return if need_bytes == 0 { 100.0 } else { 0.0 };
    }
    let completed = (global_bytes - need_bytes).max(0) as f64;
    (completed / global_bytes as f64 * 100.0).clamp(0.0, 100.0)
}

/// Worst state first, then lowest completion; the first of equals wins.
pub fn least_synced_peer(peers: &[Peer]) -> Option<&Peer> {
    peers.iter().min_by(|a, b| a.state.priority().cmp(&b.state.priority()).then(a.completion.total_cmp(&b.completion)))
}

/// `remoteState` from `/rest/db/completion` only says whether the peer shares
/// the folder and whether it paused it. Without it a paused peer below 100%
/// would look like it is syncing forever.
pub fn resolved_peer_state(
    folder_state: &str,
    remote_state: Option<&str>,
    peer_connected: bool,
    completion: f64,
) -> SyncState {
    if !peer_connected {
        return SyncState::Disconnected;
    }
    match remote_state.map(str::to_lowercase).as_deref() {
        Some("paused") => return SyncState::Paused,
        Some("notsharing") => return SyncState::Unavailable,
        _ => {}
    }
    resolved_state(folder_state, true, completion)
}

pub fn resolved_state(folder_state: &str, peer_connected: bool, completion: f64) -> SyncState {
    let normalized = folder_state.to_lowercase();
    if normalized.contains("scan") {
        return SyncState::Scanning;
    }
    if normalized.contains("sync") || normalized.contains("clean") || normalized == "idle" {
        return match (completion >= 99.999, peer_connected) {
            (_, false) => SyncState::Disconnected,
            (true, true) => SyncState::Synced,
            (false, true) => SyncState::Syncing,
        };
    }
    if peer_connected {
        SyncState::Checking
    } else {
        SyncState::Disconnected
    }
}

// MARK: formatting

/// `ByteCountFormatter` with KB...TB units and `.memory` (binary) counting.
pub fn format_bytes(bytes: i64) -> String {
    if bytes <= 0 {
        return "Zero KB".into();
    }
    let units = [("KB", 0usize), ("MB", 1), ("GB", 2), ("TB", 2)];
    let mut value = bytes as f64 / 1024.0;
    let mut idx = 0;
    while value >= 1024.0 && idx < units.len() - 1 {
        value /= 1024.0;
        idx += 1;
    }
    let (unit, digits) = units[idx];
    let mut s = format!("{value:.digits$}");
    if s.contains('.') {
        s = s.trim_end_matches('0').trim_end_matches('.').to_owned();
    }
    format!("{} {unit}", group_thousands(&s))
}

fn group_thousands(s: &str) -> String {
    let (int, frac) = s.split_once('.').map_or((s, None), |(i, f)| (i, Some(f)));
    let mut out = String::new();
    for (i, c) in int.chars().enumerate() {
        if i > 0 && (int.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if let Some(f) = frac {
        out.push('.');
        out.push_str(f);
    }
    out
}

/// `DateFormatter` with `timeStyle = .medium` in the en_US style.
pub fn format_time(t: SystemTime) -> String {
    let secs = t.duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: both pointers are valid for the duration of the call.
    if unsafe { libc::localtime_r(&secs, &mut tm) }.is_null() {
        return "-".into();
    }
    format_clock(tm.tm_hour as u32, tm.tm_min as u32, tm.tm_sec as u32)
}

pub fn format_clock(hour: u32, min: u32, sec: u32) -> String {
    let h12 = match hour % 12 {
        0 => 12,
        h => h,
    };
    let ampm = if hour < 12 { "AM" } else { "PM" };
    format!("{h12}:{min:02}:{sec:02} {ampm}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(src: &str) -> Table {
        src.parse().unwrap()
    }

    #[test]
    fn settings_parse_and_clamp_configuration() {
        let s = Settings::from_config(&table(
            r#"
            api-url = " http://127.0.0.1:8384 "
            api-key = " secret "
            folder-id = " developer "
            local-name = " Saturn "
            peer-name = " Jupiter "
            peer-device-id = " DEVICE-ID "
            refresh-interval = 2
            "#,
        ));
        assert_eq!(s.api_url, "http://127.0.0.1:8384");
        assert_eq!(s.api_key, "secret");
        assert_eq!(s.folder_id, "developer");
        assert_eq!(s.local_name, "Saturn");
        assert_eq!(s.peer_name, "Jupiter");
        assert_eq!(s.peer_device_id.as_deref(), Some("DEVICE-ID"));
        assert_eq!(s.refresh_interval, MIN_REFRESH_INTERVAL);
        assert!(s.is_configured());
    }

    #[test]
    fn settings_reject_unsafe_or_malformed_api_url() {
        let s = Settings::from_config(&table(
            r#"
            api-url = "file:///tmp/syncthing"
            refresh-interval = 50000
            "#,
        ));
        assert_eq!(s.api_url, DEFAULT_API_URL);
        assert_eq!(s.refresh_interval, MAX_REFRESH_INTERVAL);
        assert!(!s.is_configured());
    }

    #[test]
    fn settings_defaults_and_blank_values() {
        let s = Settings::from_config(&table("folder-id = \"  \"\npeer-device-id = \"\""));
        assert_eq!(s.folder_id, "developer");
        assert_eq!(s.local_name, "Saturn");
        assert_eq!(s.peer_name, "Jupiter");
        assert_eq!(s.peer_device_id, None);
        assert_eq!(s.refresh_interval, 15);
    }

    #[test]
    fn api_url_validation() {
        assert!(valid_api_url("https://sync.local:8384/base"));
        assert!(valid_api_url("HTTP://user:pw@[::1]:8384"));
        assert!(!valid_api_url("http://:8384"));
        assert!(!valid_api_url("ftp://host"));
        assert!(!valid_api_url("127.0.0.1:8384"));
        assert!(!valid_api_url("http://ho st"));
    }

    #[test]
    fn state_resolution_tracks_progress_and_connectivity() {
        assert_eq!(resolved_state("idle", true, 100.0), SyncState::Synced);
        assert_eq!(resolved_state("syncing", true, 42.0), SyncState::Syncing);
        assert_eq!(resolved_state("scanning", true, 100.0), SyncState::Scanning);
        assert_eq!(resolved_state("idle", false, 100.0), SyncState::Disconnected);
        assert_eq!(resolved_state("cleaning", true, 99.9999), SyncState::Synced);
        assert_eq!(resolved_state("error", true, 100.0), SyncState::Checking);
    }

    #[test]
    fn peer_state_honours_remote_state() {
        assert_eq!(resolved_peer_state("idle", Some("Paused"), true, 97.76), SyncState::Paused);
        assert_eq!(resolved_peer_state("idle", Some("notSharing"), true, 0.0), SyncState::Unavailable);
        assert_eq!(resolved_peer_state("idle", Some("valid"), true, 100.0), SyncState::Synced);
        assert_eq!(resolved_peer_state("idle", Some("paused"), false, 100.0), SyncState::Disconnected);
    }

    #[test]
    fn local_completion_uses_folder_database_totals() {
        assert_eq!(local_completion(1_000, 250), 75.0);
        assert_eq!(local_completion(0, 0), 100.0);
        assert_eq!(local_completion(0, 5), 0.0);
        assert_eq!(local_completion(100, 500), 0.0);
    }

    fn peer(id: &str, state: SyncState, completion: f64) -> Peer {
        Peer {
            id: id.into(),
            name: id.into(),
            connected: state != SyncState::Disconnected,
            state,
            completion,
            need_bytes: 0,
            need_items: 0,
        }
    }

    #[test]
    fn disconnected_machine_wins_overall_status() {
        let peers = [peer("local", SyncState::Syncing, 80.0), peer("jupiter", SyncState::Disconnected, 100.0)];
        assert_eq!(least_synced_peer(&peers).unwrap().id, "jupiter");
    }

    #[test]
    fn least_synced_ties_break_on_completion_then_order() {
        let peers = [
            peer("a", SyncState::Syncing, 50.0),
            peer("b", SyncState::Syncing, 40.0),
            peer("c", SyncState::Syncing, 40.0),
        ];
        assert_eq!(least_synced_peer(&peers).unwrap().id, "b");
        assert!(least_synced_peer(&[]).is_none());
    }

    #[test]
    fn byte_formatting_matches_memory_style() {
        assert_eq!(format_bytes(0), "Zero KB");
        assert_eq!(format_bytes(-5), "Zero KB");
        assert_eq!(format_bytes(2_048), "2 KB");
        assert_eq!(format_bytes(8_500_000), "8.1 MB");
        assert_eq!(format_bytes(26_400_000), "25.2 MB");
        assert_eq!(format_bytes(1_050_866_299), "1,002.2 MB");
        assert_eq!(format_bytes(46_915_167_712), "43.69 GB");
        assert_eq!(format_bytes(3 * 1024 * 1024), "3 MB");
    }

    #[test]
    fn clock_formatting() {
        assert_eq!(format_clock(0, 5, 9), "12:05:09 AM");
        assert_eq!(format_clock(12, 0, 0), "12:00:00 PM");
        assert_eq!(format_clock(15, 4, 5), "3:04:05 PM");
    }

    #[test]
    fn snapshot_helpers() {
        let mut s = Snapshot::initial();
        assert!(!s.is_current());
        s.completion = 50.0;
        assert_eq!(s.progress(), 0.0);
        s.checked_at = Some(SystemTime::UNIX_EPOCH);
        assert_eq!(s.progress(), 0.5);
        s.folder_state = Some("paused".into());
        assert!(s.is_locally_paused());
        s.global_bytes = 10;
        s.need_bytes = 20;
        assert_eq!(s.synced_bytes(), 0);
    }
}
