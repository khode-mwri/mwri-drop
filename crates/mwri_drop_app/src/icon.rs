//! The application icon, drawn in code.
//!
//! No image file ships with the binary and no decoder is linked in: the icon is
//! the same gradient-and-arrow mark the window is designed around, rasterised at
//! start-up from arithmetic. It also means the icon cannot drift out of sync
//! with the palette, and there is one less asset to lose in a packaging change.

/// Render the mark at `size` pixels square, supersampled for smooth edges.
pub fn app_icon(size: u32) -> Option<iced::window::Icon> {
    let rgba = rgba(size, 4);
    iced::window::icon::from_rgba(rgba, size, size).ok()
}

/// Raw RGBA for the icon, exposed for tests.
pub fn rgba(size: u32, samples: u32) -> Vec<u8> {
    let n = size.max(8) as usize;
    let ss = samples.max(1) as usize;
    let mut out = vec![0u8; n * n * 4];

    for y in 0..n {
        for x in 0..n {
            let mut acc = [0f32; 4];
            for sy in 0..ss {
                for sx in 0..ss {
                    let fx = (x as f32 + (sx as f32 + 0.5) / ss as f32) / n as f32;
                    let fy = (y as f32 + (sy as f32 + 0.5) / ss as f32) / n as f32;
                    let c = sample(fx, fy);
                    for k in 0..4 {
                        acc[k] += c[k];
                    }
                }
            }
            let denom = (ss * ss) as f32;
            let i = (y * n + x) * 4;
            for k in 0..4 {
                out[i + k] = ((acc[k] / denom).clamp(0.0, 1.0) * 255.0).round() as u8;
            }
        }
    }
    out
}

/// Colour at a normalised point. `(0,0)` is the top-left corner.
fn sample(x: f32, y: f32) -> [f32; 4] {
    // Rounded square in a 0..1 box, corner radius 22%.
    let r = 0.22f32;
    let inside = rounded_box(x, y, 0.04, 0.96, r);
    if inside <= 0.0 {
        return [0.0, 0.0, 0.0, 0.0];
    }

    // Diagonal gradient, the same two stops the interface's accent uses.
    let t = ((x * 0.45) + (y * 0.55)).clamp(0.0, 1.0);
    let from = [0.310, 0.549, 1.000];
    let to = [0.133, 0.827, 0.933];
    let mut colour = [
        from[0] + (to[0] - from[0]) * t,
        from[1] + (to[1] - from[1]) * t,
        from[2] + (to[2] - from[2]) * t,
        1.0,
    ];

    // An upward arrow: shaft plus head, in the dark ink the UI uses on accent.
    let ink = [0.024, 0.063, 0.122, 1.0];
    let shaft = (x - 0.5).abs() < 0.055 && (0.36..0.70).contains(&y);
    let head = {
        let d = y - 0.30;
        (0.0..0.22).contains(&d) && (x - 0.5).abs() < 0.18 * (1.0 - d / 0.22)
    };
    if shaft || head {
        colour = ink;
    }

    // Soften the border against the transparent outside.
    let edge = inside.min(1.0);
    colour[3] *= edge;
    colour
}

/// Signed test for "inside a rounded box", with a one-pixel-ish falloff so the
/// supersampler has something to average.
fn rounded_box(x: f32, y: f32, lo: f32, hi: f32, r: f32) -> f32 {
    let cx = (lo + r).max((hi - r).min(x));
    let cy = (lo + r).max((hi - r).min(y));
    let dx = x - cx;
    let dy = y - cy;
    let dist = (dx * dx + dy * dy).sqrt();
    let edge = 0.004;
    if x < lo - edge || x > hi + edge || y < lo - edge || y > hi + edge {
        return 0.0;
    }
    ((r - dist) / edge).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_has_the_right_shape_and_is_mostly_opaque() {
        let px = rgba(64, 2);
        assert_eq!(px.len(), 64 * 64 * 4);
        let opaque = px.chunks(4).filter(|p| p[3] > 200).count();
        let total = 64 * 64;
        // A rounded square covers most of the frame, but the corners are clear.
        assert!(
            opaque > total / 2,
            "icon is too transparent: {opaque}/{total}"
        );
        assert!(opaque < total, "corners should be transparent");
    }

    #[test]
    fn corners_are_transparent_and_centre_is_not() {
        let n = 64usize;
        let px = rgba(64, 2);
        let at = |x: usize, y: usize| -> u8 { px[(y * n + x) * 4 + 3] };
        assert_eq!(at(0, 0), 0, "top-left corner must be clear");
        assert_eq!(at(n - 1, n - 1), 0, "bottom-right corner must be clear");
        assert!(at(n / 2, n / 2) > 200, "the centre must be solid");
    }

    #[test]
    fn the_arrow_is_darker_than_the_background() {
        let n = 64usize;
        let px = rgba(64, 2);
        let lum = |x: usize, y: usize| -> f32 {
            let i = (y * n + x) * 4;
            0.2126 * px[i] as f32 + 0.7152 * px[i + 1] as f32 + 0.0722 * px[i + 2] as f32
        };
        // A point inside the shaft, and one off to the side at the same height.
        assert!(
            lum(n / 2, (n as f32 * 0.55) as usize) < lum(n / 8, (n as f32 * 0.55) as usize),
            "the arrow should be the dark element"
        );
    }

    #[test]
    fn any_size_renders_without_panicking() {
        for s in [8, 16, 32, 64, 128, 256] {
            let px = rgba(s, 2);
            assert_eq!(px.len(), (s * s * 4) as usize, "size {s}");
        }
    }
}
