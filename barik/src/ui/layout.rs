//! Layout: measures a [`Node`] tree SwiftUI-style and flattens it into a [`Scene`].

use super::*;
use std::cell::RefCell;
use std::collections::HashMap;

/// Lays out `node` within `proposal` (use [`INF`] for "ideal size").
pub fn render(node: &Node, m: &dyn Measure, proposal: Size, scroll: &ScrollOffsets, fg: Color) -> Scene {
    let m = &Sizer { m, memo: RefCell::new(HashMap::new()) };
    let size = size_of(node, proposal, m);
    let mut cx = Cx { m, scroll, scene: Scene { size, ..Default::default() }, fg, scope: None, clip: None };
    place(node, Rect::new(0.0, 0.0, size.w, size.h), &mut cx);
    cx.scene
}

/// Measurer plus a memo of node sizes for one render. Stacks measure each
/// child more than once (ideal size, offered size, then again when placing),
/// which compounds with nesting depth; the memo makes each (node, proposal)
/// pair cost one measurement. Keys are node addresses, valid because the tree
/// is borrowed immutably for the whole render.
struct Sizer<'a> {
    m: &'a dyn Measure,
    memo: RefCell<HashMap<(usize, u64, u64), Size>>,
}

impl Measure for Sizer<'_> {
    fn text(&self, text: &str, font: &Font, wrap_w: Option<f64>) -> Size {
        self.m.text(text, font, wrap_w)
    }
    fn symbol(&self, name: &str, size: f64, weight: Weight) -> Size {
        self.m.symbol(name, size, weight)
    }
}

struct Cx<'a> {
    m: &'a Sizer<'a>,
    scroll: &'a ScrollOffsets,
    scene: Scene,
    fg: Color,
    scope: Option<usize>,
    clip: Option<Rect>,
}

impl Cx<'_> {
    fn clipped(&self, r: Rect) -> Rect {
        self.clip.map_or(r, |c| c.intersect(&r))
    }
}

fn main_of(s: Size, axis: Axis) -> f64 {
    if axis == Axis::H {
        s.w
    } else {
        s.h
    }
}

fn cross_of(s: Size, axis: Axis) -> f64 {
    if axis == Axis::H {
        s.h
    } else {
        s.w
    }
}

fn along(axis: Axis, main: f64, cross: f64) -> Size {
    if axis == Axis::H {
        Size::new(main, cross)
    } else {
        Size::new(cross, main)
    }
}

fn aligned(offset: f64, avail: f64, used: f64, a: Align) -> f64 {
    match a {
        Align::Start => offset,
        Align::Center => offset + ((avail - used) / 2.0).max(0.0),
        Align::End => offset + (avail - used).max(0.0),
    }
}

/// Whether the node grows to fill extra space along `axis`.
fn is_flex(node: &Node, axis: Axis) -> bool {
    match node {
        Node::Spacer(_) => true,
        Node::Shape { w, h, .. } => {
            if axis == Axis::H {
                w.is_none()
            } else {
                h.is_none()
            }
        }
        Node::Frame { spec, child } => {
            let (fixed, max) = if axis == Axis::H { (spec.w, spec.max_w) } else { (spec.h, spec.max_h) };
            fixed.is_none() && (max == Some(INF) || (max.is_none() && is_flex(child, axis)))
        }
        Node::Stack { children, .. } | Node::ZStack { children, .. } => children.iter().any(|c| is_flex(c, axis)),
        Node::Pad { child, .. }
        | Node::Background { child, .. }
        | Node::Tap { child, .. }
        | Node::Clip(child)
        | Node::Fg { child, .. }
        | Node::Scope { child, .. }
        | Node::Tooltip { child, .. } => is_flex(child, axis),
        Node::Fraction { child, .. } => is_flex(child, axis),
        _ => false,
    }
}

fn line_height(m: &Sizer, font: &Font) -> f64 {
    m.text("Ag", font, None).h
}

fn size_of(node: &Node, p: Size, m: &Sizer) -> Size {
    let key = (node as *const Node as usize, p.w.to_bits(), p.h.to_bits());
    if let Some(s) = m.memo.borrow().get(&key) {
        return *s;
    }
    let s = measure_node(node, p, m);
    m.memo.borrow_mut().insert(key, s);
    s
}

fn measure_node(node: &Node, p: Size, m: &Sizer) -> Size {
    match node {
        Node::Empty => Size::default(),
        Node::Spacer(min) => Size::new(*min, *min),
        Node::Text(t) => {
            let limit = p.w.min(t.max_w.unwrap_or(INF));
            let wrap = (t.lines != 1 && limit.is_finite()).then_some(limit);
            let nat = m.text(&t.text, &t.font, wrap);
            let mut h = nat.h;
            if t.lines > 1 {
                h = h.min(line_height(m, &t.font) * t.lines as f64);
            }
            Size::new(nat.w.min(limit).ceil(), h.ceil())
        }
        Node::Symbol(s) => m.symbol(&s.name, s.size, s.weight),
        Node::Image { w, h, .. } => Size::new(*w, *h),
        Node::Shape { w, h, .. } => {
            let fill = |v: f64| if v.is_finite() { v } else { 0.0 };
            Size::new(w.unwrap_or(fill(p.w)), h.unwrap_or(fill(p.h)))
        }
        Node::Slider { w, .. } => Size::new(*w, 18.0),
        Node::Chart { w, h, .. } => Size::new(*w, *h),
        Node::Arc { diameter, .. } => Size::new(*diameter, *diameter),
        Node::Stack { axis, spacing, children, .. } => stack_sizes(*axis, *spacing, children, p, m).1,
        Node::ZStack { children, .. } => children.iter().fold(Size::default(), |acc, c| {
            let s = size_of(c, p, m);
            Size::new(acc.w.max(s.w), acc.h.max(s.h))
        }),
        Node::Pad { insets, child } => {
            let inner =
                Size::new((p.w - insets.left - insets.right).max(0.0), (p.h - insets.top - insets.bottom).max(0.0));
            let s = size_of(child, inner, m);
            Size::new(s.w + insets.left + insets.right, s.h + insets.top + insets.bottom)
        }
        Node::Frame { spec, child } => frame_size(spec, child, p, m).0,
        Node::Scroll { max_h, child, .. } => {
            let s = size_of(child, Size::new(p.w, INF), m);
            Size::new(s.w, s.h.min(*max_h).min(p.h))
        }
        Node::Fraction { value, child } => {
            let s = size_of(child, p, m);
            let full = if p.w.is_finite() { p.w } else { s.w };
            Size::new(full * value, s.h)
        }
        Node::Background { child, .. }
        | Node::Tap { child, .. }
        | Node::Clip(child)
        | Node::Fg { child, .. }
        | Node::Scope { child, .. }
        | Node::Tooltip { child, .. } => size_of(child, p, m),
    }
}

/// Returns (frame size, proposal handed to the child).
fn frame_size(spec: &FrameSpec, child: &Node, p: Size, m: &Sizer) -> (Size, Size) {
    let dim = |fixed: Option<f64>, min: f64, max: Option<f64>, prop: f64| match fixed {
        Some(v) => v,
        None => prop.min(max.unwrap_or(INF)).max(min),
    };
    let cp = Size::new(dim(spec.w, spec.min_w, spec.max_w, p.w), dim(spec.h, spec.min_h, spec.max_h, p.h));
    let cs = size_of(child, cp, m);
    let resolve = |fixed: Option<f64>, min: f64, max: Option<f64>, prop: f64, child: f64| match fixed {
        Some(v) => v,
        None => {
            let v = match max {
                Some(mx) if mx.is_infinite() && prop.is_finite() => prop,
                Some(mx) => child.min(mx),
                None => child,
            };
            v.max(min)
        }
    };
    let size = Size::new(
        resolve(spec.w, spec.min_w, spec.max_w, p.w, cs.w),
        resolve(spec.h, spec.min_h, spec.max_h, p.h, cs.h),
    );
    (size, cp)
}

/// Per-child sizes and the stack's own size, distributing space like SwiftUI:
/// rigid children first (smallest ideal first), then flexible ones and spacers
/// share what is left.
fn stack_sizes(axis: Axis, spacing: f64, children: &[Node], p: Size, m: &Sizer) -> (Vec<Size>, Size) {
    let visible = children.iter().filter(|c| !matches!(c, Node::Empty)).count();
    let gaps = spacing * visible.saturating_sub(1) as f64;
    let avail = main_of(p, axis);
    let cross_p = cross_of(p, axis);
    let mut sizes = vec![Size::default(); children.len()];

    let spacer_min: f64 = children.iter().map(|c| if let Node::Spacer(mn) = c { *mn } else { 0.0 }).sum();
    let mut remaining = avail - gaps - spacer_min;

    let mut rigid: Vec<(usize, f64)> = Vec::new();
    let mut flex: Vec<usize> = Vec::new();
    for (i, c) in children.iter().enumerate() {
        match c {
            Node::Empty | Node::Spacer(_) => {}
            c if is_flex(c, axis) => flex.push(i),
            c => rigid.push((i, main_of(size_of(c, along(axis, INF, cross_p), m), axis))),
        }
    }
    rigid.sort_by(|a, b| a.1.total_cmp(&b.1));
    let mut left = rigid.len();
    for (i, _) in rigid {
        let offer = if remaining.is_finite() { remaining.max(0.0) / left as f64 } else { INF };
        let s = size_of(&children[i], along(axis, offer, cross_p), m);
        remaining -= main_of(s, axis);
        left -= 1;
        sizes[i] = s;
    }
    let flex_count = flex.len();
    for i in flex {
        let offer = if remaining.is_finite() { remaining.max(0.0) / flex_count as f64 } else { INF };
        sizes[i] = size_of(&children[i], along(axis, offer, cross_p), m);
    }
    let used: f64 = sizes.iter().map(|s| main_of(*s, axis)).sum();
    let spacers = children.iter().filter(|c| matches!(c, Node::Spacer(_))).count();
    let leftover = if avail.is_finite() { (avail - gaps - spacer_min - used).max(0.0) } else { 0.0 };
    for (i, c) in children.iter().enumerate() {
        if let Node::Spacer(mn) = c {
            sizes[i] = along(axis, mn + leftover / spacers as f64, 0.0);
        }
    }
    let main: f64 = sizes.iter().map(|s| main_of(*s, axis)).sum::<f64>() + gaps;
    let cross = sizes.iter().map(|s| cross_of(*s, axis)).fold(0.0, f64::max);
    (sizes, along(axis, main, cross))
}

fn place(node: &Node, r: Rect, cx: &mut Cx) {
    match node {
        Node::Empty | Node::Spacer(_) => {}
        Node::Text(t) => cx.scene.draws.push(Draw::Text {
            rect: r,
            text: t.text.clone(),
            font: t.font,
            color: t.color.unwrap_or(cx.fg),
            lines: t.lines,
            align: t.align,
        }),
        Node::Symbol(s) => cx.scene.draws.push(Draw::Symbol {
            rect: r,
            name: s.name.clone(),
            size: s.size,
            weight: s.weight,
            color: s.color.unwrap_or(cx.fg),
        }),
        Node::Image { src, radius, .. } => {
            cx.scene.draws.push(Draw::Image { rect: r, src: src.clone(), radius: *radius })
        }
        Node::Shape { shape, fill, stroke, .. } => {
            cx.scene.draws.push(Draw::Shape { rect: r, shape: *shape, fill: *fill, stroke: *stroke })
        }
        Node::Chart { values, max, color, fill, .. } => {
            cx.scene.draws.push(Draw::Chart { rect: r, values: values.clone(), max: *max, color: *color, fill: *fill })
        }
        Node::Arc { line_width, start, sweep, color, .. } => {
            if *sweep > 0.0 {
                cx.scene.draws.push(Draw::Arc {
                    rect: r,
                    line_width: *line_width,
                    start: *start,
                    sweep: *sweep,
                    color: *color,
                })
            }
        }
        Node::Slider { value, color, action, .. } => {
            let track = Rect::new(r.x, r.y + r.h / 2.0 - 2.0, r.w, 4.0);
            let knob = SLIDER_KNOB;
            let kx = r.x + (r.w - knob) * value;
            let draws = &mut cx.scene.draws;
            draws.push(Draw::Shape { rect: track, shape: Shape::Capsule, fill: color.opacity(0.25), stroke: None });
            draws.push(Draw::Shape {
                rect: Rect::new(r.x, track.y, kx - r.x + knob / 2.0, 4.0),
                shape: Shape::Capsule,
                fill: *color,
                stroke: None,
            });
            draws.push(Draw::Shape {
                rect: Rect::new(kx, r.y + r.h / 2.0 - knob / 2.0, knob, knob),
                shape: Shape::Circle,
                fill: Color::WHITE,
                stroke: Some((Color::BLACK.opacity(0.15), 0.5)),
            });
            let rect = cx.clipped(r);
            cx.scene.hits.push(Hit { rect, action: Action::Slide(action), scope: cx.scope });
        }
        Node::Stack { axis, spacing, align, children } => {
            let (sizes, _) = stack_sizes(*axis, *spacing, children, Size::new(r.w, r.h), cx.m);
            let mut cursor = if *axis == Axis::H { r.x } else { r.y };
            let mut first = true;
            for (c, s) in children.iter().zip(sizes) {
                if matches!(c, Node::Empty) {
                    continue;
                }
                if !first {
                    cursor += spacing;
                }
                first = false;
                let child_rect = if *axis == Axis::H {
                    Rect::new(cursor, aligned(r.y, r.h, s.h, *align), s.w, s.h)
                } else {
                    Rect::new(aligned(r.x, r.w, s.w, *align), cursor, s.w, s.h)
                };
                cursor += main_of(s, *axis);
                place(c, child_rect, cx);
            }
        }
        Node::ZStack { align_h, align_v, children } => {
            for c in children {
                let s = size_of(c, Size::new(r.w, r.h), cx.m);
                let (w, h) = (s.w.min(r.w), s.h.min(r.h));
                place(c, Rect::new(aligned(r.x, r.w, w, *align_h), aligned(r.y, r.h, h, *align_v), w, h), cx);
            }
        }
        Node::Pad { insets, child } => place(
            child,
            Rect::new(
                r.x + insets.left,
                r.y + insets.top,
                (r.w - insets.left - insets.right).max(0.0),
                (r.h - insets.top - insets.bottom).max(0.0),
            ),
            cx,
        ),
        Node::Frame { spec, child } => {
            let cp = frame_size(spec, child, Size::new(r.w, r.h), cx.m).1;
            let s = size_of(child, Size::new(cp.w.min(r.w), cp.h.min(r.h)), cx.m);
            let (w, h) = (s.w.min(r.w), s.h.min(r.h));
            place(child, Rect::new(aligned(r.x, r.w, w, spec.align_h), aligned(r.y, r.h, h, spec.align_v), w, h), cx);
        }
        Node::Fraction { child, .. } => place(child, r, cx),
        Node::Background { shape, fill, stroke, child } => {
            cx.scene.draws.push(Draw::Shape { rect: r, shape: *shape, fill: *fill, stroke: *stroke });
            place(child, r, cx);
        }
        Node::Tap { action, child } => {
            let rect = cx.clipped(r);
            cx.scene.hits.push(Hit { rect, action: action.clone(), scope: cx.scope });
            place(child, r, cx);
        }
        Node::Tooltip { text, child } => {
            let rect = cx.clipped(r);
            cx.scene.tooltips.push(TooltipArea { rect, text: text.clone() });
            place(child, r, cx);
        }
        Node::Clip(child) => with_clip(r, cx, |cx| place(child, r, cx)),
        Node::Scroll { id, child, .. } => {
            let content = size_of(child, Size::new(r.w, INF), cx.m);
            let max_offset = (content.h - r.h).max(0.0);
            let offset = cx.scroll.get(id).copied().unwrap_or(0.0).clamp(0.0, max_offset);
            // Pushed before the content so an inner scroll area wins the hit test.
            let rect = cx.clipped(r);
            cx.scene.scrolls.push(ScrollArea { rect, id, max_offset });
            with_clip(r, cx, |cx| place(child, Rect::new(r.x, r.y - offset, r.w, content.h), cx));
        }
        Node::Fg { color, child } => {
            let saved = std::mem::replace(&mut cx.fg, *color);
            place(child, r, cx);
            cx.fg = saved;
        }
        Node::Scope { idx, child } => {
            let saved = cx.scope.replace(*idx);
            place(child, r, cx);
            cx.scope = saved;
        }
    }
}

fn with_clip(r: Rect, cx: &mut Cx, f: impl FnOnce(&mut Cx)) {
    let saved = cx.clip;
    let clip = cx.clipped(r);
    cx.clip = Some(clip);
    cx.scene.draws.push(Draw::Clip(clip));
    f(cx);
    cx.scene.draws.push(Draw::Unclip);
    cx.clip = saved;
}
