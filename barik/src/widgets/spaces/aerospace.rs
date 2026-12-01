use super::runner::{Breaker, Runner};
use super::{group_windows, Space, Window};
use serde::Deserialize;
use std::time::Instant;

#[derive(Deserialize)]
pub struct AeroWorkspace {
    workspace: String,
}

#[derive(Deserialize)]
pub struct AeroWindow {
    #[serde(rename = "window-id")]
    id: i64,
    #[serde(rename = "window-title")]
    title: String,
    #[serde(rename = "app-name")]
    app_name: Option<String>,
    workspace: Option<String>,
}

/// Windows without a workspace belong to the focused one; windows are ordered
/// by id within each space and empty spaces are dropped.
pub fn assemble(
    workspaces: Vec<AeroWorkspace>,
    mut windows: Vec<AeroWindow>,
    focused_space: Option<&str>,
    focused_window: Option<i64>,
) -> Vec<Space> {
    let spaces = workspaces
        .into_iter()
        .map(|w| Space {
            is_focused: focused_space == Some(w.workspace.as_str()),
            id: w.workspace,
            windows: Vec::new(),
        })
        .collect();
    windows.sort_by_key(|w| w.id);
    let placed = windows.into_iter().filter_map(|w| {
        let key = match w.workspace {
            Some(ws) if !ws.is_empty() => ws,
            _ => focused_space?.to_owned(),
        };
        let window =
            Window { id: w.id, title: w.title, app_name: w.app_name, is_focused: focused_window == Some(w.id) };
        Some((key, window))
    });
    group_windows(spaces, placed)
}

pub struct Aerospace {
    pub run: Box<dyn Runner>,
    pub breaker: Breaker,
}

impl Aerospace {
    fn call(&mut self, args: &[&str]) -> Option<Vec<u8>> {
        self.breaker.call(self.run.as_mut(), "AeroSpace", args, Instant::now())
    }

    fn fetch<T: for<'de> Deserialize<'de>>(&mut self, args: &[&str]) -> Option<Vec<T>> {
        let data = self.call(args)?;
        serde_json::from_slice(&data).map_err(|e| eprintln!("barik: decode AeroSpace {}: {e}", args[0])).ok()
    }

    pub fn spaces(&mut self) -> Option<Vec<Space>> {
        let workspaces: Vec<AeroWorkspace> = self.fetch(&["list-workspaces", "--all", "--json"])?;
        let windows: Vec<AeroWindow> = self.fetch(&[
            "list-windows",
            "--all",
            "--json",
            "--format",
            "%{window-id} %{app-name} %{window-title} %{workspace}",
        ])?;
        let focused_space = self
            .fetch::<AeroWorkspace>(&["list-workspaces", "--focused", "--json"])
            .and_then(|v| v.into_iter().next())
            .map(|w| w.workspace);
        let focused_window = self
            .fetch::<AeroWindow>(&["list-windows", "--focused", "--json"])
            .and_then(|v| v.into_iter().next())
            .map(|w| w.id);
        Some(assemble(workspaces, windows, focused_space.as_deref(), focused_window))
    }

    pub fn focus_space(&mut self, space_id: &str) {
        self.call(&["workspace", space_id]);
    }

    pub fn focus_window(&mut self, window_id: i64) {
        self.call(&["focus", "--window-id", &window_id.to_string()]);
    }
}

#[cfg(test)]
mod tests {
    use super::super::runner::tests::{Fake, Reply};
    use super::*;

    const WORKSPACES: &str = r#"[{"workspace":"1"},{"workspace":"2"},{"workspace":"B"}]"#;
    const WINDOWS: &str = r#"[
        {"window-id":42,"app-name":"Safari","window-title":"Docs","workspace":"2"},
        {"window-id":7,"app-name":"Mail","window-title":"Inbox","workspace":"2"},
        {"window-id":9,"app-name":"Notes","window-title":"n","workspace":""},
        {"window-id":5,"window-title":"orphan","workspace":"Z"}
    ]"#;

    #[test]
    fn provider_assembles_focus_and_unassigned_windows() {
        let fake = Fake::new(vec![
            Reply::Ok(WORKSPACES),
            Reply::Ok(WINDOWS),
            Reply::Ok(r#"[{"workspace":"B"}]"#),
            Reply::Ok(r#"[{"window-id":42,"app-name":"Safari","window-title":"Docs"}]"#),
        ]);
        let mut a = Aerospace { run: Box::new(fake.clone()), breaker: Breaker::default() };
        let spaces = a.spaces().unwrap();
        assert_eq!(spaces.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), vec!["2", "B"]);
        assert_eq!(spaces[0].windows.iter().map(|w| w.id).collect::<Vec<_>>(), vec![7, 42]);
        assert!(!spaces[0].is_focused);
        assert!(spaces[0].windows[1].is_focused);
        assert!(!spaces[0].windows[0].is_focused);
        assert!(spaces[1].is_focused);
        assert_eq!(spaces[1].windows[0].title, "n");
        assert_eq!(
            fake.calls()[1],
            "list-windows --all --json --format %{window-id} %{app-name} %{window-title} %{workspace}"
        );
    }

    #[test]
    fn unassigned_windows_are_dropped_without_a_focused_space() {
        let ws: Vec<AeroWorkspace> = serde_json::from_str(WORKSPACES).unwrap();
        let wins: Vec<AeroWindow> = serde_json::from_str(WINDOWS).unwrap();
        let spaces = assemble(ws, wins, None, None);
        assert_eq!(spaces.len(), 1);
        assert_eq!(spaces[0].windows.len(), 2);
        assert!(!spaces[0].is_focused);
    }

    #[test]
    fn failed_listing_returns_none_and_focus_uses_workspace_command() {
        let fake = Fake::new(vec![Reply::Fail, Reply::Ok(""), Reply::Ok("")]);
        let mut a = Aerospace { run: Box::new(fake.clone()), breaker: Breaker::default() };
        assert_eq!(a.spaces(), None);
        a.focus_space("B");
        a.focus_window(42);
        assert_eq!(fake.calls(), vec!["list-workspaces --all --json", "workspace B", "focus --window-id 42"]);
    }
}
