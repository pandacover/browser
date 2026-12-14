//! Light/dark palette shared by the native window and the HTML UI.

/// A color as (red, green, blue).
pub type Rgb = (u8, u8, u8);

#[derive(Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    /// Window, sidebar and toolbar color. Must match `--strip` in ui/tokens.css.
    pub strip: Rgb,
    /// Neutral fallback for internal pages and the agent panel (`--page` in ui/tokens.css).
    pub page: Rgb,
    /// Command bar and agent dock background (`--raised` in ui/tokens.css).
    pub panel: Rgb,
    pub split_divider: Rgb,
}

impl Palette {
    pub fn appearance_chrome(self, color: &str, appearance: &serde_json::Value) -> Rgb {
        if let Some(intensity) = appearance["intensity"].as_u64() {
            return tint(self.strip, color, intensity.min(100) as u32 * 36 / 100).unwrap_or(self.strip);
        }
        self.space_chrome(color)
    }

    pub fn space_chrome(self, color: &str) -> Rgb {
        tint(self.strip, color, if self.dark { 16 } else { 13 }).unwrap_or(self.strip)
    }

    /// Empty panes and new tabs use a deeper shade of the space than the toolbar.
    pub fn space_page(self, color: &str) -> Rgb {
        let shade = if self.dark { tint((0, 0, 0), color, 17) } else { tint((236, 236, 236), color, 30) };
        shade.unwrap_or(self.page)
    }

    /// Menus and internal pages sit on a lighter tint than the surrounding chrome.
    pub fn space_surface(self, color: &str) -> Option<Rgb> {
        if self.dark { tint((35, 35, 35), color, 18) } else { tint((255, 255, 255), color, 8) }
    }

    pub fn new(dark: bool) -> Self {
        if dark {
            Palette {
                dark,
                strip: (0x0f, 0x0f, 0x0f),
                page: (0x0a, 0x0a, 0x0a),
                panel: (0x17, 0x17, 0x17),
                split_divider: (0x48, 0x48, 0x48),
            }
        } else {
            Palette {
                dark,
                strip: (0xfa, 0xfa, 0xfa),
                page: (0xff, 0xff, 0xff),
                panel: (0xff, 0xff, 0xff),
                split_divider: (0xcd, 0xcd, 0xcd),
            }
        }
    }
}

fn tint((r, g, b): Rgb, color: &str, weight: u32) -> Option<Rgb> {
    let hex = color.strip_prefix('#').filter(|hex| hex.len() == 6)?;
    let rgb = u32::from_str_radix(hex, 16).ok()?;
    let mix = |base: u8, channel: u32| ((u32::from(base) * (100 - weight) + channel * weight + 50) / 100) as u8;
    Some((mix(r, rgb >> 16), mix(g, (rgb >> 8) & 255), mix(b, rgb & 255)))
}

pub fn css_color((r, g, b): Rgb) -> String {
    format!("rgb({r}, {g}, {b})")
}

#[cfg(test)]
mod tests {
    use super::Palette;
    use crate::actions::SPACE_COLORS;

    #[test]
    fn first_paint_matches_the_bundled_tokens() {
        let (light, dark) = include_str!("../ui/tokens.css").split_once("@media (prefers-color-scheme: dark)").unwrap();
        for (is_dark, css) in [(false, light), (true, dark)] {
            let palette = Palette::new(is_dark);
            for (name, (r,g,b)) in [("strip",palette.strip), ("page",palette.page), ("neutral-raised",palette.panel)] {
                assert!(css.contains(&format!("--{name}: #{r:02x}{g:02x}{b:02x};")), "mismatched {name}");
            }
        }
    }

    #[test]
    fn space_pages_keep_the_hue_below_the_chrome_and_search_box() {
        for dark in [true, false] {
            let palette = Palette::new(dark);
            for color in SPACE_COLORS {
                let page = palette.space_page(color);
                let chrome = palette.space_chrome(color);
                let surface = palette.space_surface(color).unwrap();
                assert!(page.0 < chrome.0 && page.1 < chrome.1 && page.2 < chrome.2);
                assert!(chrome.0 < surface.0 && chrome.1 < surface.1 && chrome.2 < surface.2);
                assert_ne!(page, palette.page);
            }
            let blue = palette.space_page("#b9c3f1");
            let rose = palette.space_page("#f2bfc6");
            assert!(blue.2 > blue.0 && rose.0 > rose.2);
        }
    }
}
