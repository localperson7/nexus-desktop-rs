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

/// Standard OutCubic easing curve matching Qt `Easing.OutCubic`.
#[inline]
pub fn ease_out_cubic(t: f32) -> f32 {
    let clamped = t.clamp(0.0, 1.0);
    let inv = 1.0 - clamped;
    1.0 - inv * inv * inv
}

/// Theme-derived palette for the live history spline chart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlotPalette {
    pub cpu: [u8; 3],
    pub gpu: [u8; 3],
    pub ram: [u8; 3],
    pub grid_major: [u8; 4],
    pub grid_minor: [u8; 4],
}

impl Default for PlotPalette {
    fn default() -> Self {
        Self {
            cpu: [21, 139, 255],
            gpu: [0, 229, 255],
            ram: [129, 140, 248],
            grid_major: [214, 231, 242, 26],
            grid_minor: [214, 231, 242, 18],
        }
    }
}

impl PlotPalette {
    pub fn from_theme(cpu: [u8; 3], gpu: [u8; 3], ram: [u8; 3], light: bool) -> Self {
        let (grid_major, grid_minor) = if light {
            ([15, 23, 42, 34], [15, 23, 42, 20])
        } else {
            ([214, 231, 242, 26], [214, 231, 242, 18])
        };
        Self {
            cpu,
            gpu,
            ram,
            grid_major,
            grid_minor,
        }
    }
}

/// Renders the live load history plot at `phase = 1.0` (settled state).
pub fn render_history_plot(
    ring: &HistoryRing,
    width: u32,
    height: u32,
    show_gpu: bool,
) -> SharedPixelBuffer<Rgba8Pixel> {
    render_history_plot_phase_with_palette(
        ring,
        width,
        height,
        show_gpu,
        1.0,
        PlotPalette::default(),
    )
}

pub fn render_history_plot_with_palette(
    ring: &HistoryRing,
    width: u32,
    height: u32,
    show_gpu: bool,
    palette: PlotPalette,
) -> SharedPixelBuffer<Rgba8Pixel> {
    render_history_plot_phase_with_palette(ring, width, height, show_gpu, 1.0, palette)
}

pub fn render_history_plot_phase(
    ring: &HistoryRing,
    width: u32,
    height: u32,
    show_gpu: bool,
    phase: f32,
) -> SharedPixelBuffer<Rgba8Pixel> {
    render_history_plot_phase_with_palette(
        ring,
        width,
        height,
        show_gpu,
        phase,
        PlotPalette::default(),
    )
}

pub fn render_history_plot_phase_with_palette(
    ring: &HistoryRing,
    width: u32,
    height: u32,
    show_gpu: bool,
    phase: f32,
    palette: PlotPalette,
) -> SharedPixelBuffer<Rgba8Pixel> {
    let w = width.max(32) as usize;
    let h = height.max(32) as usize;
    let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(w as u32, h as u32);
    let pixels = buf.make_mut_slice();

    let pad_x = 5usize;
    let pad_top = 5usize;
    let pad_bottom = 8usize;
    let plot_w = w.saturating_sub(pad_x * 2).max(1);
    let plot_h = h.saturating_sub(pad_top + pad_bottom).max(1);

    // 1. Subtle dashed horizontal & vertical gridlines (theme-aware light/dark)
    for i in 0..=5 {
        let y = pad_top + (plot_h * i) / 5;
        draw_dashed_hline(pixels, w, h, pad_x, pad_x + plot_w, y, palette.grid_major);
    }
    for i in 1..6 {
        let x = pad_x + (plot_w * i) / 6;
        draw_dashed_vline(pixels, w, h, x, pad_top, pad_top + plot_h, palette.grid_minor);
    }

    let cap = ring.capacity().max(2);
    let samples = ring.samples();
    if samples.is_empty() {
        return buf;
    }

    let eased = ease_out_cubic(phase);
    let len = samples.len();
    let step_x = plot_w as f32 / (cap - 1) as f32;
    let shift_px = if len >= 2 {
        step_x * (1.0 - eased)
    } else {
        0.0
    };

    let build_points = |extract: fn(&HistorySample) -> Option<f32>| -> Vec<Option<(f32, f32)>> {
        let offset_slots = cap.saturating_sub(len);
        let mut pts = Vec::with_capacity(len);
        for (i, sample) in samples.iter().enumerate() {
            let is_head = i + 1 == len;
            let raw_val = if is_head && len >= 2 && eased < 1.0 {
                match (extract(&samples[len - 2]), extract(sample)) {
                    (Some(prior), Some(last)) => Some(prior + eased * (last - prior)),
                    (_, last) => last,
                }
            } else {
                extract(sample)
            };

            let pt = raw_val.map(|val| {
                let slot = offset_slots + i;
                let base_x = pad_x as f32 + (slot as f32 / (cap - 1) as f32) * plot_w as f32;
                let x = if is_head {
                    base_x
                } else {
                    (base_x + shift_px).min(pad_x as f32 + plot_w as f32)
                };
                let clamped = val.clamp(0.0, 100.0);
                let y = pad_top as f32 + (1.0 - clamped / 100.0) * plot_h as f32;
                (x, y)
            });
            pts.push(pt);
        }
        pts
    };

    // RAM glowing spline area (Theme.chart-ram)
    let ram_pts = build_points(|s| s.ram);
    draw_smooth_series(
        pixels,
        w,
        h,
        &ram_pts,
        palette.ram,
        2.0,
        pad_top,
        pad_top + plot_h,
        56.0,
    );

    // Optional GPU glowing spline area (Theme.chart-gpu)
    if show_gpu {
        let gpu_pts = build_points(|s| s.gpu);
        draw_smooth_series(
            pixels,
            w,
            h,
            &gpu_pts,
            palette.gpu,
            2.1,
            pad_top,
            pad_top + plot_h,
            62.0,
        );
    }

    // CPU glowing spline area (Theme.chart-cpu)
    let cpu_pts = build_points(|s| s.cpu);
    draw_smooth_series(
        pixels,
        w,
        h,
        &cpu_pts,
        palette.cpu,
        2.3,
        pad_top,
        pad_top + plot_h,
        68.0,
    );

    buf
}

fn draw_dashed_hline(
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
    let end = x1.min(w - 1);
    for x in x0..=end {
        if (x / 3).is_multiple_of(2) {
            blend_pixel(pixels, w, h, x, y, rgba);
        }
    }
}

fn draw_dashed_vline(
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
    let end = y1.min(h - 1);
    for y in y0..=end {
        if (y / 3).is_multiple_of(2) {
            blend_pixel(pixels, w, h, x, y, rgba);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_smooth_series(
    pixels: &mut [Rgba8Pixel],
    w: usize,
    h: usize,
    points: &[Option<(f32, f32)>],
    rgb: [u8; 3],
    thickness: f32,
    min_y: usize,
    baseline_y: usize,
    fill_alpha: f32,
) {
    // Split into contiguous valid runs so None gaps are never bridged
    let mut run: Vec<(f32, f32)> = Vec::new();
    let mut last_valid: Option<(f32, f32)> = None;

    let flush = |pixels: &mut [Rgba8Pixel], run: &[(f32, f32)]| {
        if run.len() < 2 {
            return;
        }
        let mut dense: Vec<(f32, f32)> = Vec::with_capacity(run.len() * 6);
        let lo = min_y as f32;
        let hi = baseline_y as f32;
        for i in 0..(run.len() - 1) {
            let p0 = run[i.saturating_sub(1)];
            let p1 = run[i];
            let p2 = run[i + 1];
            let p3 = run[(i + 2).min(run.len() - 1)];
            let steps = 6usize;
            for s in 0..steps {
                let t = s as f32 / steps as f32;
                let t2 = t * t;
                let t3 = t2 * t;
                let x = p1.0 + t * (p2.0 - p1.0);
                let y = 0.5
                    * ((2.0 * p1.1)
                        + (-p0.1 + p2.1) * t
                        + (2.0 * p0.1 - 5.0 * p1.1 + 4.0 * p2.1 - p3.1) * t2
                        + (-p0.1 + 3.0 * p1.1 - 3.0 * p2.1 + p3.1) * t3);
                dense.push((x, y.clamp(lo, hi)));
            }
        }
        dense.push(*run.last().unwrap());

        for seg in dense.windows(2) {
            fill_trapezoid_gradient_alpha(pixels, w, h, seg[0], seg[1], baseline_y, rgb, fill_alpha);
        }
        // Soft luminous outer aura
        for seg in dense.windows(2) {
            draw_aa_segment_alpha(pixels, w, h, seg[0], seg[1], thickness + 3.4, rgb, 0.24);
        }
        // Crisp bright main curve
        for seg in dense.windows(2) {
            draw_aa_segment_alpha(pixels, w, h, seg[0], seg[1], thickness, rgb, 1.0);
        }
    };

    for pt in points {
        match pt {
            Some(p) => {
                run.push(*p);
                last_valid = Some(*p);
            }
            None => {
                flush(pixels, &run);
                run.clear();
            }
        }
    }
    flush(pixels, &run);

    if let Some((hx, hy)) = last_valid {
        draw_circle(pixels, w, h, hx, hy, 5.5, [rgb[0], rgb[1], rgb[2], 64]);
        draw_circle(pixels, w, h, hx, hy, 2.5, [rgb[0], rgb[1], rgb[2], 255]);
    }
}

#[allow(clippy::too_many_arguments)]
fn fill_trapezoid_gradient_alpha(
    pixels: &mut [Rgba8Pixel],
    w: usize,
    h: usize,
    a: (f32, f32),
    b: (f32, f32),
    baseline_y: usize,
    rgb: [u8; 3],
    top_alpha: f32,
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
            let alpha = ((1.0 - frac).powf(1.35) * top_alpha + 2.0) as u8;
            blend_pixel(pixels, w, h, x, y, [rgb[0], rgb[1], rgb[2], alpha]);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_aa_segment_alpha(
    pixels: &mut [Rgba8Pixel],
    w: usize,
    h: usize,
    a: (f32, f32),
    b: (f32, f32),
    thickness: f32,
    rgb: [u8; 3],
    opacity: f32,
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
                    [rgb[0], rgb[1], rgb[2], (cov * 255.0 * opacity) as u8],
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
    fn renders_history_with_gaps_and_phases_without_panicking() {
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

        for phase in [0.0f32, 0.5, 1.0] {
            let buf = render_history_plot_phase(&ring, 480, 180, true, phase);
            assert_eq!(buf.width(), 480);
            assert_eq!(buf.height(), 180);
            assert!(buf.as_slice().iter().any(|p| p.a > 0));
        }
    }

    #[test]
    fn ease_out_cubic_bounds() {
        assert!((ease_out_cubic(0.0) - 0.0).abs() < 1e-6);
        assert!(ease_out_cubic(0.5) > 0.8);
        assert!((ease_out_cubic(1.0) - 1.0).abs() < 1e-6);
    }
}
