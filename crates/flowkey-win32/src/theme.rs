use flowkey_core::config::PrivacyMode;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rgba {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Rgba {
    pub const fn from_rgb_u8(r: u8, g: u8, b: u8, a: f32) -> Self {
        Self {
            r: r as f32 / 255.0,
            g: g as f32 / 255.0,
            b: b as f32 / 255.0,
            a,
        }
    }

    pub const fn with_alpha(self, a: f32) -> Self {
        Self { a, ..self }
    }
}

pub const SURFACE_BG: Rgba = Rgba::from_rgb_u8(0x14, 0x17, 0x1F, 0.95);
pub const SURFACE_BORDER: Rgba = Rgba::from_rgb_u8(0x2D, 0x35, 0x48, 1.0);
pub const TEXT_PRIMARY: Rgba = Rgba::from_rgb_u8(0xF1, 0xF5, 0xF9, 1.0);
pub const TEXT_MUTED: Rgba = Rgba::from_rgb_u8(0x94, 0xA3, 0xB8, 1.0);

pub const LOCAL_GREEN: Rgba = Rgba::from_rgb_u8(0x22, 0xC5, 0x5E, 1.0);
pub const CLOUD_BLUE: Rgba = Rgba::from_rgb_u8(0x38, 0xBD, 0xF8, 1.0);
pub const HYBRID_TEAL: Rgba = Rgba::from_rgb_u8(0x14, 0xB8, 0xA6, 1.0);
pub const SENSITIVE_RED: Rgba = Rgba::from_rgb_u8(0xEF, 0x44, 0x44, 1.0);
pub const RECORDING_CRIMSON: Rgba = Rgba::from_rgb_u8(0xF4, 0x3F, 0x5E, 1.0);
pub const KEY_SURFACE: Rgba = Rgba::from_rgb_u8(0x1E, 0x24, 0x33, 1.0);
pub const KEY_HOVER: Rgba = Rgba::from_rgb_u8(0x2B, 0x34, 0x47, 1.0);
pub const KEY_ACTIVE: Rgba = Rgba::from_rgb_u8(0x3B, 0x82, 0xF6, 1.0);

pub fn privacy_badge_color(mode: PrivacyMode, sensitive_active: bool) -> Rgba {
    if sensitive_active {
        return SENSITIVE_RED;
    }
    match mode {
        PrivacyMode::LocalOnly => LOCAL_GREEN,
        PrivacyMode::HybridAuto => HYBRID_TEAL,
        PrivacyMode::CloudFast => CLOUD_BLUE,
    }
}

pub fn dpi_scale(value_dip: f32, dpi: u32) -> i32 {
    let effective_dpi = if dpi == 0 { 96 } else { dpi };
    (value_dip * (effective_dpi as f32 / 96.0)).round() as i32
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RectDip {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl RectDip {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }

    pub fn overlaps(&self, other: &RectDip) -> bool {
        self.x < other.x + other.w
            && self.x + self.w > other.x
            && self.y < other.y + other.h
            && self.y + self.h > other.y
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PillZone {
    DragHandle,
    MicButton,
    PrivacyToggle,
    KeyboardToggle,
    CommandToggle,
    MenuButton,
}

#[derive(Debug, Clone)]
pub struct PillLayout {
    zones: [(PillZone, RectDip); 6],
}

impl PillLayout {
    pub const PILL_WIDTH: f32 = 286.0;
    pub const PILL_HEIGHT: f32 = 44.0;

    pub const fn new() -> Self {
        Self {
            zones: [
                (PillZone::DragHandle, RectDip::new(6.0, 6.0, 18.0, 32.0)),
                (PillZone::MicButton, RectDip::new(28.0, 5.0, 84.0, 34.0)),
                (PillZone::PrivacyToggle, RectDip::new(116.0, 6.0, 62.0, 32.0)),
                (PillZone::KeyboardToggle, RectDip::new(182.0, 6.0, 32.0, 32.0)),
                (PillZone::CommandToggle, RectDip::new(218.0, 6.0, 32.0, 32.0)),
                (PillZone::MenuButton, RectDip::new(254.0, 6.0, 26.0, 32.0)),
            ],
        }
    }

    pub fn zones(&self) -> &[(PillZone, RectDip)] {
        &self.zones
    }

    pub fn hit_test(&self, x: f32, y: f32) -> Option<PillZone> {
        for (zone, rect) in &self.zones {
            if rect.contains(x, y) {
                return Some(*zone);
            }
        }
        None
    }

    pub fn zone_rect(&self, zone: PillZone) -> RectDip {
        for (z, rect) in &self.zones {
            if *z == zone {
                return *rect;
            }
        }
        RectDip::new(0.0, 0.0, 0.0, 0.0)
    }
}

impl Default for PillLayout {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone)]
pub struct WaveformBuffer {
    bars: [f32; 16],
}

impl WaveformBuffer {
    pub const fn new() -> Self {
        Self { bars: [0.0; 16] }
    }

    pub fn push(&mut self, level: f32) {
        let clamped = if level.is_nan() {
            0.0
        } else {
            level.clamp(0.0, 1.0)
        };
        self.bars.copy_within(1.., 0);
        self.bars[15] = clamped;
    }

    pub fn bars(&self) -> &[f32; 16] {
        &self.bars
    }

    pub fn clear(&mut self) {
        self.bars = [0.0; 16];
    }
}

impl Default for WaveformBuffer {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx_eq(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-4
    }

    #[test]
    fn palette_surface_bg_matches_hex_and_alpha() {
        assert!(approx_eq(SURFACE_BG.r, 0x14 as f32 / 255.0));
        assert!(approx_eq(SURFACE_BG.g, 0x17 as f32 / 255.0));
        assert!(approx_eq(SURFACE_BG.b, 0x1F as f32 / 255.0));
        assert!(approx_eq(SURFACE_BG.a, 0.95));
    }

    #[test]
    fn palette_accent_tokens_match_expected_rgb() {
        assert!(approx_eq(LOCAL_GREEN.g, 0xC5 as f32 / 255.0));
        assert!(approx_eq(CLOUD_BLUE.b, 0xF8 as f32 / 255.0));
        assert!(approx_eq(HYBRID_TEAL.r, 0x14 as f32 / 255.0));
        assert!(approx_eq(SENSITIVE_RED.r, 0xEF as f32 / 255.0));
        assert!(approx_eq(RECORDING_CRIMSON.r, 0xF4 as f32 / 255.0));
        assert!(approx_eq(KEY_SURFACE.r, 0x1E as f32 / 255.0));
        assert!(approx_eq(KEY_HOVER.g, 0x34 as f32 / 255.0));
        assert!(approx_eq(KEY_ACTIVE.b, 0xF6 as f32 / 255.0));
    }

    #[test]
    fn privacy_badge_color_selects_mode_and_sensitive_override() {
        assert_eq!(privacy_badge_color(PrivacyMode::LocalOnly, false), LOCAL_GREEN);
        assert_eq!(privacy_badge_color(PrivacyMode::HybridAuto, false), HYBRID_TEAL);
        assert_eq!(privacy_badge_color(PrivacyMode::CloudFast, false), CLOUD_BLUE);
        assert_eq!(privacy_badge_color(PrivacyMode::CloudFast, true), SENSITIVE_RED);
        assert_eq!(privacy_badge_color(PrivacyMode::HybridAuto, true), SENSITIVE_RED);
        assert_eq!(privacy_badge_color(PrivacyMode::LocalOnly, true), SENSITIVE_RED);
    }

    #[test]
    fn dpi_scale_scales_correctly_and_guards_zero() {
        assert_eq!(dpi_scale(286.0, 96), 286);
        assert_eq!(dpi_scale(44.0, 144), 66);
        assert_eq!(dpi_scale(100.0, 120), 125);
        assert_eq!(dpi_scale(100.0, 192), 200);
        assert_eq!(dpi_scale(44.0, 0), 44);
    }

    #[test]
    fn rect_dip_contains_uses_half_open_bounds() {
        let r = RectDip::new(10.0, 20.0, 30.0, 40.0);
        assert!(r.contains(10.0, 20.0));
        assert!(r.contains(39.9, 59.9));
        assert!(!r.contains(40.0, 20.0));
        assert!(!r.contains(10.0, 60.0));
        assert!(!r.contains(9.9, 20.0));
    }

    #[test]
    fn pill_zones_are_within_bounds_and_zero_overlap() {
        let layout = PillLayout::new();
        let zones = layout.zones();
        assert_eq!(zones.len(), 6);
        for (i, (_, a)) in zones.iter().enumerate() {
            assert!(a.x >= 0.0 && a.y >= 0.0);
            assert!(a.x + a.w <= PillLayout::PILL_WIDTH);
            assert!(a.y + a.h <= PillLayout::PILL_HEIGHT);
            for (j, (_, b)) in zones.iter().enumerate() {
                if i != j {
                    assert!(!a.overlaps(b), "zones {} and {} overlap", i, j);
                }
            }
        }
    }

    #[test]
    fn pill_hit_test_returns_exact_zones() {
        let layout = PillLayout::new();
        let expected = [
            PillZone::DragHandle,
            PillZone::MicButton,
            PillZone::PrivacyToggle,
            PillZone::KeyboardToggle,
            PillZone::CommandToggle,
            PillZone::MenuButton,
        ];
        for zone in expected {
            let r = layout.zone_rect(zone);
            let cx = r.x + r.w * 0.5;
            let cy = r.y + r.h * 0.5;
            assert_eq!(layout.hit_test(cx, cy), Some(zone));
        }
    }

    #[test]
    fn pill_hit_test_returns_none_in_gaps_and_outside() {
        let layout = PillLayout::new();
        assert_eq!(layout.hit_test(1.0, 1.0), None);
        assert_eq!(layout.hit_test(26.0, 22.0), None);
        assert_eq!(layout.hit_test(300.0, 22.0), None);
        assert_eq!(layout.hit_test(-5.0, 22.0), None);
    }

    #[test]
    fn waveform_buffer_pushes_shifts_and_clamps() {
        let mut wf = WaveformBuffer::new();
        assert_eq!(wf.bars(), &[0.0; 16]);
        wf.push(0.5);
        assert!(approx_eq(wf.bars()[15], 0.5));
        assert!(approx_eq(wf.bars()[14], 0.0));
        wf.push(2.5);
        wf.push(-0.4);
        wf.push(f32::NAN);
        assert!(approx_eq(wf.bars()[12], 0.5));
        assert!(approx_eq(wf.bars()[13], 1.0));
        assert!(approx_eq(wf.bars()[14], 0.0));
        assert!(approx_eq(wf.bars()[15], 0.0));
    }

    #[test]
    fn waveform_buffer_clear_resets_all_bars() {
        let mut wf = WaveformBuffer::new();
        for i in 1..=20 {
            wf.push(i as f32 / 20.0);
        }
        assert!(wf.bars().iter().all(|&v| v > 0.0));
        wf.clear();
        assert_eq!(wf.bars(), &[0.0; 16]);
    }

    #[test]
    fn rgba_with_alpha_preserves_rgb() {
        let c = KEY_ACTIVE.with_alpha(0.42);
        assert_eq!(c.r, KEY_ACTIVE.r);
        assert_eq!(c.g, KEY_ACTIVE.g);
        assert_eq!(c.b, KEY_ACTIVE.b);
        assert!(approx_eq(c.a, 0.42));
    }
}
