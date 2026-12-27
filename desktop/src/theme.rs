use egui::Color32;
use image::GenericImageView;

pub const DEFAULT_SEED_RGB: [u8; 3] = [237, 85, 100]; // Morible coral-rose #ED5564

pub const ACCENT_PRESETS: &[(&str, &str, Option<[u8; 3]>)] = &[
    ("dynamic", "Dynamic (Album)", None),
    ("coral", "Morible Coral", Some([237, 85, 100])),
    ("emerald", "Emerald", Some([52, 211, 153])),
    ("sky", "Ocean Sky", Some([56, 189, 248])),
    ("amber", "Warm Amber", Some([245, 158, 11])),
    ("violet", "Soft Violet", Some([167, 139, 250])),
    ("rose", "Rose Pink", Some([251, 113, 133])),
];

pub fn resolve_accent_seed(preset: &str, dynamic_seed: [u8; 3], dynamic_enabled: bool) -> [u8; 3] {
    for (id, _, rgb_opt) in ACCENT_PRESETS {
        if *id == preset {
            if let Some(rgb) = rgb_opt {
                return *rgb;
            }
            return if dynamic_enabled {
                dynamic_seed
            } else {
                DEFAULT_SEED_RGB
            };
        }
    }
    if dynamic_enabled {
        dynamic_seed
    } else {
        DEFAULT_SEED_RGB
    }
}

#[derive(Clone, Copy)]
pub struct ThemeTokens {
    pub primary: Color32,
    pub on_primary: Color32,
    pub primary_container: Color32,
    pub on_primary_container: Color32,
    pub secondary_container: Color32,
    pub on_secondary_container: Color32,
    pub surface: Color32,
    pub surface_container_low: Color32,
    pub surface_container: Color32,
    pub surface_container_high: Color32,
    pub surface_container_highest: Color32,
    pub on_surface: Color32,
    pub on_surface_variant: Color32,
    pub outline_variant: Color32,
    pub ok: Color32,
    pub warning: Color32,
    pub error: Color32,
    pub np_grad_top: Color32,
    pub np_grad_bottom: Color32,
}

impl ThemeTokens {
    pub fn from_seed(seed_rgb: [u8; 3], pure_black: bool) -> Self {
        let (h, s, v) = rgb_to_hsv(seed_rgb);
        let primary_rgb = hsv_to_rgb(h, s.max(0.50), v.clamp(0.78, 0.94));
        let container_rgb = hsv_to_rgb(h, (s * 0.65).max(0.28), 0.28);
        let on_container_rgb = hsv_to_rgb(h, 0.35, 0.96);
        let sec_container_rgb = hsv_to_rgb(h, 0.26, 0.22);
        let bg_top_rgb = ensure_comfortable_rgb(seed_rgb, 0.32, 0.17, 0.42);
        let bg_bot_rgb = if pure_black {
            [0, 0, 0]
        } else {
            ensure_comfortable_rgb(seed_rgb, 0.20, 0.08, 0.14)
        };

        let (surface, low, mid, high, highest) = if pure_black {
            (
                Color32::from_rgb(0, 0, 0),
                Color32::from_rgb(9, 9, 11),
                Color32::from_rgb(16, 15, 19),
                Color32::from_rgb(24, 22, 27),
                Color32::from_rgb(33, 30, 37),
            )
        } else {
            (
                Color32::from_rgb(18, 17, 20),
                Color32::from_rgb(23, 21, 25),
                Color32::from_rgb(29, 27, 32),
                Color32::from_rgb(38, 35, 42),
                Color32::from_rgb(47, 43, 52),
            )
        };

        Self {
            primary: Color32::from_rgb(primary_rgb[0], primary_rgb[1], primary_rgb[2]),
            on_primary: Color32::from_rgb(24, 9, 12),
            primary_container: Color32::from_rgb(
                container_rgb[0],
                container_rgb[1],
                container_rgb[2],
            ),
            on_primary_container: Color32::from_rgb(
                on_container_rgb[0],
                on_container_rgb[1],
                on_container_rgb[2],
            ),
            secondary_container: Color32::from_rgb(
                sec_container_rgb[0],
                sec_container_rgb[1],
                sec_container_rgb[2],
            ),
            on_secondary_container: Color32::from_rgb(242, 232, 236),
            surface,
            surface_container_low: low,
            surface_container: mid,
            surface_container_high: high,
            surface_container_highest: highest,
            on_surface: Color32::from_rgb(244, 239, 243),
            on_surface_variant: Color32::from_rgb(182, 173, 180),
            outline_variant: Color32::from_rgba_unmultiplied(255, 255, 255, 22),
            ok: Color32::from_rgb(112, 214, 148),
            warning: Color32::from_rgb(242, 193, 92),
            error: Color32::from_rgb(242, 118, 128),
            np_grad_top: Color32::from_rgb(bg_top_rgb[0], bg_top_rgb[1], bg_top_rgb[2]),
            np_grad_bottom: Color32::from_rgb(bg_bot_rgb[0], bg_bot_rgb[1], bg_bot_rgb[2]),
        }
    }
}

pub fn extract_seed_from_image(img: &image::DynamicImage) -> [u8; 3] {
    let small = img.thumbnail(24, 24);
    let mut best = DEFAULT_SEED_RGB;
    let mut best_score = -1.0_f32;
    for (_, _, p) in small.pixels() {
        let rgb = [p.0[0], p.0[1], p.0[2]];
        let (_, s, v) = rgb_to_hsv(rgb);
        let score = s * (1.0 - (v - 0.60).abs());
        if score > best_score {
            best_score = score;
            best = rgb;
        }
    }
    best
}

pub fn ensure_comfortable_rgb(rgb: [u8; 3], min_sat: f32, min_val: f32, max_val: f32) -> [u8; 3] {
    let (h, s, v) = rgb_to_hsv(rgb);
    hsv_to_rgb(h, s.max(min_sat), v.clamp(min_val, max_val))
}

fn rgb_to_hsv([r, g, b]: [u8; 3]) -> (f32, f32, f32) {
    let rf = r as f32 / 255.0;
    let gf = g as f32 / 255.0;
    let bf = b as f32 / 255.0;
    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let d = max - min;
    let h = if d == 0.0 {
        0.0
    } else if (max - rf).abs() < f32::EPSILON {
        60.0 * (((gf - bf) / d).rem_euclid(6.0))
    } else if (max - gf).abs() < f32::EPSILON {
        60.0 * (((bf - rf) / d) + 2.0)
    } else {
        60.0 * (((rf - gf) / d) + 4.0)
    };
    let s = if max == 0.0 { 0.0 } else { d / max };
    (h, s, max)
}

fn hsv_to_rgb(h: f32, s: f32, v: f32) -> [u8; 3] {
    let c = v * s;
    let x = c * (1.0 - (((h / 60.0) % 2.0) - 1.0).abs());
    let m = v - c;
    let (rf, gf, bf) = if h < 60.0 {
        (c, x, 0.0)
    } else if h < 120.0 {
        (x, c, 0.0)
    } else if h < 180.0 {
        (0.0, c, x)
    } else if h < 240.0 {
        (0.0, x, c)
    } else if h < 300.0 {
        (x, 0.0, c)
    } else {
        (c, 0.0, x)
    };
    [
        ((rf + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((gf + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((bf + m) * 255.0).round().clamp(0.0, 255.0) as u8,
    ]
}
