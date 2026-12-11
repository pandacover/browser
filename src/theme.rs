//! Light/dark palette shared by the native window and the HTML UI.

/// A color as (red, green, blue).
pub type Rgb = (u8, u8, u8);

#[derive(Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    /// Window, sidebar and toolbar color. Must match `--strip` in ui/tokens.css.
    pub strip: Rgb,
    /// New tab page and agent panel background (`--page` in ui/tokens.css).
    pub page: Rgb,
    /// Command bar and agent dock background (`--raised` in ui/tokens.css).
    pub panel: Rgb,
    pub split_divider: Rgb,
}

impl Palette {
    pub fn space_chrome(self, color: &str) -> Rgb {
        tint(self.strip, color, if self.dark { 16 } else { 13 }).unwrap_or(self.strip)
    }

    /// Menus and internal pages use more of the space hue over a darker base.
    pub fn space_surface(self, color: &str) -> Option<Rgb> {
        if self.dark { tint((3, 3, 3), color, 17) } else { tint((233, 233, 233), color, 38) }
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
