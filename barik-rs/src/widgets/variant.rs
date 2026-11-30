//! Swift `MenuBarPopupVariantView`, shared by the calendar and Now Playing popups.

use crate::theme::Color;
use crate::ui::*;

/// Message the switcher buttons send, with the variant key as `Arg::Str`.
pub(crate) const MSG: &str = "variant";

/// `content` with the variant buttons (`(key, SF Symbol)`) at the bottom
/// trailing edge. Without hover the switcher is always shown.
pub(crate) fn variant_view(content: Node, variants: &[(&str, &str)], selected: &str) -> Node {
    let buttons = variants
        .iter()
        .map(|&(key, icon)| {
            let b = symbol(icon).color(Color::WHITE.opacity(0.5)).frame(13.0, 10.0).pad(8.0);
            let b = if key == selected { b.border(Color::WHITE.opacity(0.3), 1.0, Shape::Rounded(8.0)) } else { b };
            b.msg(MSG, Arg::Str(key.to_owned()))
        })
        .collect();
    let switcher = hstack(3.0, buttons).pad_edges(0.0, 20.0, 5.0, 20.0);
    Node::ZStack { align_h: Align::End, align_v: Align::End, children: vec![content, switcher] }
}
