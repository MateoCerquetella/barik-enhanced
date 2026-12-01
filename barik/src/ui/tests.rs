use super::*;

/// 7pt per character, 1.2 x font size per line.
pub struct FakeMeasure;

impl Measure for FakeMeasure {
    fn text(&self, text: &str, font: &Font, wrap_w: Option<f64>) -> Size {
        let w = text.chars().count() as f64 * 7.0;
        let line = font.size * 1.2;
        match wrap_w {
            Some(ww) if ww > 0.0 && w > ww => Size::new(ww, (w / ww).ceil() * line),
            _ => Size::new(w, line),
        }
    }
    fn symbol(&self, _: &str, size: f64, _: Weight) -> Size {
        Size::new(size, size)
    }
}

fn draw_rects(scene: &Scene) -> Vec<Rect> {
    scene
        .draws
        .iter()
        .filter_map(|d| match d {
            Draw::Text { rect, .. } | Draw::Symbol { rect, .. } | Draw::Shape { rect, .. } => Some(*rect),
            _ => None,
        })
        .collect()
}

fn go(node: &Node, w: f64, h: f64) -> Scene {
    render(node, &FakeMeasure, Size::new(w, h), &ScrollOffsets::new(), Color::WHITE)
}

#[test]
fn hstack_spacer_pushes_to_edges() {
    let n = hstack(10.0, vec![text("ab"), spacer(), text("cde")]);
    let s = go(&n, 200.0, 20.0);
    assert_eq!(s.size, Size::new(200.0, 16.0));
    let rects = draw_rects(&s);
    assert_eq!(rects[0].x, 0.0);
    assert_eq!(rects[1].x, 200.0 - 21.0);
}

#[test]
fn ideal_size_without_spacer_room() {
    let n = hstack(4.0, vec![symbol("x").size(10.0), text("hello")]);
    let s = go(&n, INF, INF);
    assert_eq!(s.size, Size::new(10.0 + 4.0 + 35.0, 16.0));
}

#[test]
fn small_children_get_ideal_and_large_one_truncates() {
    let n = hstack(0.0, vec![text("a".repeat(20)), text("bb")]);
    let s = go(&n, 60.0, 20.0);
    let rects = draw_rects(&s);
    assert_eq!(rects[1].w, 14.0);
    assert_eq!(rects[0].w, 46.0);
}

#[test]
fn fill_w_expands_and_aligns() {
    let n = vstack(0.0, vec![text("ab").fill_w(Align::End)]);
    let s = go(&n, 100.0, 50.0);
    assert_eq!(s.size.w, 100.0);
    assert_eq!(draw_rects(&s)[0].x, 86.0);
}

#[test]
fn padding_and_background_wrap_child() {
    let n = text("abc").pad(5.0).bg(Color::BLACK, Shape::Rounded(4.0));
    let s = go(&n, INF, INF);
    assert_eq!(s.size, Size::new(31.0, 26.0));
    let rects = draw_rects(&s);
    assert_eq!(rects[0], Rect::new(0.0, 0.0, 31.0, 26.0));
    assert_eq!(rects[1], Rect::new(5.0, 5.0, 21.0, 16.0));
}

#[test]
fn taps_are_scoped_and_innermost_wins() {
    let n = hstack(0.0, vec![text("x").msg("inner", Arg::None), text("y")]).popup_on_tap().scope(3);
    let s = go(&n, INF, INF);
    let inner = s.hit(2.0, 2.0).unwrap();
    assert_eq!(inner.action, Action::Msg("inner", Arg::None));
    assert_eq!(inner.scope, Some(3));
    assert_eq!(s.hit(10.0, 2.0).unwrap().action, Action::TogglePopup);
    assert!(s.hit(100.0, 2.0).is_none());
}

#[test]
fn scroll_clips_content_and_hits() {
    let rows: Vec<Node> = (0..10).map(|i| text(format!("r{i}")).msg("row", Arg::Num(i as f64))).collect();
    let n = vstack(0.0, rows).scroll("list", 48.0);
    let mut offsets = ScrollOffsets::new();
    offsets.insert("list", 32.0);
    let s = render(&n, &FakeMeasure, Size::new(100.0, INF), &offsets, Color::WHITE);
    assert_eq!(s.size.h, 48.0);
    assert_eq!(s.scrolls[0].max_offset, 160.0 - 48.0);
    assert_eq!(s.hit(1.0, 1.0).unwrap().action, Action::Msg("row", Arg::Num(2.0)));
    assert!(s.hit(1.0, 60.0).is_none());
}

#[test]
fn fg_color_is_inherited_and_overridable() {
    let n = hstack(0.0, vec![text("a"), text("b").color(Color::RED)]).fg(Color::GREEN);
    let s = go(&n, INF, INF);
    let colors: Vec<Color> =
        s.draws.iter().filter_map(|d| if let Draw::Text { color, .. } = d { Some(*color) } else { None }).collect();
    assert_eq!(colors, vec![Color::GREEN, Color::RED]);
}

#[test]
fn progress_fills_fraction_of_width() {
    let n = progress(0.25, Some(100.0), 4.0, Color::GREEN, Color::GRAY);
    let s = go(&n, INF, INF);
    let rects = draw_rects(&s);
    assert_eq!(rects[0].w, 100.0);
    assert_eq!(rects[1].w, 25.0);
}

#[test]
fn wrapping_text_respects_line_limit() {
    let n = text("x".repeat(30)).lines(2);
    let s = go(&n, 70.0, INF);
    assert_eq!(s.size, Size::new(70.0, 32.0));
}
