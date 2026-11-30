//! `CanvasView`: draws a laid-out [`Scene`] and turns mouse input into
//! actions for the app. One class serves the bars, the popup and the
//! configurator window.

use crate::theme::Color;
use crate::ui::{Action, Align, Design, Draw, Font, Hit, ImageSrc, Measure, Rect, Scene, Shape, Size, Weight};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{define_class, msg_send, AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSAttributedStringNSExtendedStringDrawing, NSBezierPath, NSColor, NSCompositingOperation, NSEvent, NSFont,
    NSFontAttributeName, NSFontDescriptorSystemDesignRounded, NSFontWeight, NSFontWeightBold, NSFontWeightLight,
    NSFontWeightMedium, NSFontWeightRegular, NSFontWeightSemibold, NSForegroundColorAttributeName, NSGraphicsContext,
    NSImage, NSImageSymbolConfiguration, NSLineBreakMode, NSLineCapStyle, NSLineJoinStyle, NSMutableParagraphStyle,
    NSParagraphStyleAttributeName, NSStringDrawingOptions, NSTextAlignment, NSView, NSWorkspace,
};
use objc2_foundation::{
    NSArray, NSAttributedString, NSData, NSDictionary, NSPoint, NSRect, NSSize, NSString, NSZeroRect,
};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Bar(usize),
    Popup,
    Configurator,
}

pub struct Ivars {
    kind: Cell<Kind>,
    scene: RefCell<Scene>,
    pressed: RefCell<Option<Hit>>,
    tooltips: RefCell<Vec<Retained<NSString>>>,
}

define_class!(
    // SAFETY: NSView has no subclassing requirements; CanvasView does not implement Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "BarikCanvasView"]
    #[ivars = Ivars]
    pub struct CanvasView;

    impl CanvasView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            draw_scene(&self.ivars().scene.borrow());
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            let (x, y) = self.point(event);
            let hit = self.ivars().scene.borrow().hit(x, y).cloned();
            if let Some(h) = &hit {
                if let Action::Slide(name) = h.action {
                    self.slide(h, name, x);
                }
            }
            *self.ivars().pressed.borrow_mut() = hit;
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            let (x, _) = self.point(event);
            let pressed = self.ivars().pressed.borrow().clone();
            if let Some(h) = pressed {
                if let Action::Slide(name) = h.action {
                    self.slide(&h, name, x);
                }
            }
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, event: &NSEvent) {
            let (x, y) = self.point(event);
            let pressed = self.ivars().pressed.borrow_mut().take();
            if let Some(h) = pressed {
                if !matches!(h.action, Action::Slide(_)) && h.rect.contains(x, y) {
                    let anchor = self.screen_rect(h.rect);
                    super::app::dispatch(self.ivars().kind.get(), h.scope, h.action, anchor);
                }
            }
        }

        #[unsafe(method(rightMouseDown:))]
        fn right_mouse_down(&self, event: &NSEvent) {
            if let Kind::Bar(_) = self.ivars().kind.get() {
                super::menu::show_context_menu(event, self);
            }
        }

        #[unsafe(method(scrollWheel:))]
        fn scroll_wheel(&self, event: &NSEvent) {
            let (x, y) = self.point(event);
            let area = self.ivars().scene.borrow().scroll_at(x, y).cloned();
            if let Some(a) = area {
                let dy = event.scrollingDeltaY() * if event.hasPreciseScrollingDeltas() { 1.0 } else { 10.0 };
                super::app::scroll(self.ivars().kind.get(), a.id, -dy, a.max_offset);
            }
        }
    }
);

impl CanvasView {
    pub fn new(mtm: MainThreadMarker, kind: Kind, frame: NSRect) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(Ivars {
            kind: Cell::new(kind),
            scene: RefCell::new(Scene::default()),
            pressed: RefCell::new(None),
            tooltips: RefCell::new(Vec::new()),
        });
        unsafe { msg_send![super(this), initWithFrame: frame] }
    }

    /// Replaces the scene, redrawing only when it changed.
    pub fn set_scene(&self, scene: Scene) {
        let old = self.ivars().scene.borrow();
        if *old == scene {
            return;
        }
        // Reinstalling cancels a pending tooltip, so only do it when they changed;
        // the bar's text changes every few seconds.
        let tooltips_changed = old.tooltips != scene.tooltips;
        drop(old);
        if tooltips_changed {
            self.removeAllToolTips();
            let mut owners = self.ivars().tooltips.borrow_mut();
            owners.clear();
            for t in &scene.tooltips {
                // An NSString owner supplies its own description as the tooltip text.
                let s = NSString::from_str(&t.text);
                unsafe {
                    self.addToolTipRect_owner_userData(ns_rect(t.rect), &s, std::ptr::null_mut());
                }
                owners.push(s);
            }
        }
        *self.ivars().scene.borrow_mut() = scene;
        self.setNeedsDisplay(true);
    }

    fn point(&self, event: &NSEvent) -> (f64, f64) {
        let p = self.convertPoint_fromView(event.locationInWindow(), None);
        (p.x, p.y)
    }

    fn slide(&self, h: &Hit, name: &'static str, x: f64) {
        // The knob centre travels from x + r to x + w - r (see `ui::place`).
        let r = crate::ui::SLIDER_KNOB / 2.0;
        let travel = h.rect.w - 2.0 * r;
        let v = if travel > 0.0 { ((x - h.rect.x - r) / travel).clamp(0.0, 1.0) } else { 0.0 };
        super::app::dispatch(
            self.ivars().kind.get(),
            h.scope,
            Action::Msg(name, crate::ui::Arg::Num(v)),
            self.screen_rect(h.rect),
        );
    }

    /// View rect to screen coordinates (bottom-left origin).
    pub fn screen_rect(&self, r: Rect) -> Rect {
        let in_window = self.convertRect_toView(ns_rect(r), None);
        let s = match self.window() {
            Some(w) => w.convertRectToScreen(in_window),
            None => in_window,
        };
        Rect::new(s.origin.x, s.origin.y, s.size.width, s.size.height)
    }
}

pub fn ns_rect(r: Rect) -> NSRect {
    NSRect::new(NSPoint::new(r.x, r.y), NSSize::new(r.w, r.h))
}

fn ns_color(c: Color) -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(c.r, c.g, c.b, c.a)
}

fn ns_weight(w: Weight) -> NSFontWeight {
    unsafe {
        match w {
            Weight::Light => NSFontWeightLight,
            Weight::Regular => NSFontWeightRegular,
            Weight::Medium => NSFontWeightMedium,
            Weight::Semibold => NSFontWeightSemibold,
            Weight::Bold => NSFontWeightBold,
        }
    }
}

// MARK: caches (main thread only; all bounded)

const SYMBOL_CACHE_LIMIT: usize = 512;
const ICON_CACHE_LIMIT: usize = 256;
const ICON_MISS_RETRY: Duration = Duration::from_secs(10);

type FontKey = (u64, Weight, Design);
type SymbolKey = (String, u64, Weight, [u64; 4]);
/// Decoded image keyed by its bytes' address; holding the `Arc` keeps that address unique.
/// Icon (or a miss) and when it was looked up.
type AppIcon = (Option<Retained<NSImage>>, Instant);
type DataImage = (Arc<Vec<u8>>, Option<Retained<NSImage>>);

thread_local! {
    static FONTS: RefCell<HashMap<FontKey, Retained<NSFont>>> = RefCell::new(HashMap::new());
    static SYMBOLS: RefCell<HashMap<SymbolKey, Option<Retained<NSImage>>>> = RefCell::new(HashMap::new());
    static DATA_IMAGES: RefCell<HashMap<usize, DataImage>> = RefCell::new(HashMap::new());
    static ICONS: RefCell<HashMap<String, AppIcon>> = RefCell::new(HashMap::new());
    static TEXT_SIZES: RefCell<HashMap<(String, FontKey, u64), Size>> = RefCell::new(HashMap::new());
}

const TEXT_CACHE_LIMIT: usize = 2048;

fn font(f: &Font) -> Retained<NSFont> {
    let key = (f.size.to_bits(), f.weight, f.design);
    FONTS.with(|c| {
        c.borrow_mut()
            .entry(key)
            .or_insert_with(|| {
                let w = ns_weight(f.weight);
                match f.design {
                    Design::Default => NSFont::systemFontOfSize_weight(f.size, w),
                    Design::Mono => NSFont::monospacedSystemFontOfSize_weight(f.size, w),
                    Design::MonoDigits => NSFont::monospacedDigitSystemFontOfSize_weight(f.size, w),
                    Design::Rounded => {
                        let base = NSFont::systemFontOfSize_weight(f.size, w);
                        base.fontDescriptor()
                            .fontDescriptorWithDesign(unsafe { NSFontDescriptorSystemDesignRounded })
                            .and_then(|d| NSFont::fontWithDescriptor_size(&d, f.size))
                            .unwrap_or(base)
                    }
                }
            })
            .clone()
    })
}

fn attributed(text: &str, f: &Font, color: Color, lines: u16, align: Align) -> Retained<NSAttributedString> {
    let para = NSMutableParagraphStyle::new();
    para.setLineBreakMode(if lines == 1 { NSLineBreakMode::ByTruncatingTail } else { NSLineBreakMode::ByWordWrapping });
    para.setAlignment(match align {
        Align::Start => NSTextAlignment::Left,
        Align::Center => NSTextAlignment::Center,
        Align::End => NSTextAlignment::Right,
    });
    let font = font(f);
    let color = ns_color(color);
    let keys: [&NSString; 3] =
        unsafe { [NSFontAttributeName, NSForegroundColorAttributeName, NSParagraphStyleAttributeName] };
    let values: [&AnyObject; 3] = [&font, &color, &para];
    let attrs = NSDictionary::from_slices(&keys, &values);
    unsafe {
        NSAttributedString::initWithString_attributes(
            NSAttributedString::alloc(),
            &NSString::from_str(text),
            Some(&attrs),
        )
    }
}

fn symbol_image(name: &str, size: f64, weight: Weight, color: Color) -> Option<Retained<NSImage>> {
    let key = (
        name.to_owned(),
        size.to_bits(),
        weight,
        [color.r.to_bits(), color.g.to_bits(), color.b.to_bits(), color.a.to_bits()],
    );
    SYMBOLS.with(|c| {
        let mut c = c.borrow_mut();
        if let Some(img) = c.get(&key) {
            return img.clone();
        }
        if c.len() >= SYMBOL_CACHE_LIMIT {
            c.clear();
        }
        let img = NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(name), None)
            .and_then(|img| {
                let sized = NSImageSymbolConfiguration::configurationWithPointSize_weight(size, ns_weight(weight));
                let colored =
                    NSImageSymbolConfiguration::configurationWithPaletteColors(&NSArray::from_retained_slice(&[
                        ns_color(color),
                    ]));
                img.imageWithSymbolConfiguration(&sized.configurationByApplyingConfiguration(&colored))
            });
        c.insert(key, img.clone());
        img
    })
}

fn data_image(bytes: &Arc<Vec<u8>>) -> Option<Retained<NSImage>> {
    let key = Arc::as_ptr(bytes) as usize;
    DATA_IMAGES.with(|c| {
        let mut c = c.borrow_mut();
        // Drop entries whose bytes no widget references any more.
        c.retain(|_, (arc, _)| Arc::strong_count(arc) > 1);
        c.entry(key)
            .or_insert_with(|| {
                let data = NSData::with_bytes(bytes);
                (bytes.clone(), NSImage::initWithData(NSImage::alloc(), &data))
            })
            .1
            .clone()
    })
}

fn app_icon(name: &str) -> Option<Retained<NSImage>> {
    ICONS.with(|c| {
        let mut c = c.borrow_mut();
        if let Some((img, at)) = c.get(name) {
            // A miss is retried after a while: the app may have launched since.
            if img.is_some() || at.elapsed() < ICON_MISS_RETRY {
                return img.clone();
            }
        }
        if c.len() >= ICON_CACHE_LIMIT {
            c.clear();
        }
        let ws = NSWorkspace::sharedWorkspace();
        let img = ws
            .runningApplications()
            .iter()
            .find(|app| app.localizedName().is_some_and(|n| n.to_string() == name))
            .and_then(|app| app.bundleURL())
            .and_then(|url| url.path())
            .map(|path| ws.iconForFile(&path));
        c.insert(name.to_owned(), (img.clone(), Instant::now()));
        img
    })
}

// MARK: measurement

pub struct AppKitMeasure;

impl Measure for AppKitMeasure {
    fn text(&self, text: &str, font: &Font, wrap_w: Option<f64>) -> Size {
        let key =
            (text.to_owned(), (font.size.to_bits(), font.weight, font.design), wrap_w.map_or(u64::MAX, f64::to_bits));
        if let Some(s) = TEXT_SIZES.with(|c| c.borrow().get(&key).copied()) {
            return s;
        }
        let size = measure_text(text, font, wrap_w);
        TEXT_SIZES.with(|c| {
            let mut c = c.borrow_mut();
            if c.len() >= TEXT_CACHE_LIMIT {
                c.clear();
            }
            c.insert(key, size);
        });
        size
    }

    fn symbol(&self, name: &str, size: f64, weight: Weight) -> Size {
        symbol_image(name, size, weight, Color::WHITE).map_or(Size::default(), |img| {
            let s = img.size();
            Size::new(s.width, s.height)
        })
    }
}

fn measure_text(text: &str, font: &Font, wrap_w: Option<f64>) -> Size {
    let s = attributed(text, font, Color::WHITE, if wrap_w.is_some() { 0 } else { 1 }, Align::Start);
    let bound = NSSize::new(wrap_w.unwrap_or(f64::MAX), f64::MAX);
    let r = s.boundingRectWithSize_options_context(
        bound,
        NSStringDrawingOptions::UsesLineFragmentOrigin | NSStringDrawingOptions::UsesFontLeading,
        None,
    );
    Size::new(r.size.width.ceil(), r.size.height.ceil())
}

// MARK: drawing

fn path_for(shape: Shape, r: Rect) -> Retained<NSBezierPath> {
    let rect = ns_rect(r);
    match shape {
        Shape::Rect => NSBezierPath::bezierPathWithRect(rect),
        Shape::Rounded(radius) => NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(rect, radius, radius),
        Shape::Capsule => {
            let radius = r.w.min(r.h) / 2.0;
            NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(rect, radius, radius)
        }
        Shape::Circle => NSBezierPath::bezierPathWithOvalInRect(rect),
    }
}

fn save() {
    NSGraphicsContext::saveGraphicsState_class();
}

fn restore() {
    NSGraphicsContext::restoreGraphicsState_class();
}

pub fn draw_scene(scene: &Scene) {
    for d in &scene.draws {
        match d {
            Draw::Text { rect, text, font, color, lines, align } => {
                let s = attributed(text, font, *color, *lines, *align);
                let mut opts = NSStringDrawingOptions::UsesLineFragmentOrigin | NSStringDrawingOptions::UsesFontLeading;
                if *lines != 0 {
                    opts |= NSStringDrawingOptions::TruncatesLastVisibleLine;
                }
                s.drawWithRect_options_context(ns_rect(*rect), opts, None);
            }
            Draw::Symbol { rect, name, size, weight, color } => {
                if let Some(img) = symbol_image(name, *size, *weight, *color) {
                    draw_image(&img, *rect, 0.0);
                }
            }
            Draw::Image { rect, src, radius } => {
                let img = match src {
                    ImageSrc::Bytes(b) => data_image(b),
                    ImageSrc::AppIcon(name) => app_icon(name),
                };
                if let Some(img) = img {
                    draw_image(&img, *rect, *radius);
                }
            }
            Draw::Shape { rect, shape, fill, stroke } => {
                let path = path_for(*shape, *rect);
                if fill.a > 0.0 {
                    ns_color(*fill).setFill();
                    path.fill();
                }
                if let Some((c, w)) = stroke {
                    let inset = Rect::new(rect.x + w / 2.0, rect.y + w / 2.0, rect.w - w, rect.h - w);
                    let p = path_for(*shape, inset);
                    p.setLineWidth(*w);
                    ns_color(*c).setStroke();
                    p.stroke();
                }
            }
            Draw::Chart { rect, values, max, color, fill } => draw_chart(*rect, values, *max, *color, *fill),
            Draw::Arc { rect, line_width, start, sweep, color } => draw_arc(*rect, *line_width, *start, *sweep, *color),
            Draw::Clip(r) => {
                save();
                NSBezierPath::bezierPathWithRect(ns_rect(*r)).addClip();
            }
            Draw::Unclip => restore(),
        }
    }
}

fn draw_image(img: &NSImage, r: Rect, radius: f64) {
    if radius > 0.0 {
        save();
        path_for(Shape::Rounded(radius), r).addClip();
    }
    unsafe {
        img.drawInRect_fromRect_operation_fraction_respectFlipped_hints(
            ns_rect(r),
            NSZeroRect,
            NSCompositingOperation::SourceOver,
            1.0,
            true,
            None,
        );
    }
    if radius > 0.0 {
        restore();
    }
}

/// Arc as a polyline at <=2 degree steps; computing points directly keeps it
/// independent of AppKit's flipped-coordinate angle conventions.
fn draw_arc(r: Rect, line_width: f64, start: f64, sweep: f64, color: Color) {
    let (cx, cy, radius) = (r.x + r.w / 2.0, r.y + r.h / 2.0, r.w.min(r.h) / 2.0);
    let steps = ((sweep * 180.0).ceil() as usize).max(1);
    let point = |turns: f64| {
        let a = std::f64::consts::TAU * turns - std::f64::consts::FRAC_PI_2;
        NSPoint::new(cx + radius * a.cos(), cy + radius * a.sin())
    };
    let path = NSBezierPath::bezierPath();
    path.moveToPoint(point(start));
    for i in 1..=steps {
        path.lineToPoint(point(start + sweep * i as f64 / steps as f64));
    }
    path.setLineWidth(line_width);
    path.setLineCapStyle(NSLineCapStyle::Round);
    path.setLineJoinStyle(NSLineJoinStyle::Round);
    ns_color(color).setStroke();
    path.stroke();
}

fn draw_chart(r: Rect, values: &[f64], max: f64, color: Color, fill: bool) {
    if values.len() < 2 || max <= 0.0 {
        return;
    }
    let step = r.w / (values.len() - 1) as f64;
    let point = |i: usize, v: f64| NSPoint::new(r.x + step * i as f64, r.y + r.h - (v / max).clamp(0.0, 1.0) * r.h);
    let line = NSBezierPath::bezierPath();
    line.moveToPoint(point(0, values[0]));
    for (i, v) in values.iter().enumerate().skip(1) {
        line.lineToPoint(point(i, *v));
    }
    if fill {
        let area = NSBezierPath::bezierPath();
        area.moveToPoint(NSPoint::new(r.x, r.y + r.h));
        for (i, v) in values.iter().enumerate() {
            area.lineToPoint(point(i, *v));
        }
        area.lineToPoint(NSPoint::new(r.x + r.w, r.y + r.h));
        area.closePath();
        ns_color(color.opacity(0.25)).setFill();
        area.fill();
    }
    line.setLineWidth(1.5);
    ns_color(color).setStroke();
    line.stroke();
}
