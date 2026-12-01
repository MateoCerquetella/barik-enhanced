//! Battery level and charging state from IOKit power sources.

use super::*;
use crate::perf::{self, Source};
use crate::poll::Poller;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BatteryInfo {
    pub level: i64,
    pub charging: bool,
    pub plugged_in: bool,
}

/// The four keys the Swift code read from one power-source description.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RawSource {
    pub current: Option<i64>,
    pub max: Option<i64>,
    pub charging: Option<bool>,
    pub state: Option<String>,
}

const AC_POWER: &str = "AC Power";

/// Like the Swift loop, the last source carrying all four keys wins.
pub fn pick(sources: impl IntoIterator<Item = RawSource>) -> Option<BatteryInfo> {
    sources
        .into_iter()
        .filter_map(|s| {
            let (current, max, charging, state) = (s.current?, s.max?, s.charging?, s.state?);
            // Swift divided unguarded; a zero max would have trapped.
            (max > 0).then(|| BatteryInfo { level: current * 100 / max, charging, plugged_in: state == AC_POWER })
        })
        .last()
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Settings {
    show_percentage: bool,
    warning_level: i64,
    critical_level: i64,
}

impl Settings {
    fn from_config(cfg: &Table) -> Settings {
        Settings {
            show_percentage: crate::config::get_bool(cfg, "show-percentage").unwrap_or(true),
            warning_level: crate::config::get_i64(cfg, "warning-level").unwrap_or(20),
            critical_level: crate::config::get_i64(cfg, "critical-level").unwrap_or(10),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Level {
    Charging,
    Critical,
    Warning,
    Normal,
}

fn level_kind(b: &BatteryInfo, warning: i64, critical: i64) -> Level {
    if b.charging {
        Level::Charging
    } else if b.level <= critical {
        Level::Critical
    } else if b.level <= warning {
        Level::Warning
    } else {
        Level::Normal
    }
}

fn level_color(l: Level, normal: Color) -> Color {
    match l {
        Level::Charging => Color::GREEN,
        Level::Critical => Color::RED,
        Level::Warning => Color::YELLOW,
        Level::Normal => normal,
    }
}

/// Width of the filled part of the 30pt battery (Swift integer math).
fn fill_width(level: i64, show_percentage: bool) -> f64 {
    (30 * level / if show_percentage { 110 } else { 130 }) as f64
}

pub fn create(cfg: &Table, _root: &Config) -> Box<dyn Widget> {
    let state = Shared::new(BatteryInfo::default());
    let s = state.clone();
    let poller = Poller::spawn(
        "battery",
        || perf::interval(Source::Battery),
        move || {
            // Swift kept the previous reading when no source qualified.
            if let Some(info) = pick(read_sources()) {
                s.set(info);
            }
        },
    );
    Box::new(BatteryWidget { state, settings: Settings::from_config(cfg), _poller: poller })
}

struct BatteryWidget {
    state: Shared<BatteryInfo>,
    settings: Settings,
    _poller: Poller,
}

impl Widget for BatteryWidget {
    fn view(&self, cx: &Ctx) -> Node {
        let b = *self.state.lock();
        bar_item(bar_content(&b, &self.settings, cx.theme), cx).popup_on_tap()
    }

    fn popup(&self, _cx: &Ctx) -> Option<Node> {
        Some(popup_content(&self.state.lock()))
    }
}

fn shape_at(shape: Shape, x: f64, y: f64, w: f64, h: f64, fill: Color) -> Node {
    Node::Shape { shape, fill, stroke: None, w: Some(w), h: Some(h) }.pad_edges(y, x, 0.0, 0.0)
}

/// Swift `BatteryBodyView` in a 30x14 box. The resizable `battery.0` SF Symbol
/// is drawn as an outline plus terminal because the host cannot scale a symbol
/// into an arbitrary frame. 14pt keeps the 12pt percentage inside the body.
fn battery_body(mask: bool, show_percentage: bool, color: Color) -> Node {
    let mut parts = Vec::new();
    if show_percentage || !mask {
        parts.push(Node::Shape {
            shape: Shape::Rounded(5.0),
            fill: Color::CLEAR,
            stroke: Some((color, 1.0)),
            w: Some(27.0),
            h: Some(14.0),
        });
        parts.push(shape_at(Shape::Rounded(0.75), 27.5, 5.0, 1.5, 4.0, color));
    }
    if show_percentage || mask {
        // `.padding(h 3, v 2).offset(x: -2)` or `.padding(h 4.4, v 3.5).offset(-1.77, 0.2)`,
        // except the percentage fill covers the whole capsule so it reads as a solid pill.
        let (x, y, w, h, radius) =
            if show_percentage { (0.0, 0.0, 27.0, 14.0, 5.0) } else { (2.63, 4.9, 21.2, 4.2, 2.0) };
        parts.push(shape_at(Shape::Rounded(radius), x, y, w, h, color));
    }
    zstack(parts).align(Align::Start).frame_spec(FrameSpec {
        w: Some(30.0),
        h: Some(14.0),
        align_h: Align::Start,
        align_v: Align::Start,
        ..Default::default()
    })
}

/// Shows only `x..x+w` of a `total_w` wide node, like Swift's `clipShape(Rectangle)`.
/// The negative trailing inset lets the child keep its full width inside the clip.
fn clip_x(node: Node, total_w: f64, x: f64, w: f64) -> Node {
    Node::Clip(Box::new(node.pad_edges(0.0, -x, 0.0, -(total_w - x - w)))).pad_edges(0.0, x, 0.0, 0.0)
}

fn battery_text(b: &BatteryInfo, show_percentage: bool, color: Color) -> Node {
    let mut items = Vec::new();
    if show_percentage {
        items.push(text(b.level.to_string()).size(12.0).weight(Weight::Semibold));
    }
    if b.charging && b.level != 100 {
        items.push(symbol("bolt.fill").size(if show_percentage { 8.0 } else { 10.0 }).weight(Weight::Semibold));
    }
    if !b.charging && b.plugged_in && b.level != 100 {
        items.push(symbol("powerplug.portrait.fill").size(8.0).weight(Weight::Semibold).pad_edges(0.0, 1.0, 0.0, 0.0));
    }
    hstack(-1.0, items).color(color).frame(26.0, 15.0)
}

fn bar_content(b: &BatteryInfo, s: &Settings, theme: &Theme) -> Node {
    let kind = level_kind(b, s.warning_level, s.critical_level);
    let fg = theme.foreground_outside;
    let track = battery_body(false, s.show_percentage, fg.opacity(if s.show_percentage { 0.3 } else { 0.4 }));
    let clip_start = if s.show_percentage { 0.0 } else { 2.0 };
    let fill = clip_x(
        battery_body(true, s.show_percentage, level_color(kind, theme.icon)),
        30.0,
        clip_start,
        fill_width(b.level, s.show_percentage).clamp(0.0, 30.0 - clip_start),
    );
    // The inner `foregroundStyle` of Swift's BatteryText overrides `batteryTextColor`.
    let text_color = if s.show_percentage { theme.foreground_outside_invert } else { fg };
    // Body is 14pt tall, centered against the 15pt text frame.
    zstack(vec![
        track.pad_edges(0.5, 0.0, 0.0, 0.0),
        fill.pad_edges(0.5, 0.0, 0.0, 0.0),
        battery_text(b, s.show_percentage, text_color),
    ])
    .align(Align::Start)
    .frame(30.0, 15.0)
}

/// Swift `BatteryPopup` ring colors use fixed 10/20 thresholds.
fn popup_color(b: &BatteryInfo) -> Color {
    level_color(level_kind(b, 20, 10), Color::WHITE)
}

fn popup_content(b: &BatteryInfo) -> Node {
    let color = popup_color(b);
    let mut layers = vec![Node::Shape {
        shape: Shape::Circle,
        fill: Color::CLEAR,
        stroke: Some((Color::GRAY.opacity(0.3), 6.0)),
        w: Some(60.0),
        h: Some(60.0),
    }
    .pad_edges(3.0, 3.0, 0.0, 0.0)];
    layers.push(arc(60.0, 6.0, 0.0, b.level.clamp(0, 100) as f64 / 100.0, color).pad_edges(3.0, 3.0, 0.0, 0.0));
    // `laptopcomputer` scaled to fit the 32pt inner area.
    layers.push(symbol("laptopcomputer").size(20.0).color(Color::WHITE).frame(66.0, 66.0));
    if b.plugged_in {
        let icon = if b.charging { "bolt.fill" } else { "powerplug.portrait.fill" };
        // Centered on the top of the ring (`offset(y: -30)`).
        layers.push(symbol(icon).color(Color::WHITE).frame(66.0, 20.0).pad_edges(-7.0, 0.0, 0.0, 0.0));
    }
    zstack(layers).align(Align::Start).frame(66.0, 66.0).pad(27.0)
}

#[cfg(target_os = "macos")]
fn read_sources() -> Vec<RawSource> {
    use objc2_core_foundation::{CFBoolean, CFDictionary, CFNumber, CFString, CFType};
    use objc2_io_kit::{
        kIOPSCurrentCapacityKey, kIOPSIsChargingKey, kIOPSMaxCapacityKey, kIOPSPowerSourceStateKey,
        IOPSCopyPowerSourcesInfo, IOPSCopyPowerSourcesList, IOPSGetPowerSourceDescription,
    };
    use std::ffi::CStr;

    fn value<'a>(d: &'a CFDictionary, key: &CStr) -> Option<&'a CFType> {
        let k = CFString::from_str(key.to_str().ok()?);
        let kp: *const CFString = &*k;
        // SAFETY: the dictionary holds CF objects; the value lives as long as `d`.
        unsafe { (d.value(kp.cast()) as *const CFType).as_ref() }
    }
    fn int(d: &CFDictionary, key: &CStr) -> Option<i64> {
        value(d, key)?.downcast_ref::<CFNumber>()?.as_i64()
    }
    fn boolean(d: &CFDictionary, key: &CStr) -> Option<bool> {
        let v = value(d, key)?;
        v.downcast_ref::<CFBoolean>()
            .map(CFBoolean::as_bool)
            .or_else(|| v.downcast_ref::<CFNumber>()?.as_i64().map(|n| n != 0))
    }
    fn string(d: &CFDictionary, key: &CStr) -> Option<String> {
        Some(value(d, key)?.downcast_ref::<CFString>()?.to_string())
    }

    let Some(blob) = IOPSCopyPowerSourcesInfo() else { return Vec::new() };
    // SAFETY: `blob` is the IOPSCopyPowerSourcesInfo snapshot these functions expect.
    let Some(list) = (unsafe { IOPSCopyPowerSourcesList(Some(&blob)) }) else { return Vec::new() };
    (0..list.count())
        .filter_map(|i| {
            // SAFETY: `i` is in bounds; elements are CF power-source handles.
            let ps = unsafe { (list.value_at_index(i) as *const CFType).as_ref() }?;
            let desc = unsafe { IOPSGetPowerSourceDescription(Some(&blob), Some(ps)) }?;
            Some(RawSource {
                current: int(&desc, kIOPSCurrentCapacityKey),
                max: int(&desc, kIOPSMaxCapacityKey),
                charging: boolean(&desc, kIOPSIsChargingKey),
                state: string(&desc, kIOPSPowerSourceStateKey),
            })
        })
        .collect()
}

#[cfg(not(target_os = "macos"))]
fn read_sources() -> Vec<RawSource> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::tests::FakeMeasure;

    fn raw(current: i64, max: i64, charging: bool, state: &str) -> RawSource {
        RawSource { current: Some(current), max: Some(max), charging: Some(charging), state: Some(state.into()) }
    }

    #[test]
    fn pick_uses_last_complete_source() {
        let info = pick([raw(50, 100, false, "Battery Power"), RawSource { current: Some(1), ..Default::default() }]);
        assert_eq!(info, Some(BatteryInfo { level: 50, charging: false, plugged_in: false }));
        let info = pick([raw(50, 100, false, "Battery Power"), raw(4_000, 5_000, true, "AC Power")]);
        assert_eq!(info, Some(BatteryInfo { level: 80, charging: true, plugged_in: true }));
        assert_eq!(pick([raw(2, 3, false, "AC Power")]).unwrap().level, 66);
        assert_eq!(pick([raw(5, 0, false, "AC Power")]), None);
        assert_eq!(pick(Vec::new()), None);
    }

    #[test]
    fn colors_follow_thresholds() {
        let b = |level, charging| BatteryInfo { level, charging, plugged_in: charging };
        assert_eq!(level_kind(&b(10, false), 20, 10), Level::Critical);
        assert_eq!(level_kind(&b(20, false), 20, 10), Level::Warning);
        assert_eq!(level_kind(&b(21, false), 20, 10), Level::Normal);
        assert_eq!(level_kind(&b(5, true), 20, 10), Level::Charging);
        assert_eq!(level_kind(&b(25, false), 30, 10), Level::Warning);
        assert_eq!(popup_color(&b(15, false)), Color::YELLOW);
        assert_eq!(popup_color(&b(80, false)), Color::WHITE);
    }

    #[test]
    fn settings_defaults() {
        let s = Settings::from_config(&Table::new());
        assert_eq!(s, Settings { show_percentage: true, warning_level: 20, critical_level: 10 });
        let s = Settings::from_config(&"show-percentage = false\nwarning-level = 30".parse().unwrap());
        assert_eq!(s, Settings { show_percentage: false, warning_level: 30, critical_level: 10 });
    }

    #[test]
    fn fill_width_uses_integer_math() {
        assert_eq!(fill_width(100, true), 27.0);
        assert_eq!(fill_width(50, true), 13.0);
        assert_eq!(fill_width(100, false), 23.0);
        assert_eq!(fill_width(0, true), 0.0);
    }

    fn scene(node: &Node) -> Scene {
        render(node, &FakeMeasure, Size::new(INF, INF), &ScrollOffsets::new(), Color::WHITE)
    }

    #[test]
    fn bar_fill_is_clipped_to_level() {
        let theme = Theme::new(true);
        let s = Settings { show_percentage: true, warning_level: 20, critical_level: 10 };
        let b = BatteryInfo { level: 50, charging: true, plugged_in: true };
        let sc = scene(&bar_content(&b, &s, &theme));
        assert_eq!(sc.size, Size::new(30.0, 15.0));
        let clip = sc.draws.iter().find_map(|d| if let Draw::Clip(r) = d { Some(*r) } else { None }).unwrap();
        assert_eq!(clip, Rect::new(0.0, 0.5, 13.0, 14.0));
        // The clipped inner fill keeps its full 27pt width and green color.
        assert!(sc.draws.iter().any(|d| matches!(d, Draw::Shape { rect, fill, .. }
            if *fill == Color::GREEN && rect.w == 27.0 && rect.x == 0.0)));
        let texts: Vec<_> = sc
            .draws
            .iter()
            .filter_map(|d| if let Draw::Text { text, color, .. } = d { Some((text.clone(), *color)) } else { None })
            .collect();
        assert_eq!(texts, [("50".to_string(), theme.foreground_outside_invert)]);
        assert!(sc.draws.iter().any(|d| matches!(d, Draw::Symbol { name, .. } if name == "bolt.fill")));
    }

    #[test]
    fn plugged_not_charging_shows_plug_and_hides_at_full() {
        let theme = Theme::new(true);
        let s = Settings { show_percentage: false, warning_level: 20, critical_level: 10 };
        let symbols = |b: BatteryInfo| -> Vec<String> {
            scene(&bar_content(&b, &s, &theme))
                .draws
                .iter()
                .filter_map(|d| if let Draw::Symbol { name, .. } = d { Some(name.clone()) } else { None })
                .collect()
        };
        assert_eq!(symbols(BatteryInfo { level: 60, charging: false, plugged_in: true }), ["powerplug.portrait.fill"]);
        assert!(symbols(BatteryInfo { level: 100, charging: false, plugged_in: true }).is_empty());
    }

    #[test]
    fn popup_size_and_plug_icon() {
        let sc = scene(&popup_content(&BatteryInfo { level: 50, charging: true, plugged_in: true }));
        assert_eq!(sc.size, Size::new(120.0, 120.0));
        let bolt = sc.draws.iter().find_map(|d| match d {
            Draw::Symbol { name, rect, .. } if name == "bolt.fill" => Some(*rect),
            _ => None,
        });
        // FakeMeasure symbols are 13pt; centered on y = 27 + 3.
        assert_eq!(bolt.map(|r| r.y + r.h / 2.0), Some(30.0));
        let ring = sc.draws.iter().find(|d| matches!(d, Draw::Arc { .. }));
        assert_eq!(
            ring,
            Some(&Draw::Arc {
                rect: Rect::new(30.0, 30.0, 60.0, 60.0),
                line_width: 6.0,
                start: 0.0,
                sweep: 0.5,
                color: Color::GREEN
            })
        );
    }
}
