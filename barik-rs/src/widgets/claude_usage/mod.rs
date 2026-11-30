//! Claude rate-limit usage (Swift `ClaudeUsageWidget` / `ClaudeUsagePopup` /
//! `ClaudeUsageManager`): OAuth token from Claude Code's keychain item, usage
//! from `api.anthropic.com/api/oauth/usage`.

use super::usage_common::{self as uc, Cadence, PopupState, Section};
use super::*;
use crate::poll::Poller;
use serde::Deserialize;
use std::time::Duration;

const WIDGET_KEY: &str = "default.claude-usage";
const CONNECTED_KEY: &str = "claude-usage-connected";
const ACT_CONNECT: &str = "claude.connect";
const CLAUDE_ORANGE: Color = crate::theme::rgba(0.89, 0.45, 0.29, 1.0);
const RATE_LIMITED: &str = "Claude is rate limiting usage checks right now. Try again later.";
const FAILED: &str = "The request failed. Your token may have expired.";

/// Upper bound on a 429 `retry-after` wait; Refresh still works meanwhile.
const MAX_RETRY_AFTER: Duration = Duration::from_secs(3600);

static ICON: uc::BrandIcon = uc::BrandIcon {
    full: uc::Png::new(include_bytes!("claude-icon.png")),
    dim: uc::Png::new(include_bytes!("claude-icon-dim.png")),
};

// MARK: model

#[derive(Clone, Debug, PartialEq)]
pub struct UsageData {
    pub five_hour: f64,
    pub five_hour_reset: Option<f64>,
    pub weekly: f64,
    pub weekly_reset: Option<f64>,
    pub plan: String,
    pub last_updated: f64,
    pub available: bool,
}

impl Default for UsageData {
    fn default() -> Self {
        UsageData {
            five_hour: 0.0,
            five_hour_reset: None,
            weekly: 0.0,
            weekly_reset: None,
            plan: "Pro".into(),
            last_updated: 0.0,
            available: false,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
struct ViewState {
    data: UsageData,
    connected: bool,
    fetch_failed: bool,
    error: Option<&'static str>,
}

#[derive(Deserialize)]
struct UsageResponse {
    five_hour: Option<Bucket>,
    seven_day: Option<Bucket>,
}

#[derive(Deserialize)]
struct Bucket {
    utilization: f64,
    resets_at: Option<String>,
}

/// Decodes the usage endpoint body; `None` where Swift's `JSONDecoder` failed.
fn parse_usage(body: &str, plan: &str, now: f64) -> Option<UsageData> {
    let r: UsageResponse = serde_json::from_str(body).ok()?;
    let reset = |b: &Option<Bucket>| b.as_ref().and_then(|b| b.resets_at.as_deref()).and_then(uc::parse_iso8601);
    Some(UsageData {
        five_hour: r.five_hour.as_ref().map_or(0.0, |b| b.utilization) / 100.0,
        five_hour_reset: reset(&r.five_hour),
        weekly: r.seven_day.as_ref().map_or(0.0, |b| b.utilization) / 100.0,
        weekly_reset: reset(&r.seven_day),
        plan: uc::capitalized(plan),
        last_updated: now,
        available: true,
    })
}

/// OAuth token snapshot from the `Claude Code-credentials` item. No `Debug`,
/// so the token can never end up in a log line.
#[derive(Clone)]
struct Credentials {
    access_token: String,
    plan: String,
    expires_at: Option<f64>,
}

impl Credentials {
    /// Refreshes a minute early to avoid racing the expiry boundary.
    fn is_expired(&self, now: f64) -> bool {
        self.expires_at.is_some_and(|e| now >= e - 60.0)
    }
}

fn parse_credentials(secret: &str) -> Option<Credentials> {
    let json: serde_json::Value = serde_json::from_str(secret.trim()).ok()?;
    let oauth = json.get("claudeAiOauth")?;
    Some(Credentials {
        access_token: oauth.get("accessToken")?.as_str()?.to_owned(),
        plan: oauth.get("subscriptionType").and_then(|v| v.as_str()).unwrap_or("pro").to_owned(),
        // Unix epoch in milliseconds.
        expires_at: oauth.get("expiresAt").and_then(|v| v.as_f64()).map(|ms| ms / 1000.0),
    })
}

#[derive(Debug, PartialEq)]
enum FetchResult {
    Success(UsageData),
    RateLimited(i64),
    Failed,
}

/// When to poll again after a 429. Swift slept `retry-after` (up to 180 s)
/// inside the fetch and retried once; here the poller waits instead, so a
/// Refresh or Allow Access click is never stuck behind the sleep.
fn retry_delay(retry_after: i64) -> Option<Duration> {
    (retry_after > 0).then(|| Duration::from_secs(retry_after as u64).min(MAX_RETRY_AFTER))
}

// MARK: platform

#[cfg(target_os = "macos")]
mod platform {
    use super::*;

    /// Same item and service as Swift's `SecItemCopyMatching` query. The
    /// `security` CLI is what Claude Code itself uses to write the item, so it
    /// is normally on the item's ACL; a prompt can still appear, hence the
    /// longer timeout when the user asked for access.
    pub fn read_keychain(allow_prompt: bool) -> Option<Credentials> {
        let timeout = Duration::from_secs(if allow_prompt { 60 } else { 10 });
        let out = crate::cmd::run(
            "/usr/bin/security",
            &["find-generic-password", "-s", "Claude Code-credentials", "-w"],
            timeout,
        )
        .ok()?;
        if !out.ok() {
            return None;
        }
        parse_credentials(std::str::from_utf8(&out.stdout).ok()?)
    }

    pub fn fetch_usage(token: &str, plan: &str) -> FetchResult {
        let resp = crate::http::agent()
            .get("https://api.anthropic.com/api/oauth/usage")
            .timeout(Duration::from_secs(10))
            .set("Authorization", &format!("Bearer {token}"))
            .set("Content-Type", "application/json")
            .set("anthropic-beta", "oauth-2025-04-20")
            .set("User-Agent", "claude-code/2.1.69")
            .call();
        match resp {
            Ok(r) if r.status() == 200 => r
                .into_string()
                .ok()
                .and_then(|body| parse_usage(&body, plan, uc::now()))
                .map_or(FetchResult::Failed, FetchResult::Success),
            Err(ureq::Error::Status(429, r)) => {
                FetchResult::RateLimited(r.header("retry-after").and_then(|v| v.parse().ok()).unwrap_or(0))
            }
            _ => FetchResult::Failed,
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use super::*;

    pub fn read_keychain(_allow_prompt: bool) -> Option<Credentials> {
        None
    }

    pub fn fetch_usage(_token: &str, _plan: &str) -> FetchResult {
        FetchResult::Failed
    }
}

// MARK: manager

#[derive(Clone, Copy, Debug, PartialEq)]
enum Request {
    /// `startUpdating` / `reconnectIfNeeded` / `refresh`: no prompt.
    Fetch,
    /// "Allow Access": the keychain read may prompt.
    Access,
}

#[derive(Default)]
struct Control {
    request: Option<Request>,
    has_credentials: bool,
}

struct Manager {
    state: Shared<ViewState>,
    control: Arc<Mutex<Control>>,
    cadence: Arc<Cadence>,
    plan_override: Option<String>,
    cached: Option<Credentials>,
}

impl Manager {
    fn tick(&mut self) {
        let request = self.control.lock().unwrap_or_else(|e| e.into_inner()).request.take();
        // Swift stops its timer when disconnected and ignores wake without a
        // cached token, so only an explicit request may read the keychain then.
        if request.is_none() && !self.cadence.is_active() {
            return;
        }
        match self.connect(request == Some(Request::Access)) {
            Some(creds) => self.fetch(&creds),
            None => {
                self.cadence.set_active(false);
                self.state.update(|s| {
                    s.connected = false;
                    s.error = None;
                });
            }
        }
    }

    /// Swift `connectAndFetch`: reuse the in-memory token while valid, because
    /// every read of the foreign keychain item can pop the macOS dialog.
    fn connect(&mut self, allow_prompt: bool) -> Option<Credentials> {
        let now = uc::now();
        let valid_cache = |c: &Option<Credentials>| c.as_ref().filter(|c| !c.is_expired(now)).cloned();
        if !allow_prompt {
            if let Some(c) = valid_cache(&self.cached) {
                return Some(self.mark_connected(c, false));
            }
        }
        if let Some(c) = platform::read_keychain(allow_prompt) {
            self.cached = Some(c.clone());
            return Some(self.mark_connected(c, true));
        }
        // Keep serving a still-valid token rather than dropping the UI.
        if let Some(c) = valid_cache(&self.cached) {
            return Some(self.mark_connected(c, false));
        }
        self.cached = None;
        self.control.lock().unwrap_or_else(|e| e.into_inner()).has_credentials = false;
        crate::sys::defaults_set(CONNECTED_KEY, "0");
        None
    }

    fn mark_connected(&self, c: Credentials, persist: bool) -> Credentials {
        if persist {
            crate::sys::defaults_set(CONNECTED_KEY, "1");
        }
        self.control.lock().unwrap_or_else(|e| e.into_inner()).has_credentials = true;
        self.cadence.set_active(true);
        if !self.state.lock().connected {
            self.state.update(|s| s.connected = true);
        }
        c
    }

    fn fetch(&self, creds: &Credentials) {
        let plan = self.plan_override.clone().unwrap_or_else(|| creds.plan.clone());
        let result = platform::fetch_usage(&creds.access_token, &plan);
        if let FetchResult::RateLimited(after) = result {
            if let Some(d) = retry_delay(after) {
                self.cadence.delay_next(d);
            }
        }
        self.state.update(|s| match result {
            FetchResult::Success(data) => {
                s.fetch_failed = false;
                s.error = None;
                s.data = data;
            }
            FetchResult::RateLimited(_) => {
                s.fetch_failed = true;
                s.error = Some(RATE_LIMITED);
            }
            FetchResult::Failed => {
                s.fetch_failed = true;
                s.error = Some(FAILED);
            }
        });
    }
}

// MARK: widget

struct ClaudeUsageWidget {
    state: Shared<ViewState>,
    control: Arc<Mutex<Control>>,
    popup: PopupState,
    poller: Poller,
}

pub fn create(cfg: &Table, _root: &Config) -> Box<dyn Widget> {
    let state = Shared::new(ViewState::default());
    let control = Arc::new(Mutex::new(Control { request: Some(Request::Fetch), has_credentials: false }));
    let cadence = Cadence::new(false);
    let mut manager = Manager {
        state: state.clone(),
        control: control.clone(),
        cadence: cadence.clone(),
        plan_override: uc::plan_override(cfg),
        cached: None,
    };
    let poller = Poller::spawn("claude-usage", move || cadence.interval(), move || manager.tick());
    Box::new(ClaudeUsageWidget { state, control, popup: PopupState::new(cfg, WIDGET_KEY), poller })
}

fn plan_badge_color(plan: &str) -> Color {
    uc::plan_badge_color(plan, &[("max", Color::PURPLE), ("team", Color::BLUE), ("free", Color::GRAY)], Color::ORANGE)
}

fn defaults_bool(key: &str) -> bool {
    crate::sys::defaults_get(key).is_some_and(|v| matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
}

impl ClaudeUsageWidget {
    fn request(&self, r: Request) {
        self.control.lock().unwrap_or_else(|e| e.into_inner()).request = Some(r);
        self.poller.poke();
    }

    fn body(&self, s: &ViewState) -> Vec<Node> {
        let t = &self.popup.thresholds;
        if self.popup.show_settings {
            return vec![self.popup.settings_view("Claude", CLAUDE_ORANGE)];
        }
        if !s.connected {
            return vec![uc::message_view(
                ICON.full.image(28.0),
                "View your Claude rate limit usage directly in the menu bar.",
                None,
                uc::prominent_button("Allow Access", ACT_CONNECT, CLAUDE_ORANGE),
                Some("Reads credentials from your Claude Code keychain entry."),
            )];
        }
        let d = &s.data;
        if d.available {
            let now = uc::now();
            return vec![
                uc::rate_limit_section(
                    Section {
                        icon: "clock",
                        title: "5-Hour Window",
                        percentage: d.five_hour,
                        reset: d.five_hour_reset,
                        reset_prefix: "Resets in",
                        subtitle: None,
                    },
                    t,
                    now,
                ),
                uc::section_divider(),
                uc::rate_limit_section(
                    Section {
                        icon: "calendar",
                        title: "Weekly",
                        percentage: d.weekly,
                        reset: d.weekly_reset,
                        reset_prefix: "Resets",
                        subtitle: None,
                    },
                    t,
                    now,
                ),
                uc::section_divider(),
                uc::updated_footer(format!("Updated {}", uc::time_ago(d.last_updated, now)), vec![]),
            ];
        }
        if s.fetch_failed {
            return vec![uc::message_view(
                uc::error_icon(),
                s.error.unwrap_or(FAILED),
                None,
                uc::prominent_button("Retry", uc::ACT_REFRESH, CLAUDE_ORANGE),
                None,
            )];
        }
        // shortcut: no ProgressView spinner in the view tree; a static symbol.
        vec![vstack(
            12.0,
            vec![
                symbol("progress.indicator").size(16.0).color(Color::WHITE.opacity(0.5)),
                text("Loading usage data...").size(11.0).color(Color::WHITE.opacity(0.5)),
            ],
        )
        .fill_w(Align::Center)
        .pad(40.0)]
    }
}

impl Widget for ClaudeUsageWidget {
    fn view(&self, cx: &Ctx) -> Node {
        let s = self.state.lock();
        let d = &s.data;
        let pct = d.five_hour.min(1.0);
        let ring =
            if d.available { uc::ring(28.0, 2.5, pct, self.popup.thresholds.color(d.five_hour)) } else { Node::Empty };
        let weekly_remaining = (1.0 - d.weekly).clamp(0.0, 1.0);
        uc::usage_bar_item(vec![ring, ICON.drain(weekly_remaining)], cx)
    }

    fn popup(&self, _cx: &Ctx) -> Option<Node> {
        let s = self.state.lock();
        let badge = (s.data.available).then(|| (s.data.plan.as_str(), plan_badge_color(&s.data.plan)));
        let title = uc::title_bar(ICON.full.image(18.0), "Claude Usage", badge, self.popup.show_settings);
        Some(uc::popup_shell(title, self.body(&s)))
    }

    fn on_action(&mut self, name: &str, arg: &Arg) {
        if self.popup.on_action(name, arg) {
            return;
        }
        match name {
            uc::ACT_REFRESH => {
                self.state.update(|s| {
                    s.fetch_failed = false;
                    s.error = None;
                });
                self.request(Request::Fetch);
            }
            ACT_CONNECT => self.request(Request::Access),
            _ => {}
        }
    }

    fn reconfigure(&mut self, cfg: &Table) -> bool {
        self.popup.reconfigure(cfg)
    }

    fn popup_visibility(&mut self, open: bool) {
        self.popup.on_popup_visibility(open);
        // Swift `reconnectIfNeeded` on popup appear.
        if open {
            let has = self.control.lock().unwrap_or_else(|e| e.into_inner()).has_credentials;
            if has || defaults_bool(CONNECTED_KEY) {
                self.request(Request::Fetch);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_usage_response() {
        let body = r#"{"five_hour":{"utilization":42.5,"resets_at":"2025-09-15T17:00:00.500+00:00"},
            "seven_day":{"utilization":105,"resets_at":null},"seven_day_sonnet":null,"extra":1}"#;
        let d = parse_usage(body, "max", 100.0).unwrap();
        assert_eq!(d.five_hour, 0.425);
        assert_eq!(d.five_hour_reset, Some(1_757_955_600.5));
        assert_eq!(d.weekly, 1.05);
        assert_eq!(d.weekly_reset, None);
        assert_eq!(d.plan, "Max");
        assert_eq!(d.last_updated, 100.0);
        assert!(d.available);

        let empty = parse_usage("{}", "pro", 0.0).unwrap();
        assert_eq!((empty.five_hour, empty.weekly, empty.plan.as_str()), (0.0, 0.0, "Pro"));
        // A bucket without utilization fails the whole decode, like Swift.
        assert_eq!(parse_usage(r#"{"five_hour":{"resets_at":null}}"#, "pro", 0.0), None);
        assert_eq!(parse_usage("not json", "pro", 0.0), None);
    }

    #[test]
    fn parses_keychain_secret() {
        let c = parse_credentials(
            "{\"claudeAiOauth\":{\"accessToken\":\"tok\",\"subscriptionType\":\"max\",\"expiresAt\":1757955600000}}\n",
        )
        .unwrap();
        assert_eq!((c.access_token.as_str(), c.plan.as_str(), c.expires_at), ("tok", "max", Some(1_757_955_600.0)));
        assert!(!c.is_expired(1_757_955_539.0));
        assert!(c.is_expired(1_757_955_540.0));

        let c = parse_credentials(r#"{"claudeAiOauth":{"accessToken":"t"}}"#).unwrap();
        assert_eq!((c.plan.as_str(), c.expires_at), ("pro", None));
        assert!(!c.is_expired(f64::MAX));
        assert!(parse_credentials(r#"{"claudeAiOauth":{}}"#).is_none());
        assert!(parse_credentials("").is_none());
    }

    #[test]
    fn rate_limit_delays_next_poll_by_retry_after() {
        assert_eq!(retry_delay(30), Some(Duration::from_secs(30)));
        assert_eq!(retry_delay(600), Some(Duration::from_secs(600)));
        assert_eq!(retry_delay(86_400), Some(MAX_RETRY_AFTER));
        assert_eq!(retry_delay(0), None);
        assert_eq!(retry_delay(-1), None);
    }

    #[test]
    fn plan_badge_colors() {
        assert_eq!(plan_badge_color("Max"), Color::PURPLE);
        assert_eq!(plan_badge_color("Team"), Color::BLUE);
        assert_eq!(plan_badge_color("Free"), Color::GRAY);
        assert_eq!(plan_badge_color("Pro"), Color::ORANGE);
        assert_eq!(plan_badge_color("Enterprise"), Color::ORANGE);
    }
}
