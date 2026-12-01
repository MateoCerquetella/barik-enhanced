//! A small declarative view tree, laid out into a flat display list.
//!
//! Widgets return a [`Node`] tree. [`render`] measures and places it into a
//! [`Scene`]: draw commands plus hit regions. The platform layer only draws
//! the scene and routes clicks; it never sees widget state. Layout follows
//! SwiftUI's rules closely enough that ported views keep their proportions.

use crate::theme::Color;
use std::collections::HashMap;
use std::sync::Arc;

pub const INF: f64 = f64::INFINITY;
/// Diameter of a slider's knob; its centre travels `w - SLIDER_KNOB`.
pub const SLIDER_KNOB: f64 = 14.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Size {
    pub w: f64,
    pub h: f64,
}

impl Size {
    pub const fn new(w: f64, h: f64) -> Size {
        Size { w, h }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub const fn new(x: f64, y: f64, w: f64, h: f64) -> Rect {
        Rect { x, y, w, h }
    }
    pub fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.x && x <= self.x + self.w && y >= self.y && y <= self.y + self.h
    }
    pub fn intersect(&self, o: &Rect) -> Rect {
        let x = self.x.max(o.x);
        let y = self.y.max(o.y);
        let r = (self.x + self.w).min(o.x + o.w);
        let b = (self.y + self.h).min(o.y + o.h);
        Rect::new(x, y, (r - x).max(0.0), (b - y).max(0.0))
    }
    pub fn mid_x(&self) -> f64 {
        self.x + self.w / 2.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Weight {
    Light,
    Regular,
    Medium,
    Semibold,
    Bold,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Design {
    Default,
    /// Fully monospaced (`design: .monospaced`).
    Mono,
    /// Proportional letters, fixed-width digits (`.monospacedDigit()`).
    MonoDigits,
    Rounded,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Font {
    pub size: f64,
    pub weight: Weight,
    pub design: Design,
}

impl Font {
    pub const fn system(size: f64) -> Font {
        Font { size, weight: Weight::Regular, design: Design::Default }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ImageSrc {
    /// Encoded image bytes (PNG/JPEG/TIFF), e.g. album art.
    Bytes(Arc<Vec<u8>>),
    /// Icon of a running app, looked up by its localized name.
    AppIcon(String),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shape {
    Rect,
    Rounded(f64),
    Capsule,
    Circle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Start,
    Center,
    End,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    H,
    V,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Arg {
    None,
    Num(f64),
    Str(String),
}

impl Arg {
    pub fn num(&self) -> f64 {
        match self {
            Arg::Num(n) => *n,
            _ => 0.0,
        }
    }
    pub fn str(&self) -> &str {
        match self {
            Arg::Str(s) => s,
            _ => "",
        }
    }
}

/// App-level commands any view can trigger.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppAction {
    ShowSettings,
    Configure,
    EditConfig,
    Reload,
    Quit,
    About,
    ToggleLaunchAtLogin,
    ToggleBackgroundBlur,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Open or close the owning widget's popup, anchored at the tapped area.
    TogglePopup,
    /// Delivered to the owning widget's `on_action`.
    Msg(&'static str, Arg),
    /// Slider drag; delivered as `Msg(name, Num(0...1))`.
    Slide(&'static str),
    OpenUrl(String),
    App(AppAction),
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Insets {
    pub top: f64,
    pub left: f64,
    pub bottom: f64,
    pub right: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FrameSpec {
    pub w: Option<f64>,
    pub h: Option<f64>,
    pub min_w: f64,
    pub min_h: f64,
    /// `Some(INF)` expands to the proposed size, like `maxWidth: .infinity`.
    pub max_w: Option<f64>,
    pub max_h: Option<f64>,
    pub align_h: Align,
    pub align_v: Align,
}

impl Default for FrameSpec {
    fn default() -> Self {
        FrameSpec {
            w: None,
            h: None,
            min_w: 0.0,
            min_h: 0.0,
            max_w: None,
            max_h: None,
            align_h: Align::Center,
            align_v: Align::Center,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct TextNode {
    pub text: String,
    pub font: Font,
    /// `None` inherits the nearest [`Node::Fg`] color.
    pub color: Option<Color>,
    /// 1 truncates on one line; 0 wraps without limit; n wraps to n lines.
    pub lines: u16,
    pub max_w: Option<f64>,
    pub align: Align,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SymbolNode {
    pub name: String,
    pub size: f64,
    pub weight: Weight,
    pub color: Option<Color>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Empty,
    Text(Box<TextNode>),
    /// SF Symbol by name.
    Symbol(Box<SymbolNode>),
    Image {
        src: ImageSrc,
        w: f64,
        h: f64,
        radius: f64,
    },
    /// A sized or flexible shape. `None` dimensions fill the proposal.
    Shape {
        shape: Shape,
        fill: Color,
        stroke: Option<(Color, f64)>,
        w: Option<f64>,
        h: Option<f64>,
    },
    Stack {
        axis: Axis,
        spacing: f64,
        align: Align,
        children: Vec<Node>,
    },
    ZStack {
        align_h: Align,
        align_v: Align,
        children: Vec<Node>,
    },
    Spacer(f64),
    Pad {
        insets: Insets,
        child: Box<Node>,
    },
    Frame {
        spec: FrameSpec,
        child: Box<Node>,
    },
    Background {
        shape: Shape,
        fill: Color,
        stroke: Option<(Color, f64)>,
        child: Box<Node>,
    },
    Tap {
        action: Action,
        child: Box<Node>,
    },
    Slider {
        value: f64,
        w: f64,
        color: Color,
        action: &'static str,
    },
    /// Line chart of `values` scaled to `max`; `fill` shades the area below.
    Chart {
        values: Vec<f64>,
        max: f64,
        w: f64,
        h: f64,
        color: Color,
        fill: bool,
    },
    /// Round-capped stroke along a circle of `diameter`, from `start` for
    /// `sweep`, both in turns clockwise from 12 o'clock.
    Arc {
        diameter: f64,
        line_width: f64,
        start: f64,
        sweep: f64,
        color: Color,
    },
    Scroll {
        id: &'static str,
        max_h: f64,
        child: Box<Node>,
    },
    Clip(Box<Node>),
    Fg {
        color: Color,
        child: Box<Node>,
    },
    /// Tags hits inside with the widget instance that owns them.
    Scope {
        idx: usize,
        child: Box<Node>,
    },
    Tooltip {
        text: String,
        child: Box<Node>,
    },
    /// Takes `value` (0...1) of the proposed width; used by [`progress`].
    Fraction {
        value: f64,
        child: Box<Node>,
    },
}

// MARK: builders

pub fn text(s: impl Into<String>) -> Node {
    Node::Text(Box::new(TextNode {
        text: s.into(),
        font: Font::system(13.0),
        color: None,
        lines: 1,
        max_w: None,
        align: Align::Start,
    }))
}

pub fn symbol(name: impl Into<String>) -> Node {
    Node::Symbol(Box::new(SymbolNode { name: name.into(), size: 13.0, weight: Weight::Regular, color: None }))
}

pub fn hstack(spacing: f64, children: Vec<Node>) -> Node {
    Node::Stack { axis: Axis::H, spacing, align: Align::Center, children }
}

pub fn vstack(spacing: f64, children: Vec<Node>) -> Node {
    Node::Stack { axis: Axis::V, spacing, align: Align::Center, children }
}

pub fn zstack(children: Vec<Node>) -> Node {
    Node::ZStack { align_h: Align::Center, align_v: Align::Center, children }
}

pub fn spacer() -> Node {
    Node::Spacer(0.0)
}

pub fn shape(shape: Shape, fill: Color) -> Node {
    Node::Shape { shape, fill, stroke: None, w: None, h: None }
}

pub fn rect(w: f64, h: f64, fill: Color) -> Node {
    Node::Shape { shape: Shape::Rect, fill, stroke: None, w: Some(w), h: Some(h) }
}

pub fn circle(d: f64, fill: Color) -> Node {
    Node::Shape { shape: Shape::Circle, fill, stroke: None, w: Some(d), h: Some(d) }
}

pub fn capsule(w: f64, h: f64, fill: Color) -> Node {
    Node::Shape { shape: Shape::Capsule, fill, stroke: None, w: Some(w), h: Some(h) }
}

/// A 1pt line across the proposed width.
pub fn divider(color: Color) -> Node {
    Node::Shape { shape: Shape::Rect, fill: color, stroke: None, w: None, h: Some(1.0) }
}

pub fn image(src: ImageSrc, w: f64, h: f64) -> Node {
    Node::Image { src, w, h, radius: 0.0 }
}

pub fn slider(value: f64, w: f64, action: &'static str) -> Node {
    Node::Slider { value: value.clamp(0.0, 1.0), w, color: Color::WHITE, action }
}

pub fn chart(values: Vec<f64>, max: f64, w: f64, h: f64, color: Color) -> Node {
    Node::Chart { values, max, w, h, color, fill: true }
}

pub fn arc(diameter: f64, line_width: f64, start: f64, sweep: f64, color: Color) -> Node {
    Node::Arc { diameter, line_width, start, sweep: if sweep.is_finite() { sweep.clamp(0.0, 1.0) } else { 0.0 }, color }
}

/// Horizontal progress bar, `value` in 0...1.
pub fn progress(value: f64, w: Option<f64>, h: f64, fill: Color, track: Color) -> Node {
    let v = if value.is_finite() { value.clamp(0.0, 1.0) } else { 0.0 };
    let bar = Node::Shape { shape: Shape::Capsule, fill: track, stroke: None, w, h: Some(h) };
    let filled = Node::Shape { shape: Shape::Capsule, fill, stroke: None, w: None, h: Some(h) };
    Node::Stack {
        axis: Axis::H,
        spacing: 0.0,
        align: Align::Center,
        children: vec![Node::Frame {
            spec: FrameSpec { w, h: Some(h), max_w: Some(INF), ..Default::default() },
            child: Box::new(Node::ZStack {
                align_h: Align::Start,
                align_v: Align::Center,
                children: vec![bar, Node::Fraction { value: v, child: Box::new(filled) }],
            }),
        }],
    }
}

impl Node {
    // MARK: text / symbol modifiers

    pub fn size(mut self, pt: f64) -> Node {
        match &mut self {
            Node::Text(t) => t.font.size = pt,
            Node::Symbol(s) => s.size = pt,
            _ => debug_assert!(false, "size() on non-text node"),
        }
        self
    }

    pub fn weight(mut self, w: Weight) -> Node {
        match &mut self {
            Node::Text(t) => t.font.weight = w,
            Node::Symbol(s) => s.weight = w,
            _ => debug_assert!(false, "weight() on non-text node"),
        }
        self
    }

    pub fn design(mut self, d: Design) -> Node {
        match &mut self {
            Node::Text(t) => t.font.design = d,
            _ => debug_assert!(false, "design() on non-text node"),
        }
        self
    }

    pub fn mono(self) -> Node {
        self.design(Design::Mono)
    }

    pub fn mono_digits(self) -> Node {
        self.design(Design::MonoDigits)
    }

    /// Text/symbol color, or the stroke-less fill of a shape.
    pub fn color(mut self, c: Color) -> Node {
        match &mut self {
            Node::Text(t) => t.color = Some(c),
            Node::Symbol(s) => s.color = Some(c),
            Node::Shape { fill, .. } => *fill = c,
            Node::Slider { color, .. } | Node::Chart { color, .. } => *color = c,
            _ => return Node::Fg { color: c, child: Box::new(self) },
        }
        self
    }

    pub fn lines(mut self, n: u16) -> Node {
        if let Node::Text(t) = &mut self {
            t.lines = n;
        }
        self
    }

    pub fn text_align(mut self, a: Align) -> Node {
        if let Node::Text(t) = &mut self {
            t.align = a;
        }
        self
    }

    /// Stack / zstack alignment (both axes for a zstack).
    pub fn align(mut self, a: Align) -> Node {
        match &mut self {
            Node::Stack { align, .. } => *align = a,
            Node::ZStack { align_h, align_v, .. } => {
                *align_h = a;
                *align_v = a;
            }
            Node::Frame { spec, .. } => {
                spec.align_h = a;
                spec.align_v = a;
            }
            _ => debug_assert!(false, "align() on non-container"),
        }
        self
    }

    pub fn stroke(mut self, c: Color, width: f64) -> Node {
        match &mut self {
            Node::Shape { stroke, .. } | Node::Background { stroke, .. } => *stroke = Some((c, width)),
            _ => debug_assert!(false, "stroke() on non-shape"),
        }
        self
    }

    pub fn radius(mut self, r: f64) -> Node {
        if let Node::Image { radius, .. } = &mut self {
            *radius = r;
        }
        self
    }

    // MARK: layout modifiers

    pub fn pad(self, all: f64) -> Node {
        self.pad_edges(all, all, all, all)
    }

    pub fn pad_h(self, h: f64) -> Node {
        self.pad_edges(0.0, h, 0.0, h)
    }

    pub fn pad_v(self, v: f64) -> Node {
        self.pad_edges(v, 0.0, v, 0.0)
    }

    pub fn pad_edges(self, top: f64, left: f64, bottom: f64, right: f64) -> Node {
        Node::Pad { insets: Insets { top, left, bottom, right }, child: Box::new(self) }
    }

    pub fn frame_spec(self, spec: FrameSpec) -> Node {
        Node::Frame { spec, child: Box::new(self) }
    }

    pub fn frame(self, w: f64, h: f64) -> Node {
        self.frame_spec(FrameSpec { w: Some(w), h: Some(h), ..Default::default() })
    }

    pub fn width(self, w: f64) -> Node {
        self.frame_spec(FrameSpec { w: Some(w), ..Default::default() })
    }

    pub fn height(self, h: f64) -> Node {
        self.frame_spec(FrameSpec { h: Some(h), ..Default::default() })
    }

    /// `frame(maxWidth: .infinity, alignment:)`.
    pub fn fill_w(self, align: Align) -> Node {
        self.frame_spec(FrameSpec { max_w: Some(INF), align_h: align, ..Default::default() })
    }

    /// `frame(maxHeight: .infinity)`, the usual bar-item modifier.
    pub fn fill_h(self) -> Node {
        self.frame_spec(FrameSpec { max_h: Some(INF), ..Default::default() })
    }

    pub fn min_w(self, w: f64) -> Node {
        self.frame_spec(FrameSpec { min_w: w, ..Default::default() })
    }

    pub fn bg(self, fill: Color, shape: Shape) -> Node {
        Node::Background { shape, fill, stroke: None, child: Box::new(self) }
    }

    pub fn border(self, c: Color, width: f64, shape: Shape) -> Node {
        Node::Background { shape, fill: Color::CLEAR, stroke: Some((c, width)), child: Box::new(self) }
    }

    pub fn on_tap(self, action: Action) -> Node {
        Node::Tap { action, child: Box::new(self) }
    }

    pub fn msg(self, name: &'static str, arg: Arg) -> Node {
        self.on_tap(Action::Msg(name, arg))
    }

    pub fn popup_on_tap(self) -> Node {
        self.on_tap(Action::TogglePopup)
    }

    pub fn fg(self, color: Color) -> Node {
        Node::Fg { color, child: Box::new(self) }
    }

    pub fn scroll(self, id: &'static str, max_h: f64) -> Node {
        Node::Scroll { id, max_h, child: Box::new(self) }
    }

    pub fn clip(self) -> Node {
        Node::Clip(Box::new(self))
    }

    pub fn tooltip(self, t: impl Into<String>) -> Node {
        Node::Tooltip { text: t.into(), child: Box::new(self) }
    }

    pub fn scope(self, idx: usize) -> Node {
        Node::Scope { idx, child: Box::new(self) }
    }

    /// Hides the node while keeping nothing of its size.
    pub fn when(self, show: bool) -> Node {
        if show {
            self
        } else {
            Node::Empty
        }
    }
}

// MARK: measurement and output

pub trait Measure {
    /// Natural size of `text`. With `wrap_w`, wraps to that width.
    fn text(&self, text: &str, font: &Font, wrap_w: Option<f64>) -> Size;
    fn symbol(&self, name: &str, size: f64, weight: Weight) -> Size;
}

#[derive(Clone, Debug, PartialEq)]
pub enum Draw {
    Text { rect: Rect, text: String, font: Font, color: Color, lines: u16, align: Align },
    Symbol { rect: Rect, name: String, size: f64, weight: Weight, color: Color },
    Image { rect: Rect, src: ImageSrc, radius: f64 },
    Shape { rect: Rect, shape: Shape, fill: Color, stroke: Option<(Color, f64)> },
    Chart { rect: Rect, values: Vec<f64>, max: f64, color: Color, fill: bool },
    Arc { rect: Rect, line_width: f64, start: f64, sweep: f64, color: Color },
    Clip(Rect),
    Unclip,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub rect: Rect,
    pub action: Action,
    pub scope: Option<usize>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ScrollArea {
    pub rect: Rect,
    pub id: &'static str,
    pub max_offset: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TooltipArea {
    pub rect: Rect,
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scene {
    pub size: Size,
    pub draws: Vec<Draw>,
    pub hits: Vec<Hit>,
    pub scrolls: Vec<ScrollArea>,
    pub tooltips: Vec<TooltipArea>,
}

impl Scene {
    /// Innermost hit region under the point.
    pub fn hit(&self, x: f64, y: f64) -> Option<&Hit> {
        self.hits.iter().rev().find(|h| h.rect.contains(x, y))
    }

    pub fn scroll_at(&self, x: f64, y: f64) -> Option<&ScrollArea> {
        self.scrolls.iter().rev().find(|s| s.rect.contains(x, y))
    }
}

pub type ScrollOffsets = HashMap<&'static str, f64>;

mod layout;
pub use layout::render;

#[cfg(test)]
pub mod tests;
