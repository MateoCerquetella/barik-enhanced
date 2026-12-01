//! Colors. Values come from the Swift app's asset catalog
//! (`Resources/Assets.xcassets/Colors`) and Apple's dark-mode system colors.

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color {
    pub r: f64,
    pub g: f64,
    pub b: f64,
    pub a: f64,
}

pub const fn rgba(r: f64, g: f64, b: f64, a: f64) -> Color {
    Color { r, g, b, a }
}

impl Color {
    pub const CLEAR: Color = rgba(0.0, 0.0, 0.0, 0.0);
    pub const WHITE: Color = rgba(1.0, 1.0, 1.0, 1.0);
    pub const BLACK: Color = rgba(0.0, 0.0, 0.0, 1.0);
    pub const RED: Color = rgba(1.0, 0.271, 0.227, 1.0);
    pub const ORANGE: Color = rgba(1.0, 0.624, 0.039, 1.0);
    pub const YELLOW: Color = rgba(1.0, 0.839, 0.039, 1.0);
    pub const GREEN: Color = rgba(0.196, 0.843, 0.294, 1.0);
    pub const CYAN: Color = rgba(0.392, 0.824, 1.0, 1.0);
    pub const BLUE: Color = rgba(0.039, 0.518, 1.0, 1.0);
    pub const PURPLE: Color = rgba(0.749, 0.353, 0.949, 1.0);
    pub const GRAY: Color = rgba(0.557, 0.557, 0.576, 1.0);

    /// Same color with alpha multiplied by `a` (SwiftUI `.opacity`).
    pub fn opacity(self, a: f64) -> Color {
        Color { a: self.a * a, ..self }
    }
}

/// Bar palette for one appearance.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Theme {
    pub dark: bool,
    pub active: Color,
    pub no_active: Color,
    pub foreground: Color,
    pub foreground_outside: Color,
    pub foreground_outside_invert: Color,
    pub foreground_shadow_outside: Color,
    pub icon: Color,
    pub icon_shadow: Color,
    pub selected: Color,
    pub shadow: Color,
}

impl Theme {
    pub fn new(dark: bool) -> Theme {
        let pick = |light: Color, dark_c: Color| if dark { dark_c } else { light };
        Theme {
            dark,
            active: pick(rgba(1.0, 1.0, 1.0, 0.8), rgba(1.0, 1.0, 1.0, 0.4)),
            no_active: pick(rgba(1.0, 1.0, 1.0, 0.4), rgba(1.0, 1.0, 1.0, 0.1)),
            foreground: pick(rgba(0.0, 0.0, 0.0, 0.9), rgba(1.0, 1.0, 1.0, 0.9)),
            foreground_outside: rgba(1.0, 1.0, 1.0, 0.9),
            foreground_outside_invert: rgba(0.0, 0.0, 0.0, 0.8),
            foreground_shadow_outside: pick(rgba(0.0, 0.0, 0.0, 0.3), rgba(0.0, 0.0, 0.0, 0.5)),
            icon: rgba(1.0, 1.0, 1.0, 0.9),
            icon_shadow: rgba(0.0, 0.0, 0.0, 0.1),
            selected: pick(rgba(0.0, 0.0, 0.0, 0.1), rgba(1.0, 1.0, 1.0, 0.4)),
            shadow: pick(rgba(0.0, 0.0, 0.0, 0.1), rgba(0.0, 0.0, 0.0, 0.5)),
        }
    }
}
