//! Material 3 Expressive (ColorSpec 2025) HCT dynamic color scheme generator.
//!
//! Ported from google/material-color-utilities (CAM16, HCT solver, WCAG contrast
//! curves, ToneDeltaPair, and ColorSpec 2025 tonal spot surface ramp).

use std::f64::consts::{PI, TAU};
use std::sync::LazyLock;

use gpui::{Hsla, Rgba};

const SRGB_TO_XYZ: [[f64; 3]; 3] = [
    [0.41233895, 0.35762064, 0.18051042],
    [0.2126, 0.7152, 0.0722],
    [0.01932141, 0.11916382, 0.95034478],
];

const SCALED_DISCOUNT_FROM_LINRGB: [[f64; 3]; 3] = [
    [0.001200833568784504, 0.002389694492170889, 0.0002795742885861124],
    [0.0005891086651375999, 0.0029785502573438758, 0.0003270666104008398],
    [0.00010146692491640572, 0.0005364214359186694, 0.0032979401770712076],
];

const LINRGB_FROM_SCALED_DISCOUNT: [[f64; 3]; 3] = [
    [1373.2198709594231, -1100.4251190754821, -7.278681089101213],
    [-271.815969077903, 559.6580465940733, -32.46047482791194],
    [1.9622899599665666, -57.173814538844006, 308.7233197812385],
];

const Y_FROM_LINRGB: [f64; 3] = [0.2126, 0.7152, 0.0722];
const WHITE_POINT_D65: [f64; 3] = [95.047, 100.0, 108.883];

#[derive(Clone, Copy)]
struct ViewingConditions {
    n: f64,
    aw: f64,
    nbb: f64,
    ncb: f64,
    c: f64,
    nc: f64,
    rgb_d: [f64; 3],
    fl: f64,
    z: f64,
    t_inner_coeff: f64,
}

static VC: LazyLock<ViewingConditions> = LazyLock::new(|| {
    let xyz = WHITE_POINT_D65;
    let adapting_lum = (200.0 / PI) * y_from_lstar(50.0) / 100.0;
    let r_w = xyz[0] * 0.401288 + xyz[1] * 0.650173 + xyz[2] * -0.051461;
    let g_w = xyz[0] * -0.250268 + xyz[1] * 1.204414 + xyz[2] * 0.045854;
    let b_w = xyz[0] * -0.002079 + xyz[1] * 0.048952 + xyz[2] * 0.953127;
    let f = 1.0;
    let c = 0.69;
    let d = (f * (1.0 - (1.0 / 3.6) * ((-adapting_lum - 42.0) / 92.0).exp())).clamp(0.0, 1.0);
    let rgb_d = [
        d * (100.0 / r_w) + 1.0 - d,
        d * (100.0 / g_w) + 1.0 - d,
        d * (100.0 / b_w) + 1.0 - d,
    ];
    let k = 1.0 / (5.0 * adapting_lum + 1.0);
    let k4 = k * k * k * k;
    let k4_f = 1.0 - k4;
    let fl = k4 * adapting_lum + 0.1 * k4_f * k4_f * (5.0 * adapting_lum).cbrt();
    let n = y_from_lstar(50.0) / xyz[1];
    let z = 1.48 + n.sqrt();
    let nbb = 0.725 / n.powf(0.2);
    let raf = [
        ((fl * rgb_d[0] * r_w) / 100.0).powf(0.42),
        ((fl * rgb_d[1] * g_w) / 100.0).powf(0.42),
        ((fl * rgb_d[2] * b_w) / 100.0).powf(0.42),
    ];
    let ra = [
        (400.0 * raf[0]) / (raf[0] + 27.13),
        (400.0 * raf[1]) / (raf[1] + 27.13),
        (400.0 * raf[2]) / (raf[2] + 27.13),
    ];
    let aw = (2.0 * ra[0] + ra[1] + 0.05 * ra[2]) * nbb;
    let t_inner_coeff = 1.0 / (1.64 - 0.29f64.powf(n)).powf(0.73);
    ViewingConditions { n, aw, nbb, ncb: nbb, c, nc: f, rgb_d, fl, z, t_inner_coeff }
});

static CRITICAL_PLANES: LazyLock<[f64; 255]> = LazyLock::new(|| {
    std::array::from_fn(|i| {
        let s = (i as f64 + 0.5) / 255.0;
        if s <= 0.040449936 {
            (s / 12.92) * 100.0
        } else {
            ((s + 0.055) / 1.055).powf(2.4) * 100.0
        }
    })
});

#[derive(Clone, Copy, Debug)]
pub struct Hct {
    pub hue: f64,
    pub chroma: f64,
    pub tone: f64,
}

#[derive(Clone, Copy, Debug)]
pub struct Scheme {
    pub hue: f32,
    pub primary: Hsla,
    pub on_primary: Hsla,
    pub secondary_container: Hsla,
    pub on_secondary_container: Hsla,
    pub error: Hsla,
    pub surface: Hsla,
    pub on_surface: Hsla,
    pub on_surface_variant: Hsla,
    pub surface_container_low: Hsla,
    pub surface_container: Hsla,
    pub surface_container_high: Hsla,
    pub surface_container_highest: Hsla,
    pub outline: Hsla,
    pub outline_variant: Hsla,
}

/// Default Material violet seed when no artwork or custom accent/hue is active.
pub const DEFAULT_HUE: f64 = 294.0;
pub const DEFAULT_CHROMA: f64 = 48.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Variant {
    #[default]
    TonalSpot,
    Expressive,
    Vibrant,
    Neutral,
    Monochrome,
    Fidelity,
}

impl Variant {
    pub const ALL: [Self; 6] = [
        Self::TonalSpot,
        Self::Expressive,
        Self::Vibrant,
        Self::Neutral,
        Self::Monochrome,
        Self::Fidelity,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::TonalSpot => "tonal_spot",
            Self::Expressive => "expressive",
            Self::Vibrant => "vibrant",
            Self::Neutral => "neutral",
            Self::Monochrome => "monochrome",
            Self::Fidelity => "fidelity",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::TonalSpot => "Tonal Spot",
            Self::Expressive => "Expressive",
            Self::Vibrant => "Vibrant",
            Self::Neutral => "Neutral",
            Self::Monochrome => "Monochrome",
            Self::Fidelity => "Fidelity",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "tonal_spot" => Some(Self::TonalSpot),
            "expressive" => Some(Self::Expressive),
            "vibrant" => Some(Self::Vibrant),
            "neutral" => Some(Self::Neutral),
            "monochrome" => Some(Self::Monochrome),
            "fidelity" => Some(Self::Fidelity),
            _ => None,
        }
    }
}

const EXPR_HUES: [f64; 9] = [0.0, 21.0, 51.0, 121.0, 151.0, 191.0, 271.0, 321.0, 360.0];
const EXPR_SEC_ROT: [f64; 9] = [45.0, 95.0, 45.0, 20.0, 45.0, 90.0, 45.0, 45.0, 45.0];
const VIB_HUES: [f64; 9] = [0.0, 41.0, 61.0, 101.0, 131.0, 181.0, 251.0, 301.0, 360.0];
const VIB_SEC_ROT: [f64; 9] = [18.0, 15.0, 10.0, 12.0, 15.0, 18.0, 15.0, 12.0, 12.0];

fn rotated_hue(source_hue: f64, hues: &[f64], rotations: &[f64]) -> f64 {
    for i in 0..hues.len() - 1 {
        if source_hue >= hues[i] && source_hue < hues[i + 1] {
            return sanitize_degrees(source_hue + rotations[i]);
        }
    }
    sanitize_degrees(source_hue)
}

fn sanitize_degrees(degrees: f64) -> f64 {
    degrees.rem_euclid(360.0)
}

fn sanitize_radians(angle: f64) -> f64 {
    (angle + PI * 8.0).rem_euclid(TAU)
}

fn mat_mul(v: [f64; 3], m: [[f64; 3]; 3]) -> [f64; 3] {
    [
        v[0] * m[0][0] + v[1] * m[0][1] + v[2] * m[0][2],
        v[0] * m[1][0] + v[1] * m[1][1] + v[2] * m[1][2],
        v[0] * m[2][0] + v[1] * m[2][1] + v[2] * m[2][2],
    ]
}

fn lab_f(t: f64) -> f64 {
    const E: f64 = 216.0 / 24389.0;
    const KAPPA: f64 = 24389.0 / 27.0;
    if t > E {
        t.cbrt()
    } else {
        (KAPPA * t + 16.0) / 116.0
    }
}

fn lab_invf(ft: f64) -> f64 {
    const E: f64 = 216.0 / 24389.0;
    const KAPPA: f64 = 24389.0 / 27.0;
    let ft3 = ft * ft * ft;
    if ft3 > E {
        ft3
    } else {
        (116.0 * ft - 16.0) / KAPPA
    }
}

fn y_from_lstar(lstar: f64) -> f64 {
    100.0 * lab_invf((lstar + 16.0) / 116.0)
}

fn lstar_from_y(y: f64) -> f64 {
    lab_f(y / 100.0) * 116.0 - 16.0
}

fn linearize_norm(norm: f64) -> f64 {
    if norm <= 0.040449936 {
        (norm / 12.92) * 100.0
    } else {
        ((norm + 0.055) / 1.055).powf(2.4) * 100.0
    }
}

fn true_delinearized(component: f64) -> f64 {
    let norm = component / 100.0;
    let delin = if norm <= 0.0031308 {
        norm * 12.92
    } else {
        1.055 * norm.powf(1.0 / 2.4) - 0.055
    };
    delin * 255.0
}

fn delinearized(component: f64) -> u8 {
    true_delinearized(component).round().clamp(0.0, 255.0) as u8
}

fn rgb_from_linrgb(lin: [f64; 3]) -> [u8; 3] {
    [delinearized(lin[0]), delinearized(lin[1]), delinearized(lin[2])]
}

fn rgb_from_lstar(lstar: f64) -> [u8; 3] {
    let c = delinearized(y_from_lstar(lstar));
    [c, c, c]
}

fn hsla_from_rgb([r, g, b]: [u8; 3]) -> Hsla {
    Rgba { r: r as f32 / 255.0, g: g as f32 / 255.0, b: b as f32 / 255.0, a: 1.0 }.into()
}

pub fn hct_from_rgb([r, g, b]: [f32; 3]) -> Hct {
    let vc = &*VC;
    let lin = [linearize_norm(r as f64), linearize_norm(g as f64), linearize_norm(b as f64)];
    let xyz = mat_mul(lin, SRGB_TO_XYZ);
    let tone = 116.0 * lab_f(xyz[1] / 100.0) - 16.0;

    let r_c = 0.401288 * xyz[0] + 0.650173 * xyz[1] - 0.051461 * xyz[2];
    let g_c = -0.250268 * xyz[0] + 1.204414 * xyz[1] + 0.045854 * xyz[2];
    let b_c = -0.002079 * xyz[0] + 0.048952 * xyz[1] + 0.953127 * xyz[2];

    let r_d = vc.rgb_d[0] * r_c;
    let g_d = vc.rgb_d[1] * g_c;
    let b_d = vc.rgb_d[2] * b_c;

    let adapt = |d: f64| {
        let af = ((vc.fl * d.abs()) / 100.0).powf(0.42);
        d.signum() * 400.0 * af / (af + 27.13)
    };
    let (r_a, g_a, b_a) = (adapt(r_d), adapt(g_d), adapt(b_d));

    let a_val = (11.0 * r_a - 12.0 * g_a + b_a) / 11.0;
    let b_val = (r_a + g_a - 2.0 * b_a) / 9.0;
    let u_val = (20.0 * r_a + 20.0 * g_a + 21.0 * b_a) / 20.0;
    let p2 = (40.0 * r_a + 20.0 * g_a + b_a) / 20.0;

    let hue = sanitize_degrees(b_val.atan2(a_val).to_degrees());
    let ac = p2 * vc.nbb;
    let j = 100.0 * (ac / vc.aw).powf(vc.c * vc.z);
    let hue_prime = if hue < 20.14 { hue + 360.0 } else { hue };
    let e_hue = 0.25 * ((hue_prime * PI / 180.0 + 2.0).cos() + 3.8);
    let p1 = (50000.0 / 13.0) * e_hue * vc.nc * vc.ncb;
    let t = (p1 * a_val.hypot(b_val)) / (u_val + 0.305);
    let alpha = t.powf(0.9) * (1.64 - 0.29f64.powf(vc.n)).powf(0.73);
    let chroma = alpha * (j / 100.0).sqrt();

    Hct { hue, chroma, tone }
}

fn chromatic_adaptation(component: f64) -> f64 {
    let af = component.abs().powf(0.42);
    component.signum() * 400.0 * af / (af + 27.13)
}

fn inverse_chromatic_adaptation(adapted: f64) -> f64 {
    let abs = adapted.abs();
    let base = (27.13 * abs / (400.0 - abs)).max(0.0);
    adapted.signum() * base.powf(1.0 / 0.42)
}

fn hue_of(linrgb: [f64; 3]) -> f64 {
    let sd = mat_mul(linrgb, SCALED_DISCOUNT_FROM_LINRGB);
    let r_a = chromatic_adaptation(sd[0]);
    let g_a = chromatic_adaptation(sd[1]);
    let b_a = chromatic_adaptation(sd[2]);
    let a_val = (11.0 * r_a - 12.0 * g_a + b_a) / 11.0;
    let b_val = (r_a + g_a - 2.0 * b_a) / 9.0;
    b_val.atan2(a_val)
}

fn are_in_cyclic_order(a_rad: f64, b_rad: f64, c_rad: f64) -> bool {
    sanitize_radians(b_rad - a_rad) < sanitize_radians(c_rad - a_rad)
}

fn set_coordinate(source: [f64; 3], coord: f64, target: [f64; 3], axis: usize) -> [f64; 3] {
    let t = (coord - source[axis]) / (target[axis] - source[axis]);
    [
        source[0] + (target[0] - source[0]) * t,
        source[1] + (target[1] - source[1]) * t,
        source[2] + (target[2] - source[2]) * t,
    ]
}

fn nth_vertex(y: f64, n: usize) -> [f64; 3] {
    let [k_r, k_g, k_b] = Y_FROM_LINRGB;
    let coord_a = if (n % 4) <= 1 { 0.0 } else { 100.0 };
    let coord_b = if (n % 2) == 0 { 0.0 } else { 100.0 };
    if n < 4 {
        let r = (y - coord_a * k_g - coord_b * k_b) / k_r;
        if (0.0..=100.0).contains(&r) { [r, coord_a, coord_b] } else { [-1.0; 3] }
    } else if n < 8 {
        let g = (y - coord_b * k_r - coord_a * k_b) / k_g;
        if (0.0..=100.0).contains(&g) { [coord_b, g, coord_a] } else { [-1.0; 3] }
    } else {
        let b = (y - coord_a * k_r - coord_b * k_g) / k_b;
        if (0.0..=100.0).contains(&b) { [coord_a, coord_b, b] } else { [-1.0; 3] }
    }
}

fn bisect_to_segment(y: f64, target_hue: f64) -> ([f64; 3], [f64; 3]) {
    let mut left = [-1.0; 3];
    let mut right = left;
    let mut left_hue = 0.0;
    let mut right_hue = 0.0;
    let mut initialized = false;
    let mut uncut = true;
    for n in 0..12 {
        let mid = nth_vertex(y, n);
        if mid[0] >= 0.0 {
            let mid_hue = hue_of(mid);
            if !initialized {
                left = mid;
                right = mid;
                left_hue = mid_hue;
                right_hue = mid_hue;
                initialized = true;
            } else if uncut || are_in_cyclic_order(left_hue, mid_hue, right_hue) {
                uncut = false;
                if are_in_cyclic_order(left_hue, target_hue, mid_hue) {
                    right = mid;
                    right_hue = mid_hue;
                } else {
                    left = mid;
                    left_hue = mid_hue;
                }
            }
        }
    }
    (left, right)
}

fn bisect_to_limit(y: f64, target_hue: f64) -> [f64; 3] {
    let (mut left, mut right) = bisect_to_segment(y, target_hue);
    let mut left_hue = hue_of(left);
    let planes = &*CRITICAL_PLANES;
    for axis in 0..3 {
        if (left[axis] - right[axis]).abs() > f64::EPSILON {
            let (mut l_plane, mut r_plane) = if left[axis] < right[axis] {
                (
                    (true_delinearized(left[axis]) - 0.5).floor() as i32,
                    (true_delinearized(right[axis]) - 0.5).ceil() as i32,
                )
            } else {
                (
                    (true_delinearized(left[axis]) - 0.5).ceil() as i32,
                    (true_delinearized(right[axis]) - 0.5).floor() as i32,
                )
            };
            for _ in 0..8 {
                if (r_plane - l_plane).abs() <= 1 {
                    break;
                }
                let m_plane = ((l_plane + r_plane) as f64 / 2.0).floor() as i32;
                let idx = m_plane.clamp(0, 254) as usize;
                let mid = set_coordinate(left, planes[idx], right, axis);
                let mid_hue = hue_of(mid);
                if are_in_cyclic_order(left_hue, target_hue, mid_hue) {
                    right = mid;
                    r_plane = m_plane;
                } else {
                    left = mid;
                    left_hue = mid_hue;
                    l_plane = m_plane;
                }
            }
        }
    }
    [
        (left[0] + right[0]) * 0.5,
        (left[1] + right[1]) * 0.5,
        (left[2] + right[2]) * 0.5,
    ]
}

fn find_result_by_j(hue_rad: f64, chroma: f64, y: f64) -> Option<[u8; 3]> {
    let vc = &*VC;
    let mut j = y.sqrt() * 11.0;
    let e_hue = 0.25 * ((hue_rad + 2.0).cos() + 3.8);
    let p1 = e_hue * (50000.0 / 13.0) * vc.nc * vc.ncb;
    let (h_sin, h_cos) = hue_rad.sin_cos();
    for iter in 0..5 {
        let j_norm = j / 100.0;
        let alpha = if chroma == 0.0 || j == 0.0 { 0.0 } else { chroma / j_norm.sqrt() };
        let t = (alpha * vc.t_inner_coeff).powf(1.0 / 0.9);
        let ac = vc.aw * j_norm.powf(1.0 / vc.c / vc.z);
        let p2 = ac / vc.nbb;
        let gamma = 23.0 * (p2 + 0.305) * t / (23.0 * p1 + 11.0 * t * h_cos + 108.0 * t * h_sin);
        let a_val = gamma * h_cos;
        let b_val = gamma * h_sin;
        let r_a = (460.0 * p2 + 451.0 * a_val + 288.0 * b_val) / 1403.0;
        let g_a = (460.0 * p2 - 891.0 * a_val - 261.0 * b_val) / 1403.0;
        let b_a = (460.0 * p2 - 220.0 * a_val - 6300.0 * b_val) / 1403.0;
        let linrgb = mat_mul(
            [
                inverse_chromatic_adaptation(r_a),
                inverse_chromatic_adaptation(g_a),
                inverse_chromatic_adaptation(b_a),
            ],
            LINRGB_FROM_SCALED_DISCOUNT,
        );
        if linrgb[0] < 0.0 || linrgb[1] < 0.0 || linrgb[2] < 0.0 {
            return None;
        }
        let fnj = Y_FROM_LINRGB[0] * linrgb[0]
            + Y_FROM_LINRGB[1] * linrgb[1]
            + Y_FROM_LINRGB[2] * linrgb[2];
        if fnj <= 0.0 {
            return None;
        }
        if iter == 4 || (fnj - y).abs() < 0.002 {
            if linrgb[0] > 100.01 || linrgb[1] > 100.01 || linrgb[2] > 100.01 {
                return None;
            }
            return Some(rgb_from_linrgb(linrgb));
        }
        j -= (fnj - y) * j / (2.0 * fnj);
    }
    None
}

pub fn solve_to_rgb(hue_degrees: f64, chroma: f64, tone: f64) -> [u8; 3] {
    if chroma < 0.0001 || tone < 0.0001 || tone > 99.9999 {
        return rgb_from_lstar(tone);
    }
    let hue_rad = sanitize_degrees(hue_degrees).to_radians();
    let y = y_from_lstar(tone);
    if let Some(exact) = find_result_by_j(hue_rad, chroma, y) {
        return exact;
    }
    rgb_from_linrgb(bisect_to_limit(y, hue_rad))
}

fn ratio_of_ys(y1: f64, y2: f64) -> f64 {
    let lighter = y1.max(y2);
    let darker = y1.min(y2);
    (lighter + 5.0) / (darker + 5.0)
}

pub fn contrast_ratio(tone_a: f64, tone_b: f64) -> f64 {
    ratio_of_ys(y_from_lstar(tone_a.clamp(0.0, 100.0)), y_from_lstar(tone_b.clamp(0.0, 100.0)))
}

fn lighter(tone: f64, ratio: f64) -> Option<f64> {
    if !(0.0..=100.0).contains(&tone) {
        return None;
    }
    let dark_y = y_from_lstar(tone);
    let light_y = ratio * (dark_y + 5.0) - 5.0;
    let real = ratio_of_ys(light_y, dark_y);
    if real < ratio && (real - ratio).abs() > 0.04 {
        return None;
    }
    let out = lstar_from_y(light_y) + 0.4;
    (0.0..=100.0).contains(&out).then_some(out)
}

fn darker(tone: f64, ratio: f64) -> Option<f64> {
    if !(0.0..=100.0).contains(&tone) {
        return None;
    }
    let light_y = y_from_lstar(tone);
    let dark_y = ((light_y + 5.0) / ratio) - 5.0;
    let real = ratio_of_ys(light_y, dark_y);
    if real < ratio && (real - ratio).abs() > 0.04 {
        return None;
    }
    let out = lstar_from_y(dark_y) - 0.4;
    (0.0..=100.0).contains(&out).then_some(out)
}

fn lighter_unsafe(tone: f64, ratio: f64) -> f64 {
    lighter(tone, ratio).unwrap_or(100.0)
}

fn darker_unsafe(tone: f64, ratio: f64) -> f64 {
    darker(tone, ratio).unwrap_or(0.0)
}

fn foreground_tone(bg_tone: f64, ratio: f64) -> f64 {
    let l = lighter_unsafe(bg_tone, ratio);
    let d = darker_unsafe(bg_tone, ratio);
    let l_ratio = contrast_ratio(l, bg_tone);
    let d_ratio = contrast_ratio(d, bg_tone);
    let prefer_light = (bg_tone + 0.5).floor() < 60.0;
    if prefer_light {
        let negligible = (l_ratio - d_ratio).abs() < 0.1 && l_ratio < ratio && d_ratio < ratio;
        if l_ratio >= ratio || l_ratio >= d_ratio || negligible { l } else { d }
    } else if d_ratio >= ratio || d_ratio >= l_ratio {
        d
    } else {
        l
    }
}

fn ensure_contrast(tone: f64, bg_tone: f64, min_ratio: f64) -> f64 {
    if contrast_ratio(tone, bg_tone) >= min_ratio {
        return tone;
    }
    if tone >= bg_tone {
        lighter_unsafe(bg_tone, min_ratio)
    } else {
        darker_unsafe(bg_tone, min_ratio)
    }
}

fn tone_delta_pair(mut a: f64, mut b: f64, delta: f64, dark: bool) -> (f64, f64) {
    // RelativeLighter polarity: in light mode container (a) is lighter than accent (b);
    // in dark mode accent (b) is lighter than container (a).
    if !dark {
        if a - b < delta {
            a = (b + delta).clamp(0.0, 100.0);
            if a - b < delta {
                b = (a - delta).clamp(0.0, 100.0);
            }
        }
    } else if b - a < delta {
        b = (a + delta).clamp(0.0, 100.0);
        if b - a < delta {
            a = (b - delta).clamp(0.0, 100.0);
        }
    }
    (a, b)
}

fn find_best_tone_for_chroma(hue: f64, chroma: f64, start_tone: f64, decreasing: bool) -> f64 {
    let mut answer = start_tone;
    let mut tone = start_tone;
    let to_f32 = |[r, g, b]: [u8; 3]| [r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0];
    let mut best = hct_from_rgb(to_f32(solve_to_rgb(hue, chroma, answer)));
    while best.chroma < chroma {
        if !(0.0..=100.0).contains(&tone) {
            break;
        }
        tone += if decreasing { -1.0 } else { 1.0 };
        let cand = hct_from_rgb(to_f32(solve_to_rgb(hue, chroma, tone)));
        if best.chroma < cand.chroma {
            best = cand;
            answer = tone;
        }
    }
    answer
}

#[derive(Clone, Copy)]
struct TonalPalette {
    hue: f64,
    chroma: f64,
}

impl TonalPalette {
    fn new(hue: f64, chroma: f64) -> Self {
        Self { hue: sanitize_degrees(hue), chroma }
    }

    fn tone(self, lstar: f64) -> Hsla {
        hsla_from_rgb(solve_to_rgb(self.hue, self.chroma, lstar))
    }
}

/// Build an M3 Expressive (ColorSpec 2025) color scheme for `variant` from a seed hue and chroma.
pub fn scheme(seed_hue: f64, seed_chroma: f64, variant: Variant, dark: bool) -> Scheme {
    let hue = sanitize_degrees(seed_hue);
    let chroma = seed_chroma.max(0.0);
    let (p, s, n, nv) = match variant {
        Variant::TonalSpot => (
            TonalPalette::new(hue, 36.0),
            TonalPalette::new(hue, 16.0),
            TonalPalette::new(hue, 6.0),
            TonalPalette::new(hue, 8.0),
        ),
        Variant::Expressive => (
            TonalPalette::new(hue + 240.0, 40.0),
            TonalPalette::new(rotated_hue(hue, &EXPR_HUES, &EXPR_SEC_ROT), 24.0),
            TonalPalette::new(hue + 15.0, 8.0),
            TonalPalette::new(hue + 15.0, 12.0),
        ),
        Variant::Vibrant => (
            TonalPalette::new(hue, 200.0),
            TonalPalette::new(rotated_hue(hue, &VIB_HUES, &VIB_SEC_ROT), 24.0),
            TonalPalette::new(hue, 10.0),
            TonalPalette::new(hue, 12.0),
        ),
        Variant::Neutral => (
            TonalPalette::new(hue, 12.0),
            TonalPalette::new(hue, 8.0),
            TonalPalette::new(hue, 2.0),
            TonalPalette::new(hue, 2.0),
        ),
        Variant::Monochrome => (
            TonalPalette::new(hue, 0.0),
            TonalPalette::new(hue, 0.0),
            TonalPalette::new(hue, 0.0),
            TonalPalette::new(hue, 0.0),
        ),
        Variant::Fidelity => (
            TonalPalette::new(hue, chroma),
            TonalPalette::new(hue, (chroma - 32.0).max(chroma * 0.5)),
            TonalPalette::new(hue, chroma / 8.0),
            TonalPalette::new(hue, chroma / 8.0 + 4.0),
        ),
    };
    let e = TonalPalette::new(25.0, 84.0);

    // ColorSpec 2025 surface ramp.
    let (surf_t, surf_contrast_t, sc_low_t, sc_t, sc_high_t, sc_highest_t) = if dark {
        (4.0, 18.0, 6.0, 10.0, 15.0, 20.0)
    } else {
        (98.0, 87.0, 96.0, 94.0, 92.0, 90.0)
    };

    // Normal contrast level (0.0) curves from material-color-utilities.
    let accent_ratio = 4.5;
    let text_ratio = 7.0;
    let subtext_ratio = 4.5;
    let outline_ratio = 3.0;
    let on_accent_ratio = 6.0;

    let primary_base = if matches!(variant, Variant::Expressive | Variant::Vibrant) {
        let best = find_best_tone_for_chroma(p.hue, p.chroma, 100.0, true);
        if dark { best.clamp(70.0, 96.0) } else { best.clamp(25.0, 50.0) }
    } else if dark {
        80.0
    } else {
        40.0
    };
    let primary_t = ensure_contrast(primary_base, surf_contrast_t, accent_ratio);
    let secondary_t = ensure_contrast(if dark { 80.0 } else { 40.0 }, surf_contrast_t, accent_ratio);
    let error_base = if dark {
        find_best_tone_for_chroma(e.hue, e.chroma, 0.0, false).clamp(70.0, 98.0)
    } else {
        find_best_tone_for_chroma(e.hue, e.chroma, 100.0, true).clamp(25.0, 50.0)
    };
    let error_t = ensure_contrast(error_base, surf_contrast_t, accent_ratio);

    let (_, primary_t) = tone_delta_pair(if dark { 30.0 } else { 90.0 }, primary_t, 5.0, dark);
    let (sc_c_t, _) = tone_delta_pair(if dark { 30.0 } else { 90.0 }, secondary_t, 5.0, dark);
    let (_, error_t) = tone_delta_pair(if dark { 30.0 } else { 90.0 }, error_t, 5.0, dark);

    let on_primary_t = foreground_tone(primary_t, on_accent_ratio);
    let on_sc_t = foreground_tone(sc_c_t, subtext_ratio);
    let on_surface_t = ensure_contrast(if dark { 90.0 } else { 10.0 }, surf_contrast_t, text_ratio);
    let on_surface_var_t =
        ensure_contrast(if dark { 80.0 } else { 30.0 }, surf_contrast_t, subtext_ratio);
    let outline_t = ensure_contrast(if dark { 60.0 } else { 50.0 }, surf_contrast_t, outline_ratio);
    let outline_var_t = if dark { 30.0 } else { 80.0 };

    Scheme {
        hue: hue as f32,
        primary: p.tone(primary_t),
        on_primary: p.tone(on_primary_t),
        secondary_container: s.tone(sc_c_t),
        on_secondary_container: s.tone(on_sc_t),
        error: e.tone(error_t),
        surface: n.tone(surf_t),
        on_surface: n.tone(on_surface_t),
        on_surface_variant: nv.tone(on_surface_var_t),
        surface_container_low: n.tone(sc_low_t),
        surface_container: n.tone(sc_t),
        surface_container_high: n.tone(sc_high_t),
        surface_container_highest: n.tone(sc_highest_t),
        outline: nv.tone(outline_t),
        outline_variant: nv.tone(outline_var_t),
    }
}

/// Extract a Material seed hue and chroma from an RGB color, keeping the default violet for greys.
pub fn seed_from_rgb(rgb: [f32; 3]) -> (f64, f64) {
    let hct = hct_from_rgb(rgb);
    if hct.chroma < 4.0 { (DEFAULT_HUE, DEFAULT_CHROMA) } else { (hct.hue, hct.chroma) }
}

/// Official M3E state-layer opacity tokens.
pub const STATE_HOVER: f32 = 0.08;

/// Composite a state layer of `tint` at `opacity` over `base`.
pub fn state_layer(base: Hsla, tint: Hsla, opacity: f32) -> Hsla {
    base.blend(Hsla { a: tint.a * opacity, ..tint })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hct_round_trips_hue_and_tone() {
        for &(hue, chroma, tone) in &[(294.0, 36.0, 40.0), (140.0, 36.0, 80.0), (25.0, 48.0, 60.0)]
        {
            let rgb = solve_to_rgb(hue, chroma, tone);
            let back =
                hct_from_rgb([rgb[0] as f32 / 255.0, rgb[1] as f32 / 255.0, rgb[2] as f32 / 255.0]);
            let dh = ((back.hue - hue + 540.0) % 360.0 - 180.0).abs();
            assert!(dh < 3.0, "hue {hue} -> {}", back.hue);
            assert!((back.tone - tone).abs() < 1.5, "tone {tone} -> {}", back.tone);
        }
    }

    #[test]
    fn scheme_enforces_contrast_for_bright_and_dark_seeds() {
        let seeds = [
            [1.0, 0.92, 0.23],   // yellow
            [0.18, 0.62, 0.27],  // green
            [0.40, 0.31, 0.64],  // violet
            [0.5, 0.5, 0.5],     // neutral grey -> fallback violet
        ];
        for rgb in seeds {
            let (hue, chroma) = seed_from_rgb(rgb);
            for variant in Variant::ALL {
                for dark in [false, true] {
                    let s = scheme(hue, chroma, variant, dark);
                    let to_tone = |c: Hsla| {
                        let r = Rgba::from(c);
                        hct_from_rgb([r.r, r.g, r.b]).tone
                    };
                    let primary_contrast = contrast_ratio(to_tone(s.primary), to_tone(s.on_primary));
                    assert!(
                        primary_contrast >= 4.5,
                        "variant={variant:?} dark={dark} contrast={primary_contrast}"
                    );
                    let text_contrast = contrast_ratio(to_tone(s.surface), to_tone(s.on_surface));
                    assert!(
                        text_contrast >= 7.0,
                        "variant={variant:?} dark={dark} text contrast={text_contrast}"
                    );
                }
            }
        }
    }

    #[test]
    fn colorspec_2025_surface_ramp_is_monotonic() {
        let to_tone = |c: Hsla| {
            let r = Rgba::from(c);
            hct_from_rgb([r.r, r.g, r.b]).tone
        };
        let dark = scheme(DEFAULT_HUE, DEFAULT_CHROMA, Variant::TonalSpot, true);
        assert!(to_tone(dark.surface) < to_tone(dark.surface_container_low));
        assert!(to_tone(dark.surface_container_low) < to_tone(dark.surface_container));
        assert!(to_tone(dark.surface_container) < to_tone(dark.surface_container_high));
        assert!(to_tone(dark.surface_container_high) < to_tone(dark.surface_container_highest));

        let light = scheme(DEFAULT_HUE, DEFAULT_CHROMA, Variant::TonalSpot, false);
        assert!(to_tone(light.surface) > to_tone(light.surface_container_low));
        assert!(to_tone(light.surface_container_low) > to_tone(light.surface_container));
        assert!(to_tone(light.surface_container) > to_tone(light.surface_container_high));
        assert!(to_tone(light.surface_container_high) > to_tone(light.surface_container_highest));
    }

    #[test]
    fn variants_produce_distinct_primaries() {
        let tonal = scheme(DEFAULT_HUE, DEFAULT_CHROMA, Variant::TonalSpot, true);
        let expr = scheme(DEFAULT_HUE, DEFAULT_CHROMA, Variant::Expressive, true);
        let mono = scheme(DEFAULT_HUE, DEFAULT_CHROMA, Variant::Monochrome, true);
        assert_ne!(tonal.primary, expr.primary);
        assert_ne!(tonal.primary, mono.primary);
        assert!(mono.primary.s < 0.01);
    }
}
