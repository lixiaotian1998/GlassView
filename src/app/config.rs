use std::path::PathBuf;

use crate::app::folder_nav::SortMode;
use crate::updater::DEFAULT_MANIFEST_URL;

/// P2-3: JPEG export quality bounds — the slider, `AppConfig::clamp` and the host parser
/// all agree on 60..=100 with a default of 92 (the P2-3 aligned spec). WebP export is
/// always lossless (`image-webp`), so this only affects JPEG saves / exports.
pub const JPEG_QUALITY_MIN: u32 = 60;
pub const JPEG_QUALITY_MAX: u32 = 100;
pub const JPEG_QUALITY_DEFAULT: u32 = 92;

/// P3-2: slideshow auto-advance interval steps (2 s / 3 s / 5 s), default 3 s.
pub const SLIDESHOW_INTERVALS: [u32; 3] = [2000, 3000, 5000];
pub const SLIDESHOW_INTERVAL_DEFAULT: u32 = 3000;

/// P3-2: snaps an arbitrary interval to the nearest offered slideshow step, so a
/// hand-edited config.json (or a stray message) can only land on 2 s / 3 s / 5 s.
pub fn snap_slideshow_interval(ms: u32) -> u32 {
    let clamped = ms.clamp(
        SLIDESHOW_INTERVALS[0],
        SLIDESHOW_INTERVALS[SLIDESHOW_INTERVALS.len() - 1],
    );
    SLIDESHOW_INTERVALS
        .iter()
        .copied()
        .min_by_key(|&v| (v as i64 - clamped as i64).abs())
        .unwrap_or(SLIDESHOW_INTERVAL_DEFAULT)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeMode {
    System,
    Dark,
    Light,
}

impl ThemeMode {
    pub fn as_str(self) -> &'static str {
        match self {
            ThemeMode::System => "system",
            ThemeMode::Dark => "dark",
            ThemeMode::Light => "light",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s {
            "dark" => ThemeMode::Dark,
            "light" => ThemeMode::Light,
            _ => ThemeMode::System,
        }
    }
}

/// Backing plate drawn behind transparent images (PNG/SVG/ICO...).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum BgPlate {
    /// 8px device-pixel checkerboard
    #[default]
    Checker,
    /// Solid dark plate
    Dark,
    /// Solid light plate
    Light,
}

impl BgPlate {
    pub fn as_str(self) -> &'static str {
        match self {
            BgPlate::Checker => "checker",
            BgPlate::Dark => "dark",
            BgPlate::Light => "light",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s {
            "dark" => BgPlate::Dark,
            "light" => BgPlate::Light,
            "checker" => BgPlate::Checker,
            _ => BgPlate::Checker,
        }
    }
}

#[derive(Clone, Debug)]
pub struct AppConfig {
    /// Window translucent canvas backdrop opacity (0.05..=1.0)
    pub window_opacity: f32,
    /// Floating Liquid Glass pill opacity multiplier (0.25..=1.0)
    pub pill_opacity: f32,
    /// Liquid Glass CSS backdrop blur radius in px (8..=36)
    pub blur_radius: u32,
    pub theme_mode: ThemeMode,
    /// Backing plate style behind transparent images
    pub bg_plate: BgPlate,
    pub single_instance: bool,
    pub auto_hide_chrome: bool,
    pub auto_check_updates: bool,
    pub update_manifest_url: String,
    /// P2-1: bottom thumbnail filmstrip (toggled with T / the dock button / the context
    /// menu). Off by default — opt-in chrome, persisted across sessions.
    pub filmstrip_visible: bool,
    /// P2-3: JPEG export quality 60..=100 (default 92), fed to WIC's IPropertyBag2
    /// "ImageQuality". Ignored by the lossless formats (PNG / WebP).
    pub jpeg_quality: u32,
    /// P3-1: high-zoom pixel grid (drawn at ≥800%, toggled with `G` / the context menu /
    /// the settings switch). On by default — the grid only ever appears at ≥800%.
    pub pixel_grid: bool,
    /// P3-2: folder sort key — natural name order (default), modification time or byte
    /// size. Persisted so the folder order survives restarts.
    pub sort_mode: SortMode,
    /// P3-2: sort direction (`true` = ascending, the default).
    pub sort_ascending: bool,
    /// P3-2: slideshow interval in milliseconds — one of `SLIDESHOW_INTERVALS` (2/3/5 s).
    pub slideshow_interval_ms: u32,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            window_opacity: 0.78,
            pill_opacity: 0.85,
            blur_radius: 22,
            theme_mode: ThemeMode::System,
            bg_plate: BgPlate::Checker,
            single_instance: false,
            auto_hide_chrome: true,
            auto_check_updates: true,
            update_manifest_url: DEFAULT_MANIFEST_URL.to_string(),
            filmstrip_visible: false,
            jpeg_quality: JPEG_QUALITY_DEFAULT,
            pixel_grid: true,
            sort_mode: SortMode::Name,
            sort_ascending: true,
            slideshow_interval_ms: SLIDESHOW_INTERVAL_DEFAULT,
        }
    }
}

impl AppConfig {
    pub fn clamp(&mut self) {
        self.window_opacity = self.window_opacity.clamp(0.05, 1.0);
        self.pill_opacity = self.pill_opacity.clamp(0.25, 1.0);
        self.blur_radius = self.blur_radius.clamp(8, 36);
        self.jpeg_quality = self.jpeg_quality.clamp(JPEG_QUALITY_MIN, JPEG_QUALITY_MAX);
        self.slideshow_interval_ms = snap_slideshow_interval(self.slideshow_interval_ms);
    }

    pub fn config_path() -> PathBuf {
        // Portable mode check: if `.portable` exists next to the executable, store config alongside exe
        if let Some(dir) = Self::portable_dir() {
            return dir.join("config.json");
        }
        if let Ok(appdata) = std::env::var("APPDATA") {
            PathBuf::from(appdata).join("GlassView").join("config.json")
        } else {
            std::env::temp_dir().join("glassview_config.json")
        }
    }

    /// Returns the executable directory when the `.portable` marker is present next to it.
    pub fn portable_dir() -> Option<PathBuf> {
        let exe = std::env::current_exe().ok()?;
        let dir = exe.parent()?;
        dir.join(".portable").exists().then(|| dir.to_path_buf())
    }

    pub fn is_portable_mode() -> bool {
        Self::portable_dir().is_some()
    }

    pub fn load() -> Self {
        let path = Self::config_path();
        let Ok(raw) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        Self::from_json(&raw)
    }

    pub fn save(&self) {
        let path = Self::config_path();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let json = self.to_json();
        let _ = std::fs::write(path, json);
    }

    pub fn to_json(&self) -> String {
        let escaped_url = self
            .update_manifest_url
            .replace('\\', "\\\\")
            .replace('"', "\\\"");
        format!(
            "{{\n  \"window_opacity\": {:.3},\n  \"pill_opacity\": {:.3},\n  \"blur_radius\": {},\n  \"theme_mode\": \"{}\",\n  \"bg_plate\": \"{}\",\n  \"single_instance\": {},\n  \"auto_hide_chrome\": {},\n  \"auto_check_updates\": {},\n  \"update_manifest_url\": \"{}\",\n  \"filmstrip_visible\": {},\n  \"jpeg_quality\": {},\n  \"pixel_grid\": {},\n  \"sort_mode\": \"{}\",\n  \"sort_ascending\": {},\n  \"slideshow_interval_ms\": {}\n}}\n",
            self.window_opacity,
            self.pill_opacity,
            self.blur_radius,
            self.theme_mode.as_str(),
            self.bg_plate.as_str(),
            self.single_instance,
            self.auto_hide_chrome,
            self.auto_check_updates,
            escaped_url,
            self.filmstrip_visible,
            self.jpeg_quality,
            self.pixel_grid,
            self.sort_mode.as_str(),
            self.sort_ascending,
            self.slideshow_interval_ms
        )
    }

    pub fn from_json(raw: &str) -> Self {
        let mut cfg = Self::default();
        if let Some(v) = extract_f32(raw, "window_opacity") {
            cfg.window_opacity = v;
        }
        if let Some(v) = extract_f32(raw, "pill_opacity") {
            cfg.pill_opacity = v;
        }
        if let Some(v) = extract_u32(raw, "blur_radius") {
            cfg.blur_radius = v;
        }
        if let Some(v) = extract_str(raw, "theme_mode") {
            cfg.theme_mode = ThemeMode::from_str(&v);
        }
        if let Some(v) = extract_str(raw, "bg_plate") {
            cfg.bg_plate = BgPlate::from_str(&v);
        }
        if let Some(v) = extract_bool(raw, "single_instance") {
            cfg.single_instance = v;
        }
        if let Some(v) = extract_bool(raw, "auto_hide_chrome") {
            cfg.auto_hide_chrome = v;
        }
        if let Some(v) = extract_bool(raw, "auto_check_updates") {
            cfg.auto_check_updates = v;
        }
        if let Some(v) = extract_str(raw, "update_manifest_url") {
            if !v.is_empty() {
                cfg.update_manifest_url = v;
            }
        }
        if let Some(v) = extract_bool(raw, "filmstrip_visible") {
            cfg.filmstrip_visible = v;
        }
        if let Some(v) = extract_u32(raw, "jpeg_quality") {
            cfg.jpeg_quality = v;
        }
        // P3-1: a legacy config without the key keeps the grid on (its default).
        if let Some(v) = extract_bool(raw, "pixel_grid") {
            cfg.pixel_grid = v;
        }
        // P3-2: folder sort (key + direction) and slideshow interval. A legacy config
        // without these keys keeps natural name order and the 3 s interval.
        if let Some(v) = extract_str(raw, "sort_mode") {
            cfg.sort_mode = SortMode::from_str(&v);
        }
        if let Some(v) = extract_bool(raw, "sort_ascending") {
            cfg.sort_ascending = v;
        }
        if let Some(v) = extract_u32(raw, "slideshow_interval_ms") {
            cfg.slideshow_interval_ms = v;
        }
        cfg.clamp();
        cfg
    }
}

fn find_value_slice<'a>(s: &'a str, key: &str) -> Option<&'a str> {
    let pat = format!("\"{key}\"");
    let start = s.find(&pat)? + pat.len();
    let rest = s[start..].trim_start().strip_prefix(':')?.trim_start();
    Some(rest)
}

fn extract_f32(s: &str, key: &str) -> Option<f32> {
    let rest = find_value_slice(s, key)?;
    let end = rest
        .find(|c: char| !c.is_ascii_digit() && c != '.' && c != '-')
        .unwrap_or(rest.len());
    rest[..end].parse::<f32>().ok()
}

fn extract_u32(s: &str, key: &str) -> Option<u32> {
    let rest = find_value_slice(s, key)?;
    let end = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    rest[..end].parse::<u32>().ok()
}

fn extract_bool(s: &str, key: &str) -> Option<bool> {
    let rest = find_value_slice(s, key)?;
    if rest.starts_with("true") {
        Some(true)
    } else if rest.starts_with("false") {
        Some(false)
    } else {
        None
    }
}

fn extract_str(s: &str, key: &str) -> Option<String> {
    let rest = find_value_slice(s, key)?.strip_prefix('"')?;
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_roundtrip_and_clamp() {
        let mut cfg = AppConfig {
            window_opacity: 0.42,
            pill_opacity: 0.65,
            blur_radius: 28,
            theme_mode: ThemeMode::Light,
            bg_plate: BgPlate::Dark,
            single_instance: true,
            auto_hide_chrome: false,
            auto_check_updates: false,
            update_manifest_url: "https://cdn.example.com/latest.json".to_string(),
            filmstrip_visible: true,
            jpeg_quality: 78,
            pixel_grid: false,
            sort_mode: SortMode::Size,
            sort_ascending: false,
            slideshow_interval_ms: 5000,
        };
        let parsed = AppConfig::from_json(&cfg.to_json());
        assert!((parsed.window_opacity - 0.42).abs() < 0.01);
        assert!((parsed.pill_opacity - 0.65).abs() < 0.01);
        assert_eq!(parsed.blur_radius, 28);
        assert_eq!(parsed.theme_mode, ThemeMode::Light);
        assert_eq!(parsed.bg_plate, BgPlate::Dark);
        assert!(parsed.single_instance);
        assert!(!parsed.auto_hide_chrome);
        // P2-1: the filmstrip toggle round-trips through config.json.
        assert!(parsed.filmstrip_visible);
        // P2-3: the JPEG export quality round-trips through config.json.
        assert_eq!(parsed.jpeg_quality, 78);
        // P3-1: the pixel grid toggle round-trips through config.json.
        assert!(!parsed.pixel_grid);
        // P3-2: folder sort key + direction and the slideshow interval round-trip too.
        assert_eq!(parsed.sort_mode, SortMode::Size);
        assert!(!parsed.sort_ascending);
        assert_eq!(parsed.slideshow_interval_ms, 5000);
        // Missing key in a legacy config -> filmstrip stays collapsed, JPEG quality 92,
        // pixel grid on (its default).
        assert!(!AppConfig::from_json("{}").filmstrip_visible);
        assert_eq!(AppConfig::from_json("{}").jpeg_quality, 92);
        assert!(AppConfig::from_json("{}").pixel_grid);
        assert!(AppConfig::from_json("{\"pixel_grid\": true}").pixel_grid);
        assert!(!AppConfig::from_json("{\"pixel_grid\": false}").pixel_grid);
        // P3-2: a legacy config keeps natural name order ascending and the 3 s slideshow.
        let legacy = AppConfig::from_json("{}");
        assert_eq!(legacy.sort_mode, SortMode::Name);
        assert!(legacy.sort_ascending);
        assert_eq!(legacy.slideshow_interval_ms, 3000);
        let sorted = AppConfig::from_json(
            "{\n  \"sort_mode\": \"modified\",\n  \"sort_ascending\": false,\n  \"slideshow_interval_ms\": 5000\n}",
        );
        assert_eq!(sorted.sort_mode, SortMode::Modified);
        assert!(!sorted.sort_ascending);
        assert_eq!(sorted.slideshow_interval_ms, 5000);
        // A bogus sort key falls back to natural name order; an off-step interval snaps to
        // the nearest offered step (2 s / 3 s / 5 s).
        assert_eq!(
            AppConfig::from_json("{\"sort_mode\":\"weird\"}").sort_mode,
            SortMode::Name
        );
        assert_eq!(
            AppConfig::from_json("{\"slideshow_interval_ms\": 1500}").slideshow_interval_ms,
            2000
        );
        assert_eq!(
            AppConfig::from_json("{\"slideshow_interval_ms\": 4200}").slideshow_interval_ms,
            5000
        );
        assert_eq!(
            AppConfig::from_json("{\"slideshow_interval_ms\": 99999}").slideshow_interval_ms,
            5000
        );
        assert_eq!(snap_slideshow_interval(0), 2000);
        assert_eq!(snap_slideshow_interval(2400), 2000);
        assert_eq!(snap_slideshow_interval(2600), 3000);
        assert_eq!(snap_slideshow_interval(3000), 3000);
        assert_eq!(snap_slideshow_interval(4100), 5000);

        cfg.window_opacity = 5.0;
        cfg.blur_radius = 100;
        cfg.jpeg_quality = 5;
        cfg.clamp();
        assert_eq!(cfg.window_opacity, 1.0);
        assert_eq!(cfg.blur_radius, 36);
        // P2-3: JPEG quality is clamped to the slider's 60..=100 range.
        assert_eq!(cfg.jpeg_quality, 60);
        cfg.jpeg_quality = 500;
        cfg.clamp();
        assert_eq!(cfg.jpeg_quality, 100);
        // A hand-edited config.json cannot smuggle an out-of-range quality in either.
        assert_eq!(
            AppConfig::from_json("{\"jpeg_quality\": 10}").jpeg_quality,
            60
        );
        assert_eq!(
            AppConfig::from_json("{\"jpeg_quality\": 250}").jpeg_quality,
            100
        );
    }

    #[test]
    fn bg_plate_defaults_and_roundtrip() {
        let cfg = AppConfig::default();
        assert_eq!(cfg.bg_plate, BgPlate::Checker);
        // P2-1: the filmstrip is opt-in — a fresh or legacy config keeps it off.
        assert!(!cfg.filmstrip_visible);
        assert!(!AppConfig::from_json("{\n  \"window_opacity\": 0.5\n}").filmstrip_visible);
        // Missing key in legacy config falls back to the checkerboard default
        let legacy = AppConfig::from_json("{\n  \"window_opacity\": 0.5\n}");
        assert_eq!(legacy.bg_plate, BgPlate::Checker);
        assert_eq!(BgPlate::from_str("dark"), BgPlate::Dark);
        assert_eq!(BgPlate::from_str("light"), BgPlate::Light);
        assert_eq!(BgPlate::from_str("checker"), BgPlate::Checker);
        assert_eq!(BgPlate::from_str("bogus"), BgPlate::Checker);
        assert_eq!(BgPlate::Light.as_str(), "light");
        assert_eq!(
            AppConfig::from_json("{\n  \"bg_plate\": \"light\"\n}").bg_plate,
            BgPlate::Light
        );
    }
}
