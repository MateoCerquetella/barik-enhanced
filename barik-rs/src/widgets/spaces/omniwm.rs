//! OmniWM via its IPC CLI (`omniwmctl`). OmniWM names windows with opaque
//! session ids (`ow_…`); the widget keys windows by integer, so each opaque id
//! maps to a stable hash and back.

use super::runner::{Breaker, Runner};
use super::{group_windows, Space, Window};
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashMap;
use std::time::Instant;

#[derive(Deserialize)]
struct OmniWorkspace {
    #[serde(rename = "rawName")]
    raw_name: String,
    #[serde(rename = "isFocused")]
    is_focused: Option<bool>,
}

#[derive(Deserialize)]
struct OmniWindow {
    id: String,
    title: Option<String>,
    #[serde(rename = "isFocused")]
    is_focused: Option<bool>,
    #[serde(rename = "isScratchpad")]
    is_scratchpad: Option<bool>,
    #[serde(default)]
    app: Value,
    #[serde(default)]
    workspace: Value,
}

/// FNV-1a style hash, stable across launches. The multiplier is the Swift
/// app's literal `0x1000_0000_01b3` (not the standard FNV prime) so ids match.
pub fn stable_id(opaque: &str) -> i64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in opaque.bytes() {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x1000_0000_01b3);
    }
    (hash ^ (hash >> 32)) as i64
}

/// `result.payload[key]` of the CLI's JSON envelope.
fn payload<T: for<'de> Deserialize<'de>>(data: &[u8], key: &str) -> Option<T> {
    let mut root: Value = serde_json::from_slice(data).ok()?;
    let rows = root.get_mut("result")?.get_mut("payload")?.get_mut(key)?.take();
    serde_json::from_value(rows).map_err(|e| eprintln!("barik: decode OmniWM {key}: {e}")).ok()
}

/// Builds the spaces plus the stable-id to opaque-id map for focusing.
pub fn assemble(workspaces_json: &[u8], windows_json: &[u8]) -> Option<(Vec<Space>, HashMap<i64, String>)> {
    let workspaces: Vec<OmniWorkspace> = payload(workspaces_json, "workspaces")?;
    let windows: Vec<OmniWindow> = payload(windows_json, "windows")?;
    let spaces = workspaces
        .into_iter()
        .map(|w| Space { id: w.raw_name, is_focused: w.is_focused.unwrap_or(false), windows: Vec::new() })
        .collect();
    let mut ids = HashMap::new();
    let mut placed = Vec::new();
    for w in windows.into_iter().filter(|w| !w.is_scratchpad.unwrap_or(false)) {
        let id = stable_id(&w.id);
        ids.insert(id, w.id);
        let app_name = w.app.get("name").and_then(Value::as_str).map(str::to_owned);
        let Some(workspace) = w.workspace.get("rawName").and_then(Value::as_str) else { continue };
        // OmniWM 0.5.x does not emit window titles.
        let title = w.title.or_else(|| app_name.clone()).unwrap_or_else(|| "Window".into());
        placed.push((workspace.to_owned(), Window { id, title, app_name, is_focused: w.is_focused.unwrap_or(false) }));
    }
    placed.sort_by_key(|(_, w)| w.id);
    Some((group_windows(spaces, placed), ids))
}

pub struct OmniWM {
    pub run: Box<dyn Runner>,
    pub breaker: Breaker,
    pub opaque_ids: HashMap<i64, String>,
}

impl OmniWM {
    fn call(&mut self, args: &[&str]) -> Option<Vec<u8>> {
        self.breaker.call(self.run.as_mut(), "OmniWM", args, Instant::now())
    }

    pub fn spaces(&mut self) -> Option<Vec<Space>> {
        let workspaces = self.call(&["query", "workspaces", "--format", "json"])?;
        let windows = self.call(&["query", "windows", "--format", "json"])?;
        let (spaces, ids) = assemble(&workspaces, &windows)?;
        self.opaque_ids = ids;
        Some(spaces)
    }

    pub fn focus_space(&mut self, space_id: &str) {
        match space_id.parse::<i64>() {
            Ok(n) => self.call(&["command", "switch-workspace", &n.to_string()]),
            Err(_) => self.call(&["workspace", "focus-name", space_id]),
        };
    }

    pub fn focus_window(&mut self, window_id: i64) {
        if let Some(opaque) = self.opaque_ids.get(&window_id).cloned() {
            self.call(&["window", "focus", &opaque]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::runner::tests::{Fake, Reply};
    use super::*;

    const WORKSPACES: &str = r#"{"result":{"payload":{"workspaces":[
        {"rawName":"1","number":1,"isFocused":true},
        {"rawName":"web","number":null},
        {"rawName":"3","number":3}
    ]}}}"#;
    const WINDOWS: &str = r#"{"result":{"payload":{"windows":[
        {"id":"ow_2","app":{"name":"Safari"},"workspace":{"rawName":"1"},"isFocused":true},
        {"id":"ow_1","title":"Inbox","app":{"name":"Mail"},"workspace":{"rawName":"1"}},
        {"id":"ow_abc","workspace":{"rawName":"web"}},
        {"id":"ow_s","app":{"name":"Scratch"},"workspace":{"rawName":"3"},"isScratchpad":true},
        {"id":"ow_x","app":{"name":"Loose"}}
    ]}}}"#;

    #[test]
    fn stable_id_matches_swift_fnv() {
        assert_eq!(stable_id("ow_1"), -3169096300220537181);
        assert_eq!(stable_id("ow_2"), -3169078708034497154);
        assert_eq!(stable_id("ow_abc"), -4543689419437975361);
        assert_eq!(stable_id(""), -3750763035240644671);
    }

    #[test]
    fn assembles_spaces_titles_and_id_map() {
        let (spaces, ids) = assemble(WORKSPACES.as_bytes(), WINDOWS.as_bytes()).unwrap();
        assert_eq!(spaces.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), vec!["1", "web"]);
        assert!(spaces[0].is_focused);
        assert!(!spaces[1].is_focused);
        let titles: Vec<_> = spaces[0].windows.iter().map(|w| w.title.as_str()).collect();
        assert_eq!(titles, vec!["Inbox", "Safari"]);
        assert!(spaces[0].windows[1].is_focused);
        assert_eq!(spaces[1].windows[0].title, "Window");
        assert_eq!(spaces[1].windows[0].app_name, None);
        assert_eq!(ids.len(), 4);
        assert_eq!(ids[&stable_id("ow_x")], "ow_x");
        assert!(!ids.contains_key(&stable_id("ow_s")));
    }

    #[test]
    fn rejects_payload_without_envelope() {
        assert!(assemble(br#"{"workspaces":[]}"#, WINDOWS.as_bytes()).is_none());
    }

    #[test]
    fn focus_commands_use_number_name_and_opaque_id() {
        let fake = Fake::new(vec![Reply::Ok(WORKSPACES), Reply::Ok(WINDOWS)]);
        let mut o = OmniWM { run: Box::new(fake.clone()), breaker: Breaker::default(), opaque_ids: HashMap::new() };
        o.spaces().unwrap();
        o.focus_space("03");
        o.focus_space("web");
        o.focus_window(stable_id("ow_1"));
        o.focus_window(12345);
        let calls = fake.calls();
        assert_eq!(
            calls[2..],
            ["command switch-workspace 3", "workspace focus-name web", "window focus ow_1"].map(String::from)
        );
    }
}
