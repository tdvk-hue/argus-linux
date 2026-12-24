use argus_core::omarchy::{load_omarchy_colors, validate_hex, OmarchyColors};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeMode {
    ArgusDark,
    ArgusLight,
    AutoOmarchy,
}

impl Default for ThemeMode {
    fn default() -> Self {
        Self::AutoOmarchy
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Rgba {
    pub r: f64,
    pub g: f64,
    pub b: f64,
    pub a: f64,
}

impl Rgba {
    pub const fn from_hex(rgb: u32, a: f64) -> Self {
        Self {
            r: ((rgb >> 16) & 0xff) as f64 / 255.0,
            g: ((rgb >> 8) & 0xff) as f64 / 255.0,
            b: (rgb & 0xff) as f64 / 255.0,
            a,
        }
    }

    /// Crash-proof ASCII hex parser (never slices non-ASCII strings).
    pub fn parse_hex(s: &str, fallback: Self) -> Self {
        let Some(valid) = validate_hex(s) else {
            return fallback;
        };
        let Ok(v) = u32::from_str_radix(&valid[1..], 16) else {
            return fallback;
        };
        Self::from_hex(v, 1.0)
    }

    pub fn to_rgb_u8(self) -> (u8, u8, u8) {
        (
            (self.r * 255.0).round().clamp(0.0, 255.0) as u8,
            (self.g * 255.0).round().clamp(0.0, 255.0) as u8,
            (self.b * 255.0).round().clamp(0.0, 255.0) as u8,
        )
    }

    pub fn to_css_hex(self) -> String {
        let (r, g, b) = self.to_rgb_u8();
        format!("#{r:02x}{g:02x}{b:02x}")
    }

    pub fn to_css_rgba(self, alpha: f64) -> String {
        let (r, g, b) = self.to_rgb_u8();
        format!("rgba({r}, {g}, {b}, {alpha:.3})")
    }

    /// W3C WCAG 2.2 relative luminance.
    pub fn relative_luminance(self) -> f64 {
        fn lin(c: f64) -> f64 {
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        }
        0.2126 * lin(self.r) + 0.7152 * lin(self.g) + 0.0722 * lin(self.b)
    }
}

pub fn contrast_ratio(a: Rgba, b: Rgba) -> f64 {
    let la = a.relative_luminance();
    let lb = b.relative_luminance();
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

fn mix(a: Rgba, b: Rgba, t: f64) -> Rgba {
    let t = t.clamp(0.0, 1.0);
    Rgba {
        r: a.r + (b.r - a.r) * t,
        g: a.g + (b.g - a.g) * t,
        b: a.b + (b.b - a.b) * t,
        a: 1.0,
    }
}

/// Ensures `fg` reaches at least `min_ratio` WCAG contrast against `bg` by nudging toward `target_ink`.
pub fn ensure_contrast(fg: Rgba, bg: Rgba, target_ink: Rgba, min_ratio: f64) -> Rgba {
    if contrast_ratio(fg, bg) >= min_ratio {
        return fg;
    }
    for step in 1..=20 {
        let cand = mix(fg, target_ink, step as f64 / 20.0);
        if contrast_ratio(cand, bg) >= min_ratio {
            return cand;
        }
    }
    target_ink
}

/// Picks highest-contrast text color (`#ffffff` vs `#111318`) on a colored button background.
pub fn best_on_color(bg: Rgba) -> Rgba {
    let white = Rgba::from_hex(0xffffff, 1.0);
    let dark = Rgba::from_hex(0x0d1117, 1.0);
    if contrast_ratio(white, bg) >= contrast_ratio(dark, bg) {
        white
    } else {
        dark
    }
}

#[derive(Clone, Debug)]
pub struct Palette {
    pub name: String,
    pub is_dark: bool,
    pub window_bg: Rgba,
    pub card_bg: Rgba,
    pub card_hover: Rgba,
    pub chart_surface: Rgba,
    pub stroke: Rgba,
    pub stroke_strong: Rgba,
    pub ink: Rgba,
    pub ink_muted: Rgba,
    pub ink_faint: Rgba,
    pub accent: Rgba,
    pub on_accent: Rgba,
    pub cpu: Rgba,
    pub mem: Rgba,
    pub disk: Rgba,
    pub net: Rgba,
    pub gpu: Rgba,
    pub temp: Rgba,
    pub danger: Rgba,
    pub on_danger: Rgba,
    pub group_apps: Rgba,
    pub group_bg: Rgba,
    pub group_sys: Rgba,
    pub heat_rgb: (u8, u8, u8),
}

impl Palette {
    /// Exact colors from Ray-lea/Argus `resources/theme.json` ("dark") with WCAG >= 4.5:1 text contrast.
    pub fn argus_dark() -> Self {
        let card_bg = Rgba::from_hex(0x27282b, 1.0);
        let ink = Rgba::from_hex(0xf1f2f6, 1.0);
        let accent = Rgba::from_hex(0x4cc2ff, 1.0);
        let danger = Rgba::from_hex(0xff6a5c, 1.0);
        let ink_muted = ensure_contrast(Rgba::from_hex(0xb2b6c4, 1.0), card_bg, ink, 5.5);
        let ink_faint = ensure_contrast(Rgba::from_hex(0x9398aa, 1.0), card_bg, ink, 4.6);

        Self {
            name: "Argus Dark".to_string(),
            is_dark: true,
            window_bg: Rgba::from_hex(0x202020, 1.0),
            card_bg,
            card_hover: Rgba::from_hex(0x2f3035, 1.0),
            chart_surface: Rgba::from_hex(0x232427, 1.0),
            stroke: Rgba::from_hex(0xffffff, 0.075),
            stroke_strong: Rgba::from_hex(0xffffff, 0.14),
            ink,
            ink_muted,
            ink_faint,
            accent,
            on_accent: best_on_color(accent),
            cpu: Rgba::from_hex(0x46cff4, 1.0),
            mem: Rgba::from_hex(0x9b8cff, 1.0),
            disk: Rgba::from_hex(0xf4b446, 1.0),
            net: Rgba::from_hex(0x4fd18b, 1.0),
            gpu: Rgba::from_hex(0xff7aa8, 1.0),
            temp: Rgba::from_hex(0xff8b66, 1.0),
            danger,
            on_danger: best_on_color(danger),
            group_apps: Rgba::from_hex(0x4cc2ff, 1.0),
            group_bg: Rgba::from_hex(0xf28cb8, 1.0),
            group_sys: Rgba::from_hex(0x9aabbf, 1.0),
            heat_rgb: (244, 170, 60),
        }
    }

    /// Exact colors from Ray-lea/Argus `resources/theme.json` ("light") with WCAG >= 4.5:1 text contrast.
    pub fn argus_light() -> Self {
        let card_bg = Rgba::from_hex(0xfafafb, 1.0);
        let ink = Rgba::from_hex(0x1b1c22, 1.0);
        let accent = Rgba::from_hex(0x0067c0, 1.0);
        let danger = Rgba::from_hex(0xc42b1c, 1.0);
        let ink_muted = ensure_contrast(Rgba::from_hex(0x525666, 1.0), card_bg, ink, 5.5);
        let ink_faint = ensure_contrast(Rgba::from_hex(0x666b7a, 1.0), card_bg, ink, 4.6);

        Self {
            name: "Argus Light".to_string(),
            is_dark: false,
            window_bg: Rgba::from_hex(0xf3f3f3, 1.0),
            card_bg,
            card_hover: Rgba::from_hex(0xeeeeee, 1.0),
            chart_surface: Rgba::from_hex(0xf5f6f8, 1.0),
            stroke: Rgba::from_hex(0x000000, 0.08),
            stroke_strong: Rgba::from_hex(0x000000, 0.14),
            ink,
            ink_muted,
            ink_faint,
            accent,
            on_accent: best_on_color(accent),
            cpu: Rgba::from_hex(0x0a8bbd, 1.0),
            mem: Rgba::from_hex(0x6a52ec, 1.0),
            disk: Rgba::from_hex(0xb87300, 1.0),
            net: Rgba::from_hex(0x1a8a4b, 1.0),
            gpu: Rgba::from_hex(0xc92c63, 1.0),
            temp: Rgba::from_hex(0xc44820, 1.0),
            danger,
            on_danger: best_on_color(danger),
            group_apps: Rgba::from_hex(0x0067c0, 1.0),
            group_bg: Rgba::from_hex(0xb83870, 1.0),
            group_sys: Rgba::from_hex(0x526478, 1.0),
            heat_rgb: (240, 160, 30),
        }
    }

    pub fn from_omarchy(c: &OmarchyColors) -> Self {
        let base = if c.is_dark {
            Self::argus_dark()
        } else {
            Self::argus_light()
        };
        let bg = Rgba::parse_hex(&c.background, base.window_bg);
        let card = lift_color(bg, if c.is_dark { 0.045 } else { -0.025 });
        let hover = lift_color(bg, if c.is_dark { 0.085 } else { -0.05 });
        let surface = lift_color(bg, if c.is_dark { 0.025 } else { -0.015 });
        let ink = Rgba::parse_hex(&c.foreground, base.ink);
        let raw_muted = Rgba::parse_hex(&c.muted, base.ink_muted);

        // Enforce WCAG >= 5.2:1 for secondary text and >= 4.5:1 for faint text on ANY Omarchy theme!
        let ink_muted = ensure_contrast(mix(ink, bg, 0.25), card, ink, 5.2);
        let ink_faint = ensure_contrast(raw_muted, card, ink, 4.6);

        let accent = Rgba::parse_hex(&c.accent, base.accent);
        let disk = Rgba::parse_hex(&c.yellow, base.disk);
        let danger = Rgba::parse_hex(&c.red, base.danger);

        Self {
            name: format!("Omarchy ({})", c.theme_name),
            is_dark: c.is_dark,
            window_bg: bg,
            card_bg: card,
            card_hover: hover,
            chart_surface: surface,
            stroke: base.stroke,
            stroke_strong: base.stroke_strong,
            ink,
            ink_muted,
            ink_faint,
            accent,
            on_accent: best_on_color(accent),
            cpu: Rgba::parse_hex(&c.cyan, base.cpu),
            mem: Rgba::parse_hex(&c.magenta, base.mem),
            disk,
            net: Rgba::parse_hex(&c.green, base.net),
            gpu: Rgba::parse_hex(&c.red, base.gpu),
            temp: disk,
            danger,
            on_danger: best_on_color(danger),
            group_apps: accent,
            group_bg: Rgba::parse_hex(&c.magenta, base.group_bg),
            group_sys: Rgba::parse_hex(&c.blue, base.group_sys),
            heat_rgb: disk.to_rgb_u8(),
        }
    }

    pub fn resolve(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::ArgusDark => Self::argus_dark(),
            ThemeMode::ArgusLight => Self::argus_light(),
            ThemeMode::AutoOmarchy => {
                if let Some(om) = load_omarchy_colors() {
                    Self::from_omarchy(&om)
                } else {
                    Self::argus_dark()
                }
            }
        }
    }
}

fn lift_color(c: Rgba, delta: f64) -> Rgba {
    Rgba {
        r: (c.r + delta).clamp(0.0, 1.0),
        g: (c.g + delta).clamp(0.0, 1.0),
        b: (c.b + delta).clamp(0.0, 1.0),
        a: 1.0,
    }
}

fn alpha_over(fg: Rgba, alpha: f64, bg: Rgba) -> Rgba {
    let a = alpha.clamp(0.0, 1.0);
    Rgba {
        r: fg.r * a + bg.r * (1.0 - a),
        g: fg.g * a + bg.g * (1.0 - a),
        b: fg.b * a + bg.b * (1.0 - a),
        a: 1.0,
    }
}

struct BadgeContrastColors {
    ok_fg: Rgba,
    warn_fg: Rgba,
    danger_fg: Rgba,
    heat_4_ink: Rgba,
    heat_5_ink: Rgba,
    heat_4_alpha: f64,
    heat_5_alpha: f64,
}

fn min_contrast_over(fg: Rgba, bgs: &[Rgba]) -> f64 {
    bgs.iter()
        .map(|&bg| contrast_ratio(fg, bg))
        .fold(f64::INFINITY, f64::min)
}

/// Adjusts `fg` toward white or black until it achieves at least `min_ratio` contrast on EVERY
/// background in `bgs` (card, hover row, AND selected row!).
fn ensure_contrast_all(fg: Rgba, bgs: &[Rgba], min_ratio: f64) -> Rgba {
    if min_contrast_over(fg, bgs) >= min_ratio {
        return fg;
    }
    let white = Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
    let black = Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };
    // Try shifting gently toward white or black, preferring whichever preserves hue closest
    for step in 1..=25 {
        let t = step as f64 / 25.0;
        let toward_w = mix(fg, white, t);
        let toward_b = mix(fg, black, t);
        let cw = min_contrast_over(toward_w, bgs);
        let cb = min_contrast_over(toward_b, bgs);
        if cw >= min_ratio && cb >= min_ratio {
            return if cw >= cb { toward_w } else { toward_b };
        }
        if cw >= min_ratio {
            return toward_w;
        }
        if cb >= min_ratio {
            return toward_b;
        }
    }
    if min_contrast_over(white, bgs) >= min_contrast_over(black, bgs) {
        white
    } else {
        black
    }
}

fn row_state_backgrounds(p: &Palette) -> [Rgba; 3] {
    let hover_ov = if p.is_dark {
        Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }
    } else {
        Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }
    };
    let hover_alpha = if p.is_dark { 0.045 } else { 0.04 };
    let sel_alpha = if p.is_dark { 0.16 } else { 0.13 };
    [
        p.card_bg,
        alpha_over(hover_ov, hover_alpha, p.card_bg),
        alpha_over(p.accent, sel_alpha, p.card_bg),
    ]
}

fn resolve_badge_and_heat_colors(p: &Palette) -> BadgeContrastColors {
    let heat_base = Rgba {
        r: p.heat_rgb.0 as f64 / 255.0,
        g: p.heat_rgb.1 as f64 / 255.0,
        b: p.heat_rgb.2 as f64 / 255.0,
        a: 1.0,
    };
    let bases = row_state_backgrounds(p);
    let ok_bgs = bases.map(|b| alpha_over(p.net, 0.15, b));
    let warn_bgs = bases.map(|b| alpha_over(heat_base, 0.18, b));
    let danger_bgs = bases.map(|b| alpha_over(p.danger, 0.16, b));

    let ok_fg = ensure_contrast_all(p.net, &ok_bgs, 4.7);
    let warn_fg = ensure_contrast_all(p.disk, &warn_bgs, 4.7);
    let danger_fg = ensure_contrast_all(p.danger, &danger_bgs, 4.7);

    let heat_4_alpha = if p.is_dark { 0.21 } else { 0.24 };
    let heat_5_alpha = if p.is_dark { 0.26 } else { 0.30 };
    let h4_bgs = bases.map(|b| alpha_over(heat_base, heat_4_alpha, b));
    let h5_bgs = bases.map(|b| alpha_over(heat_base, heat_5_alpha, b));
    let heat_4_ink = ensure_contrast_all(p.ink, &h4_bgs, 4.7);
    let heat_5_ink = ensure_contrast_all(p.ink, &h5_bgs, 4.7);

    BadgeContrastColors {
        ok_fg,
        warn_fg,
        danger_fg,
        heat_4_ink,
        heat_5_ink,
        heat_4_alpha,
        heat_5_alpha,
    }
}

pub fn generate_css(p: &Palette) -> String {
    let win_bg = p.window_bg.to_css_hex();
    let card_bg = p.card_bg.to_css_hex();
    let card_hover = p.card_hover.to_css_hex();
    let surface = p.chart_surface.to_css_hex();
    let ink = p.ink.to_css_hex();
    let muted = p.ink_muted.to_css_hex();
    let faint = p.ink_faint.to_css_hex();
    let accent = p.accent.to_css_hex();
    let on_accent = p.on_accent.to_css_hex();
    let danger = p.danger.to_css_hex();
    let on_danger = p.on_danger.to_css_hex();
    let cpu = p.cpu.to_css_hex();
    let mem = p.mem.to_css_hex();
    let disk = p.disk.to_css_hex();
    let net = p.net.to_css_hex();
    let gpu = p.gpu.to_css_hex();
    let grp_apps = p.group_apps.to_css_hex();
    let grp_bg = p.group_bg.to_css_hex();
    let grp_sys = p.group_sys.to_css_hex();
    let bc = resolve_badge_and_heat_colors(p);
    let ok_fg = bc.ok_fg.to_css_hex();
    let warn_fg = bc.warn_fg.to_css_hex();
    let danger_fg = bc.danger_fg.to_css_hex();
    let heat_4_ink = bc.heat_4_ink.to_css_hex();
    let heat_5_ink = bc.heat_5_ink.to_css_hex();
    let heat_4_alpha = bc.heat_4_alpha;
    let heat_5_alpha = bc.heat_5_alpha;

    let stroke = if p.is_dark {
        "rgba(255, 255, 255, 0.07)"
    } else {
        "rgba(0, 0, 0, 0.08)"
    };
    let stroke_strong = if p.is_dark {
        "rgba(255, 255, 255, 0.13)"
    } else {
        "rgba(0, 0, 0, 0.14)"
    };
    let row_hover = if p.is_dark {
        "rgba(255, 255, 255, 0.045)"
    } else {
        "rgba(0, 0, 0, 0.04)"
    };
    let row_selected = p.accent.to_css_rgba(if p.is_dark { 0.16 } else { 0.13 });
    let control_bg = if p.is_dark {
        "rgba(255, 255, 255, 0.055)"
    } else {
        "rgba(255, 255, 255, 0.86)"
    };
    let control_hover = if p.is_dark {
        "rgba(255, 255, 255, 0.10)"
    } else {
        "rgba(255, 255, 255, 0.98)"
    };
    let (hr, hg, hb) = p.heat_rgb;

    let tile_cpu_bg = p.cpu.to_css_rgba(0.14);
    let tile_cpu_bd = p.cpu.to_css_rgba(0.28);
    let tile_mem_bg = p.mem.to_css_rgba(0.14);
    let tile_mem_bd = p.mem.to_css_rgba(0.28);
    let tile_disk_bg = p.disk.to_css_rgba(0.14);
    let tile_disk_bd = p.disk.to_css_rgba(0.28);
    let tile_gpu_bg = p.gpu.to_css_rgba(0.14);
    let tile_gpu_bd = p.gpu.to_css_rgba(0.28);
    let tile_net_bg = p.net.to_css_rgba(0.14);
    let tile_net_bd = p.net.to_css_rgba(0.28);
    let tile_sys_bg = p.accent.to_css_rgba(0.14);
    let tile_sys_bd = p.accent.to_css_rgba(0.28);
    let danger_bg = p.danger.to_css_rgba(0.16);
    let danger_bd = p.danger.to_css_rgba(0.48);
    let ok_bg = p.net.to_css_rgba(0.15);
    let ok_bd = p.net.to_css_rgba(0.45);
    let focus_ring = p.accent.to_css_rgba(0.55);

    format!(
        r#"
window.argus-window {{
    background-color: {win_bg};
    color: {ink};
    font-family: system-ui, "Noto Sans", "Cantarell", sans-serif;
    font-size: 13px;
}}

.argus-topbar {{
    background-color: {win_bg};
    padding: 6px 12px 4px 12px;
    min-height: 44px;
}}

.argus-brand {{
    font-size: 14px;
    font-weight: 600;
    color: {ink};
    letter-spacing: -0.01em;
}}

.argus-search-wrap {{
    background-color: {control_bg};
    border: 1px solid {stroke_strong};
    border-radius: 7px;
    padding: 0 8px;
    min-height: 30px;
}}

.argus-search-wrap:focus-within {{
    border-color: {accent};
    box-shadow: 0 0 0 1px {focus_ring};
}}

entry {{
    background-color: {control_bg};
    background-image: none;
    border: 1px solid {stroke_strong};
    border-radius: 7px;
    box-shadow: none;
    color: {ink};
    caret-color: {accent};
    padding: 4px 10px;
    min-height: 32px;
}}

entry:focus-within {{
    border-color: {accent};
}}

entry.argus-search {{
    background: transparent;
    border: none;
    box-shadow: none;
    color: {ink};
    font-size: 12.5px;
    min-height: 28px;
    padding: 0 4px;
}}

.argus-kbd {{
    background-color: {control_bg};
    border: 1px solid {stroke};
    border-radius: 4px;
    padding: 1px 6px;
    font-size: 11px;
    color: {muted};
}}

.argus-nav-bar {{
    padding: 2px 12px 6px 12px;
    border-bottom: 1px solid {stroke};
}}

button.argus-nav-tab {{
    background: transparent;
    background-image: none;
    border: none;
    box-shadow: none;
    border-radius: 6px;
    padding: 6px 10px 7px 10px;
    color: {muted};
    font-weight: 500;
    font-size: 13px;
    min-height: 28px;
}}

button.argus-nav-tab:hover {{
    background-color: {row_hover};
    color: {ink};
}}

button.argus-nav-tab.active {{
    color: {ink};
    font-weight: 600;
    box-shadow: inset 0 -2.5px 0 0 {accent};
    border-radius: 6px 6px 0 0;
}}

button.argus-icon-btn,
menubutton.argus-icon-btn > button {{
    background: transparent;
    background-image: none;
    border: 1px solid transparent;
    box-shadow: none;
    border-radius: 6px;
    padding: 4px 7px;
    min-width: 28px;
    min-height: 28px;
    color: {muted};
}}

button.argus-icon-btn:hover,
menubutton.argus-icon-btn > button:hover {{
    background-color: {control_hover};
    color: {ink};
}}

button.argus-icon-btn.active {{
    background-color: {control_hover};
    border-color: {stroke_strong};
    color: {accent};
}}

button.argus-chev-btn {{
    background: transparent;
    background-image: none;
    border: none;
    box-shadow: none;
    padding: 0 3px;
    min-width: 18px;
    min-height: 20px;
    color: {muted};
}}

button.argus-chev-btn:hover {{
    color: {ink};
}}

button.argus-win-close:hover {{
    background-color: {danger};
    color: {on_danger};
}}

.argus-segmented {{
    background-color: {control_bg};
    border: 1px solid {stroke};
    border-radius: 7px;
    padding: 2px;
}}

.argus-card {{
    background-color: {card_bg};
    border: 1px solid {stroke};
    border-radius: 8px;
}}

.argus-kpi-card {{
    background-color: {card_bg};
    border: 1px solid {stroke};
    border-radius: 8px;
    min-height: 114px;
    transition: background-color 140ms ease, border-color 140ms ease;
}}

.argus-kpi-card:hover {{
    background-color: {card_hover};
    border-color: {stroke_strong};
}}

.argus-table-panel {{
    background-color: {card_bg};
    border: 1px solid {stroke};
    border-radius: 8px;
}}

.argus-table-header {{
    padding: 8px 12px 6px 12px;
    border-bottom: 1px solid {stroke};
    background-color: {surface};
    border-radius: 8px 8px 0 0;
}}

button.argus-col-btn {{
    background: transparent;
    background-image: none;
    border: none;
    box-shadow: none;
    padding: 2px 4px;
    color: {muted};
    font-size: 11.5px;
    font-weight: 500;
}}

button.argus-col-btn:hover {{
    color: {ink};
}}

.argus-col-total {{
    font-size: 14px;
    font-weight: 600;
    color: {ink};
    font-variant-numeric: tabular-nums;
}}

.argus-section-row {{
    padding: 5px 10px;
    background-color: {surface};
    border-top: 1px solid {stroke};
    border-bottom: 1px solid {stroke};
}}

.argus-section-title {{
    font-size: 12.5px;
    font-weight: 600;
    color: {ink};
}}

.argus-section-count {{
    background-color: {control_bg};
    border-radius: 10px;
    padding: 1px 7px;
    font-size: 11px;
    color: {muted};
}}

.argus-dot-apps {{ color: {grp_apps}; }}
.argus-dot-bg {{ color: {grp_bg}; }}
.argus-dot-sys {{ color: {grp_sys}; }}
.argus-dot-cpu {{ color: {cpu}; }}
.argus-dot-mem {{ color: {mem}; }}
.argus-dot-disk {{ color: {disk}; }}
.argus-dot-net {{ color: {net}; }}
.argus-dot-gpu {{ color: {gpu}; }}

.argus-proc-row {{
    padding: 2px 10px;
    min-height: 27px;
    border-bottom: 1px solid {stroke};
}}

.argus-proc-row:hover {{
    background-color: {row_hover};
}}

.argus-proc-row.selected {{
    background-color: {row_selected};
    box-shadow: inset 3px 0 0 0 {accent};
}}

.argus-proc-name {{
    font-weight: 500;
    color: {ink};
    font-size: 12.8px;
}}

.argus-proc-sub {{
    color: {faint};
    font-size: 11.5px;
}}

.argus-child-count {{
    background-color: {control_bg};
    border-radius: 9px;
    padding: 0 6px;
    font-size: 11px;
    color: {muted};
}}

.argus-badge {{
    background-color: {control_bg};
    border: 1px solid {stroke};
    border-radius: 4px;
    padding: 0 5px;
    font-size: 10.5px;
    color: {muted};
}}

.argus-badge-warn {{
    background-color: rgba({hr}, {hg}, {hb}, 0.18);
    border: 1px solid rgba({hr}, {hg}, {hb}, 0.45);
    border-radius: 4px;
    padding: 0 5px;
    font-size: 10.5px;
    color: {warn_fg};
}}

.argus-badge-danger {{
    background-color: {danger_bg};
    border: 1px solid {danger_bd};
    border-radius: 4px;
    padding: 0 5px;
    font-size: 10.5px;
    color: {danger_fg};
}}

.argus-badge-ok {{
    background-color: {ok_bg};
    border: 1px solid {ok_bd};
    border-radius: 4px;
    padding: 0 5px;
    font-size: 10.5px;
    color: {ok_fg};
}}

.argus-num {{
    font-variant-numeric: tabular-nums;
    font-size: 12.5px;
    color: {ink};
    padding: 3px 6px;
    border-radius: 4px;
}}

.argus-num-dim {{
    font-variant-numeric: tabular-nums;
    font-size: 12.5px;
    color: {faint};
    padding: 3px 6px;
}}

.heat-1 {{ background-color: rgba({hr}, {hg}, {hb}, 0.07); }}
.heat-2 {{ background-color: rgba({hr}, {hg}, {hb}, 0.12); }}
.heat-3 {{ background-color: rgba({hr}, {hg}, {hb}, 0.17); }}
.heat-4 {{ background-color: rgba({hr}, {hg}, {hb}, {heat_4_alpha:.2}); color: {heat_4_ink}; }}
.heat-5 {{ background-color: rgba({hr}, {hg}, {hb}, {heat_5_alpha:.2}); color: {heat_5_ink}; font-weight: 600; }}

.argus-inspector {{
    background-color: {card_bg};
    border: 1px solid {stroke};
    border-radius: 8px;
    padding: 12px 14px;
}}

.argus-inspector-title {{
    font-size: 16.5px;
    font-weight: 600;
    color: {ink};
}}

.argus-tip-card {{
    background-color: {surface};
    border: 1px solid {stroke};
    border-radius: 7px;
    padding: 8px 10px;
}}

.argus-hw-row {{
    padding: 6px 6px;
    border-radius: 6px;
}}

.argus-hw-row:hover {{
    background-color: {row_hover};
}}

.argus-hw-icon {{
    background-color: {control_bg};
    border: 1px solid {stroke};
    border-radius: 7px;
    min-width: 32px;
    min-height: 32px;
    padding: 0;
}}

.argus-hw-icon-cpu {{ background-color: {tile_cpu_bg}; border-color: {tile_cpu_bd}; }}
.argus-hw-icon-mem {{ background-color: {tile_mem_bg}; border-color: {tile_mem_bd}; }}
.argus-hw-icon-disk {{ background-color: {tile_disk_bg}; border-color: {tile_disk_bd}; }}
.argus-hw-icon-gpu {{ background-color: {tile_gpu_bg}; border-color: {tile_gpu_bd}; }}
.argus-hw-icon-net {{ background-color: {tile_net_bg}; border-color: {tile_net_bd}; }}
.argus-hw-icon-sys {{ background-color: {tile_sys_bg}; border-color: {tile_sys_bd}; }}

.argus-muted {{
    color: {muted};
    font-size: 12px;
}}

.argus-faint {{
    color: {faint};
    font-size: 11.5px;
}}

.argus-mono {{
    font-family: "JetBrains Mono", "Cascadia Mono", "Fira Code", monospace;
    font-size: 11.8px;
}}

.argus-page-title {{
    font-size: 21px;
    font-weight: 600;
    color: {ink};
}}

button.argus-btn {{
    background-color: {control_bg};
    background-image: none;
    border: 1px solid {stroke_strong};
    box-shadow: none;
    border-radius: 6px;
    padding: 5px 11px;
    color: {ink};
    font-size: 12.2px;
    font-weight: 500;
}}

button.argus-btn:hover {{
    background-color: {control_hover};
}}

button.argus-btn-accent {{
    background-color: {accent};
    background-image: none;
    border: 1px solid {accent};
    box-shadow: none;
    border-radius: 6px;
    padding: 5px 12px;
    color: {on_accent};
    font-size: 12.2px;
    font-weight: 600;
}}

button.argus-btn-danger {{
    background-color: {danger_bg};
    background-image: none;
    border: 1px solid {danger_bd};
    box-shadow: none;
    border-radius: 6px;
    padding: 5px 11px;
    color: {danger_fg};
    font-size: 12.2px;
    font-weight: 600;
}}

button.argus-btn-danger:hover {{
    background-color: {danger};
    color: {on_danger};
}}

.argus-rail-item {{
    background-color: transparent;
    border: 1px solid transparent;
    border-radius: 7px;
    padding: 7px 9px;
}}

.argus-rail-item:hover {{
    background-color: {row_hover};
}}

.argus-rail-item.selected {{
    background-color: {control_bg};
    border-color: {stroke_strong};
    box-shadow: inset 3px 0 0 0 {accent};
}}

.argus-statusbar {{
    background-color: {surface};
    border-top: 1px solid {stroke};
    padding: 5px 14px;
    min-height: 28px;
    font-size: 11.5px;
    color: {muted};
}}

.argus-toast {{
    background-color: {card_hover};
    border: 1px solid {accent};
    border-radius: 7px;
    padding: 4px 10px;
    color: {ink};
    font-size: 12px;
}}

textview.argus-logview {{
    background-color: {surface};
    color: {ink};
    font-family: "JetBrains Mono", "Cascadia Mono", monospace;
    font-size: 11.5px;
    padding: 8px;
}}

textview.argus-logview text {{
    background-color: {surface};
    color: {ink};
}}

scrollbar slider {{
    min-width: 6px;
    min-height: 6px;
    border-radius: 99px;
    background-color: {stroke_strong};
}}

listview.argus-listview {{
    background: transparent;
    color: {ink};
    outline: none;
}}

listview.argus-listview > row,
listview.argus-listview > row:hover,
listview.argus-listview > row:focus,
listview.argus-listview > row:focus-visible,
listview.argus-listview > row:selected {{
    padding: 0;
    margin: 0;
    background: transparent;
    background-color: transparent;
    outline: none;
    box-shadow: none;
}}

popover.argus-popover > contents {{
    background-color: {card_bg};
    border: 1px solid {stroke_strong};
    border-radius: 8px;
    padding: 6px;
    color: {ink};
    box-shadow: 0 8px 24px rgba(0, 0, 0, 0.45);
}}

button.argus-menu-item {{
    background: transparent;
    background-image: none;
    border: none;
    box-shadow: none;
    border-radius: 5px;
    padding: 5px 10px;
    color: {ink};
    font-size: 12.2px;
    font-weight: 400;
}}

button.argus-menu-item:hover {{
    background-color: {control_hover};
}}

button.argus-menu-item-danger {{
    color: {danger};
    font-weight: 500;
}}

button.argus-core-chip {{
    background-color: {control_bg};
    background-image: none;
    border: 1px solid {stroke};
    box-shadow: none;
    border-radius: 4px;
    padding: 2px 5px;
    min-width: 28px;
    min-height: 22px;
    font-size: 11px;
    color: {muted};
}}

button.argus-core-chip.active {{
    background-color: {tile_sys_bg};
    border-color: {accent};
    color: {ink};
    font-weight: 600;
}}

window.argus-dialog {{
    background-color: {card_bg};
    border: 1px solid {stroke_strong};
    border-radius: 10px;
    color: {ink};
}}

.argus-dropzone {{
    background-color: {surface};
    border: 1.5px dashed {stroke_strong};
    border-radius: 10px;
    padding: 22px 18px;
}}
"#
    )
}

pub fn heat_class(alpha: f64) -> Option<&'static str> {
    if alpha <= 0.01 {
        None
    } else if alpha < 0.09 {
        Some("heat-1")
    } else if alpha < 0.16 {
        Some("heat-2")
    } else if alpha < 0.23 {
        Some("heat-3")
    } else if alpha < 0.30 {
        Some("heat-4")
    } else {
        Some("heat-5")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use argus_core::omarchy::parse_omarchy_toml;

    #[test]
    fn contrast_holds_across_all_palettes_including_tokyo_night() {
        let tokyo_toml = r##"
accent = "#7aa2f7"
background = "#1a1b26"
foreground = "#a9b1d6"
color1 = "#f7768e"
color2 = "#9ece6a"
color3 = "#e0af68"
color4 = "#7aa2f7"
color5 = "#ad8ee6"
color6 = "#449dab"
color8 = "#444b6a"
"##;
        let om = parse_omarchy_toml(tokyo_toml, "Tokyo Night");
        for pal in [
            Palette::argus_dark(),
            Palette::argus_light(),
            Palette::from_omarchy(&om),
        ] {
            let bc = resolve_badge_and_heat_colors(&pal);
            let heat_base = Rgba {
                r: pal.heat_rgb.0 as f64 / 255.0,
                g: pal.heat_rgb.1 as f64 / 255.0,
                b: pal.heat_rgb.2 as f64 / 255.0,
                a: 1.0,
            };
            let bases = row_state_backgrounds(&pal);
            let state_names = ["card", "hover", "selected"];

            for (label, ratio, min_ratio) in [
                ("ink on card_bg", contrast_ratio(pal.ink, pal.card_bg), 7.0),
                ("ink_muted on card_bg", contrast_ratio(pal.ink_muted, pal.card_bg), 4.5),
                ("ink_faint on card_bg", contrast_ratio(pal.ink_faint, pal.card_bg), 4.5),
                ("on_accent on accent", contrast_ratio(pal.on_accent, pal.accent), 4.5),
                ("on_danger on danger", contrast_ratio(pal.on_danger, pal.danger), 4.5),
            ] {
                assert!(
                    ratio >= min_ratio,
                    "{}: {label} contrast {ratio:.2} < {min_ratio:.1}",
                    pal.name
                );
            }

            // Check EVERY badge, danger button, heat-4, and heat-5 on card, hover, AND selected rows!
            for (b_idx, &base) in bases.iter().enumerate() {
                let sname = state_names[b_idx];
                let ok_comp = alpha_over(pal.net, 0.15, base);
                let warn_comp = alpha_over(heat_base, 0.18, base);
                let danger_comp = alpha_over(pal.danger, 0.16, base);
                let heat4_comp = alpha_over(heat_base, bc.heat_4_alpha, base);
                let heat5_comp = alpha_over(heat_base, bc.heat_5_alpha, base);
                for (label, ratio) in [
                    ("ok_fg on ok_bg", contrast_ratio(bc.ok_fg, ok_comp)),
                    ("warn_fg on warn_bg", contrast_ratio(bc.warn_fg, warn_comp)),
                    ("danger_fg on danger_bg", contrast_ratio(bc.danger_fg, danger_comp)),
                    ("heat_4_ink on heat_4_bg", contrast_ratio(bc.heat_4_ink, heat4_comp)),
                    ("heat_5_ink on heat_5_bg", contrast_ratio(bc.heat_5_ink, heat5_comp)),
                ] {
                    assert!(
                        ratio >= 4.5,
                        "{} ({sname}): {label} contrast {ratio:.2} < 4.5",
                        pal.name
                    );
                }
            }
        }
    }
}
