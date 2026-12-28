//! Material 3 Expressive (ColorSpec 2025) color scheme adapter over `material-colors`.

use gpui::{Hsla, Rgba};
use material_colors::{
    color::Rgb,
    dynamic_color::{DynamicScheme, Platform, Role, SpecVersion, Variant as MaterialVariant},
    hct::Hct,
};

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
const DEFAULT_CHROMA: f64 = 48.0;
const DEFAULT_TONE: f64 = 50.0;

/// HCT seed passed to `scheme`, preserving the source tone for `Fidelity` and `Content`.
#[derive(Clone, Copy, Debug)]
pub struct Seed {
    pub hue: f64,
    hct: Hct,
}

impl Default for Seed {
    fn default() -> Self {
        Self::from_hue(DEFAULT_HUE)
    }
}

impl Seed {
    pub fn from_hue(hue: f64) -> Self {
        let hue = hue.rem_euclid(360.0);
        Self { hue, hct: Hct::from(hue, DEFAULT_CHROMA, DEFAULT_TONE) }
    }

    /// Extract a Material seed from an RGB color, falling back to the default violet for greys.
    pub fn from_rgb(rgb: [f32; 3]) -> Self {
        let hct = Hct::new(rgb_from_f32(rgb));
        if hct.get_chroma() < 4.0 {
            Self::default()
        } else {
            Self { hue: hct.get_hue(), hct }
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Variant {
    #[default]
    TonalSpot,
    Expressive,
    Vibrant,
    Neutral,
    Monochrome,
    Fidelity,
    Content,
    Rainbow,
    FruitSalad,
}

impl Variant {
    pub const ALL: [Self; 9] = [
        Self::TonalSpot,
        Self::Expressive,
        Self::Vibrant,
        Self::Neutral,
        Self::Monochrome,
        Self::Fidelity,
        Self::Content,
        Self::Rainbow,
        Self::FruitSalad,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::TonalSpot => "tonal_spot",
            Self::Expressive => "expressive",
            Self::Vibrant => "vibrant",
            Self::Neutral => "neutral",
            Self::Monochrome => "monochrome",
            Self::Fidelity => "fidelity",
            Self::Content => "content",
            Self::Rainbow => "rainbow",
            Self::FruitSalad => "fruit_salad",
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
            Self::Content => "Content",
            Self::Rainbow => "Rainbow",
            Self::FruitSalad => "Fruit Salad",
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
            "content" => Some(Self::Content),
            "rainbow" => Some(Self::Rainbow),
            "fruit_salad" => Some(Self::FruitSalad),
            _ => None,
        }
    }

    const fn to_material(self) -> MaterialVariant {
        match self {
            Self::TonalSpot => MaterialVariant::TonalSpot,
            Self::Expressive => MaterialVariant::Expressive,
            Self::Vibrant => MaterialVariant::Vibrant,
            Self::Neutral => MaterialVariant::Neutral,
            Self::Monochrome => MaterialVariant::Monochrome,
            Self::Fidelity => MaterialVariant::Fidelity,
            Self::Content => MaterialVariant::Content,
            Self::Rainbow => MaterialVariant::Rainbow,
            Self::FruitSalad => MaterialVariant::FruitSalad,
        }
    }
}

fn hsla_from_rgb(rgb: Rgb) -> Hsla {
    Rgba {
        r: f32::from(rgb.red) / 255.0,
        g: f32::from(rgb.green) / 255.0,
        b: f32::from(rgb.blue) / 255.0,
        a: 1.0,
    }
    .into()
}

fn rgb_from_f32([r, g, b]: [f32; 3]) -> Rgb {
    let to_u8 = |c: f32| (c.clamp(0.0, 1.0) * 255.0).round() as u8;
    Rgb::new(to_u8(r), to_u8(g), to_u8(b))
}

/// Build an M3 Expressive (ColorSpec 2025) color scheme for `variant` from `seed`.
pub fn scheme(seed: Seed, variant: Variant, dark: bool) -> Scheme {
    let dynamic = DynamicScheme::from_spec(
        seed.hct,
        variant.to_material(),
        dark,
        None,
        Platform::Phone,
        SpecVersion::Spec2025,
    );
    let resolver = dynamic.resolver();
    let role = |r: Role| hsla_from_rgb(resolver.rgb(r));

    Scheme {
        hue: seed.hue as f32,
        primary: role(Role::Primary),
        on_primary: role(Role::OnPrimary),
        secondary_container: role(Role::SecondaryContainer),
        on_secondary_container: role(Role::OnSecondaryContainer),
        error: role(Role::Error),
        surface: role(Role::Surface),
        on_surface: role(Role::OnSurface),
        on_surface_variant: role(Role::OnSurfaceVariant),
        surface_container_low: role(Role::SurfaceContainerLow),
        surface_container: role(Role::SurfaceContainer),
        surface_container_high: role(Role::SurfaceContainerHigh),
        surface_container_highest: role(Role::SurfaceContainerHighest),
        outline: role(Role::Outline),
        outline_variant: role(Role::OutlineVariant),
    }
}

/// Official M3E state-layer opacity tokens.
pub const STATE_HOVER: f32 = 0.08;

/// Composite a state layer of `tint` at `opacity` over `base`.
pub fn state_layer(base: Hsla, tint: Hsla, opacity: f32) -> Hsla {
    base.blend(Hsla { a: tint.a * opacity, ..tint })
}

#[cfg(test)]
mod tests {
    use material_colors::contrast::ratio_of_tones;

    use super::*;

    fn tone_of(color: Hsla) -> f64 {
        let rgba = Rgba::from(color);
        rgb_from_f32([rgba.r, rgba.g, rgba.b]).as_lstar()
    }

    #[test]
    fn scheme_enforces_contrast_for_bright_and_dark_seeds() {
        let seeds = [[1.0, 0.92, 0.23], [0.18, 0.62, 0.27], [0.40, 0.31, 0.64], [0.5, 0.5, 0.5]];
        for rgb in seeds {
            let seed = Seed::from_rgb(rgb);
            for variant in Variant::ALL {
                for dark in [false, true] {
                    let s = scheme(seed, variant, dark);
                    let primary_contrast =
                        ratio_of_tones(tone_of(s.primary), tone_of(s.on_primary));
                    assert!(
                        primary_contrast >= 4.5,
                        "variant={variant:?} dark={dark} contrast={primary_contrast}"
                    );
                    let text_contrast = ratio_of_tones(tone_of(s.surface), tone_of(s.on_surface));
                    assert!(
                        text_contrast >= 7.0,
                        "variant={variant:?} dark={dark} text contrast={text_contrast}"
                    );
                }
            }
        }
    }

    #[test]
    fn rgb_seed_preserves_source_tone_and_chroma() {
        let yellow = Seed::from_rgb([1.0, 0.92, 0.23]);
        let clipped = Hct::from(yellow.hue, yellow.hct.get_chroma(), DEFAULT_TONE);
        assert!(yellow.hct.get_tone() > 85.0);
        assert!(yellow.hct.get_chroma() > clipped.get_chroma() + 10.0);
    }

    #[test]
    fn colorspec_2025_surface_ramp_is_monotonic() {
        let dark = scheme(Seed::default(), Variant::TonalSpot, true);
        assert!(tone_of(dark.surface) < tone_of(dark.surface_container_low));
        assert!(tone_of(dark.surface_container_low) < tone_of(dark.surface_container));
        assert!(tone_of(dark.surface_container) < tone_of(dark.surface_container_high));
        assert!(tone_of(dark.surface_container_high) < tone_of(dark.surface_container_highest));

        let light = scheme(Seed::default(), Variant::TonalSpot, false);
        assert!(tone_of(light.surface) > tone_of(light.surface_container_low));
        assert!(tone_of(light.surface_container_low) > tone_of(light.surface_container));
        assert!(tone_of(light.surface_container) > tone_of(light.surface_container_high));
        assert!(tone_of(light.surface_container_high) > tone_of(light.surface_container_highest));
    }
}
