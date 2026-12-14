//! The native gutters and round corner masks are outside the toolbar WebView.
//! Upsample the soft backdrop first, then composite the same 128 CSS pixel
//! grain tile as ui/scenery.js. Only rasterize the thin exposed strips.
use super::{PAGE_GUTTER_DIP, Rect};
use std::sync::LazyLock;

const WIDTH: usize = 128;
const HEIGHT: usize = 80;
const BYTES: usize = WIDTH * HEIGHT * 4;

static NOISE: LazyLock<Vec<u8>> = LazyLock::new(|| {
    let mut seed = 241u32;
    (0..128 * 128)
        .map(|_| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 24) as u8
        })
        .collect()
});

pub(crate) struct Strip {
    pub rect: Rect,
    pub rgba: Vec<u8>,
}

#[derive(Default)]
pub(super) struct Frame {
    pixels: Vec<u8>,
    grain: u8,
    geometry: Option<(Rect, i32)>,
}

impl Frame {
    pub(super) fn set(&mut self, pixels: Vec<u8>, grain: u8) -> bool {
        if pixels.len() != BYTES || (self.pixels == pixels && self.grain == grain) {
            return false;
        }
        self.pixels = pixels;
        self.grain = grain;
        self.geometry = None;
        true
    }

    pub(super) fn clear(&mut self) -> bool {
        if self.pixels.is_empty() {
            return false;
        }
        *self = Self::default();
        true
    }

    pub(super) fn gutters(&mut self, area: Rect, scale: i32) -> Option<Vec<Strip>> {
        if self.pixels.is_empty() || self.geometry == Some((area, scale)) || area.width() <= 0 || area.height() <= 0 {
            return None;
        }
        self.geometry = Some((area, scale));
        let edge = (PAGE_GUTTER_DIP * scale / 1000).min(area.width() / 2).min(area.height() / 2);
        let middle = Rect { top: edge, bottom: area.bottom - edge, ..area };
        let edges = [
            Rect { bottom: edge, ..area },
            Rect { top: middle.bottom, ..area },
            Rect { right: edge, ..middle },
            Rect { left: area.right - edge, ..middle },
        ];
        Some(
            edges
                .into_iter()
                .filter(|r| r.width() > 0 && r.height() > 0)
                .map(|rect| Strip { rect, rgba: self.raster(rect) })
                .collect(),
        )
    }

    pub(super) fn raster(&self, rect: Rect) -> Vec<u8> {
        let Some((area, scale)) = self.geometry else { return Vec::new() };
        let axis = |i: i32, length: i32, count: usize| {
            let p = ((i as f32 + 0.5) * count as f32 / length as f32 - 0.5).clamp(0., (count - 1) as f32);
            let n = p as usize;
            (n, (n + 1).min(count - 1), p - n as f32)
        };
        let tile = |i: i32| ((i * 1000 + 500) / scale) as usize % 128;
        let mut out = Vec::with_capacity((rect.width() * rect.height() * 4) as usize);
        let alpha = self.grain as f32 / 800.;
        for y in rect.top..rect.bottom {
            let (y0, y1, v) = axis(y, area.height(), HEIGHT);
            for x in rect.left..rect.right {
                let (x0, x1, u) = axis(x, area.width(), WIDTH);
                let noise = NOISE[tile(y) * 128 + tile(x)] as f32;
                for c in 0..3 {
                    let at = |x: usize, y: usize| self.pixels[(y * WIDTH + x) * 4 + c] as f32;
                    let row = |y| at(x0, y) * (1. - u) + at(x1, y) * u;
                    let base = row(y0) * (1. - v) + row(y1) * v;
                    out.push((base + (noise - base) * alpha).round() as u8);
                }
                out.push(255);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grain_continues_from_window_edges_through_the_corner_masks() {
        let mut frame = Frame::default();
        let area = Rect { right: 800, bottom: 600, ..Rect::default() };
        let corner = Rect { left: 8, top: 40, right: 18, bottom: 50 };
        assert!(frame.set(vec![40; BYTES], 0));
        frame.gutters(area, 1000).unwrap();
        assert!(frame.raster(corner).chunks_exact(4).all(|p| p == [40, 40, 40, 255]));
        // A grain-only edit must repaint even when every sampled color is unchanged.
        assert!(frame.set(vec![40; BYTES], 33));
        let strips = frame.gutters(area, 1000).unwrap();
        let edge = &strips[2];
        assert_eq!(edge.rect.right, corner.left);
        assert!(edge.rgba.chunks_exact(4).any(|p| p[0] > 45));
        let pixels = frame.raster(corner);
        assert!(pixels.chunks_exact(4).any(|p| p[0] > 45));
        assert_eq!(pixels, frame.raster(Rect { top: 168, bottom: 178, ..corner }));
        assert!(frame.gutters(area, 1000).is_none());
        let scaled = frame.gutters(area, 2000).unwrap();
        assert_eq!(scaled[2].rect.right, 16);
        assert_eq!(frame.raster(Rect { left: 16, top: 80, right: 18, bottom: 81 }), pixels[..4].repeat(2));
        assert!(frame.clear());
        assert!(frame.raster(corner).is_empty());
    }
}
