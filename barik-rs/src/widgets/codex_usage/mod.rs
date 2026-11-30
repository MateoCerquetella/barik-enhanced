//! Codex rate-limit usage (Swift `CodexUsageWidget` / `CodexUsagePopup` /
//! `CodexUsageManager`): plan from `~/.codex/auth.json`, usage from the latest
//! `token_count` rate-limit snapshot in the session JSONL files.

use super::usage_common::{self as uc, Cadence, PopupState, Section};
use super::*;
use crate::poll::Poller;
use serde::Deserialize;
use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

const WIDGET_KEY: &str = "default.codex-usage";
const FINGERPRINT_KEY: &str = "codex-usage-account-fingerprint";
const ACCEPTED_REFRESH_KEY: &str = "codex-usage-accepted-auth-refresh";
const MAX_FILES: usize = 20;
const TAIL_BYTES: u64 = 512 * 1024;

static ICON: uc::BrandIcon = uc::BrandIcon {
    full: uc::Png::new(include_bytes!("codex-icon.png")),
    dim: uc::Png::new(include_bytes!("codex-icon-dim.png")),
};

// MARK: model

#[derive(Clone, Debug, PartialEq)]
pub struct UsageData {
    pub primary: f64,
    pub primary_reset: Option<f64>,
    pub primary_window: i64,
    pub secondary: f64,
    pub secondary_reset: Option<f64>,
    pub secondary_window: i64,
    pub plan: String,
    pub last_updated: f64,
    pub last_activity: Option<f64>,
    pub available: bool,
}

impl UsageData {
    fn empty(plan: String, now: f64) -> UsageData {
        UsageData {
            primary: 0.0,
            primary_reset: None,
            primary_window: 0,
            secondary: 0.0,
            secondary_reset: None,
            secondary_window: 0,
            plan,
            last_updated: now,
            last_activity: None,
            available: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct ViewState {
    data: UsageData,
    connected: bool,
}

#[derive(Debug, PartialEq)]
enum LoadState {
    Disconnected,
    /// Connected; `data.available` tells whether a snapshot was found.
    Connected(UsageData),
}

// MARK: session events

#[derive(Deserialize)]
struct Event {
    timestamp: String,
    #[serde(rename = "type")]
    kind: String,
    payload: Payload,
}

#[derive(Deserialize)]
struct Payload {
    #[serde(rename = "type")]
    kind: String,
    rate_limits: Option<RateLimits>,
}

// `credits` is unused; leaving it out keeps a schema change there from
// hiding every snapshot (Swift decoded it strictly).
#[derive(Deserialize)]
struct RateLimits {
    primary: Option<Bucket>,
    secondary: Option<Bucket>,
    plan_type: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Bucket {
    used_percent: f64,
    window_minutes: i64,
    resets_at: f64,
}

#[derive(Clone, Debug, PartialEq)]
struct Snapshot {
    primary: Bucket,
    secondary: Option<Bucket>,
    plan: Option<String>,
    timestamp: f64,
}

/// What one session file contributes: its snapshots in file order and the
/// timestamp of its last `token_count` event.
#[derive(Debug, Default, PartialEq)]
struct FileScan {
    snapshots: Vec<Snapshot>,
    activity: Option<f64>,
}

fn scan_content(content: &str) -> FileScan {
    let mut scan = FileScan::default();
    for line in content.split('\n') {
        // Cheap substring filter before decoding, as in Swift.
        if !line.contains(r#""type":"token_count""#) {
            continue;
        }
        let Ok(event) = serde_json::from_str::<Event>(line) else { continue };
        if event.kind != "event_msg" || event.payload.kind != "token_count" {
            continue;
        }
        let Some(timestamp) = uc::parse_iso8601(&event.timestamp) else { continue };
        scan.activity = Some(timestamp);
        if !line.contains(r#""rate_limits":"#) {
            continue;
        }
        if let Some(RateLimits { primary: Some(primary), secondary, plan_type }) = event.payload.rate_limits {
            scan.snapshots.push(Snapshot { primary, secondary, plan: plan_type, timestamp });
        }
    }
    scan
}

/// Swift `latestUsageSnapshot`: files newest first, each scanned from its end.
fn latest_snapshot<'a>(files: impl Iterator<Item = &'a FileScan>, cutoff: Option<f64>) -> Option<&'a Snapshot> {
    let mut best: Option<&Snapshot> = None;
    for file in files {
        for snap in file.snapshots.iter().rev() {
            if cutoff.is_some_and(|c| snap.timestamp < c) || best.is_some_and(|b| b.timestamp >= snap.timestamp) {
                continue;
            }
            best = Some(snap);
            break;
        }
    }
    best
}

fn latest_activity<'a>(files: impl Iterator<Item = &'a FileScan>) -> Option<f64> {
    files.filter_map(|f| f.activity).fold(None, |acc, t| Some(acc.map_or(t, |a: f64| a.max(t))))
}

// MARK: auth

#[derive(Clone, Debug, PartialEq)]
struct AuthState {
    plan: String,
    account_id: Option<String>,
    user_id: Option<String>,
    last_refresh: Option<f64>,
    subscription_start: Option<f64>,
}

impl AuthState {
    fn fingerprint(&self) -> Option<String> {
        let parts: Vec<&str> = [&self.account_id, &self.user_id]
            .into_iter()
            .flatten()
            .map(String::as_str)
            .filter(|s| !s.is_empty())
            .collect();
        (!parts.is_empty()).then(|| parts.join("|"))
    }

    fn switch_cutoff(&self) -> Option<f64> {
        match (self.last_refresh, self.subscription_start) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        }
    }
}

fn parse_auth(json: &str) -> Option<AuthState> {
    let json: serde_json::Value = serde_json::from_str(json).ok()?;
    let str_at = |v: &serde_json::Value, k: &str| v.get(k).and_then(|v| v.as_str()).map(str::to_owned);
    let last_refresh = str_at(&json, "last_refresh").and_then(|s| uc::parse_iso8601(&s));
    if matches!(json.get("auth_mode").and_then(|v| v.as_str()), Some("apikey" | "api_key")) {
        return Some(AuthState {
            plan: "API Key".into(),
            account_id: None,
            user_id: None,
            last_refresh,
            subscription_start: None,
        });
    }
    let tokens = json.get("tokens")?.as_object()?;
    let account_id = tokens.get("account_id").and_then(|v| v.as_str()).map(str::to_owned);
    for key in ["id_token", "access_token"] {
        let Some(payload) = tokens.get(key).and_then(|v| v.as_str()).and_then(decode_jwt_payload) else { continue };
        let Some(auth) = payload.get("https://api.openai.com/auth") else { continue };
        let Some(plan) = str_at(auth, "chatgpt_plan_type").filter(|p| !p.is_empty()) else { continue };
        return Some(AuthState {
            plan,
            account_id: str_at(auth, "chatgpt_account_id").or_else(|| account_id.clone()),
            user_id: str_at(auth, "chatgpt_user_id").or_else(|| str_at(auth, "user_id")),
            last_refresh,
            subscription_start: str_at(auth, "chatgpt_subscription_active_start").and_then(|s| uc::parse_iso8601(&s)),
        });
    }
    None
}

fn decode_jwt_payload(token: &str) -> Option<serde_json::Value> {
    let segment = token.split('.').filter(|s| !s.is_empty()).nth(1)?;
    serde_json::from_slice(&base64url_decode(segment)?).ok()
}

/// Strict base64url (padding optional), like `Data(base64Encoded:)` after
/// Swift's `-`/`_` substitution and re-padding.
fn base64url_decode(s: &str) -> Option<Vec<u8>> {
    let s = s.trim_end_matches('=');
    if s.len() % 4 == 1 {
        return None;
    }
    let val = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            _ => return None,
        } as u32)
    };
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    for chunk in s.as_bytes().chunks(4) {
        let mut acc = 0u32;
        for (i, &c) in chunk.iter().enumerate() {
            acc |= val(c)? << (18 - 6 * i);
        }
        let bytes = acc.to_be_bytes();
        out.extend_from_slice(&bytes[1..chunk.len()]);
    }
    Some(out)
}

/// Swift `accountSwitchCutoffDate`: ignore snapshots from before the latest
/// login until this account's fingerprint has been accepted once.
fn account_switch_cutoff(auth: &AuthState, previous_fingerprint: Option<&str>, accepted: bool) -> Option<f64> {
    let fp = auth.fingerprint()?;
    if previous_fingerprint == Some(fp.as_str()) && accepted {
        None
    } else {
        auth.switch_cutoff()
    }
}

fn format_plan(raw: &str) -> String {
    match raw.to_lowercase().as_str() {
        "free" => "Free".into(),
        "plus" => "Plus".into(),
        "pro" => "Pro".into(),
        "team" => "Team".into(),
        "business" => "Business".into(),
        "enterprise" => "Enterprise".into(),
        "api key" => "API Key".into(),
        _ => uc::capitalized(&raw.replace(['-', '_'], " ")),
    }
}

fn build_data(
    auth: &AuthState,
    plan_override: Option<&str>,
    snap: Option<&Snapshot>,
    activity: Option<f64>,
    now: f64,
) -> UsageData {
    let Some(s) = snap else {
        let mut d = UsageData::empty(format_plan(plan_override.unwrap_or(&auth.plan)), now);
        d.last_activity = activity;
        return d;
    };
    let pct = |b: &Bucket| (b.used_percent / 100.0).clamp(0.0, 1.0);
    UsageData {
        primary: pct(&s.primary),
        primary_reset: Some(s.primary.resets_at),
        primary_window: s.primary.window_minutes,
        secondary: s.secondary.as_ref().map_or(0.0, pct),
        secondary_reset: s.secondary.as_ref().map(|b| b.resets_at),
        secondary_window: s.secondary.as_ref().map_or(0, |b| b.window_minutes),
        plan: format_plan(plan_override.or(s.plan.as_deref()).unwrap_or(&auth.plan)),
        last_updated: s.timestamp,
        last_activity: activity,
        available: true,
    }
}

// MARK: files

/// `*.jsonl` under `dir` (hidden entries skipped), newest first, top 20.
fn recent_session_files(dir: &Path) -> Vec<(PathBuf, SystemTime, u64)> {
    let mut files = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else { continue };
        for e in entries.flatten() {
            if e.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            let Ok(ft) = e.file_type() else { continue };
            let path = e.path();
            if ft.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|x| x == "jsonl") {
                if let Ok(m) = e.metadata() {
                    files.push((path, m.modified().unwrap_or(SystemTime::UNIX_EPOCH), m.len()));
                }
            }
        }
    }
    files.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.0.cmp(&a.0)));
    files.truncate(MAX_FILES);
    files
}

/// Session transcripts can be tens of megabytes; the events we need are
/// appended, so only a bounded tail is read.
fn read_tail(path: &Path) -> Option<String> {
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.seek(SeekFrom::End(0)).ok()?;
    let offset = len.saturating_sub(TAIL_BYTES);
    f.seek(SeekFrom::Start(offset)).ok()?;
    let mut buf = Vec::with_capacity((len - offset) as usize);
    f.take(TAIL_BYTES).read_to_end(&mut buf).ok()?;
    if buf.is_empty() {
        return None;
    }
    Some(tail_text(&buf, offset > 0))
}

/// A tail may start halfway through a record; that record is dropped.
fn tail_text(buf: &[u8], partial_start: bool) -> String {
    let start = if partial_start { buf.iter().position(|&b| b == b'\n').map_or(buf.len(), |i| i + 1) } else { 0 };
    String::from_utf8_lossy(&buf[start..]).into_owned()
}

type ScanCache = HashMap<PathBuf, (SystemTime, u64, FileScan)>;

struct Loader {
    codex_home: PathBuf,
    plan_override: Option<String>,
    /// Scans of the current top files, reused while size and mtime match, so
    /// an idle minute re-reads nothing. Rebuilt each run: at most 20 entries.
    cache: ScanCache,
}

impl Loader {
    fn load(&mut self) -> LoadState {
        let Some(auth) = std::fs::read_to_string(self.codex_home.join("auth.json")).ok().and_then(|s| parse_auth(&s))
        else {
            return LoadState::Disconnected;
        };
        let previous = crate::sys::defaults_get(FINGERPRINT_KEY);
        let accepted = crate::sys::defaults_get(ACCEPTED_REFRESH_KEY).is_some();
        let cutoff = account_switch_cutoff(&auth, previous.as_deref(), accepted);

        let files = recent_session_files(&self.codex_home.join("sessions"));
        let mut old = std::mem::take(&mut self.cache);
        let mut order = Vec::with_capacity(files.len());
        for (path, mtime, len) in files {
            let scan = match old.remove(&path) {
                Some((m, l, scan)) if m == mtime && l == len => scan,
                _ => read_tail(&path).map(|c| scan_content(&c)).unwrap_or_default(),
            };
            order.push(path.clone());
            self.cache.insert(path, (mtime, len, scan));
        }
        let scans = || order.iter().filter_map(|p| self.cache.get(p).map(|e| &e.2));
        let snap = latest_snapshot(scans(), cutoff);
        if snap.is_some() {
            if let Some(fp) = auth.fingerprint() {
                crate::sys::defaults_set(FINGERPRINT_KEY, &fp);
                if let Some(c) = auth.switch_cutoff() {
                    crate::sys::defaults_set(ACCEPTED_REFRESH_KEY, &c.to_string());
                }
            }
        }
        LoadState::Connected(build_data(
            &auth,
            self.plan_override.as_deref(),
            snap,
            latest_activity(scans()),
            uc::now(),
        ))
    }
}

// MARK: widget

struct CodexUsageWidget {
    state: Shared<ViewState>,
    popup: PopupState,
    poller: Poller,
}

pub fn create(cfg: &Table, _root: &Config) -> Box<dyn Widget> {
    let state = Shared::new(ViewState { data: UsageData::empty("ChatGPT".into(), uc::now()), connected: false });
    let cadence = Cadence::new(true);
    let mut loader = Loader {
        codex_home: crate::config::home().join(".codex"),
        plan_override: uc::plan_override(cfg),
        cache: HashMap::new(),
    };
    let (s, a) = (state.clone(), cadence.clone());
    let poller = Poller::spawn(
        "codex-usage",
        move || cadence.interval(),
        move || match loader.load() {
            LoadState::Disconnected => {
                a.set_active(false);
                s.set(ViewState { data: UsageData::empty("ChatGPT".into(), 0.0), connected: false });
            }
            LoadState::Connected(data) => {
                a.set_active(true);
                s.set(ViewState { data, connected: true });
            }
        },
    );
    Box::new(CodexUsageWidget { state, popup: PopupState::new(cfg, WIDGET_KEY), poller })
}

fn plan_badge_color(plan: &str) -> Color {
    let colors = [
        ("pro", Color::ORANGE),
        ("plus", Color::GREEN),
        ("business", Color::PURPLE),
        ("enterprise", Color::PURPLE),
        ("free", Color::GRAY),
    ];
    uc::plan_badge_color(plan, &colors, Color::BLUE)
}

fn window_title(minutes: i64) -> String {
    if minutes <= 0 {
        "Usage Window".into()
    } else if minutes % 1440 == 0 {
        format!("{}-Day Window", minutes / 1440)
    } else if minutes % 60 == 0 {
        format!("{}-Hour Window", minutes / 60)
    } else {
        format!("{minutes}-Minute Window")
    }
}

impl CodexUsageWidget {
    fn body(&self, s: &ViewState) -> Vec<Node> {
        if self.popup.show_settings {
            return vec![self.popup.settings_view("Codex", Color::BLUE)];
        }
        if !s.connected {
            return vec![uc::message_view(
                ICON.full.image(28.0),
                "Sign in to Codex to view your rate-limit usage directly in the menu bar.",
                None,
                uc::prominent_button("Check Again", uc::ACT_REFRESH, Color::BLUE),
                Some("Reads ~/.codex/auth.json and the latest Codex session rate-limit snapshot."),
            )];
        }
        let d = &s.data;
        let now = uc::now();
        if !d.available {
            let extra = d.last_activity.map(|a| {
                text(format!("Latest Codex activity {}", uc::time_ago(a, now)))
                    .size(10.0)
                    .color(Color::WHITE.opacity(0.35))
            });
            return vec![uc::message_view(
                symbol("chart.pie").size(24.0).color(Color::WHITE.opacity(0.5)),
                "Run a Codex task first. The widget reads the latest non-empty rate-limit snapshot from your local Codex sessions.",
                extra,
                uc::prominent_button("Refresh", uc::ACT_REFRESH, Color::BLUE),
                None,
            )];
        }
        let t = &self.popup.thresholds;
        let mut body = vec![uc::rate_limit_section(
            Section {
                icon: "clock",
                title: &window_title(d.primary_window),
                percentage: d.primary,
                reset: d.primary_reset,
                reset_prefix: "Resets in",
                subtitle: None,
            },
            t,
            now,
        )];
        if d.secondary_window > 0 {
            body.push(uc::section_divider());
            body.push(uc::rate_limit_section(
                Section {
                    icon: "calendar",
                    title: &window_title(d.secondary_window),
                    percentage: d.secondary,
                    reset: d.secondary_reset,
                    reset_prefix: "Resets",
                    subtitle: None,
                },
                t,
                now,
            ));
        }
        let active_line = d.last_activity.filter(|a| a - d.last_updated > 60.0).map_or(Node::Empty, |a| {
            text(format!("Codex active {}", uc::time_ago(a, now))).size(10.0).color(Color::WHITE.opacity(0.3))
        });
        body.push(uc::section_divider());
        body.push(
            vstack(
                3.0,
                vec![
                    text(format!("Usage updated {}", uc::time_ago(d.last_updated, now)))
                        .size(11.0)
                        .color(Color::WHITE.opacity(0.4)),
                    active_line,
                    hstack(8.0, vec![spacer(), uc::refresh_button()]),
                ],
            )
            .align(Align::Start)
            .pad_h(20.0)
            .pad_v(10.0),
        );
        body
    }
}

impl Widget for CodexUsageWidget {
    fn view(&self, cx: &Ctx) -> Node {
        let s = self.state.lock();
        let d = &s.data;
        let ring = if d.available {
            uc::ring(28.0, 2.5, d.primary.min(1.0), self.popup.thresholds.color(d.primary))
        } else {
            Node::Empty
        };
        let secondary_remaining = (1.0 - d.secondary).clamp(0.0, 1.0);
        uc::usage_bar_item(vec![ring, ICON.drain(secondary_remaining)], cx)
    }

    fn popup(&self, _cx: &Ctx) -> Option<Node> {
        let s = self.state.lock();
        let badge = s.data.available.then(|| (s.data.plan.as_str(), plan_badge_color(&s.data.plan)));
        let title = uc::title_bar(ICON.full.image(18.0), "Codex Usage", badge, self.popup.show_settings);
        Some(uc::popup_shell(title, self.body(&s)))
    }

    fn on_action(&mut self, name: &str, arg: &Arg) {
        if !self.popup.on_action(name, arg) && name == uc::ACT_REFRESH {
            self.poller.poke();
        }
    }

    fn reconfigure(&mut self, cfg: &Table) -> bool {
        self.popup.reconfigure(cfg)
    }

    fn popup_visibility(&mut self, open: bool) {
        self.popup.on_popup_visibility(open);
        if open {
            self.poller.poke();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b64url(data: &[u8]) -> String {
        const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
        let mut out = String::new();
        for c in data.chunks(3) {
            let n = c.iter().enumerate().fold(0u32, |acc, (i, &b)| acc | (b as u32) << (16 - 8 * i));
            for i in 0..=c.len() {
                out.push(A[(n >> (18 - 6 * i) & 63) as usize] as char);
            }
        }
        out
    }

    fn jwt(payload: &str) -> String {
        format!("{}.{}.sig", b64url(b"{\"alg\":\"none\"}"), b64url(payload.as_bytes()))
    }

    fn line(ts: &str, used: f64, plan: &str) -> String {
        format!(
            r#"{{"timestamp":"{ts}","type":"event_msg","payload":{{"type":"token_count","info":null,"rate_limits":{{"primary":{{"used_percent":{used},"window_minutes":300,"resets_at":1757970000}},"secondary":{{"used_percent":12.5,"window_minutes":10080,"resets_at":1758400000}},"credits":{{"balance":"0"}},"plan_type":"{plan}"}}}}}}"#
        )
    }

    #[test]
    fn base64url_round_trip() {
        for s in ["", "a", "ab", "abc", "abcd", "{\"x\":\"\u{e9}?>\"}"] {
            assert_eq!(base64url_decode(&b64url(s.as_bytes())).unwrap(), s.as_bytes());
        }
        assert_eq!(base64url_decode("aGk="), Some(b"hi".to_vec()));
        assert_eq!(base64url_decode("a"), None);
        assert_eq!(base64url_decode("a*bc"), None);
    }

    #[test]
    fn parses_chatgpt_auth() {
        let id = jwt(
            r#"{"https://api.openai.com/auth":{"chatgpt_plan_type":"plus","chatgpt_user_id":"user-1","chatgpt_subscription_active_start":"2025-09-01T00:00:00.000Z"}}"#,
        );
        let json = format!(
            r#"{{"tokens":{{"id_token":"{id}","access_token":"x","account_id":"acct-9"}},"last_refresh":"2025-09-10T12:00:00.000Z"}}"#
        );
        let a = parse_auth(&json).unwrap();
        assert_eq!(a.plan, "plus");
        assert_eq!(a.account_id.as_deref(), Some("acct-9"));
        assert_eq!(a.user_id.as_deref(), Some("user-1"));
        assert_eq!(a.fingerprint().as_deref(), Some("acct-9|user-1"));
        assert_eq!(a.last_refresh, Some(1_757_505_600.0));
        assert_eq!(a.subscription_start, Some(1_756_684_800.0));
        assert_eq!(a.switch_cutoff(), Some(1_757_505_600.0));
    }

    #[test]
    fn falls_back_to_access_token_and_api_key_mode() {
        let access = jwt(r#"{"https://api.openai.com/auth":{"chatgpt_plan_type":"pro","user_id":"u"}}"#);
        let id = jwt(r#"{"https://api.openai.com/auth":{"chatgpt_plan_type":""}}"#);
        let a = parse_auth(&format!(r#"{{"tokens":{{"id_token":"{id}","access_token":"{access}"}}}}"#)).unwrap();
        assert_eq!((a.plan.as_str(), a.user_id.as_deref(), a.account_id.as_deref()), ("pro", Some("u"), None));
        // Last refresh without fractional seconds is ignored, like Foundation.
        let k = parse_auth(r#"{"auth_mode":"apikey","last_refresh":"2025-09-10T12:00:00Z"}"#).unwrap();
        assert_eq!((k.plan.as_str(), k.last_refresh, k.fingerprint()), ("API Key", None, None));
        assert!(parse_auth(r#"{"tokens":{"id_token":"garbage"}}"#).is_none());
        assert!(parse_auth(r#"{"OPENAI_API_KEY":null}"#).is_none());
    }

    #[test]
    fn cutoff_until_fingerprint_accepted() {
        let a = AuthState {
            plan: "plus".into(),
            account_id: Some("a".into()),
            user_id: None,
            last_refresh: Some(10.0),
            subscription_start: Some(20.0),
        };
        assert_eq!(account_switch_cutoff(&a, None, true), Some(20.0));
        assert_eq!(account_switch_cutoff(&a, Some("b"), true), Some(20.0));
        assert_eq!(account_switch_cutoff(&a, Some("a"), false), Some(20.0));
        assert_eq!(account_switch_cutoff(&a, Some("a"), true), None);
        let anon = AuthState { account_id: None, ..a };
        assert_eq!(account_switch_cutoff(&anon, None, false), None);
    }

    #[test]
    fn scans_session_tail() {
        let content = [
            line("2025-09-15T10:00:00.000Z", 10.0, "plus"),
            r#"{"timestamp":"2025-09-15T10:05:00.000Z","type":"event_msg","payload":{"type":"token_count","rate_limits":null}}"#.into(),
            r#"{"timestamp":"2025-09-15T10:06:00.000Z","type":"response_item","payload":{"type":"message"}}"#.into(),
            "{broken".into(),
            line("2025-09-15T11:00:00.000Z", 40.0, "pro"),
            r#"{"timestamp":"2025-09-15T12:00:00.000Z","type":"event_msg","payload":{"type":"token_count"}}"#.into(),
        ]
        .join("\n");
        let scan = scan_content(&content);
        assert_eq!(scan.snapshots.len(), 2);
        assert_eq!(scan.snapshots[1].primary.used_percent, 40.0);
        assert_eq!(scan.snapshots[1].plan.as_deref(), Some("pro"));
        assert_eq!(scan.snapshots[1].secondary.as_ref().unwrap().window_minutes, 10080);
        assert_eq!(scan.activity, uc::parse_iso8601("2025-09-15T12:00:00.000Z"));
    }

    #[test]
    fn picks_newest_snapshot_after_cutoff() {
        let snap = |ts: f64, used: f64| Snapshot {
            primary: Bucket { used_percent: used, window_minutes: 300, resets_at: 0.0 },
            secondary: None,
            plan: None,
            timestamp: ts,
        };
        let a = FileScan { snapshots: vec![snap(100.0, 1.0), snap(300.0, 3.0)], activity: Some(310.0) };
        let b = FileScan { snapshots: vec![snap(200.0, 2.0), snap(400.0, 4.0)], activity: Some(450.0) };
        let c = FileScan::default();
        assert_eq!(latest_snapshot([&a, &b, &c].into_iter(), None).unwrap().timestamp, 400.0);
        assert_eq!(latest_snapshot([&a, &b].into_iter(), Some(350.0)).unwrap().timestamp, 400.0);
        assert!(latest_snapshot([&a, &b].into_iter(), Some(500.0)).is_none());
        assert_eq!(latest_activity([&a, &b, &c].into_iter()), Some(450.0));
        assert_eq!(latest_activity([&c].into_iter()), None);
    }

    #[test]
    fn builds_usage_data() {
        let auth = AuthState {
            plan: "plus".into(),
            account_id: None,
            user_id: None,
            last_refresh: None,
            subscription_start: None,
        };
        let s = Snapshot {
            primary: Bucket { used_percent: 140.0, window_minutes: 300, resets_at: 1000.0 },
            secondary: Some(Bucket { used_percent: 25.0, window_minutes: 10080, resets_at: 2000.0 }),
            plan: Some("pro".into()),
            timestamp: 500.0,
        };
        let d = build_data(&auth, None, Some(&s), Some(700.0), 9.0);
        assert_eq!((d.primary, d.primary_reset, d.primary_window), (1.0, Some(1000.0), 300));
        assert_eq!((d.secondary, d.secondary_reset, d.secondary_window), (0.25, Some(2000.0), 10080));
        assert_eq!((d.plan.as_str(), d.last_updated, d.last_activity, d.available), ("Pro", 500.0, Some(700.0), true));
        assert_eq!(build_data(&auth, Some("my-team_plan"), Some(&s), None, 9.0).plan, "My Team Plan");
        let e = build_data(&auth, None, None, Some(7.0), 9.0);
        assert_eq!((e.plan.as_str(), e.available, e.last_activity, e.last_updated), ("Plus", false, Some(7.0), 9.0));
    }

    #[test]
    fn labels_and_colors() {
        assert_eq!(window_title(0), "Usage Window");
        assert_eq!(window_title(300), "5-Hour Window");
        assert_eq!(window_title(10080), "7-Day Window");
        assert_eq!(window_title(90), "90-Minute Window");
        assert_eq!(format_plan("ENTERPRISE"), "Enterprise");
        assert_eq!(format_plan("api key"), "API Key");
        assert_eq!(plan_badge_color("Plus"), Color::GREEN);
        assert_eq!(plan_badge_color("Business"), Color::PURPLE);
        assert_eq!(plan_badge_color("API Key"), Color::BLUE);
    }

    #[test]
    fn tail_drops_partial_first_record() {
        assert_eq!(tail_text(b"ial\"}\n{\"a\":1}\n", true), "{\"a\":1}\n");
        assert_eq!(tail_text(b"{\"a\":1}\n", false), "{\"a\":1}\n");
        assert_eq!(tail_text(b"no newline", true), "");
    }

    #[test]
    fn loads_from_codex_home() {
        let home = std::env::temp_dir().join(format!("barik-codex-test-{}", std::process::id()));
        let day = home.join("sessions/2025/09/15");
        std::fs::create_dir_all(&day).unwrap();
        std::fs::create_dir_all(home.join("sessions/.hidden")).unwrap();
        std::fs::write(home.join("sessions/.hidden/x.jsonl"), line("2025-09-15T23:00:00.000Z", 99.0, "pro")).unwrap();
        std::fs::write(day.join("a.jsonl"), line("2025-09-15T10:00:00.000Z", 30.0, "plus")).unwrap();
        std::fs::write(day.join("b.txt"), line("2025-09-15T22:00:00.000Z", 88.0, "pro")).unwrap();
        let mut loader = Loader { codex_home: home.clone(), plan_override: None, cache: HashMap::new() };
        assert_eq!(loader.load(), LoadState::Disconnected);
        std::fs::write(home.join("auth.json"), r#"{"auth_mode":"api_key"}"#).unwrap();
        let LoadState::Connected(d) = loader.load() else { panic!() };
        assert_eq!((d.primary, d.plan.as_str(), d.available), (0.3, "Plus", true));
        assert_eq!(loader.cache.len(), 1);
        let LoadState::Connected(again) = loader.load() else { panic!() };
        assert_eq!(again.primary, 0.3);
        std::fs::remove_dir_all(&home).unwrap();
    }
}
