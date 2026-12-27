//! Shared helpers for AAF timeline export and import: identifier generation,
//! edit-unit conversions and media URL handling.

use super::store::{self, Auid, MobId};
use widevideo_core::FrameRate;

/// Sample rate at which audio tracks and sound descriptors are written. The
/// project model stores audio clip times in frames and does not record a file
/// sample rate, so audio slots use a fixed 48 kHz edit rate.
pub const AAF_AUDIO_SAMPLE_RATE: u32 = 48_000;

fn div_round(value: i128, divisor: i128) -> i64 {
    let divisor = divisor.max(1);
    if value >= 0 {
        ((value + divisor / 2) / divisor) as i64
    } else {
        -(((-value) + divisor / 2) / divisor) as i64
    }
}

/// Convert a frame position at `rate` to 48 kHz audio samples.
pub(crate) fn frame_to_samples(frame: i64, rate: FrameRate) -> i64 {
    let num = i128::from(rate.num.max(1));
    let den = i128::from(rate.den.max(1));
    div_round(
        i128::from(frame) * i128::from(AAF_AUDIO_SAMPLE_RATE) * den,
        num,
    )
}

/// Convert 48 kHz audio samples back to frames at `rate`.
#[allow(dead_code)]
pub(crate) fn samples_to_frame(samples: i64, rate: FrameRate) -> i64 {
    let num = i128::from(rate.num.max(1));
    let den = i128::from(rate.den.max(1));
    div_round(
        i128::from(samples) * num,
        i128::from(AAF_AUDIO_SAMPLE_RATE) * den,
    )
}

/// Convert a position in edit units at `edit_rate` (`numerator/denominator`
/// edits per second) to project frames at `project_rate`.
pub(crate) fn units_to_frames(
    units: i64,
    edit_rate: (i64, i64),
    project_rate: FrameRate,
) -> Option<i64> {
    let (ernum, erden) = edit_rate;
    if ernum <= 0 || erden <= 0 || project_rate.num == 0 || project_rate.den == 0 {
        return None;
    }
    Some(div_round(
        i128::from(units) * i128::from(erden) * i128::from(project_rate.num),
        i128::from(ernum) * i128::from(project_rate.den),
    ))
}

fn fnv1a(bytes: &[u8], basis: u64) -> u64 {
    let mut hash = basis;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// A deterministic, well-formed looking 16-byte AUID derived from `seed`.
pub(crate) fn hash16(seed: &str) -> Auid {
    let a = fnv1a(seed.as_bytes(), 0xcbf2_9ce4_8422_2325);
    let b = fnv1a(seed.as_bytes(), a ^ 0x9e37_79b9_7f4a_7c15);
    let mut out = [0u8; 16];
    out[..8].copy_from_slice(&a.to_le_bytes());
    out[8..].copy_from_slice(&b.to_le_bytes());
    out
}

/// A deterministic 32-byte MobID for `seed`: a 12-byte SMPTE UMID label and
/// material-number header followed by 16 bytes of material derived from the
/// seed.
pub(crate) fn mob_id(seed: &str) -> MobId {
    let mut id = [0u8; 32];
    id[..12].copy_from_slice(&[
        0x06, 0x0a, 0x2b, 0x34, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x0f, 0x00,
    ]);
    id[12] = 0x13;
    id[16..].copy_from_slice(&hash16(seed));
    id
}

/// A weak reference to a definition/mob collection member keyed by `key`.
pub(crate) fn weak_ref(
    type_name: &str,
    key: Vec<u8>,
) -> Result<store::Value, String> {
    let (_, path) = store::model::weak_target(type_name)?;
    Ok(store::Value::Weak { path, key })
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

pub(crate) fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            if let (Some(high), Some(low)) =
                (hex_value(bytes[index + 1]), hex_value(bytes[index + 2]))
            {
                out.push(high * 16 + low);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Convert a media resource path to a `file://` URL for a NetworkLocator.
/// Relative paths are made absolute-looking so the URL stays well formed;
/// Windows drive paths become `file:///C:/...`.
pub(crate) fn path_to_url(resource: &str) -> String {
    let normalised = resource.trim().replace('\\', "/");
    if normalised.starts_with("file:") {
        return normalised;
    }
    let mut encoded = String::new();
    for ch in normalised.chars() {
        match ch {
            ' ' => encoded.push_str("%20"),
            '%' => encoded.push_str("%25"),
            '#' => encoded.push_str("%23"),
            '?' => encoded.push_str("%3F"),
            '"' => encoded.push_str("%22"),
            _ => encoded.push(ch),
        }
    }
    if encoded.starts_with('/') {
        format!("file://{encoded}")
    } else {
        format!("file:///{encoded}")
    }
}

/// Convert a NetworkLocator URL (or a plain path) to a filesystem path.
/// Returns `None` for unsupported URI schemes.
pub(crate) fn url_to_path(src: &str) -> Option<String> {
    let raw = src.trim();
    if raw.is_empty() {
        return None;
    }
    let Some(after) = raw.strip_prefix("file://") else {
        if raw.contains("://") {
            return None;
        }
        return Some(percent_decode(raw));
    };
    let after = after.strip_prefix("localhost").unwrap_or(after);
    let decoded = percent_decode(after);
    let bytes = decoded.as_bytes();
    // Windows drive URL: `/D:/media/...` -> `D:/media/...`.
    if bytes.len() >= 3 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() && bytes[2] == b':' {
        return Some(decoded[1..].to_string());
    }
    // Windows drive URL without the third slash: `file://D:/media/...`.
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Some(decoded);
    }
    // UNC share: `server/share/...` -> `\\server\share\...`.
    if !decoded.starts_with('/') && decoded.contains('/') {
        return Some(format!("\\\\{}", decoded.replace('/', "\\")));
    }
    Some(decoded)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_and_sample_conversions_round_trip() {
        let pal = FrameRate::new(25, 1).unwrap();
        assert_eq!(frame_to_samples(25, pal), 48_000);
        assert_eq!(samples_to_frame(48_000, pal), 25);
        let ntsc = FrameRate::new(30_000, 1001).unwrap();
        for frame in [0, 1, 2, 25, 1001, 108_000] {
            let samples = frame_to_samples(frame, ntsc);
            assert_eq!(samples_to_frame(samples, ntsc), frame);
        }
        assert_eq!(units_to_frames(48_000, (48_000, 1), pal), Some(25));
        assert_eq!(units_to_frames(25, (1, 1), pal), Some(625));
        assert_eq!(units_to_frames(1, (0, 1), pal), None);
    }

    #[test]
    fn urls_and_identifiers_are_well_formed() {
        assert_eq!(path_to_url("C:\\media\\Shot One.mov"), "file:///C:/media/Shot%20One.mov");
        assert_eq!(
            url_to_path("file:///C:/media/Shot%20One.mov").as_deref(),
            Some("C:/media/Shot One.mov")
        );
        assert_eq!(
            url_to_path("file://C:/media/Shot%20One.mov").as_deref(),
            Some("C:/media/Shot One.mov")
        );
        assert_eq!(url_to_path("file://localhost/C:/media/a.mov").as_deref(), Some("C:/media/a.mov"));
        assert_eq!(url_to_path("https://example.com/a.mov"), None);
        let a = mob_id("one");
        let b = mob_id("two");
        assert_eq!(a.len(), 32);
        assert_ne!(a, b);
        assert_eq!(a[..12], mob_id("other")[..12]);
    }
}
