use super::runner::{plain, Runner};
use super::{group_windows, Space, Window};
use serde::Deserialize;
use std::time::Duration;

#[derive(Deserialize)]
struct YabaiSpace {
    index: i64,
    #[serde(rename = "has-focus")]
    has_focus: bool,
}

#[derive(Deserialize)]
struct YabaiWindow {
    id: i64,
    space: i64,
    title: Option<String>,
    app: Option<String>,
    #[serde(rename = "has-focus")]
    has_focus: bool,
    #[serde(rename = "stack-index")]
    stack_index: Option<i64>,
    #[serde(rename = "is-hidden")]
    is_hidden: bool,
    #[serde(rename = "is-floating")]
    is_floating: bool,
    #[serde(rename = "is-sticky")]
    is_sticky: bool,
}

/// Joins `yabai -m query --spaces` and `--windows` output into non-empty
/// spaces, skipping hidden, floating and sticky windows.
pub fn assemble(spaces_json: &[u8], windows_json: &[u8]) -> Option<Vec<Space>> {
    let spaces: Vec<YabaiSpace> = decode(spaces_json, "spaces")?;
    let windows: Vec<YabaiWindow> = decode(windows_json, "windows")?;
    let spaces = spaces
        .into_iter()
        .map(|s| Space { id: s.index.to_string(), is_focused: s.has_focus, windows: Vec::new() })
        .collect();
    let mut windows: Vec<(String, i64, Window)> = windows
        .into_iter()
        .filter(|w| !(w.is_hidden || w.is_floating || w.is_sticky))
        .map(|w| {
            let window = Window {
                id: w.id,
                title: w.title.unwrap_or_else(|| "Unnamed".into()),
                app_name: w.app,
                is_focused: w.has_focus,
            };
            (w.space.to_string(), w.stack_index.unwrap_or(0), window)
        })
        .collect();
    windows.sort_by_key(|(_, stack, _)| *stack);
    Some(group_windows(spaces, windows.into_iter().map(|(ws, _, w)| (ws, w))))
}

fn decode<T: for<'de> Deserialize<'de>>(data: &[u8], what: &str) -> Option<T> {
    serde_json::from_slice(data).map_err(|e| eprintln!("barik: decode yabai {what}: {e}")).ok()
}

pub struct Yabai {
    pub run: Box<dyn Runner>,
}

impl Yabai {
    fn call(&mut self, args: &[&str]) -> Option<Vec<u8>> {
        plain(self.run.as_mut(), "yabai", args)
    }

    pub fn spaces(&mut self) -> Option<Vec<Space>> {
        let spaces = self.call(&["-m", "query", "--spaces"])?;
        let windows = self.call(&["-m", "query", "--windows"])?;
        assemble(&spaces, &windows)
    }

    pub fn focus_space(&mut self, space_id: &str, need_window_focus: bool) {
        self.call(&["-m", "space", "--focus", space_id]);
        if !need_window_focus {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
        let Some(spaces) = self.spaces() else { return };
        let Some(space) = spaces.iter().find(|s| s.id == space_id) else { return };
        if !space.windows.iter().any(|w| w.is_focused) {
            if let Some(first) = space.windows.first() {
                self.call(&["-m", "window", "--focus", &first.id.to_string()]);
            }
        }
    }

    pub fn focus_window(&mut self, window_id: i64) {
        self.call(&["-m", "window", "--focus", &window_id.to_string()]);
    }
}

#[cfg(test)]
mod tests {
    use super::super::runner::tests::{Fake, Reply};
    use super::*;

    const SPACES: &str = r#"[
        {"id":1,"index":1,"has-focus":false,"label":""},
        {"id":2,"index":2,"has-focus":true},
        {"id":3,"index":3,"has-focus":false}
    ]"#;
    const WINDOWS: &str = r#"[
        {"id":11,"space":2,"title":"b","app":"Safari","has-focus":true,"stack-index":2,
         "is-hidden":false,"is-floating":false,"is-sticky":false},
        {"id":10,"space":2,"title":null,"app":"Mail","has-focus":false,"stack-index":1,
         "is-hidden":false,"is-floating":false,"is-sticky":false},
        {"id":12,"space":1,"title":"float","app":"Finder","has-focus":false,
         "is-hidden":false,"is-floating":true,"is-sticky":false},
        {"id":13,"space":3,"title":"term","has-focus":false,
         "is-hidden":false,"is-floating":false,"is-sticky":false},
        {"id":14,"space":9,"title":"orphan","app":"X","has-focus":false,
         "is-hidden":false,"is-floating":false,"is-sticky":false}
    ]"#;

    #[test]
    fn joins_filters_and_orders_by_stack_index() {
        let spaces = assemble(SPACES.as_bytes(), WINDOWS.as_bytes()).unwrap();
        assert_eq!(spaces.len(), 2);
        assert_eq!(spaces[0].id, "2");
        assert!(spaces[0].is_focused);
        assert_eq!(spaces[0].windows.iter().map(|w| w.id).collect::<Vec<_>>(), vec![10, 11]);
        assert_eq!(spaces[0].windows[0].title, "Unnamed");
        assert_eq!(spaces[0].windows[0].app_name.as_deref(), Some("Mail"));
        assert!(spaces[0].windows[1].is_focused);
        assert_eq!(spaces[1].id, "3");
        assert_eq!(spaces[1].windows[0].app_name, None);
    }

    #[test]
    fn missing_required_field_fails_the_whole_query() {
        let bad = r#"[{"id":1,"space":1,"has-focus":false,"is-hidden":false,"is-floating":false}]"#;
        assert_eq!(assemble(SPACES.as_bytes(), bad.as_bytes()), None);
        assert_eq!(assemble(b"not json", WINDOWS.as_bytes()), None);
    }

    #[test]
    fn space_tap_focuses_first_window_when_none_is_focused() {
        let spaces = r#"[{"index":3,"has-focus":true}]"#;
        let windows = r#"[{"id":13,"space":3,"title":"t","app":"A","has-focus":false,
            "is-hidden":false,"is-floating":false,"is-sticky":false}]"#;
        let fake = Fake::new(vec![Reply::Ok(""), Reply::Ok(spaces), Reply::Ok(windows), Reply::Ok("")]);
        let mut y = Yabai { run: Box::new(fake.clone()) };
        y.focus_space("3", true);
        assert_eq!(
            fake.calls(),
            vec!["-m space --focus 3", "-m query --spaces", "-m query --windows", "-m window --focus 13"]
        );
    }
}
