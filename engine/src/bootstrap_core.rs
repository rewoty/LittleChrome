//! Cross-platform LittleChrome bootstrap core logic (shared by Desktop `vault-server` and Android):
//! - Built-in browser icon presets & pure-Rust 2x2 supersampled RGBA renderer
//! - Zero-dependency RFC-1950/PNG encoder & data-URL builder
//! - Auto-clean RAM interval clamping, Russian interval formatting, and status structs
//! - Always-active site hostname normalization & subdomain matching

use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use std::f64::consts::PI;

// ============================================================================
// 1. Icon Presets & Pure-Rust RGBA / PNG Rendering
// ============================================================================

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct IconPresetMeta {
    pub id: &'static str,
    pub label: &'static str,
    pub bg1: &'static str,
    pub bg2: &'static str,
    pub accent: &'static str,
    pub is_default: bool,
    pub light_text: bool,
}

pub const ICON_PRESETS: [IconPresetMeta; 6] = [
    IconPresetMeta {
        id: "default",
        label: "По умолчанию",
        bg1: "#202124",
        bg2: "#3c4043",
        accent: "#8ab4f8",
        is_default: true,
        light_text: false,
    },
    IconPresetMeta {
        id: "minimal-dark",
        label: "Тёмный минимализм",
        bg1: "#111318",
        bg2: "#262b36",
        accent: "#e8eaed",
        is_default: false,
        light_text: false,
    },
    IconPresetMeta {
        id: "minimal-light",
        label: "Светлый",
        bg1: "#f1f3f4",
        bg2: "#dadce0",
        accent: "#202124",
        is_default: false,
        light_text: true,
    },
    IconPresetMeta {
        id: "cobalt",
        label: "Кобальт",
        bg1: "#1a73e8",
        bg2: "#0d47a1",
        accent: "#ffffff",
        is_default: false,
        light_text: false,
    },
    IconPresetMeta {
        id: "emerald",
        label: "Изумруд",
        bg1: "#137333",
        bg2: "#0b4f24",
        accent: "#a8dab5",
        is_default: false,
        light_text: false,
    },
    IconPresetMeta {
        id: "crimson",
        label: "Рубин",
        bg1: "#c5221f",
        bg2: "#7a1210",
        accent: "#fad2cf",
        is_default: false,
        light_text: false,
    },
];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct IconPresetPreview {
    pub id: String,
    pub label: String,
    pub bg1: String,
    pub bg2: String,
    pub accent: String,
    pub is_default: bool,
    pub light_text: bool,
    pub preview_data_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedPresetPayload {
    pub icon_id: String,
    pub label: String,
    pub preview_data_url: String,
    pub png256_bytes: Vec<u8>,
    pub frames: Vec<(u32, Vec<u8>)>,
}

/// Finds a built-in icon preset by its identifier (case-insensitive, trimmed).
pub fn find_icon_preset(preset_id: &str) -> Option<&'static IconPresetMeta> {
    let needle = preset_id.trim();
    ICON_PRESETS
        .iter()
        .find(|p| p.id.eq_ignore_ascii_case(needle))
}

#[inline]
fn parse_hex_rgb(hex: &str) -> Option<[f64; 3]> {
    let s = hex.strip_prefix('#').unwrap_or(hex);
    if s.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&s[0..2], 16).ok()? as f64 / 255.0;
    let g = u8::from_str_radix(&s[2..4], 16).ok()? as f64 / 255.0;
    let b = u8::from_str_radix(&s[4..6], 16).ok()? as f64 / 255.0;
    Some([r, g, b])
}

/// Renders the LittleChrome circular gradient badge + outer C-arc (`-0.72*PI .. +0.72*PI`,
/// radius `0.68*r`, stroke `max(1.5, size*0.065)`) + center dot (`0.28*r`) to straight RGBA8
/// pixels using 2x2 supersampling anti-aliasing.
pub fn render_preset_rgba(preset_id: &str, size: u32) -> Option<Vec<u8>> {
    if size == 0 {
        return None;
    }
    let preset = find_icon_preset(preset_id)?;
    let bg1 = parse_hex_rgb(preset.bg1)?;
    let bg2 = parse_hex_rgb(preset.bg2)?;
    let accent = parse_hex_rgb(preset.accent)?;

    let dim = size as usize;
    let total_bytes = dim.checked_mul(dim)?.checked_mul(4)?;
    let mut out = vec![0u8; total_bytes];

    let size_f = size as f64;
    let pad = size_f * 0.06;
    let r = (size_f - pad * 2.0) * 0.5;
    let r_sq = r * r;
    let cx = size_f * 0.5;
    let cy = size_f * 0.5;

    let arc_r = r * 0.68;
    let half_stroke = (1.5_f64).max(size_f * 0.065) * 0.5;
    let arc_r_min = (arc_r - half_stroke).max(0.0);
    let arc_r_max = arc_r + half_stroke;
    let arc_r_min_sq = arc_r_min * arc_r_min;
    let arc_r_max_sq = arc_r_max * arc_r_max;
    let arc_angle_limit = PI * 0.72;

    let dot_r = r * 0.28;
    let dot_r_sq = dot_r * dot_r;

    let inv_two_size = 1.0 / (2.0 * size_f);
    const OFFSETS: [f64; 2] = [0.25, 0.75];

    for py in 0..dim {
        let row_off = py * dim * 4;
        for px in 0..dim {
            let mut sum_r = 0.0_f64;
            let mut sum_g = 0.0_f64;
            let mut sum_b = 0.0_f64;
            let mut sum_a = 0.0_f64;

            for &oy in &OFFSETS {
                let sy = py as f64 + oy;
                let dy = sy - cy;
                let dy_sq = dy * dy;

                for &ox in &OFFSETS {
                    let sx = px as f64 + ox;
                    let dx = sx - cx;
                    let dist_sq = dx * dx + dy_sq;

                    let mut in_shape = false;
                    let mut rgb = [0.0_f64; 3];

                    if dist_sq <= r_sq {
                        in_shape = true;
                        let t = ((sx + sy) * inv_two_size).clamp(0.0, 1.0);
                        rgb = [
                            bg1[0] + (bg2[0] - bg1[0]) * t,
                            bg1[1] + (bg2[1] - bg1[1]) * t,
                            bg1[2] + (bg2[2] - bg1[2]) * t,
                        ];
                    }

                    // Outer C-arc and center dot (drawn over the badge circle)
                    if dist_sq <= dot_r_sq {
                        in_shape = true;
                        rgb = accent;
                    } else if dist_sq >= arc_r_min_sq && dist_sq <= arc_r_max_sq {
                        let angle = dy.atan2(dx);
                        if angle.abs() <= arc_angle_limit {
                            in_shape = true;
                            rgb = accent;
                        }
                    }

                    if in_shape {
                        sum_r += rgb[0];
                        sum_g += rgb[1];
                        sum_b += rgb[2];
                        sum_a += 1.0;
                    }
                }
            }

            let p = row_off + px * 4;
            if sum_a > 0.0 {
                let inv_a = 1.0 / sum_a;
                out[p] = ((sum_r * inv_a) * 255.0).round().clamp(0.0, 255.0) as u8;
                out[p + 1] = ((sum_g * inv_a) * 255.0).round().clamp(0.0, 255.0) as u8;
                out[p + 2] = ((sum_b * inv_a) * 255.0).round().clamp(0.0, 255.0) as u8;
                out[p + 3] = ((sum_a * 0.25) * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        }
    }

    Some(out)
}

#[inline]
fn crc32_update(mut crc: u32, data: &[u8]) -> u32 {
    for &byte in data {
        crc ^= byte as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    crc
}

fn write_png_chunk(out: &mut Vec<u8>, chunk_type: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(chunk_type);
    out.extend_from_slice(data);
    let mut crc = 0xFFFF_FFFFu32;
    crc = crc32_update(crc, chunk_type);
    crc = crc32_update(crc, data);
    out.extend_from_slice(&(!crc).to_be_bytes());
}

fn adler32(data: &[u8]) -> u32 {
    const MOD_ADLER: u32 = 65_521;
    let mut s1: u32 = 1;
    let mut s2: u32 = 0;
    for chunk in data.chunks(5552) {
        for &b in chunk {
            s1 += b as u32;
            s2 += s1;
        }
        s1 %= MOD_ADLER;
        s2 %= MOD_ADLER;
    }
    (s2 << 16) | s1
}

/// Encodes top-down straight RGBA8 pixels into a 100% spec-compliant PNG using
/// uncompressed zlib-stored DEFLATE blocks (zero external image/compression crates).
pub fn encode_rgba_to_png(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    let w = width as usize;
    let h = height as usize;
    let row_bytes = w.saturating_mul(4);
    let raw_len = h.saturating_mul(row_bytes.saturating_add(1));

    let mut raw = Vec::with_capacity(raw_len);
    for y in 0..h {
        raw.push(0u8); // Filter type 0 (None)
        let start = y * row_bytes;
        let end = start + row_bytes;
        if end <= rgba.len() {
            raw.extend_from_slice(&rgba[start..end]);
        } else if start < rgba.len() {
            raw.extend_from_slice(&rgba[start..]);
            raw.resize(raw.len() + (end - rgba.len()), 0);
        } else {
            raw.resize(raw.len() + row_bytes, 0);
        }
    }

    // Wrap raw scanlines in a valid RFC-1950 zlib stream with RFC-1951 stored blocks (max 65535 B each)
    const MAX_BLOCK: usize = 65_535;
    let num_blocks = raw.len().div_ceil(MAX_BLOCK).max(1);
    let mut zlib = Vec::with_capacity(2 + raw.len() + num_blocks * 5 + 4);
    zlib.push(0x78); // CMF: DEFLATE, 32K window
    zlib.push(0x01); // FLG: FCHECK makes (0x7801 % 31 == 0), no dict, fastest level

    if raw.is_empty() {
        zlib.push(0x01); // BFINAL=1, BTYPE=00 (stored)
        zlib.extend_from_slice(&0u16.to_le_bytes());
        zlib.extend_from_slice(&0xFFFFu16.to_le_bytes());
    } else {
        let mut offset = 0usize;
        while offset < raw.len() {
            let len = (raw.len() - offset).min(MAX_BLOCK);
            let is_final = offset + len >= raw.len();
            zlib.push(if is_final { 0x01 } else { 0x00 });
            let len16 = len as u16;
            zlib.extend_from_slice(&len16.to_le_bytes());
            zlib.extend_from_slice(&(!len16).to_le_bytes());
            zlib.extend_from_slice(&raw[offset..offset + len]);
            offset += len;
        }
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut png = Vec::with_capacity(8 + 25 + 12 + zlib.len() + 12);
    png.extend_from_slice(b"\x89PNG\r\n\x1a\n");

    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&height.to_be_bytes());
    ihdr[8] = 8; // bit depth
    ihdr[9] = 6; // color type = RGBA
    ihdr[10] = 0; // compression = deflate
    ihdr[11] = 0; // filter = adaptive
    ihdr[12] = 0; // interlace = none
    write_png_chunk(&mut png, b"IHDR", &ihdr);
    write_png_chunk(&mut png, b"IDAT", &zlib);
    write_png_chunk(&mut png, b"IEND", &[]);
    png
}

/// Encodes RGBA8 pixels into a `data:image/png;base64,...` data URL.
pub fn encode_png_data_url(width: u32, height: u32, rgba: &[u8]) -> String {
    let png = encode_rgba_to_png(width, height, rgba);
    let mut out = String::with_capacity(22 + (png.len() * 4) / 3 + 4);
    out.push_str("data:image/png;base64,");
    BASE64_STANDARD.encode_string(&png, &mut out);
    out
}

/// Returns all 6 icon presets with 64x64 PNG preview data URLs for non-default presets
/// (`default` leaves `preview_data_url: None` so clients use `LC_ICON_SVG`).
pub fn list_icon_presets_with_previews() -> Vec<IconPresetPreview> {
    ICON_PRESETS
        .iter()
        .map(|preset| {
            let preview_data_url = if preset.is_default {
                None
            } else {
                render_preset_rgba(preset.id, 64).map(|rgba| encode_png_data_url(64, 64, &rgba))
            };
            IconPresetPreview {
                id: preset.id.to_string(),
                label: preset.label.to_string(),
                bg1: preset.bg1.to_string(),
                bg2: preset.bg2.to_string(),
                accent: preset.accent.to_string(),
                is_default: preset.is_default,
                light_text: preset.light_text,
                preview_data_url,
            }
        })
        .collect()
}

/// Renders all frames (`[16, 32, 48, 64]` RGBA + 256x256 PNG + 64x64 preview data URL)
/// for a built-in preset so `vault-server/src/icon.rs` can apply any preset 100% natively in Rust.
pub fn build_preset_frames(preset_id: &str) -> Option<RenderedPresetPayload> {
    let preset = find_icon_preset(preset_id)?;
    let mut frames = Vec::with_capacity(4);
    let mut preview_data_url = String::new();

    for sz in [16u32, 32, 48, 64] {
        let rgba = render_preset_rgba(preset.id, sz)?;
        if sz == 64 {
            preview_data_url = encode_png_data_url(64, 64, &rgba);
        }
        frames.push((sz, rgba));
    }

    let rgba256 = render_preset_rgba(preset.id, 256)?;
    let png256_bytes = encode_rgba_to_png(256, 256, &rgba256);

    Some(RenderedPresetPayload {
        icon_id: preset.id.to_string(),
        label: preset.label.to_string(),
        preview_data_url,
        png256_bytes,
        frames,
    })
}

// ============================================================================
// 2. Auto-Clean State, Russian Interval Formatting & Host Normalization
// ============================================================================

pub const AUTOCLEAN_MIN_SECS: u64 = 5;
pub const AUTOCLEAN_MAX_SECS: u64 = 86_400;
pub const AUTOCLEAN_DEFAULT_SECS: u64 = 600;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AutoCleanConfig {
    pub enabled: bool,
    pub interval_seconds: u64,
}

impl Default for AutoCleanConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            interval_seconds: AUTOCLEAN_DEFAULT_SECS,
        }
    }
}

impl AutoCleanConfig {
    pub fn normalized(self) -> Self {
        let clamped = if self.interval_seconds == 0 {
            AUTOCLEAN_DEFAULT_SECS
        } else {
            self.interval_seconds
                .clamp(AUTOCLEAN_MIN_SECS, AUTOCLEAN_MAX_SECS)
        };
        Self {
            enabled: self.enabled,
            interval_seconds: clamped,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AutoCleanStatus {
    pub enabled: bool,
    pub interval_seconds: u64,
    pub next_run_ms: u64,
    pub remaining_secs: u64,
    pub last_summary: String,
    pub formatted_interval: String,
    pub formatted_remaining: String,
}

impl AutoCleanStatus {
    pub fn from_state(
        config: &AutoCleanConfig,
        next_run_ms: u64,
        now_ms: u64,
        last_summary: String,
    ) -> Self {
        let interval_seconds = if config.interval_seconds == 0 {
            AUTOCLEAN_DEFAULT_SECS
        } else {
            config
                .interval_seconds
                .clamp(AUTOCLEAN_MIN_SECS, AUTOCLEAN_MAX_SECS)
        };
        let remaining_secs = if config.enabled && next_run_ms > now_ms {
            (next_run_ms - now_ms).div_ceil(1000)
        } else {
            0
        };
        let formatted_interval = format_interval_ru(interval_seconds);
        let formatted_remaining = if remaining_secs > 0 {
            format_interval_ru(remaining_secs)
        } else {
            String::new()
        };
        Self {
            enabled: config.enabled,
            interval_seconds,
            next_run_ms,
            remaining_secs,
            last_summary,
            formatted_interval,
            formatted_remaining,
        }
    }
}

/// Clamps auto-clean interval seconds into `5..=86400`, using default `600` when `0` is passed
/// (matching JS `Math.max(5, Math.min(86400, Math.round(intervalSeconds || 600)))`).
#[inline]
pub fn clamp_autoclean_interval_secs(secs: i64) -> u64 {
    if secs == 0 {
        return AUTOCLEAN_DEFAULT_SECS;
    }
    if secs < AUTOCLEAN_MIN_SECS as i64 {
        return AUTOCLEAN_MIN_SECS;
    }
    if secs > AUTOCLEAN_MAX_SECS as i64 {
        return AUTOCLEAN_MAX_SECS;
    }
    secs as u64
}

/// Formats a duration in seconds in Russian (`1 ч 5 мин 10 сек`), matching JS `formatIntervalRu`.
pub fn format_interval_ru(total_sec: u64) -> String {
    let s = total_sec.max(1);
    let h = s / 3600;
    let m = (s % 3600) / 60;
    let sec = s % 60;
    let mut parts: Vec<String> = Vec::with_capacity(3);
    if h > 0 {
        parts.push(format!("{h} ч"));
    }
    if m > 0 {
        parts.push(format!("{m} мин"));
    }
    if sec > 0 || parts.is_empty() {
        parts.push(format!("{sec} сек"));
    }
    parts.join(" ")
}

/// Splits clamped auto-clean seconds into `(value, unit)` where unit is `"hour"`, `"min"`, or `"sec"`.
#[inline]
pub fn split_seconds_to_unit(total_sec: u64) -> (u64, &'static str) {
    let s = if total_sec == 0 {
        AUTOCLEAN_DEFAULT_SECS
    } else {
        total_sec.clamp(AUTOCLEAN_MIN_SECS, AUTOCLEAN_MAX_SECS)
    };
    if s >= 3600 && s % 3600 == 0 {
        (s / 3600, "hour")
    } else if s >= 60 && s % 60 == 0 {
        (s / 60, "min")
    } else {
        (s, "sec")
    }
}

/// Normalizes a raw URL or host string into a lowercase hostname without leading `www.`.
pub fn normalize_site_host(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let lowered = trimmed.to_lowercase();
    let after_scheme = if let Some(pos) = lowered.find("://") {
        &lowered[pos + 3..]
    } else {
        lowered.as_str()
    };

    // Extract authority before path/query/fragment
    let authority = after_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("");
    if authority.is_empty() {
        return String::new();
    }

    // Strip optional userinfo (`user:pass@host`)
    let host_port = authority
        .rsplit_once('@')
        .map(|(_, h)| h)
        .unwrap_or(authority);

    // Handle bracketed IPv6 (`[::1]:8080`) or standard `host:port`
    let host = if let Some(rest) = host_port.strip_prefix('[') {
        if let Some(end) = rest.find(']') {
            &host_port[..=end + 1]
        } else {
            host_port
        }
    } else {
        host_port.split(':').next().unwrap_or("")
    };

    let clean = host.trim().strip_prefix("www.").unwrap_or(host.trim());
    clean.to_string()
}

/// Returns `true` if `host` matches or is a subdomain of any entry in `saved`.
pub fn is_site_always_active(host: &str, saved: &[String]) -> bool {
    let h = normalize_site_host(host);
    if h.is_empty() {
        return false;
    }
    saved.iter().any(|entry| {
        let s = normalize_site_host(entry);
        !s.is_empty()
            && (h == s
                || (h.len() > s.len()
                    && h.ends_with(&s)
                    && h.as_bytes()[h.len() - s.len() - 1] == b'.'))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn verify_png_structure(png: &[u8], expected_w: u32, expected_h: u32) {
        assert!(png.len() > 33, "PNG too small");
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n", "invalid PNG magic");

        let mut pos = 8usize;
        let mut saw_ihdr = false;
        let mut saw_idat = false;
        let mut saw_iend = false;

        while pos + 12 <= png.len() {
            let len = u32::from_be_bytes([png[pos], png[pos + 1], png[pos + 2], png[pos + 3]])
                as usize;
            let chunk_type = &png[pos + 4..pos + 8];
            let data_start = pos + 8;
            let data_end = data_start + len;
            assert!(data_end + 4 <= png.len(), "chunk out of bounds");
            let data = &png[data_start..data_end];
            let stored_crc = u32::from_be_bytes([
                png[data_end],
                png[data_end + 1],
                png[data_end + 2],
                png[data_end + 3],
            ]);
            let mut calc_crc = 0xFFFF_FFFFu32;
            calc_crc = crc32_update(calc_crc, chunk_type);
            calc_crc = crc32_update(calc_crc, data);
            assert_eq!(!calc_crc, stored_crc, "CRC32 mismatch on chunk {:?}", chunk_type);

            match chunk_type {
                b"IHDR" => {
                    assert_eq!(len, 13);
                    assert_eq!(u32::from_be_bytes([data[0], data[1], data[2], data[3]]), expected_w);
                    assert_eq!(u32::from_be_bytes([data[4], data[5], data[6], data[7]]), expected_h);
                    assert_eq!(data[8], 8);
                    assert_eq!(data[9], 6);
                    saw_ihdr = true;
                }
                b"IDAT" => {
                    assert!(len >= 6);
                    let cmf = data[0] as u16;
                    let flg = data[1] as u16;
                    assert_eq!((cmf * 256 + flg) % 31, 0, "invalid zlib FCHECK");
                    // Parse all RFC-1951 stored blocks and verify Adler-32
                    let mut zpos = 2usize;
                    let mut raw_scanlines = Vec::new();
                    let mut saw_final = false;
                    while zpos + 5 <= data.len() - 4 {
                        let bheader = data[zpos];
                        let block_len = u16::from_le_bytes([data[zpos + 1], data[zpos + 2]]);
                        let block_nlen = u16::from_le_bytes([data[zpos + 3], data[zpos + 4]]);
                        assert_eq!(block_len, !block_nlen, "DEFLATE stored LEN/NLEN mismatch");
                        zpos += 5;
                        let bend = zpos + block_len as usize;
                        assert!(bend <= data.len() - 4, "DEFLATE block overflows IDAT");
                        raw_scanlines.extend_from_slice(&data[zpos..bend]);
                        zpos = bend;
                        if bheader & 0x01 != 0 {
                            saw_final = true;
                            break;
                        }
                    }
                    assert!(saw_final, "missing BFINAL DEFLATE block");
                    assert_eq!(zpos, data.len() - 4, "unexpected bytes before Adler-32");
                    let expected_raw_len = (expected_h as usize) * ((expected_w as usize) * 4 + 1);
                    assert_eq!(raw_scanlines.len(), expected_raw_len);
                    let stored_adler = u32::from_be_bytes([
                        data[zpos],
                        data[zpos + 1],
                        data[zpos + 2],
                        data[zpos + 3],
                    ]);
                    assert_eq!(adler32(&raw_scanlines), stored_adler, "Adler-32 mismatch");
                    saw_idat = true;
                }
                b"IEND" => {
                    assert_eq!(len, 0);
                    saw_iend = true;
                }
                _ => {}
            }
            pos = data_end + 4;
        }

        assert_eq!(pos, png.len(), "trailing bytes after IEND");
        assert!(saw_ihdr && saw_idat && saw_iend);
    }

    #[test]
    fn all_six_presets_render_valid_rgba_and_png() {
        assert_eq!(ICON_PRESETS.len(), 6);
        for preset in ICON_PRESETS {
            let rgba = render_preset_rgba(preset.id, 64).expect("preset must render");
            assert_eq!(rgba.len(), 64 * 64 * 4);
            // Center pixel must be opaque accent color
            let center = (32 * 64 + 32) * 4;
            assert_eq!(rgba[center + 3], 255);
            // Corner pixel (0, 0) outside circle must be transparent
            assert_eq!(rgba[3], 0);

            let png = encode_rgba_to_png(64, 64, &rgba);
            verify_png_structure(&png, 64, 64);
        }
        assert!(render_preset_rgba("nonexistent", 64).is_none());
        assert!(render_preset_rgba("cobalt", 0).is_none());
    }

    #[test]
    fn list_presets_and_build_frames_match_contract() {
        let list = list_icon_presets_with_previews();
        assert_eq!(list.len(), 6);
        assert!(list[0].is_default);
        assert!(list[0].preview_data_url.is_none());
        for item in &list[1..] {
            let url = item.preview_data_url.as_deref().expect("non-default preview");
            assert!(url.starts_with("data:image/png;base64,"));
        }

        let payload = build_preset_frames("emerald").expect("emerald payload");
        assert_eq!(payload.icon_id, "emerald");
        assert_eq!(payload.label, "Изумруд");
        assert!(payload.preview_data_url.starts_with("data:image/png;base64,"));
        assert_eq!(payload.frames.len(), 4);
        assert_eq!(payload.frames[0].0, 16);
        assert_eq!(payload.frames[0].1.len(), 16 * 16 * 4);
        assert_eq!(payload.frames[3].0, 64);
        assert_eq!(payload.frames[3].1.len(), 64 * 64 * 4);
        // 256x256 RGBA spans > 65535 raw bytes, exercising multi-block stored DEFLATE!
        verify_png_structure(&payload.png256_bytes, 256, 256);
    }

    #[test]
    fn autoclean_clamping_formatting_and_units() {
        assert_eq!(clamp_autoclean_interval_secs(0), 600);
        assert_eq!(clamp_autoclean_interval_secs(-10), 5);
        assert_eq!(clamp_autoclean_interval_secs(3), 5);
        assert_eq!(clamp_autoclean_interval_secs(45), 45);
        assert_eq!(clamp_autoclean_interval_secs(999_999), 86_400);

        assert_eq!(format_interval_ru(0), "1 сек");
        assert_eq!(format_interval_ru(45), "45 сек");
        assert_eq!(format_interval_ru(60), "1 мин");
        assert_eq!(format_interval_ru(3600), "1 ч");
        assert_eq!(format_interval_ru(3600 + 5 * 60 + 10), "1 ч 5 мин 10 сек");

        assert_eq!(split_seconds_to_unit(0), (10, "min"));
        assert_eq!(split_seconds_to_unit(7200), (2, "hour"));
        assert_eq!(split_seconds_to_unit(600), (10, "min"));
        assert_eq!(split_seconds_to_unit(95), (95, "sec"));

        let status = AutoCleanStatus::from_state(
            &AutoCleanConfig {
                enabled: true,
                interval_seconds: 600,
            },
            10_000 + 65_000,
            10_000,
            "Очищено 120 МБ".to_string(),
        );
        assert_eq!(status.remaining_secs, 65);
        assert_eq!(status.formatted_interval, "10 мин");
        assert_eq!(status.formatted_remaining, "1 мин 5 сек");
    }

    #[test]
    fn host_normalization_and_always_active_matching() {
        assert_eq!(
            normalize_site_host("https://WWW.YouTube.com/watch?v=abc"),
            "youtube.com"
        );
        assert_eq!(
            normalize_site_host("http://music.example.com:443/playlist/1"),
            "music.example.com"
        );
        assert_eq!(normalize_site_host("www.GitHub.com/user"), "github.com");
        assert_eq!(normalize_site_host("  "), "");

        let saved = vec!["youtube.com".to_string(), "https://www.twitch.tv".to_string()];
        assert!(is_site_always_active("https://www.youtube.com/feed", &saved));
        assert!(is_site_always_active("music.youtube.com", &saved));
        assert!(is_site_always_active("clips.twitch.tv", &saved));
        assert!(!is_site_always_active("notyoutube.com", &saved));
        assert!(!is_site_always_active("", &saved));
    }
}
