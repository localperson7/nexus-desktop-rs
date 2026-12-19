use slint::{Rgba8Pixel, SharedPixelBuffer};
use std::collections::VecDeque;

#[derive(Debug, Clone, Copy)]
pub struct HistorySample {
    pub cpu: Option<f32>,
    pub ram: Option<f32>,
    pub gpu: Option<f32>,
}

#[derive(Debug, Clone)]
pub struct HistoryRing {
    capacity: usize,
    samples: VecDeque<HistorySample>,
}

impl HistoryRing {
    pub fn new(capacity: usize) -> Self {
        let cap = capacity.max(2);
        Self {
            capacity: cap,
            samples: VecDeque::with_capacity(cap),
        }
    }

    pub fn push(&mut self, sample: HistorySample) {
        if self.samples.len() >= self.capacity {
            self.samples.pop_front();
        }
        self.samples.push_back(sample);
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn samples(&self) -> &VecDeque<HistorySample> {
        &self.samples
    }
}

/// Renders an anti-aliased precision hardware load history chart into a Slint RGBA buffer.
/// Includes minor/major technical gridlines, scale ticks, soft emerald gradient fill under CPU,
/// and separate curves for RAM and (optional) GPU without faking `None` gaps as 0%.
pub fn render_history_plot(
    ring: &HistoryRing,
    width: u32,
    height: u32,
    show_gpu: bool,
) -> SharedPixelBuffer<Rgba8Pixel> {
    let w = width.max(32) as usize;
    let h = height.max(32) as usize;
    let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(w as u32, h as u32);
    let pixels = buf.make_mut_slice();

    let pad_x = 6usize;
    let pad_top = 6usize;
    let pad_bottom = 8usize;
    let plot_w = w.saturating_sub(pad_x * 2).max(1);
    let plot_h = h.saturating_sub(pad_top + pad_bottom).max(1);

    // 1. Minor gridlines (12 horizontal divisions, 8 vertical divisions)
    let minor_color = [161u8, 161, 170, 14];
    for i in (1..12).step_by(2) {
        let x = pad_x + (plot_w * i) / 12;
        draw_vline(pixels, w, h, x, pad_top, pad_top + plot_h, minor_color);
    }
    for i in (1..8).step_by(2) {
        let y = pad_top + (plot_h * i) / 8;
        draw_hline(pixels, w, h, pad_x, pad_x + plot_w, y, minor_color);
    }

    // 2. Major gridlines (6 vertical, 4 horizontal)
    let major_color = [39u8, 39, 42, 185];
    for i in 0..=4 {
        let y = pad_top + (plot_h * i) / 4;
        draw_hline(pixels, w, h, pad_x, pad_x + plot_w, y, major_color);
    }
    for i in 1..6 {
        let x = pad_x + (plot_w * i) / 6;
        draw_vline(pixels, w, h, x, pad_top, pad_top + plot_h, major_color);
    }

    // 3. Precision bottom scale ticks
    let tick_color = [161u8, 161, 170, 115];
    for i in 0..=12 {
        let x = pad_x + (plot_w * i) / 12;
        let tick_len = if i % 2 == 0 { 4 } else { 2 };
        draw_vline(
            pixels,
            w,
            h,
            x,
            pad_top + plot_h,
            (pad_top + plot_h + tick_len).min(h - 1),
            tick_color,
        );
    }

    let cap = ring.capacity().max(2);
    let samples = ring.samples();
    if samples.is_empty() {
        return buf;
    }

    let map_point = |idx: usize, val: f32| -> (f32, f32) {
        // Right-aligned rolling timeline (newest sample at right edge)
        let offset = cap.saturating_sub(samples.len());
        let slot = offset + idx;
        let x = pad_x as f32 + (slot as f32 / (cap - 1) as f32) * plot_w as f32;
        let clamped = val.clamp(0.0, 100.0);
        let y = pad_top as f32 + (1.0 - clamped / 100.0) * plot_h as f32;
        (x, y)
    };

    // RAM trace (muted slate)
    draw_series(
        pixels,
        w,
        h,
        samples
            .iter()
            .enumerate()
            .map(|(i, s)| s.ram.map(|v| map_point(i, v))),
        [161, 161, 170],
        1.4,
        false,
        pad_top + plot_h,
    );

    // Optional GPU trace (amber)
    if show_gpu {
        draw_series(
            pixels,
            w,
            h,
            samples
                .iter()
                .enumerate()
                .map(|(i, s)| s.gpu.map(|v| map_point(i, v))),
            [245, 158, 11],
            1.6,
            false,
            pad_top + plot_h,
        );
    }

    // CPU trace (muted emerald #67C9A8 with soft vertical gradient fill)
    draw_series(
        pixels,
        w,
        h,
        samples
            .iter()
            .enumerate()
            .map(|(i, s)| s.cpu.map(|v| map_point(i, v))),
        [103, 201, 168],
        2.1,
        true,
        pad_top + plot_h,
    );

    buf
}

#[allow(clippy::too_many_arguments)]
fn draw_series<I>(
    pixels: &mut [Rgba8Pixel],
    w: usize,
    h: usize,
    points: I,
    rgb: [u8; 3],
    thickness: f32,
    fill_under: bool,
    baseline_y: usize,
) where
    I: Iterator<Item = Option<(f32, f32)>>,
{
    let mut prev: Option<(f32, f32)> = None;
    let mut last_valid: Option<(f32, f32)> = None;

    for pt in points {
        match (prev, pt) {
            (Some(a), Some(b)) => {
                if fill_under {
                    fill_trapezoid_gradient(pixels, w, h, a, b, baseline_y, rgb);
                }
                draw_aa_segment(pixels, w, h, a, b, thickness, rgb);
                last_valid = Some(b);
            }
            (None, Some(b)) => {
                last_valid = Some(b);
            }
            _ => {}
        }
        prev = pt;
    }

    if let Some((hx, hy)) = last_valid {
        draw_circle(pixels, w, h, hx, hy, 4.5, [rgb[0], rgb[1], rgb[2], 52]);
        draw_circle(pixels, w, h, hx, hy, 2.5, [rgb[0], rgb[1], rgb[2], 255]);
    }
}

fn fill_trapezoid_gradient(
    pixels: &mut [Rgba8Pixel],
    w: usize,
    h: usize,
    a: (f32, f32),
    b: (f32, f32),
    baseline_y: usize,
    rgb: [u8; 3],
) {
    let x0 = a.0.min(b.0).floor().max(0.0) as usize;
    let x1 = a.0.max(b.0).ceil().min((w - 1) as f32) as usize;
    let dx = (b.0 - a.0).abs().max(0.0001);
    let base_f = baseline_y as f32;

    for x in x0..=x1 {
        let t = ((x as f32 - a.0) / dx).clamp(0.0, 1.0);
        let top_y = a.1 + t * (b.1 - a.1);
        let y_start = top_y.ceil().max(0.0) as usize;
        let y_end = baseline_y.min(h - 1);
        let span = (base_f - top_y).max(1.0);
        for y in y_start..=y_end {
            let frac = ((y as f32 - top_y) / span).clamp(0.0, 1.0);
            // Smooth vertical wash: ~20% at curve down to ~1.5% at baseline
            let alpha = ((1.0 - frac) * 48.0 + 4.0) as u8;
            blend_pixel(pixels, w, h, x, y, [rgb[0], rgb[1], rgb[2], alpha]);
        }
    }
}

fn draw_aa_segment(
    pixels: &mut [Rgba8Pixel],
    w: usize,
    h: usize,
    a: (f32, f32),
    b: (f32, f32),
    thickness: f32,
    rgb: [u8; 3],
) {
    let radius = thickness * 0.5;
    let min_x = (a.0.min(b.0) - radius - 1.0).floor().max(0.0) as usize;
    let max_x = (a.0.max(b.0) + radius + 1.0).ceil().min((w - 1) as f32) as usize;
    let min_y = (a.1.min(b.1) - radius - 1.0).floor().max(0.0) as usize;
    let max_y = (a.1.max(b.1) + radius + 1.0).ceil().min((h - 1) as f32) as usize;

    let vx = b.0 - a.0;
    let vy = b.1 - a.1;
    let len_sq = vx * vx + vy * vy;

    for y in min_y..=max_y {
        let py = y as f32 + 0.5;
        for x in min_x..=max_x {
            let px = x as f32 + 0.5;
            let t = if len_sq > 1e-6 {
                (((px - a.0) * vx + (py - a.1) * vy) / len_sq).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let cx = a.0 + t * vx;
            let cy = a.1 + t * vy;
            let dist = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt();
            let cov = (radius + 0.65 - dist).clamp(0.0, 1.0);
            if cov > 0.0 {
                blend_pixel(
                    pixels,
                    w,
                    h,
                    x,
                    y,
                    [rgb[0], rgb[1], rgb[2], (cov * 255.0) as u8],
                );
            }
        }
    }
}

fn draw_circle(
    pixels: &mut [Rgba8Pixel],
    w: usize,
    h: usize,
    cx: f32,
    cy: f32,
    radius: f32,
    rgba: [u8; 4],
) {
    let min_x = (cx - radius - 1.0).floor().max(0.0) as usize;
    let max_x = (cx + radius + 1.0).ceil().min((w - 1) as f32) as usize;
    let min_y = (cy - radius - 1.0).floor().max(0.0) as usize;
    let max_y = (cy + radius + 1.0).ceil().min((h - 1) as f32) as usize;

    for y in min_y..=max_y {
        let dy = (y as f32 + 0.5) - cy;
        for x in min_x..=max_x {
            let dx = (x as f32 + 0.5) - cx;
            let dist = (dx * dx + dy * dy).sqrt();
            let cov = (radius + 0.6 - dist).clamp(0.0, 1.0);
            if cov > 0.0 {
                let a = ((rgba[3] as f32) * cov) as u8;
                blend_pixel(pixels, w, h, x, y, [rgba[0], rgba[1], rgba[2], a]);
            }
        }
    }
}

fn draw_hline(
    pixels: &mut [Rgba8Pixel],
    w: usize,
    h: usize,
    x0: usize,
    x1: usize,
    y: usize,
    rgba: [u8; 4],
) {
    if y >= h {
        return;
    }
    for x in x0..=x1.min(w - 1) {
        blend_pixel(pixels, w, h, x, y, rgba);
    }
}

fn draw_vline(
    pixels: &mut [Rgba8Pixel],
    w: usize,
    h: usize,
    x: usize,
    y0: usize,
    y1: usize,
    rgba: [u8; 4],
) {
    if x >= w {
        return;
    }
    for y in y0..=y1.min(h - 1) {
        blend_pixel(pixels, w, h, x, y, rgba);
    }
}

#[inline]
fn blend_pixel(pixels: &mut [Rgba8Pixel], w: usize, h: usize, x: usize, y: usize, src: [u8; 4]) {
    if x >= w || y >= h || src[3] == 0 {
        return;
    }
    let idx = y * w + x;
    let dst = pixels[idx];
    let sa = src[3] as u32;
    let inv = 255 - sa;
    let da = dst.a as u32;

    let out_a = sa + (da * inv + 127) / 255;
    if out_a == 0 {
        return;
    }
    let out_r = (src[0] as u32 * sa + dst.r as u32 * da * inv / 255) / out_a;
    let out_g = (src[1] as u32 * sa + dst.g as u32 * da * inv / 255) / out_a;
    let out_b = (src[2] as u32 * sa + dst.b as u32 * da * inv / 255) / out_a;

    pixels[idx] = Rgba8Pixel::new(
        out_r.min(255) as u8,
        out_g.min(255) as u8,
        out_b.min(255) as u8,
        out_a.min(255) as u8,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_history_with_gaps_without_panicking() {
        let mut ring = HistoryRing::new(60);
        ring.push(HistorySample {
            cpu: Some(25.0),
            ram: Some(40.0),
            gpu: None,
        });
        ring.push(HistorySample {
            cpu: None,
            ram: Some(41.0),
            gpu: None,
        });
        ring.push(HistorySample {
            cpu: Some(62.0),
            ram: Some(42.0),
            gpu: Some(18.0),
        });

        let buf = render_history_plot(&ring, 480, 180, true);
        assert_eq!(buf.width(), 480);
        assert_eq!(buf.height(), 180);
        assert!(buf.as_slice().iter().any(|p| p.a > 0));
    }
}
