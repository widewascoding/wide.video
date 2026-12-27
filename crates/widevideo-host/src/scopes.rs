//! Colour scopes for grading: histogram, luma waveform and Cb/Cr vectorscope
//! measured from a real rendered RGB frame.
//!
//! The RPC layer renders one project frame to PNG, this module decodes that
//! PNG to raw RGB24 through the sibling `ffmpeg` and reduces the pixels to
//! fixed-size bins so the shell and other clients can draw the scopes without
//! doing any pixel work themselves.

use crate::error::HostError;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Bins per channel in the RGB and luma histograms (256 / 64 = 4 levels per bin).
pub const HISTOGRAM_BINS: usize = 64;
/// Horizontal sample columns in the luma waveform.
pub const WAVEFORM_COLUMNS: usize = 64;
/// Luma buckets in the waveform (256 / 32 = 8 levels per bucket).
pub const WAVEFORM_LEVELS: usize = 32;
/// Cells per axis in the Cb/Cr vectorscope grid.
pub const VECTORSCOPE_GRID: usize = 16;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Histogram {
    pub r: Vec<u32>,
    pub g: Vec<u32>,
    pub b: Vec<u32>,
    pub luma: Vec<u32>,
}

/// Waveform density as `counts[level * columns + column]`; level 0 is black,
/// level `levels - 1` is white.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Waveform {
    pub columns: usize,
    pub levels: usize,
    pub counts: Vec<u32>,
}

/// Vectorscope density as `counts[y * grid + x]` where x is Cb and y is Cr,
/// both mapped from full-range 0..=255 (128 = neutral) across the grid.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Vectorscope {
    pub grid: usize,
    pub counts: Vec<u32>,
    pub max: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScopeReport {
    pub width: u32,
    pub height: u32,
    pub pixels: u64,
    pub histogram: Histogram,
    pub waveform: Waveform,
    pub vectorscope: Vectorscope,
    pub mean_luma: f64,
    pub min_luma: u8,
    pub max_luma: u8,
    pub mean_rgb: [f64; 3],
}

fn round3(value: f64) -> f64 {
    (value * 1000.0).round() / 1000.0
}

/// Reduce a packed RGB24 buffer (`width * height * 3` bytes, row-major) to
/// colour scopes. Luma uses Rec.709 weights (`0.2126 R + 0.7152 G + 0.0722 B`).
pub fn compute_scopes(rgb: &[u8], width: u32, height: u32) -> Result<ScopeReport, HostError> {
    if width == 0 || height == 0 {
        return Err(HostError::Media(
            "scope frame must have a positive width and height".into(),
        ));
    }
    let expected = width as usize * height as usize * 3;
    if rgb.len() != expected {
        return Err(HostError::Media(format!(
            "expected {expected} RGB bytes for {width}x{height}, got {}",
            rgb.len()
        )));
    }
    let mut hist_r = vec![0u32; HISTOGRAM_BINS];
    let mut hist_g = vec![0u32; HISTOGRAM_BINS];
    let mut hist_b = vec![0u32; HISTOGRAM_BINS];
    let mut hist_luma = vec![0u32; HISTOGRAM_BINS];
    let mut waveform = vec![0u32; WAVEFORM_COLUMNS * WAVEFORM_LEVELS];
    let mut vectorscope = vec![0u32; VECTORSCOPE_GRID * VECTORSCOPE_GRID];
    let (w, h) = (width as usize, height as usize);
    let mut luma_sum = 0.0f64;
    let mut r_sum = 0u64;
    let mut g_sum = 0u64;
    let mut b_sum = 0u64;
    let mut min_luma = 255u8;
    let mut max_luma = 0u8;

    for y in 0..h {
        let row = y * w * 3;
        for x in 0..w {
            let i = row + x * 3;
            let (r8, g8, b8) = (rgb[i], rgb[i + 1], rgb[i + 2]);
            let (r, g, b) = (r8 as f64, g8 as f64, b8 as f64);
            let luma = (0.2126 * r + 0.7152 * g + 0.0722 * b)
                .round()
                .clamp(0.0, 255.0) as u8;

            hist_r[(r8 as usize) >> 2] += 1;
            hist_g[(g8 as usize) >> 2] += 1;
            hist_b[(b8 as usize) >> 2] += 1;
            hist_luma[(luma as usize) >> 2] += 1;
            let column = x * WAVEFORM_COLUMNS / w;
            waveform[(luma as usize >> 3) * WAVEFORM_COLUMNS + column] += 1;

            // BT.709 Cb/Cr centred on 128 for full-range 8-bit values.
            let cb = (-0.1146 * r - 0.3854 * g + 0.5 * b) + 128.0;
            let cr = (0.5 * r - 0.4542 * g - 0.0458 * b) + 128.0;
            let cx = ((cb.clamp(0.0, 255.0) / 256.0 * VECTORSCOPE_GRID as f64).floor() as usize)
                .min(VECTORSCOPE_GRID - 1);
            let cy = ((cr.clamp(0.0, 255.0) / 256.0 * VECTORSCOPE_GRID as f64).floor() as usize)
                .min(VECTORSCOPE_GRID - 1);
            vectorscope[cy * VECTORSCOPE_GRID + cx] += 1;

            luma_sum += luma as f64;
            r_sum += r8 as u64;
            g_sum += g8 as u64;
            b_sum += b8 as u64;
            min_luma = min_luma.min(luma);
            max_luma = max_luma.max(luma);
        }
    }

    let pixels = (w * h) as u64;
    let max = vectorscope.iter().copied().max().unwrap_or(0);
    Ok(ScopeReport {
        width,
        height,
        pixels,
        histogram: Histogram {
            r: hist_r,
            g: hist_g,
            b: hist_b,
            luma: hist_luma,
        },
        waveform: Waveform {
            columns: WAVEFORM_COLUMNS,
            levels: WAVEFORM_LEVELS,
            counts: waveform,
        },
        vectorscope: Vectorscope {
            grid: VECTORSCOPE_GRID,
            counts: vectorscope,
            max,
        },
        mean_luma: round3(luma_sum / pixels as f64),
        min_luma,
        max_luma,
        mean_rgb: [
            round3(r_sum as f64 / pixels as f64),
            round3(g_sum as f64 / pixels as f64),
            round3(b_sum as f64 / pixels as f64),
        ],
    })
}

/// Read width and height from a PNG's IHDR chunk without decoding the image.
fn png_dimensions(png: &Path) -> Result<(u32, u32), HostError> {
    let bytes = std::fs::read(png)
        .map_err(|err| HostError::io(format!("failed to read {}", png.display()), err))?;
    const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    if bytes.len() < 24 || bytes[..8] != SIGNATURE || &bytes[12..16] != b"IHDR" {
        return Err(HostError::Media(format!(
            "{} is not a PNG image",
            png.display()
        )));
    }
    let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    if width == 0 || height == 0 {
        return Err(HostError::Media(format!(
            "{} has zero dimensions ({width}x{height})",
            png.display()
        )));
    }
    Ok((width, height))
}

/// Decode a PNG still to packed RGB24 using `ffmpeg`.
pub fn decode_png_rgb(
    png: &Path,
    ffmpeg: Option<PathBuf>,
) -> Result<(Vec<u8>, u32, u32), HostError> {
    let (width, height) = png_dimensions(png)?;
    let ffmpeg = crate::media::resolve_tool(ffmpeg, "WIDEVIDEO_FFMPEG", "ffmpeg.exe", "ffmpeg.exe");
    let output = Command::new(&ffmpeg)
        .arg("-v")
        .arg("error")
        .arg("-i")
        .arg(png)
        .args(["-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
        .output()
        .map_err(|err| {
            HostError::Media(format!(
                "failed to launch {} to decode {}: {err}",
                ffmpeg.display(),
                png.display()
            ))
        })?;
    if !output.status.success() {
        return Err(HostError::Media(format!(
            "ffmpeg could not decode {}: {}",
            png.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    let expected = width as usize * height as usize * 3;
    if output.stdout.len() != expected {
        return Err(HostError::Media(format!(
            "decoded {} bytes from {} (expected {expected} for {width}x{height})",
            output.stdout.len(),
            png.display()
        )));
    }
    Ok((output.stdout, width, height))
}

/// Decode a PNG still and compute its colour scopes.
pub fn scopes_from_png(png: &Path, ffmpeg: Option<PathBuf>) -> Result<ScopeReport, HostError> {
    let (rgb, width, height) = decode_png_rgb(png, ffmpeg)?;
    compute_scopes(&rgb, width, height)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scopes_measure_known_pixels() {
        // 2x2 frame: red, green / blue, black.
        let rgb = [
            255u8, 0, 0, 0, 255, 0, //
            0, 0, 255, 0, 0, 0,
        ];
        let report = compute_scopes(&rgb, 2, 2).unwrap();
        assert_eq!(report.width, 2);
        assert_eq!(report.height, 2);
        assert_eq!(report.pixels, 4);

        // RGB histograms: 255 lands in the top bin, 0 in the bottom bin.
        assert_eq!(report.histogram.r.len(), HISTOGRAM_BINS);
        assert_eq!(report.histogram.r[63], 1);
        assert_eq!(report.histogram.r[0], 3);
        assert_eq!(report.histogram.g[63], 1);
        assert_eq!(report.histogram.g[0], 3);
        assert_eq!(report.histogram.b[63], 1);
        assert_eq!(report.histogram.b[0], 3);

        // Rec.709 luma: red 54, green 182, blue 18, black 0 -> bins 13, 45, 4, 0.
        assert_eq!(report.histogram.luma[13], 1);
        assert_eq!(report.histogram.luma[45], 1);
        assert_eq!(report.histogram.luma[4], 1);
        assert_eq!(report.histogram.luma[0], 1);
        assert_eq!(report.histogram.luma.iter().sum::<u32>(), 4);
        assert_eq!(report.min_luma, 0);
        assert_eq!(report.max_luma, 182);
        assert_eq!(report.mean_luma, 63.5);

        // Waveform: x=0 -> column 0, x=1 -> column 32; levels are luma >> 3.
        assert_eq!(report.waveform.columns, WAVEFORM_COLUMNS);
        assert_eq!(report.waveform.levels, WAVEFORM_LEVELS);
        assert_eq!(report.waveform.counts.len(), 64 * 32);
        assert_eq!(report.waveform.counts[(54u8 >> 3) as usize * 64 + 0], 1);
        assert_eq!(report.waveform.counts[(182u8 >> 3) as usize * 64 + 32], 1);
        assert_eq!(report.waveform.counts[(18u8 >> 3) as usize * 64 + 0], 1);
        assert_eq!(report.waveform.counts[0 * 64 + 32], 1);
        assert_eq!(report.waveform.counts.iter().sum::<u32>(), 4);

        // Vectorscope accounts for every pixel.
        assert_eq!(report.vectorscope.grid, VECTORSCOPE_GRID);
        assert_eq!(report.vectorscope.counts.len(), 256);
        assert_eq!(report.vectorscope.counts.iter().sum::<u32>(), 4);
        assert!(report.vectorscope.max >= 1);

        assert_eq!(report.mean_rgb, [63.75, 63.75, 63.75]);
    }

    #[test]
    fn scopes_reject_bad_buffers_and_extreme_white() {
        assert!(compute_scopes(&[0; 5], 2, 2).is_err());
        assert!(compute_scopes(&[], 0, 0).is_err());
        let white = [255u8; 3 * 4];
        let report = compute_scopes(&white, 2, 2).unwrap();
        assert_eq!(report.min_luma, 255);
        assert_eq!(report.max_luma, 255);
        assert_eq!(report.mean_luma, 255.0);
        assert_eq!(report.waveform.counts[31 * 64], 2, "both columns on white level");
        assert_eq!(report.waveform.counts[31 * 64 + 32], 2);
        assert!(compute_scopes(&[], 1, 1).is_err());
    }
}
