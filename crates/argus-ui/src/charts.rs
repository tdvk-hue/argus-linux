use crate::state::{ChartTimeWindow, TimePoint};
use crate::theme::{Palette, Rgba};
use argus_core::types::HistoryRecord;
use argus_view_logic::format::format_rate_nonzero;
use argus_view_logic::treemap::TreemapRect;
use chrono::{Local, TimeZone};
use gtk::cairo::{Context, LinearGradient};
use gtk::prelude::*;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::f64::consts::PI;
use std::time::Instant;

const UI_FONT: &str = "Sans";

/// A live chart is redrawn once its curve has moved this many physical pixels.
const REDRAW_STEP_PX: f64 = 0.5;

struct ChartMotion {
    drawn_at: Instant,
    /// Fastest movement of the curve since that draw, in logical pixels per millisecond.
    px_per_ms: f64,
}

thread_local! {
    static CHART_MOTION: RefCell<HashMap<usize, ChartMotion>> = RefCell::new(HashMap::new());
    static CURRENT_CHART: Cell<usize> = const { Cell::new(0) };
}

/// Call first in a live chart's draw function, so `queue_chart_if_moved` knows when it was drawn.
pub fn begin_chart_draw(area: &gtk::DrawingArea) {
    let key = area.as_ptr() as usize;
    CURRENT_CHART.set(key);
    CHART_MOTION.with_borrow_mut(|m| {
        m.insert(key, ChartMotion { drawn_at: Instant::now(), px_per_ms: 0.0 });
    });
}

fn note_chart_speed(px_per_ms: f64) {
    CHART_MOTION.with_borrow_mut(|m| {
        if let Some(c) = m.get_mut(&CURRENT_CHART.get()) {
            c.px_per_ms = c.px_per_ms.max(px_per_ms);
        }
    });
}

fn has_moved(elapsed_ms: f64, px_per_ms: f64, scale: f64) -> bool {
    elapsed_ms * px_per_ms * scale >= REDRAW_STEP_PX
}

/// Redraws a gliding chart only when the result would look different. Drawing every chart on
/// every frame of a 120 Hz screen kept most of a CPU core busy for a few pixels per second.
pub fn queue_chart_if_moved(area: &gtk::DrawingArea) {
    let key = area.as_ptr() as usize;
    let moved = CHART_MOTION.with_borrow(|m| {
        m.get(&key).is_none_or(|c| {
            let elapsed_ms = c.drawn_at.elapsed().as_secs_f64() * 1000.0;
            has_moved(elapsed_ms, c.px_per_ms, area.scale_factor() as f64)
        })
    });
    if moved {
        area.queue_draw();
    }
}

/// Draws the Argus dot-matrix graph brand icon (matching Ray-lea/Argus `resources/logo.svg`).
pub fn draw_argus_logo(cr: &Context, size: f64, accent: Rgba, ink: Rgba) {
    let s = size / 24.0;
    cr.save().ok();
    cr.scale(s, s);

    rounded_rect(cr, 1.0, 1.0, 22.0, 22.0, 5.0);
    cr.set_source_rgba(0.14, 0.16, 0.19, 1.0);
    let _ = cr.fill_preserve();
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.14);
    cr.set_line_width(0.8);
    let _ = cr.stroke();

    let lit_heights = [1usize, 2, 3, 4];
    for col in 0..4 {
        let cx = 5.4 + col as f64 * 4.4;
        for row in 0..4 {
            let cy = 18.6 - row as f64 * 4.0;
            let lit = row < lit_heights[col];
            if col == 3 && lit {
                cr.set_source_rgba(accent.r, accent.g, accent.b, 1.0);
            } else if lit {
                cr.set_source_rgba(ink.r, ink.g, ink.b, 0.85);
            } else {
                cr.set_source_rgba(ink.r, ink.g, ink.b, 0.16);
            }
            cr.arc(cx, cy, 1.35, 0.0, 2.0 * PI);
            let _ = cr.fill();
        }
    }
    cr.restore().ok();
}

/// Draws an Argus top-ribbon KPI sparkline card with right-aligned real timeline
/// (no fabricated zeros at startup!) and smooth left fade behind big KPI figures.
#[allow(clippy::too_many_arguments)]
pub fn draw_kpi_card(
    cr: &Context,
    w: f64,
    h: f64,
    title: &str,
    figure: &str,
    figure_suffix: &str,
    subtitle: &str,
    scale_label: &str,
    samples: &[TimePoint],
    max_val: f64,
    time_win: ChartTimeWindow,
    color: Rgba,
    palette: &Palette,
) {
    if w < 10.0 || h < 10.0 {
        return;
    }
    let max_v = max_val.max(1e-6);
    let top_y = 26.0;
    let bot_y = h - 8.0;
    let plot_h = (bot_y - top_y).max(16.0);

    // Subtle top scale line fading in from left
    let line_grad = LinearGradient::new(w * 0.22, 0.0, w * 0.66, 0.0);
    line_grad.add_color_stop_rgba(0.0, palette.stroke.r, palette.stroke.g, palette.stroke.b, 0.0);
    line_grad.add_color_stop_rgba(
        1.0,
        palette.stroke.r,
        palette.stroke.g,
        palette.stroke.b,
        palette.stroke.a,
    );
    let _ = cr.set_source(&line_grad);
    cr.set_line_width(1.0);
    cr.move_to(w * 0.22, top_y);
    cr.line_to(w - 10.0, top_y);
    let _ = cr.stroke();

    // Smooth continuous VSync-scrolled curve (grows right-to-left with zero jumps!)
    if samples.len() >= 2 {
        let rich = build_chart_points(samples, 0.0, top_y + 6.0, w, plot_h - 6.0, max_v, 60, time_win);
        if rich.len() >= 2 {
            let pts: Vec<(f64, f64)> = rich.iter().map(|&(x, y, _)| (x, y)).collect();
            cr.save().ok();
            cr.rectangle(0.0, top_y, w, bot_y - top_y + 2.0);
            cr.clip();
            // Fade the curve out behind the big figure. Fading each layer directly avoids an
            // offscreen group, which cost far more than the curve itself on every redraw.
            let (fade_l, fade_r) = (w * 0.18, w * 0.64);
            trace_smooth_curve(cr, &pts);
            if let (Some(first), Some(last)) = (pts.first(), pts.last()) {
                cr.line_to(last.0, bot_y);
                cr.line_to(first.0, bot_y);
                cr.close_path();
                let fill = LinearGradient::new(0.0, top_y, 0.0, bot_y);
                fill.add_color_stop_rgba(0.0, color.r, color.g, color.b, 0.30);
                fill.add_color_stop_rgba(1.0, color.r, color.g, color.b, 0.0);
                let fade = LinearGradient::new(fade_l, 0.0, fade_r, 0.0);
                fade.add_color_stop_rgba(0.0, 0.0, 0.0, 0.0, 0.0);
                fade.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, 1.0);
                cr.save().ok();
                cr.clip();
                let _ = cr.set_source(&fill);
                let _ = cr.mask(&fade);
                cr.restore().ok();
            }

            trace_smooth_curve(cr, &pts);
            let line = LinearGradient::new(fade_l, 0.0, fade_r, 0.0);
            line.add_color_stop_rgba(0.0, color.r, color.g, color.b, 0.0);
            line.add_color_stop_rgba(1.0, color.r, color.g, color.b, 0.95);
            let _ = cr.set_source(&line);
            cr.set_line_width(1.65);
            let _ = cr.stroke();
            cr.restore().ok();
        }
    }

    // Header: colored dot + title
    cr.set_source_rgba(color.r, color.g, color.b, 1.0);
    cr.arc(16.0, 16.0, 3.2, 0.0, 2.0 * PI);
    let _ = cr.fill();

    cr.select_font_face(UI_FONT, gtk::cairo::FontSlant::Normal, gtk::cairo::FontWeight::Normal);
    cr.set_font_size(12.0);
    cr.set_source_rgba(palette.ink_muted.r, palette.ink_muted.g, palette.ink_muted.b, 1.0);
    cr.move_to(24.0, 20.0);
    let _ = cr.show_text(title);

    // Top-right scale label
    cr.set_font_size(11.0);
    cr.set_source_rgba(palette.ink_faint.r, palette.ink_faint.g, palette.ink_faint.b, 1.0);
    if let Ok(ext) = cr.text_extents(scale_label) {
        cr.move_to((w - ext.width() - 12.0).max(60.0), 19.5);
        let _ = cr.show_text(scale_label);
    }

    // Big primary figure
    cr.select_font_face(UI_FONT, gtk::cairo::FontSlant::Normal, gtk::cairo::FontWeight::Normal);
    cr.set_font_size(30.0);
    cr.set_source_rgba(palette.ink.r, palette.ink.g, palette.ink.b, 1.0);
    cr.move_to(13.0, 65.0);
    let _ = cr.show_text(figure);
    let fig_w = cr.text_extents(figure).map(|e| e.x_advance()).unwrap_or(40.0);

    if !figure_suffix.is_empty() {
        cr.set_font_size(13.0);
        cr.set_source_rgba(palette.ink_muted.r, palette.ink_muted.g, palette.ink_muted.b, 1.0);
        cr.move_to(16.0 + fig_w, 65.0);
        let _ = cr.show_text(figure_suffix);
    }

    // Subtitle line
    cr.set_font_size(11.8);
    cr.set_source_rgba(palette.ink_muted.r, palette.ink_muted.g, palette.ink_muted.b, 1.0);
    cr.move_to(14.0, 88.0);
    let _ = cr.show_text(subtitle);
}

/// Draws a full-size Performance live chart with 4x6 grid, truthful timestamped series,
/// dual-series hover tooltip (showing BOTH primary and secondary values + real elapsed time!),
/// and safe narrow-viewport clamping (never panics!).
#[allow(clippy::too_many_arguments)]
pub fn draw_perf_chart(
    cr: &Context,
    w: f64,
    h: f64,
    primary: &[TimePoint],
    secondary: Option<&[TimePoint]>,
    secondary_label: &str,
    max_val: f64,
    time_win: ChartTimeWindow,
    color: Rgba,
    secondary_color: Option<Rgba>,
    dashed_secondary: bool,
    top_right_label: &str,
    bottom_left_label: &str,
    hover_x: Option<f64>,
    format_value: Option<&dyn Fn(f64) -> String>,
    palette: &Palette,
) {
    if w < 16.0 || h < 16.0 {
        return;
    }
    let pad_x = 1.0;
    let pad_y = 1.0;
    let pw = w - 2.0 * pad_x;
    let ph = h - 2.0 * pad_y;

    rounded_rect(cr, pad_x, pad_y, pw, ph, 6.0);
    cr.set_source_rgba(
        palette.chart_surface.r,
        palette.chart_surface.g,
        palette.chart_surface.b,
        1.0,
    );
    let _ = cr.fill_preserve();
    cr.set_source_rgba(
        palette.stroke_strong.r,
        palette.stroke_strong.g,
        palette.stroke_strong.b,
        palette.stroke_strong.a,
    );
    cr.set_line_width(1.0);
    let _ = cr.stroke();

    cr.save().ok();
    rounded_rect(cr, pad_x + 0.5, pad_y + 0.5, pw - 1.0, ph - 1.0, 5.5);
    cr.clip();

    // 4x6 interior grid
    cr.set_source_rgba(
        palette.stroke.r,
        palette.stroke.g,
        palette.stroke.b,
        palette.stroke.a * 0.9,
    );
    cr.set_line_width(1.0);
    for r in 1..4 {
        let y = pad_y + ph * (r as f64 / 4.0);
        cr.move_to(pad_x, y.round() + 0.5);
        cr.line_to(pad_x + pw, y.round() + 0.5);
    }
    for c in 1..6 {
        let x = pad_x + pw * (c as f64 / 6.0);
        cr.move_to(x.round() + 0.5, pad_y);
        cr.line_to(x.round() + 0.5, pad_y + ph);
    }
    let _ = cr.stroke();

    let max_v = max_val.max(1e-6);

    let primary_rich = if primary.len() >= 2 {
        let rich = build_chart_points(primary, pad_x, pad_y + 4.0, pw, ph - 4.0, max_v, 60, time_win);
        if rich.len() >= 2 {
            let pts: Vec<(f64, f64)> = rich.iter().map(|&(x, y, _)| (x, y)).collect();
            trace_smooth_curve(cr, &pts);
            if let (Some(first), Some(last)) = (pts.first(), pts.last()) {
                cr.line_to(last.0, pad_y + ph);
                cr.line_to(first.0, pad_y + ph);
                cr.close_path();
                let fill = LinearGradient::new(0.0, pad_y, 0.0, pad_y + ph);
                fill.add_color_stop_rgba(0.0, color.r, color.g, color.b, 0.28);
                fill.add_color_stop_rgba(1.0, color.r, color.g, color.b, 0.02);
                let _ = cr.set_source(&fill);
                let _ = cr.fill();
            }
            trace_smooth_curve(cr, &pts);
            cr.set_source_rgba(color.r, color.g, color.b, 1.0);
            cr.set_line_width(1.75);
            let _ = cr.stroke();
        }
        rich
    } else {
        Vec::new()
    };

    if let Some(sec) = secondary {
        if sec.len() >= 2 {
            let sc = secondary_color.unwrap_or(color);
            let rich = build_chart_points(sec, pad_x, pad_y + 4.0, pw, ph - 4.0, max_v, 60, time_win);
            if rich.len() >= 2 {
                let pts: Vec<(f64, f64)> = rich.iter().map(|&(x, y, _)| (x, y)).collect();
                trace_smooth_curve(cr, &pts);
                cr.set_source_rgba(sc.r, sc.g, sc.b, 0.80);
                cr.set_line_width(1.3);
                if dashed_secondary {
                    cr.set_dash(&[4.0, 3.0], 0.0);
                }
                let _ = cr.stroke();
                cr.set_dash(&[], 0.0);
            }
        }
    }

    // Inside labels
    cr.select_font_face(UI_FONT, gtk::cairo::FontSlant::Normal, gtk::cairo::FontWeight::Normal);
    cr.set_font_size(11.0);
    cr.set_source_rgba(palette.ink_faint.r, palette.ink_faint.g, palette.ink_faint.b, 1.0);
    if let Ok(ext) = cr.text_extents(top_right_label) {
        cr.move_to((pad_x + pw - ext.width() - 8.0).max(pad_x + 8.0), pad_y + 15.0);
        let _ = cr.show_text(top_right_label);
    }
    if !bottom_left_label.is_empty() {
        cr.move_to(pad_x + 8.0, pad_y + ph - 6.0);
        let _ = cr.show_text(bottom_left_label);
    }

    // Interactive Hover Crosshair + Dual-Series Reading Pill + Real Elapsed Timestamp!
    if let Some(hx) = hover_x {
        if primary_rich.len() >= 2 && hx >= pad_x && hx <= pad_x + pw {
            let mut best_i = 0usize;
            let mut best_dist = f64::INFINITY;
            for (i, &(px, _, _)) in primary_rich.iter().enumerate() {
                let d = (px - hx).abs();
                if d < best_dist {
                    best_dist = d;
                    best_i = i;
                }
            }
            let (px, py, pt) = primary_rich[best_i];
            let latest_ts = time_win
                .cursor_ms
                .map(|c| c as i64)
                .or_else(|| primary.last().map(|p| p.ts_ms))
                .unwrap_or(pt.ts_ms);
            let secs_ago = ((latest_ts - pt.ts_ms).max(0) as f64 / 1000.0).round() as i64;

            cr.set_source_rgba(palette.ink_muted.r, palette.ink_muted.g, palette.ink_muted.b, 0.35);
            cr.set_line_width(1.0);
            cr.move_to(px.round() + 0.5, pad_y);
            cr.line_to(px.round() + 0.5, pad_y + ph);
            let _ = cr.stroke();

            cr.set_source_rgba(color.r, color.g, color.b, 0.28);
            cr.arc(px, py, 6.5, 0.0, 2.0 * PI);
            let _ = cr.fill();
            cr.set_source_rgba(color.r, color.g, color.b, 1.0);
            cr.arc(px, py, 3.2, 0.0, 2.0 * PI);
            let _ = cr.fill();

            let fmt_v = |v: f64| {
                format_value
                    .map(|f| f(v))
                    .unwrap_or_else(|| format!("{:.1}%", v))
            };
            let mut pill_txt = fmt_v(pt.val);
            if let Some(sec) = secondary {
                if let Some(spt) = sec.iter().min_by_key(|s| (s.ts_ms - pt.ts_ms).abs()) {
                    if !secondary_label.is_empty() {
                        pill_txt.push_str(&format!(" · {secondary_label} {}", fmt_v(spt.val)));
                    }
                }
            }
            if secs_ago == 0 {
                pill_txt.push_str(" · now");
            } else {
                pill_txt.push_str(&format!(" · -{secs_ago}s"));
            }

            cr.set_font_size(11.5);
            if let Ok(ext) = cr.text_extents(&pill_txt) {
                let tw = ext.width() + 14.0;
                let th = 22.0;
                let max_tx = (pad_x + pw - tw - 6.0).max(pad_x + 6.0);
                let tx = (px - tw / 2.0).clamp(pad_x + 6.0, max_tx);
                let ty = if py > pad_y + th + 14.0 {
                    py - th - 10.0
                } else {
                    (py + 10.0).min((pad_y + ph - th - 6.0).max(pad_y + 4.0))
                };
                rounded_rect(cr, tx, ty, tw, th, 5.0);
                cr.set_source_rgba(palette.card_bg.r, palette.card_bg.g, palette.card_bg.b, 0.96);
                let _ = cr.fill_preserve();
                cr.set_source_rgba(color.r, color.g, color.b, 0.75);
                cr.set_line_width(1.0);
                let _ = cr.stroke();

                cr.set_source_rgba(palette.ink.r, palette.ink.g, palette.ink.b, 1.0);
                cr.move_to(tx + 7.0, ty + 15.0);
                let _ = cr.show_text(&pill_txt);
            }
        }
    }

    cr.restore().ok();
}

/// Compact mini sparkline for the Performance left device rail or per-core tiles.
#[allow(clippy::too_many_arguments)]
pub fn draw_mini_sparkline(
    cr: &Context,
    w: f64,
    h: f64,
    samples: &[TimePoint],
    max_val: f64,
    time_win: ChartTimeWindow,
    color: Rgba,
    palette: &Palette,
) {
    if w < 6.0 || h < 6.0 {
        return;
    }
    rounded_rect(cr, 0.5, 0.5, w - 1.0, h - 1.0, 4.0);
    cr.set_source_rgba(
        palette.chart_surface.r,
        palette.chart_surface.g,
        palette.chart_surface.b,
        1.0,
    );
    let _ = cr.fill_preserve();
    cr.set_source_rgba(palette.stroke.r, palette.stroke.g, palette.stroke.b, palette.stroke.a);
    cr.set_line_width(1.0);
    let _ = cr.stroke();

    if samples.len() < 2 {
        return;
    }
    cr.save().ok();
    rounded_rect(cr, 1.0, 1.0, w - 2.0, h - 2.0, 3.5);
    cr.clip();

    let rich = build_chart_points(samples, 1.0, 3.0, w - 2.0, h - 4.0, max_val.max(1e-6), 60, time_win);
    if rich.len() >= 2 {
        let pts: Vec<(f64, f64)> = rich.iter().map(|&(x, y, _)| (x, y)).collect();
        trace_smooth_curve(cr, &pts);
        if let (Some(first), Some(last)) = (pts.first(), pts.last()) {
            cr.line_to(last.0, h - 1.0);
            cr.line_to(first.0, h - 1.0);
            cr.close_path();
            cr.set_source_rgba(color.r, color.g, color.b, 0.22);
            let _ = cr.fill();
        }
        trace_smooth_curve(cr, &pts);
        cr.set_source_rgba(color.r, color.g, color.b, 0.95);
        cr.set_line_width(1.3);
        let _ = cr.stroke();
    }
    cr.restore().ok();
}

/// Draws the time-proportional multi-lane History timeline (CPU, Memory, GPU) with real time ticks,
/// missing-data gaps (> 5 minutes), timestamped selection marker, and hover reading pill!
pub fn draw_history_timeline(
    cr: &Context,
    w: f64,
    h: f64,
    records: &[HistoryRecord],
    selected_ts: Option<i64>,
    hover_x: Option<f64>,
    palette: &Palette,
) {
    if w < 20.0 || h < 30.0 {
        return;
    }
    rounded_rect(cr, 0.5, 0.5, w - 1.0, h - 1.0, 8.0);
    cr.set_source_rgba(
        palette.chart_surface.r,
        palette.chart_surface.g,
        palette.chart_surface.b,
        1.0,
    );
    let _ = cr.fill_preserve();
    cr.set_source_rgba(palette.stroke.r, palette.stroke.g, palette.stroke.b, palette.stroke.a);
    cr.set_line_width(1.0);
    let _ = cr.stroke();

    if records.len() < 2 {
        cr.select_font_face(UI_FONT, gtk::cairo::FontSlant::Normal, gtk::cairo::FontWeight::Normal);
        cr.set_font_size(12.5);
        cr.set_source_rgba(palette.ink_muted.r, palette.ink_muted.g, palette.ink_muted.b, 1.0);
        let msg = "Recording live history every 15 seconds — stay open or keep the background recorder active to build 30-day history.";
        cr.move_to(20.0, h / 2.0);
        let _ = cr.show_text(msg);
        return;
    }

    let min_ts = records.first().unwrap().ts;
    let max_ts = records.last().unwrap().ts.max(min_ts + 1);
    let span_ts = (max_ts - min_ts) as f64;
    let left_x = 14.0;
    let plot_w = (w - 28.0).max(20.0);
    let axis_h = 22.0;
    let lane_h = ((h - axis_h - 10.0) / 3.0).max(24.0);

    let ts_to_x = |ts: i64| -> f64 { left_x + ((ts - min_ts) as f64 / span_ts).clamp(0.0, 1.0) * plot_w };

    // Time ticks & faint vertical grid lines
    cr.select_font_face(UI_FONT, gtk::cairo::FontSlant::Normal, gtk::cairo::FontWeight::Normal);
    cr.set_font_size(10.8);
    let ticks = 6usize;
    for t in 0..=ticks {
        let frac = t as f64 / ticks as f64;
        let x = left_x + frac * plot_w;
        let ts = min_ts + (span_ts * frac).round() as i64;
        let label = Local
            .timestamp_opt(ts, 0)
            .single()
            .map(|d| {
                if span_ts > 86_400.0 {
                    d.format("%b %d %H:%M").to_string()
                } else {
                    d.format("%H:%M").to_string()
                }
            })
            .unwrap_or_default();

        if t > 0 && t < ticks {
            cr.set_source_rgba(palette.stroke.r, palette.stroke.g, palette.stroke.b, palette.stroke.a * 0.7);
            cr.set_line_width(1.0);
            cr.move_to(x.round() + 0.5, 6.0);
            cr.line_to(x.round() + 0.5, h - axis_h);
            let _ = cr.stroke();
        }

        cr.set_source_rgba(palette.ink_faint.r, palette.ink_faint.g, palette.ink_faint.b, 1.0);
        if let Ok(ext) = cr.text_extents(&label) {
            let lx = (x - ext.width() / 2.0).clamp(10.0, (w - ext.width() - 10.0).max(10.0));
            cr.move_to(lx, h - 6.0);
            let _ = cr.show_text(&label);
        }
    }

    let lanes: [(&str, Rgba, Vec<(i64, Option<f64>)>); 3] = [
        (
            "CPU %",
            palette.cpu,
            records.iter().map(|r| (r.ts, Some(r.cpu_pct as f64))).collect(),
        ),
        (
            "Memory %",
            palette.mem,
            records.iter().map(|r| (r.ts, Some(r.mem_pct as f64))).collect(),
        ),
        (
            "GPU %",
            palette.gpu,
            records
                .iter()
                .map(|r| (r.ts, r.gpu_pct.map(|v| v as f64)))
                .collect(),
        ),
    ];

    let gap_threshold_secs = (span_ts / 40.0).max(300.0) as i64;

    for (idx, (label, color, series)) in lanes.iter().enumerate() {
        let ly = 6.0 + idx as f64 * lane_h;
        if idx > 0 {
            cr.set_source_rgba(palette.stroke.r, palette.stroke.g, palette.stroke.b, palette.stroke.a);
            cr.set_line_width(1.0);
            cr.move_to(left_x, ly);
            cr.line_to(left_x + plot_w, ly);
            let _ = cr.stroke();
        }

        // Split into contiguous segments separated by real recording gaps OR unavailable (`None`) values!
        let mut seg: Vec<(f64, f64)> = Vec::new();
        let mut any_valid = false;
        let draw_seg = |cr: &Context, pts: &[(f64, f64)]| {
            if pts.len() < 2 {
                return;
            }
            trace_smooth_curve(cr, pts);
            if let (Some(f), Some(l)) = (pts.first(), pts.last()) {
                cr.line_to(l.0, ly + lane_h - 4.0);
                cr.line_to(f.0, ly + lane_h - 4.0);
                cr.close_path();
                cr.set_source_rgba(color.r, color.g, color.b, 0.18);
                let _ = cr.fill();
            }
            trace_smooth_curve(cr, pts);
            cr.set_source_rgba(color.r, color.g, color.b, 0.95);
            cr.set_line_width(1.55);
            let _ = cr.stroke();
        };

        let mut prev_ts: Option<i64> = None;
        for &(ts, val_opt) in series {
            let Some(val) = val_opt else {
                draw_seg(cr, &seg);
                seg.clear();
                prev_ts = None;
                continue;
            };
            any_valid = true;
            if let Some(pt) = prev_ts {
                if ts - pt > gap_threshold_secs {
                    draw_seg(cr, &seg);
                    seg.clear();
                }
            }
            let x = ts_to_x(ts);
            let y = ly + 16.0 + (lane_h - 22.0) * (1.0 - (val / 100.0).clamp(0.0, 1.0));
            seg.push((x, y));
            prev_ts = Some(ts);
        }
        draw_seg(cr, &seg);

        if !any_valid {
            cr.set_font_size(11.0);
            cr.set_source_rgba(palette.ink_faint.r, palette.ink_faint.g, palette.ink_faint.b, 1.0);
            cr.move_to(left_x + 64.0, ly + lane_h * 0.55);
            let _ = cr.show_text("Telemetry unavailable on this GPU");
        }

        cr.set_font_size(11.0);
        cr.set_source_rgba(color.r, color.g, color.b, 1.0);
        cr.move_to(left_x + 2.0, ly + 13.0);
        let _ = cr.show_text(label);

        cr.set_source_rgba(palette.ink_faint.r, palette.ink_faint.g, palette.ink_faint.b, 1.0);
        if let Ok(ext) = cr.text_extents("100%") {
            cr.move_to((left_x + plot_w - ext.width() - 2.0).max(left_x + 40.0), ly + 13.0);
            let _ = cr.show_text("100%");
        }
    }

    // Selected timestamp marker
    if let Some(sts) = selected_ts {
        let x = ts_to_x(sts);
        cr.set_source_rgba(palette.accent.r, palette.accent.g, palette.accent.b, 0.92);
        cr.set_line_width(1.7);
        cr.move_to(x, 4.0);
        cr.line_to(x, h - axis_h);
        let _ = cr.stroke();
    }

    // Interactive hover crosshair + full reading pill (with timestamp, Disk & Network!)
    if let Some(hx) = hover_x {
        if hx >= left_x && hx <= left_x + plot_w {
            let target_ts = min_ts + (((hx - left_x) / plot_w).clamp(0.0, 1.0) * span_ts).round() as i64;
            if let Some(rec) = records.iter().min_by_key(|r| (r.ts - target_ts).abs()) {
                let x = ts_to_x(rec.ts);
                cr.set_source_rgba(palette.ink_muted.r, palette.ink_muted.g, palette.ink_muted.b, 0.45);
                cr.set_line_width(1.0);
                cr.move_to(x.round() + 0.5, 4.0);
                cr.line_to(x.round() + 0.5, h - axis_h);
                let _ = cr.stroke();

                let time_str = Local
                    .timestamp_opt(rec.ts, 0)
                    .single()
                    .map(|d| d.format("%H:%M:%S").to_string())
                    .unwrap_or_default();
                let gpu_str = rec
                    .gpu_pct
                    .map(|g| format!("{:.0}%", g))
                    .unwrap_or_else(|| "—".to_string());
                let pill = format!(
                    "{time_str}  ·  CPU {:.0}%  ·  Mem {:.0}%  ·  GPU {gpu_str}  ·  Disk {}  ·  Net {}",
                    rec.cpu_pct,
                    rec.mem_pct,
                    format_rate_nonzero(rec.disk_bps),
                    format_rate_nonzero(rec.net_bps)
                );
                cr.set_font_size(11.0);
                if let Ok(ext) = cr.text_extents(&pill) {
                    let tw = ext.width() + 14.0;
                    let max_tx = (w - tw - 12.0).max(12.0);
                    let tx = (x - tw / 2.0).clamp(12.0, max_tx);
                    rounded_rect(cr, tx, 6.0, tw, 21.0, 5.0);
                    cr.set_source_rgba(palette.card_bg.r, palette.card_bg.g, palette.card_bg.b, 0.96);
                    let _ = cr.fill_preserve();
                    cr.set_source_rgba(palette.accent.r, palette.accent.g, palette.accent.b, 0.75);
                    let _ = cr.stroke();
                    cr.set_source_rgba(palette.ink.r, palette.ink.g, palette.ink.b, 1.0);
                    cr.move_to(tx + 7.0, 20.0);
                    let _ = cr.show_text(&pill);
                }
            }
        }
    }
}

/// Draws the interactive squarified Treemap for Argus's Distribution view!
pub fn draw_treemap(
    cr: &Context,
    rects: &[TreemapRect],
    selected_pid: Option<i32>,
    palette: &Palette,
) {
    let colors = [
        palette.cpu,
        palette.mem,
        palette.disk,
        palette.net,
        palette.gpu,
        palette.accent,
        palette.group_bg,
        palette.group_sys,
    ];

    for r in rects {
        if r.w < 3.0 || r.h < 3.0 {
            continue;
        }
        let c = colors[r.color_index % colors.len()];
        let is_sel = selected_pid.is_some() && selected_pid == r.pid;
        let pad = 2.0;
        let x = r.x + pad;
        let y = r.y + pad;
        let w = (r.w - 2.0 * pad).max(1.0);
        let h = (r.h - 2.0 * pad).max(1.0);

        rounded_rect(cr, x, y, w, h, 5.0);
        cr.set_source_rgba(c.r, c.g, c.b, if is_sel { 0.42 } else { 0.24 });
        let _ = cr.fill_preserve();
        cr.set_source_rgba(c.r, c.g, c.b, if is_sel { 0.95 } else { 0.55 });
        cr.set_line_width(if is_sel { 2.0 } else { 1.0 });
        let _ = cr.stroke();

        if w > 54.0 && h > 28.0 {
            cr.save().ok();
            rounded_rect(cr, x + 3.0, y + 3.0, w - 6.0, h - 6.0, 3.0);
            cr.clip();
            cr.select_font_face(UI_FONT, gtk::cairo::FontSlant::Normal, gtk::cairo::FontWeight::Bold);
            cr.set_font_size(12.0);
            cr.set_source_rgba(palette.ink.r, palette.ink.g, palette.ink.b, 0.95);
            cr.move_to(x + 8.0, y + 19.0);
            let _ = cr.show_text(&r.label);
            if h > 42.0 {
                cr.select_font_face(UI_FONT, gtk::cairo::FontSlant::Normal, gtk::cairo::FontWeight::Normal);
                cr.set_font_size(11.0);
                cr.set_source_rgba(palette.ink_muted.r, palette.ink_muted.g, palette.ink_muted.b, 0.95);
                cr.move_to(x + 8.0, y + 35.0);
                let _ = cr.show_text(&r.sublabel);
            }
            cr.restore().ok();
        }
    }
}

/// Maps timestamped samples into chart coordinates.
/// - In live GUI mode (`time_win.cursor_ms == Some(cursor)`), uses real continuous timestamps so
///   curves scroll fluidly pixel-by-pixel at 60–144 FPS with smooth right-edge interpolation!
/// - In static preview mode (`None`), anchors cleanly to right-edge slots without fabricating zeros.
#[allow(clippy::too_many_arguments)]
fn build_chart_points(
    samples: &[TimePoint],
    x0: f64,
    y0: f64,
    w: f64,
    h: f64,
    max_val: f64,
    slots: usize,
    time_win: ChartTimeWindow,
) -> Vec<(f64, f64, TimePoint)> {
    let n = samples.len();
    if n == 0 {
        return Vec::new();
    }
    let Some(cursor_ms) = time_win.cursor_ms else {
        let denom = slots.max(n).saturating_sub(1).max(1) as f64;
        let offset = slots.saturating_sub(n);
        return samples
            .iter()
            .enumerate()
            .map(|(i, &pt)| {
                let norm = (pt.val / max_val).clamp(0.0, 1.0);
                let x = x0 + ((offset + i) as f64 / denom) * w;
                let y = y0 + h * (1.0 - norm);
                (x, y, pt)
            })
            .collect();
    };

    let win_ms = time_win.window_ms.max(1000.0);
    let left_ts = cursor_ms - win_ms;
    note_chart_speed(w / win_ms);
    let mut out = Vec::with_capacity(n + 2);

    // Keep one sample just left of the left border so the smooth Bézier curve exits cleanly off-edge
    let first_visible = samples
        .iter()
        .position(|p| (p.ts_ms as f64) >= left_ts)
        .unwrap_or(n);
    let start_idx = first_visible.saturating_sub(1);

    let mut prev_pt: Option<TimePoint> = None;
    for &pt in &samples[start_idx..] {
        let t = pt.ts_ms as f64;
        if t <= cursor_ms {
            let x = x0 + w * (1.0 - (cursor_ms - t) / win_ms);
            let y = y0 + h * (1.0 - (pt.val / max_val).clamp(0.0, 1.0));
            out.push((x, y, pt));
            prev_pt = Some(pt);
        } else {
            // Interpolate the live leading tip right at `cursor_ms` so the right border moves smoothly!
            if let Some(p_prev) = prev_pt {
                let dt = (t - p_prev.ts_ms as f64).max(1.0);
                let norm = |v: f64| (v / max_val).clamp(0.0, 1.0);
                note_chart_speed(h * (norm(pt.val) - norm(p_prev.val)).abs() / dt);
                let frac = ((cursor_ms - p_prev.ts_ms as f64) / dt).clamp(0.0, 1.0);
                let interp_val = p_prev.val + (pt.val - p_prev.val) * frac;
                let interp_pt = TimePoint {
                    ts_ms: cursor_ms.round() as i64,
                    val: interp_val,
                };
                let y = y0 + h * (1.0 - (interp_val / max_val).clamp(0.0, 1.0));
                out.push((x0 + w, y, interp_pt));
            }
            break;
        }
    }

    // If cursor is at or slightly past the latest sample (e.g. paused or sample arriving), pin right edge cleanly
    if let Some(&last_s) = samples.last() {
        if (last_s.ts_ms as f64) < cursor_ms && !out.is_empty() {
            let y = y0 + h * (1.0 - (last_s.val / max_val).clamp(0.0, 1.0));
            if out.last().map(|p| (x0 + w - p.0).abs() > 0.25).unwrap_or(false) {
                out.push((
                    x0 + w,
                    y,
                    TimePoint {
                        ts_ms: cursor_ms.round() as i64,
                        val: last_s.val,
                    },
                ));
            }
        }
    }

    out
}

fn trace_smooth_curve(cr: &Context, pts: &[(f64, f64)]) {
    if pts.is_empty() {
        return;
    }
    cr.new_path();
    cr.move_to(pts[0].0, pts[0].1);
    if pts.len() == 2 {
        cr.line_to(pts[1].0, pts[1].1);
        return;
    }
    for i in 0..pts.len() - 1 {
        let p0 = if i == 0 { pts[0] } else { pts[i - 1] };
        let p1 = pts[i];
        let p2 = pts[i + 1];
        let p3 = if i + 2 < pts.len() { pts[i + 2] } else { p2 };

        let dx = (p2.0 - p1.0) / 3.0;
        let m1 = monotone_slope(p0, p1, p2);
        let m2 = monotone_slope(p1, p2, p3);

        let c1x = p1.0 + dx;
        let c1y = p1.1 + m1 * dx;
        let c2x = p2.0 - dx;
        let c2y = p2.1 - m2 * dx;
        cr.curve_to(c1x, c1y, c2x, c2y, p2.0, p2.1);
    }
}

fn monotone_slope(a: (f64, f64), b: (f64, f64), c: (f64, f64)) -> f64 {
    let d1 = if (b.0 - a.0).abs() > 1e-6 {
        (b.1 - a.1) / (b.0 - a.0)
    } else {
        0.0
    };
    let d2 = if (c.0 - b.0).abs() > 1e-6 {
        (c.1 - b.1) / (c.0 - b.0)
    } else {
        0.0
    };
    if d1 * d2 <= 0.0 {
        0.0
    } else {
        2.0 * d1 * d2 / (d1 + d2)
    }
}

pub fn rounded_rect(cr: &Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -PI / 2.0, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, PI / 2.0);
    cr.arc(x + r, y + h - r, r, PI / 2.0, PI);
    cr.arc(x + r, y + r, r, PI, 3.0 * PI / 2.0);
    cr.close_path();
}

#[cfg(test)]
mod motion_tests {
    use super::has_moved;

    #[test]
    fn chart_redraws_only_after_half_a_physical_pixel() {
        let slow = 260.0 / 58_000.0; // a KPI card gliding across its one-minute window
        assert!(!has_moved(8.3, slow, 2.0));
        assert!(has_moved(60.0, slow, 2.0));
        // A tall spike moves fast enough to be drawn on every frame.
        assert!(has_moved(8.3, 0.08, 2.0));
        // A chart without any movement never asks for a redraw.
        assert!(!has_moved(60_000.0, 0.0, 2.0));
    }
}
