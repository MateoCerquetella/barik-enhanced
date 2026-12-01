//! Focus / Do Not Disturb indicator (Swift `Focus/`).
//!
//! Same source as the Swift manager: the Focus assertions database. Reading
//! it needs Full Disk Access on recent macOS; without it the file is
//! unreadable and the widget shows Focus as off, exactly like the Swift app.

use super::*;
use crate::poll::Poller;
use std::time::Duration;

const REFRESH: Duration = Duration::from_secs(30);
const FOCUS_SETTINGS_URL: &str = "x-apple.systempreferences:com.apple.Focus";

/// Active assertion records mean a Focus mode is on.
fn focus_active(content: &str) -> bool {
    content.contains("storeAssertionRecords") && content.chars().count() > 100
}

fn read_focus_state() -> bool {
    let path = crate::config::home().join("Library/DoNotDisturb/DB/Assertions.json");
    std::fs::read(path).ok().and_then(|b| String::from_utf8(b).ok()).is_some_and(|s| focus_active(&s))
}

pub fn create(_cfg: &Table, _root: &Config) -> Box<dyn Widget> {
    let state = Shared::new(false);
    let s = state.clone();
    let poller = Poller::spawn("dnd", || REFRESH, move || s.set(read_focus_state()));
    Box::new(DndWidget { state, _poller: poller })
}

struct DndWidget {
    state: Shared<bool>,
    _poller: Poller,
}

fn bar_view(active: bool, theme: &Theme) -> Node {
    symbol(if active { "moon.fill" } else { "moon" }).size(14.0).weight(Weight::Medium).color(if active {
        Color::PURPLE
    } else {
        theme.icon
    })
}

impl Widget for DndWidget {
    fn view(&self, cx: &Ctx) -> Node {
        bar_item(bar_view(*self.state.lock(), cx.theme), cx).on_tap(Action::OpenUrl(FOCUS_SETTINGS_URL.into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn focus_detection_matches_swift() {
        let on = format!("{{\"data\":[{{\"storeAssertionRecords\":[{}]}}]}}", "{\"a\":1},".repeat(12));
        assert!(focus_active(&on));
        assert!(!focus_active("{\"data\":[{\"storeAssertionRecords\":[]}]}"));
        assert!(!focus_active(&"x".repeat(200)));
    }

    #[test]
    fn icon_reflects_state() {
        let theme = Theme::new(true);
        assert!(
            matches!(bar_view(true, &theme), Node::Symbol(s) if s.name == "moon.fill" && s.color == Some(Color::PURPLE))
        );
        assert!(matches!(bar_view(false, &theme), Node::Symbol(s) if s.name == "moon" && s.color == Some(theme.icon)));
    }
}
