//! Volume, microphone and brightness widgets (Swift `Widgets/AudioVisual`).

use super::*;
use crate::config;
use crate::poll::Poller;
use std::time::Duration;

mod device;

// The Swift managers used fixed timers and ignored performance mode.
const VOLUME_INTERVAL: Duration = Duration::from_secs(10);
const MICROPHONE_INTERVAL: Duration = Duration::from_secs(10);
const BRIGHTNESS_INTERVAL: Duration = Duration::from_secs(5);

const POPUP_WIDTH: f64 = 280.0;
const SLIDER_WIDTH: f64 = 160.0;

// MARK: pure logic

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Volume {
    pub level: f32,
    pub muted: bool,
}

/// One read of the default output device: `None` when there is no device,
/// otherwise each property is `None` when its read failed.
pub type VolumeRead = Option<(Option<f32>, Option<bool>)>;

/// Applies a read like `AudioVisualManager.updateVolumeStatus`.
pub fn merge_volume(prev: Volume, read: VolumeRead) -> Volume {
    let Some((level, muted)) = read else {
        return Volume { level: 0.0, muted: false };
    };
    let level = match level {
        Some(v) => v.clamp(0.0, 1.0),
        None if prev.level == 0.0 => 0.5,
        None => prev.level,
    };
    Volume { level, muted: muted.unwrap_or(prev.muted) }
}

/// Swift `Int(level * 100)`: truncates in single precision.
pub fn percent(level: f32) -> i64 {
    (level * 100.0) as i64
}

pub fn volume_icon(v: Volume) -> &'static str {
    if v.muted {
        "speaker.slash.fill"
    } else if v.level < 0.33 {
        "speaker.wave.1.fill"
    } else if v.level < 0.66 {
        "speaker.wave.2.fill"
    } else {
        "speaker.wave.3.fill"
    }
}

pub fn volume_status(v: Volume) -> String {
    if v.muted {
        "Muted".into()
    } else {
        format!("{}%", percent(v.level))
    }
}

pub fn brightness_icon(level: f32) -> &'static str {
    if level < 0.33 {
        "sun.min.fill"
    } else {
        "sun.max.fill"
    }
}

pub fn mic_icon(muted: bool) -> &'static str {
    if muted {
        "mic.slash.fill"
    } else {
        "mic.fill"
    }
}

fn muted_red() -> Color {
    Color::RED.opacity(0.8)
}

// MARK: shared views

fn bar_icon(icon: &str, size: f64, color: Color, label: Option<String>) -> Node {
    hstack(
        4.0,
        vec![
            symbol(icon).size(size).weight(Weight::Medium).color(color),
            match label {
                Some(l) => text(l).size(10.0).weight(Weight::Medium).mono(),
                None => Node::Empty,
            },
        ],
    )
}

fn popup_title(icon: &str, icon_color: Color, title: &str, subtitle: String) -> Node {
    hstack(
        12.0,
        vec![
            symbol(icon).size(24.0).weight(Weight::Medium).color(icon_color).frame(30.0, 30.0),
            vstack(
                2.0,
                vec![
                    text(title).size(13.0).weight(Weight::Semibold),
                    text(subtitle).size(11.0).color(Color::WHITE.opacity(0.7)),
                ],
            )
            .align(Align::Start),
            spacer(),
        ],
    )
}

fn slider_row(low: &str, high: &str, value: f32, action: &'static str, color: Color) -> Node {
    let dim = Color::WHITE.opacity(0.6);
    hstack(
        12.0,
        vec![
            symbol(low).size(14.0).color(dim),
            slider(value as f64, SLIDER_WIDTH, action).color(color),
            symbol(high).size(14.0).color(dim),
        ],
    )
}

fn popup_frame(content: Vec<Node>) -> Node {
    vstack(20.0, content).pad(25.0).width(POPUP_WIDTH)
}

// MARK: volume

struct VolumeWidget {
    state: Shared<Volume>,
    show_percentage: bool,
    _poller: Poller,
}

pub fn create_volume(cfg: &Table, _root: &Config) -> Box<dyn Widget> {
    let state = Shared::new(Volume::default());
    let s = state.clone();
    let poller = Poller::spawn(
        "volume",
        || VOLUME_INTERVAL,
        move || {
            let prev = *s.lock();
            s.set(merge_volume(prev, device::read_volume()));
        },
    );
    Box::new(VolumeWidget {
        state,
        show_percentage: config::get_bool(cfg, "show-percentage").unwrap_or(false),
        _poller: poller,
    })
}

impl Widget for VolumeWidget {
    fn view(&self, cx: &Ctx) -> Node {
        let v = *self.state.lock();
        let color = if v.muted { muted_red() } else { cx.theme.icon };
        let label = self.show_percentage.then(|| format!("{}%", percent(v.level)));
        bar_item(bar_icon(volume_icon(v), 15.0, color, label), cx).popup_on_tap()
    }

    fn popup(&self, _cx: &Ctx) -> Option<Node> {
        let v = *self.state.lock();
        let icon_color = if v.muted { muted_red() } else { Color::WHITE };
        // A muted slider is disabled in Swift; dimmed here and its drags ignored.
        let slider_color = if v.muted { Color::WHITE.opacity(0.4) } else { Color::WHITE };
        let mute_button = hstack(
            8.0,
            vec![
                symbol(if v.muted { "speaker.slash.fill" } else { "speaker.wave.2.fill" })
                    .size(16.0)
                    .weight(Weight::Medium),
                text(if v.muted { "Unmute" } else { "Mute" }).size(14.0).weight(Weight::Medium),
            ],
        )
        .color(Color::WHITE)
        .pad_h(16.0)
        .pad_v(8.0)
        .bg(if v.muted { Color::RED.opacity(0.3) } else { Color::WHITE.opacity(0.2) }, Shape::Rounded(8.0))
        .msg("mute", Arg::None);
        Some(popup_frame(vec![
            popup_title(volume_icon(v), icon_color, "Volume", volume_status(v)),
            vstack(
                12.0,
                vec![slider_row("speaker.wave.1", "speaker.wave.3", v.level, "volume", slider_color), mute_button],
            ),
        ]))
    }

    fn on_action(&mut self, name: &str, arg: &Arg) {
        match name {
            "volume" => {
                if self.state.lock().muted {
                    return;
                }
                let level = (arg.num() as f32).clamp(0.0, 1.0);
                if device::set_volume(level) {
                    self.state.update(|v| v.level = level);
                }
            }
            "mute" => {
                let muted = !self.state.lock().muted;
                if device::set_output_mute(muted) {
                    self.state.update(|v| v.muted = muted);
                }
            }
            _ => {}
        }
    }
}

// MARK: microphone

struct MicrophoneWidget {
    muted: Shared<bool>,
    _poller: Poller,
}

pub fn create_microphone(_cfg: &Table, _root: &Config) -> Box<dyn Widget> {
    let muted = Shared::new(false);
    let m = muted.clone();
    let poller = Poller::spawn(
        "microphone",
        || MICROPHONE_INTERVAL,
        move || {
            // No input device leaves the last mute state, like the Swift manager.
            if let Some(read) = device::read_input_mute() {
                m.set(read.unwrap_or(false));
            }
        },
    );
    Box::new(MicrophoneWidget { muted, _poller: poller })
}

impl Widget for MicrophoneWidget {
    fn view(&self, cx: &Ctx) -> Node {
        let muted = *self.muted.lock();
        let color = if muted { muted_red() } else { cx.theme.icon };
        bar_item(bar_icon(mic_icon(muted), 14.0, color, None), cx).msg("toggle", Arg::None)
    }

    fn on_action(&mut self, name: &str, _arg: &Arg) {
        if name == "toggle" {
            let muted = !*self.muted.lock();
            if device::set_input_mute(muted) {
                self.muted.update(|m| *m = muted);
            }
        }
    }
}

// MARK: brightness

struct BrightnessWidget {
    level: Shared<f32>,
    show_percentage: bool,
    _poller: Poller,
}

pub fn create_brightness(cfg: &Table, _root: &Config) -> Box<dyn Widget> {
    let level = Shared::new(1.0f32);
    let l = level.clone();
    let poller = Poller::spawn(
        "brightness",
        || BRIGHTNESS_INTERVAL,
        move || {
            if let Some(b) = device::read_brightness() {
                l.set(b.clamp(0.0, 1.0));
            }
        },
    );
    Box::new(BrightnessWidget {
        level,
        show_percentage: config::get_bool(cfg, "show-percentage").unwrap_or(false),
        _poller: poller,
    })
}

impl Widget for BrightnessWidget {
    fn view(&self, cx: &Ctx) -> Node {
        let b = *self.level.lock();
        let label = self.show_percentage.then(|| format!("{}%", percent(b)));
        bar_item(bar_icon(brightness_icon(b), 15.0, cx.theme.icon, label), cx).popup_on_tap()
    }

    fn popup(&self, _cx: &Ctx) -> Option<Node> {
        let b = *self.level.lock();
        Some(popup_frame(vec![
            popup_title(brightness_icon(b), Color::WHITE, "Brightness", format!("{}%", percent(b))),
            slider_row("sun.min", "sun.max", b, "brightness", Color::WHITE),
        ]))
    }

    fn on_action(&mut self, name: &str, arg: &Arg) {
        if name == "brightness" {
            let level = (arg.num() as f32).clamp(0.0, 1.0);
            if device::set_brightness(level) {
                self.level.update(|b| *b = level);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_output_device_resets_to_zero_unmuted() {
        let prev = Volume { level: 0.7, muted: true };
        assert_eq!(merge_volume(prev, None), Volume { level: 0.0, muted: false });
    }

    #[test]
    fn failed_volume_read_falls_back_to_half_only_from_zero() {
        let zero = Volume { level: 0.0, muted: false };
        assert_eq!(merge_volume(zero, Some((None, Some(true)))), Volume { level: 0.5, muted: true });
        let set = Volume { level: 0.8, muted: true };
        assert_eq!(merge_volume(set, Some((None, None))), Volume { level: 0.8, muted: true });
    }

    #[test]
    fn volume_read_is_clamped() {
        let v = merge_volume(Volume::default(), Some((Some(1.4), Some(false))));
        assert_eq!(v, Volume { level: 1.0, muted: false });
        let v = merge_volume(Volume::default(), Some((Some(-0.2), None)));
        assert_eq!(v.level, 0.0);
    }

    #[test]
    fn volume_icon_thresholds() {
        let at = |level, muted| volume_icon(Volume { level, muted });
        assert_eq!(at(0.9, true), "speaker.slash.fill");
        assert_eq!(at(0.0, false), "speaker.wave.1.fill");
        assert_eq!(at(0.32, false), "speaker.wave.1.fill");
        assert_eq!(at(0.33, false), "speaker.wave.2.fill");
        assert_eq!(at(0.65, false), "speaker.wave.2.fill");
        assert_eq!(at(0.66, false), "speaker.wave.3.fill");
        assert_eq!(at(1.0, false), "speaker.wave.3.fill");
    }

    #[test]
    fn status_and_percent_truncate_like_swift() {
        assert_eq!(volume_status(Volume { level: 0.5, muted: true }), "Muted");
        assert_eq!(volume_status(Volume { level: 0.456, muted: false }), "45%");
        assert_eq!(percent(1.0), 100);
        assert_eq!(percent(0.999), 99);
        assert_eq!(percent(0.0), 0);
    }

    #[test]
    fn brightness_and_mic_icons() {
        assert_eq!(brightness_icon(0.2), "sun.min.fill");
        assert_eq!(brightness_icon(0.33), "sun.max.fill");
        assert_eq!(brightness_icon(1.0), "sun.max.fill");
        assert_eq!(mic_icon(true), "mic.slash.fill");
        assert_eq!(mic_icon(false), "mic.fill");
    }

    #[test]
    fn muted_volume_ignores_slider_drags() {
        let state = Shared::new(Volume { level: 0.3, muted: true });
        let mut w = VolumeWidget { state: state.clone(), show_percentage: false, _poller: idle_poller() };
        w.on_action("volume", &Arg::Num(0.9));
        assert_eq!(state.lock().level, 0.3);
    }

    fn idle_poller() -> Poller {
        Poller::spawn("test", || Duration::from_secs(3600), || {})
    }
}
