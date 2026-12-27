// SPDX-License-Identifier: AGPL-3.0-only
//! RFC-002 Section 3.3 Worker screenshot fast non-pure-black check + WebP compression.

use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};

use image::codecs::webp::WebPEncoder;
use image::imageops::FilterType;
use image::{ColorType, DynamicImage, GenericImageView};

const MAX_WEBP_TARGET_BYTES: usize = 150 * 1024;
const MAX_SCREENSHOT_DIM: u32 = 1600;

/// Fast non-pure-black pixel check: rejects dead/locked-screen all-black captures
/// (< 0.5% of sampled pixels with Rec.601 luma > 8).
pub(super) fn is_pure_black_image(img: &DynamicImage) -> bool {
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return true;
    }
    let step_x = (w / 64).max(1);
    let step_y = (h / 64).max(1);
    let mut total = 0u64;
    let mut non_black = 0u64;
    let rgba = img.to_rgba8();
    let mut y = 0;
    while y < h {
        let mut x = 0;
        while x < w {
            let p = rgba.get_pixel(x, y);
            let luma = (299u32 * u32::from(p[0]) + 587u32 * u32::from(p[1]) + 114u32 * u32::from(p[2])) / 1000;
            if luma > 8 {
                non_black += 1;
            }
            total += 1;
            x += step_x;
        }
        y += step_y;
    }
    total == 0 || (non_black * 200) < total
}

fn encode_webp_lossless(rgb: &image::RgbImage) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let encoder = WebPEncoder::new_lossless(&mut out);
    encoder
        .encode(rgb.as_raw(), rgb.width(), rgb.height(), ColorType::Rgb8.into())
        .map_err(|e| format!("webp encode failed: {e}"))?;
    Ok(out)
}

fn try_cwebp_lossy(raw_bytes: &[u8], quality: u8) -> Option<Vec<u8>> {
    let dir = tempfile::tempdir().ok()?;
    let in_path = dir.path().join("in.png");
    let out_path = dir.path().join("out.webp");
    fs::write(&in_path, raw_bytes).ok()?;
    let status = Command::new("cwebp")
        .args(["-quiet", "-q", &quality.to_string()])
        .arg(&in_path)
        .arg("-o")
        .arg(&out_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .ok()?;
    if !status.success() {
        return None;
    }
    let bytes = fs::read(&out_path).ok()?;
    (bytes.len() > 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP").then_some(bytes)
}

/// Validates non-black content and compresses PNG/JPEG/BMP screenshots into compact WebP.
pub(super) fn compress_worker_screenshot_to_webp(raw_bytes: &[u8]) -> Result<Vec<u8>, String> {
    let img = image::load_from_memory(raw_bytes)
        .map_err(|e| format!("invalid screenshot image: {e}"))?;
    if is_pure_black_image(&img) {
        return Err("screenshot_black_frame_rejected".into());
    }
    let (w, h) = img.dimensions();
    let resized = if w > MAX_SCREENSHOT_DIM || h > MAX_SCREENSHOT_DIM {
        img.resize(MAX_SCREENSHOT_DIM, MAX_SCREENSHOT_DIM, FilterType::Triangle)
    } else {
        img
    };

    // Prefer system `cwebp -q 78` if installed for true lossy VP8 WebP.
    if resized.dimensions() == (w, h) {
        if let Some(lossy) = try_cwebp_lossy(raw_bytes, 78) {
            if lossy.len() <= MAX_WEBP_TARGET_BYTES {
                return Ok(lossy);
            }
        }
    }

    let mut rgb = resized.to_rgb8();
    let mut encoded = encode_webp_lossless(&rgb)?;
    if encoded.len() <= MAX_WEBP_TARGET_BYTES {
        return Ok(encoded);
    }

    // Pure-Rust size-bounded fallback: gently quantize low-order RGB noise bits and bound to 1280px.
    let compact = if rgb.width() > 1280 || rgb.height() > 1280 {
        DynamicImage::ImageRgb8(rgb)
            .resize(1280, 1280, FilterType::Triangle)
            .to_rgb8()
    } else {
        rgb
    };
    rgb = compact;
    for px in rgb.pixels_mut() {
        px[0] &= 0xF0;
        px[1] &= 0xF0;
        px[2] &= 0xF0;
    }
    encoded = encode_webp_lossless(&rgb)?;
    Ok(encoded)
}

/// Scans `<home>/.nola-artifacts` for image captures, rejects pure-black frames, and returns
/// `(name.webp, "image/webp", webp_bytes)` plus any diagnostic notes.
pub(super) fn collect_compressed_screenshots(
    home: &Path,
) -> (Vec<(String, &'static str, Vec<u8>)>, Vec<String>) {
    let mut out = Vec::new();
    let mut notes = Vec::new();
    let dir = home.join(".nola-artifacts");
    let Ok(entries) = fs::read_dir(&dir) else {
        return (out, notes);
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        if !matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "bmp" | "webp") {
            continue;
        }
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("capture");
        let Ok(raw) = fs::read(&path) else { continue };
        match compress_worker_screenshot_to_webp(&raw) {
            Ok(webp) => {
                out.push((format!("{stem}.webp"), "image/webp", webp));
            }
            Err(reason) => {
                notes.push(format!("{stem}.{ext}: {reason}"));
            }
        }
    }
    (out, notes)
}
