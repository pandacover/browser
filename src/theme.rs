//! Light/dark palette shared by the native window and the HTML UI.

/// A color as (red, green, blue).
pub type Rgb = (u8, u8, u8);

#[derive(Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    /// Window and sidebar color. Must match `--strip` in ui/tokens.css.
    pub strip: Rgb,
    /// New tab page and agent panel background (`--page` in ui/tokens.css).
    pub page: Rgb,
    /// Command bar and agent dock background (`--raised` in ui/tokens.css).
    pub panel: Rgb,
    /// The toolbar across the top of each page card. `--bar` in ui/tokens.css.
    pub toolbar: Rgb,
    pub split_divider: Rgb,
}

impl Palette {
    pub fn new(dark: bool) -> Self {
        if dark {
            Palette {
                dark,
                strip: (0x0f, 0x0f, 0x0f),
                page: (0x0a, 0x0a, 0x0a),
                panel: (0x17, 0x17, 0x17),
                toolbar: (0x0a, 0x0a, 0x0a),
                split_divider: (0x48, 0x48, 0x48),
            }
        } else {
            Palette {
                dark,
                strip: (0xfa, 0xfa, 0xfa),
                page: (0xff, 0xff, 0xff),
                panel: (0xff, 0xff, 0xff),
                toolbar: (0xff, 0xff, 0xff),
                split_divider: (0xcd, 0xcd, 0xcd),
            }
        }
    }
}
