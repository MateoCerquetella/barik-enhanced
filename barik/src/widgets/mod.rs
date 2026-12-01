//! Widget contract and registry.
//!
//! A widget instance exists only while it is listed in `widgets.displayed`.
//! It owns its pollers, so removing it from the config stops all of its
//! background work (dropping a [`crate::poll::Poller`] stops its thread).
//!
//! Threading: `view`, `popup` and `on_action` run on the main thread. Data
//! sources run on poller threads and publish into a [`Shared`] value, which
//! requests a redraw only when the value actually changed.

use crate::config::Config;
use crate::theme::{Color, Theme};
use crate::ui::*;
use std::sync::{Arc, Mutex, MutexGuard};
use toml::Table;

mod audio;
mod battery;
mod calendar;
mod claude_usage;
mod clipboard;
mod codex_usage;
mod countdown;
mod disk;
mod dnd;
mod keyboard;
mod meetings;
mod network;
mod nowplaying;
mod opencode_usage;
mod performance;
mod pomodoro;
mod spaces;
mod syncthing;
mod system_monitor;
mod uptime;
pub mod usage_common;
mod variant;
mod weather;
mod wireguard;

/// Read-only context for building views.
pub struct Ctx<'a> {
    pub theme: &'a Theme,
    pub config: &'a Config,
}

impl Ctx<'_> {
    pub fn bar_height(&self) -> f64 {
        self.config.foreground.resolved_height()
    }
}

pub trait Widget {
    /// Content shown in the bar.
    fn view(&self, cx: &Ctx) -> Node;

    /// Popup content, opened by an [`Action::TogglePopup`] tap in `view`.
    /// The framework adds the black rounded popup chrome around it.
    fn popup(&self, _cx: &Ctx) -> Option<Node> {
        None
    }

    /// Handles an [`Action::Msg`] (or slider value) emitted by this widget's views.
    fn on_action(&mut self, _name: &str, _arg: &Arg) {}

    /// Popup opened or closed, e.g. to sample faster while it is visible.
    fn popup_visibility(&mut self, _open: bool) {}

    /// Applies a changed widget config in place. Return `false` (the
    /// default) to have the host rebuild the widget instead. Widgets that save
    /// their own settings from a popup implement this, so a click does not
    /// throw away their state, credentials or open popup.
    fn reconfigure(&mut self, _cfg: &Table) -> bool {
        false
    }
}

/// Builds the widget for a `widgets.displayed` id, with its resolved config.
/// `None` for ids the bar lays out itself (spacer, divider, system-banner).
pub fn create(id: &str, cfg: &Table, root: &Config) -> Option<Box<dyn Widget>> {
    Some(match id {
        "default.spaces" => spaces::create(cfg, root),
        "default.network" => network::create(cfg, root),
        "default.wireguard" => wireguard::create(cfg, root),
        "default.syncthing" => syncthing::create(cfg, root),
        "default.battery" => battery::create(cfg, root),
        "default.time" => calendar::create(cfg, root),
        "default.meetings" => meetings::create(cfg, root),
        "default.clipboard" => clipboard::create(cfg, root),
        "default.nowplaying" => nowplaying::create(cfg, root),
        "default.cpuram" => system_monitor::create_cpuram(cfg, root),
        "default.networkactivity" => system_monitor::create_network_activity(cfg, root),
        "default.volume" => audio::create_volume(cfg, root),
        "default.microphone" => audio::create_microphone(cfg, root),
        "default.brightness" => audio::create_brightness(cfg, root),
        "default.weather" => weather::create(cfg, root),
        "default.dnd" => dnd::create(cfg, root),
        "default.disk" => disk::create(cfg, root),
        "default.uptime" => uptime::create(cfg, root),
        "default.pomodoro" => pomodoro::create(cfg, root),
        "default.performance" => performance::create(cfg, root),
        "default.reload" => performance::create_reload(cfg, root),
        "default.keyboardlayout" => keyboard::create(cfg, root),
        "default.claude-usage" => claude_usage::create(cfg, root),
        "default.codex-usage" => codex_usage::create(cfg, root),
        "default.opencode-usage" => opencode_usage::create(cfg, root),
        "default.countdown" => countdown::create(cfg, root),
        "spacer" | "divider" | "system-banner" => return None,
        other => Box::new(Unknown(other.to_owned())),
    })
}

/// Every id the configurator can offer, with a display name and SF Symbol.
pub const CATALOG: &[(&str, &str, &str)] = &[
    ("default.spaces", "Spaces", "square.stack.3d.up"),
    ("default.nowplaying", "Now Playing", "music.note"),
    ("default.weather", "Weather", "cloud.sun"),
    ("default.cpuram", "CPU & RAM", "cpu"),
    ("default.networkactivity", "Network Activity", "arrow.up.arrow.down"),
    ("default.volume", "Volume", "speaker.wave.2"),
    ("default.microphone", "Microphone", "mic"),
    ("default.brightness", "Brightness", "sun.max"),
    ("default.battery", "Battery", "battery.75"),
    ("default.network", "Network", "wifi"),
    ("default.wireguard", "WireGuard", "lock.shield"),
    ("default.syncthing", "Syncthing", "arrow.triangle.2.circlepath"),
    ("default.time", "Time", "clock"),
    ("default.meetings", "Meetings", "video"),
    ("default.clipboard", "Clipboard", "doc.on.clipboard"),
    ("default.claude-usage", "Claude Usage", "sparkles"),
    ("default.codex-usage", "Codex Usage", "terminal"),
    ("default.opencode-usage", "OpenCode Usage", "chevron.left.forwardslash.chevron.right"),
    ("default.pomodoro", "Pomodoro", "timer"),
    ("default.disk", "Disk Usage", "internaldrive"),
    ("default.uptime", "Uptime", "clock.arrow.circlepath"),
    ("default.dnd", "Do Not Disturb", "moon"),
    ("default.countdown", "Countdown", "calendar.badge.clock"),
    ("default.keyboardlayout", "Keyboard Layout", "keyboard"),
    ("default.performance", "Performance Mode", "speedometer"),
    ("default.reload", "Reload", "arrow.clockwise"),
    ("spacer", "Spacer", "arrow.left.and.right"),
    ("divider", "Divider", "line.3.horizontal"),
];

struct Unknown(String);

impl Widget for Unknown {
    fn view(&self, _: &Ctx) -> Node {
        text(format!("?{}?", self.0)).color(Color::RED)
    }
}

/// Mutex-guarded state shared between a widget and its poller thread.
pub struct Shared<T>(Arc<Mutex<T>>);

impl<T> Clone for Shared<T> {
    fn clone(&self) -> Self {
        Shared(self.0.clone())
    }
}

impl<T> Shared<T> {
    pub fn new(v: T) -> Self {
        Shared(Arc::new(Mutex::new(v)))
    }

    pub fn lock(&self) -> MutexGuard<'_, T> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Mutates the value and requests a redraw.
    pub fn update(&self, f: impl FnOnce(&mut T)) {
        f(&mut self.lock());
        crate::sys::invalidate();
    }
}

impl<T: PartialEq> Shared<T> {
    /// Stores `v`, requesting a redraw only if it differs from the current value.
    pub fn set(&self, v: T) {
        let mut g = self.lock();
        if *g != v {
            *g = v;
            drop(g);
            crate::sys::invalidate();
        }
    }
}

/// Swift `.experimentalConfiguration(cornerRadius:)` plus the usual
/// `.frame(maxHeight: .infinity)`: the standard wrapper for a bar item.
pub fn bar_item(content: Node, cx: &Ctx) -> Node {
    bar_item_padded(content, cx, 15.0)
}

pub fn bar_item_padded(content: Node, cx: &Ctx, horizontal_padding: f64) -> Node {
    let fg = &cx.config.foreground;
    if !fg.widgets_background {
        return content.fill_h();
    }
    let h = fg.resolved_height();
    let pad = if (h < 45.0 && horizontal_padding != 15.0) || h < 30.0 { 0.0 } else { horizontal_padding };
    let shape = if h < 30.0 { Shape::Rect } else { Shape::Capsule };
    // shortcut: a translucent fill stands in for the SwiftUI Material blur.
    let fill = if cx.theme.dark { Color::BLACK.opacity(0.35) } else { Color::WHITE.opacity(0.18) };
    let mut item = content.pad_h(pad).height(if h < 45.0 { 30.0 } else { 38.0 }).bg(fill, shape);
    if h >= 30.0 {
        item = item.border(cx.theme.no_active, 1.0, Shape::Capsule);
    }
    item.fill_h()
}
