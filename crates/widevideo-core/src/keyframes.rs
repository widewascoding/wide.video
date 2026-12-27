//! MLT/Kdenlive keyframe animation strings.
//!
//! Kdenlive stores an effect's animated parameter (for example `level` on a
//! brightness filter) as a `;`-separated list of `time=value` pairs. `time`
//! is either an MLT clock (`HH:MM:SS.mmm`) or an integer frame, and an
//! interpolation marker may sit between the time and `=` (for example
//! `0~=1;10=2`). The separator characters are Kdenlive's mapping from
//! `KeyframeModel::typeMap`.
//!
//! Model keyframes are measured in clip-relative frames for clip effects and
//! timeline frames for track effects. [`parse_keyframe_string`] and
//! [`format_keyframe_string`] apply an `offset` (the clip's source in-point
//! for clip effects) at the XML boundary.

use crate::model::{Effect, Interpolation, Keyframe};
use crate::time::{Frame, FrameRate};
use std::str::FromStr;

pub fn format_number(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() < 1e15 {
        format!("{}", value as i64)
    } else {
        format!("{value}")
    }
}

/// Parse an MLT keyframe animation string into model keyframes.
///
/// `offset` is subtracted from every frame, so clip-relative effects pass the
/// clip's source in-point. Non-numeric or malformed entries return an error
/// and leave the property untouched in the DOM.
pub fn parse_keyframe_string(
    text: &str,
    rate: FrameRate,
    offset: Frame,
) -> Result<Vec<Keyframe>, String> {
    let mut keyframes: Vec<Keyframe> = Vec::new();
    for part in text.split(';') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let Some((left, right)) = part.split_once('=') else {
            return Err(format!("keyframe '{part}' has no '='"));
        };
        let mut time_text = left.trim();
        let mut interpolation = Interpolation::Linear;
        if let Some(last) = time_text.chars().last() {
            if !last.is_ascii_digit() && !last.is_ascii_whitespace() {
                if let Some(kind) = Interpolation::from_separator(last) {
                    interpolation = kind;
                    time_text = time_text[..time_text.len() - last.len_utf8()].trim();
                }
            }
        }
        let raw_frame = if time_text.contains(':') {
            rate.mlt_clock_to_frame(time_text)
                .map_err(|e| format!("invalid keyframe clock '{time_text}': {e}"))?
        } else {
            time_text
                .parse::<i64>()
                .map(Frame)
                .map_err(|_| format!("invalid keyframe frame '{time_text}'"))?
        };
        let mut value_text = right.trim();
        if let Some(last) = value_text.chars().last() {
            if !last.is_ascii_digit() && !last.is_ascii_whitespace() && last != '.' {
                if let Some(kind) = Interpolation::from_separator(last) {
                    // Some writers place the interpolation marker after the
                    // value instead of after the frame.
                    interpolation = kind;
                    value_text = value_text[..value_text.len() - last.len_utf8()].trim();
                }
            }
        }
        let value: f64 = value_text
            .parse()
            .map_err(|_| format!("invalid keyframe value '{value_text}'"))?;
        if !value.is_finite() {
            return Err(format!("keyframe value '{value_text}' is not finite"));
        }
        let frame = raw_frame - offset;
        if let Some(prev) = keyframes.last() {
            if frame <= prev.frame {
                return Err(format!(
                    "keyframe frames must be strictly increasing ({} after {})",
                    frame.get(),
                    prev.frame.get()
                ));
            }
        }
        keyframes.push(Keyframe {
            frame,
            value,
            interpolation,
        });
    }
    Ok(keyframes)
}

/// Format model keyframes as an MLT animation string. `clock` selects the
/// `HH:MM:SS.mmm` form (Kdenlive's newer files) instead of integer frames.
pub fn format_keyframe_string(
    keyframes: &[Keyframe],
    rate: FrameRate,
    offset: Frame,
    clock: bool,
) -> String {
    let mut parts = Vec::with_capacity(keyframes.len());
    for keyframe in keyframes {
        let raw = keyframe.frame + offset;
        let time = if clock {
            rate.frame_to_mlt_clock(raw)
        } else {
            raw.get().to_string()
        };
        parts.push(format!(
            "{}{}={}",
            time,
            keyframe.interpolation.separator(),
            format_number(keyframe.value)
        ));
    }
    parts.join(";")
}

/// Value of an animation at `frame` using the model's approximation: linear
/// between keyframes, held before the first and after the last, and held
/// across a discrete segment. Returns `None` when there are no keyframes.
pub fn evaluate_keyframes(keyframes: &[Keyframe], frame: Frame) -> Option<f64> {
    evaluate_keyframes_at(keyframes, frame.get() as f64)
}

/// Fractional-frame form of [`evaluate_keyframes`], used when re-timing
/// animations. A keyframe's own value wins at its exact frame, including the
/// key that ends a discrete segment.
pub fn evaluate_keyframes_at(keyframes: &[Keyframe], frame: f64) -> Option<f64> {
    if keyframes.is_empty() {
        return None;
    }
    let first = &keyframes[0];
    if frame <= first.frame.get() as f64 {
        return Some(first.value);
    }
    let last = keyframes.last().unwrap();
    if frame >= last.frame.get() as f64 {
        return Some(last.value);
    }
    for pair in keyframes.windows(2) {
        let a = &pair[0];
        let b = &pair[1];
        let af = a.frame.get() as f64;
        let bf = b.frame.get() as f64;
        if frame >= af && frame <= bf {
            if frame == af {
                return Some(a.value);
            }
            if frame == bf {
                return Some(b.value);
            }
            if a.interpolation == Interpolation::Discrete {
                return Some(a.value);
            }
            let t = (frame - af) / (bf - af);
            return Some(a.value + (b.value - a.value) * t);
        }
    }
    Some(last.value)
}

fn interpolation_at(keyframes: &[Keyframe], frame: Frame) -> Interpolation {
    interpolation_at_position(keyframes, frame.get() as f64)
}

fn interpolation_at_position(keyframes: &[Keyframe], frame: f64) -> Interpolation {
    for pair in keyframes.windows(2) {
        let af = pair[0].frame.get() as f64;
        let bf = pair[1].frame.get() as f64;
        if frame >= af && frame < bf {
            return pair[0].interpolation;
        }
    }
    if let Some(first) = keyframes.first() {
        if frame < first.frame.get() as f64 {
            return first.interpolation;
        }
    }
    keyframes
        .last()
        .map(|k| k.interpolation)
        .unwrap_or(Interpolation::Linear)
}

/// Split an animation at `at` (the left clip's duration in frames). Both
/// returned lists are relative to their half's start. When the original had
/// keyframes past `at`, boundary keyframes are added using the linear
/// approximation so both halves start/end at the interpolated value.
pub fn split_keyframes(keyframes: &[Keyframe], at: Frame) -> (Vec<Keyframe>, Vec<Keyframe>) {
    if keyframes.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let mut left: Vec<Keyframe> = keyframes
        .iter()
        .filter(|k| k.frame < at)
        .cloned()
        .collect();
    let mut right: Vec<Keyframe> = keyframes
        .iter()
        .filter(|k| k.frame >= at)
        .map(|k| Keyframe {
            frame: k.frame - at,
            value: k.value,
            interpolation: k.interpolation,
        })
        .collect();
    if !right.is_empty() {
        if at > Frame::ZERO && left.last().map(|k| k.frame) != Some(at - Frame(1)) {
            let value = evaluate_keyframes(keyframes, at - Frame(1)).unwrap_or(0.0);
            left.push(Keyframe {
                frame: at - Frame(1),
                value,
                interpolation: interpolation_at(keyframes, at - Frame(1)),
            });
        }
        if right.first().map(|k| k.frame) != Some(Frame::ZERO) {
            let value = evaluate_keyframes(keyframes, at).unwrap_or(0.0);
            right.insert(
                0,
                Keyframe {
                    frame: Frame::ZERO,
                    value,
                    interpolation: interpolation_at(keyframes, at),
                },
            );
        }
    }
    (left, right)
}

/// Keep only the part of a keyframe list active before `duration`, dropping
/// keyframes past the new end and pinning the final value at the last frame.
pub fn truncate_keyframes(keyframes: &[Keyframe], duration: Frame) -> Vec<Keyframe> {
    if keyframes.is_empty() || duration <= Frame::ZERO {
        return Vec::new();
    }
    let had_later = keyframes.iter().any(|k| k.frame >= duration);
    let mut kept: Vec<Keyframe> = keyframes
        .iter()
        .filter(|k| k.frame < duration)
        .cloned()
        .collect();
    if had_later && kept.last().map(|k| k.frame) != Some(duration - Frame(1)) {
        let value = evaluate_keyframes(keyframes, duration - Frame(1)).unwrap_or(0.0);
        kept.push(Keyframe {
            frame: duration - Frame(1),
            value,
            interpolation: interpolation_at(keyframes, duration - Frame(1)),
        });
    }
    kept
}

/// Re-time an MLT animation string through `map`, which receives an old time
/// in frames (producer-absolute for clip filters) and returns the new time in
/// frames. Only the time part of each `time=value` entry is rewritten; the
/// raw value text, interpolation markers and entry order are preserved.
/// Entries that do not parse as `time=value` are left untouched. Clocks stay
/// clocks and frame numbers stay frame numbers.
pub fn retime_animation_string<F>(text: &str, rate: FrameRate, map: F) -> String
where
    F: Fn(f64) -> f64,
{
    let mut parts: Vec<String> = Vec::new();
    let mut changed = false;
    for part in text.split(';') {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some((left, right)) = trimmed.split_once('=') else {
            parts.push(trimmed.to_string());
            continue;
        };
        let mut value_text = right.trim();
        if let Some(last) = value_text.chars().last() {
            if !last.is_ascii_digit() && !last.is_ascii_whitespace() && last != '.' {
                if Interpolation::from_separator(last).is_some() {
                    value_text = value_text[..value_text.len() - last.len_utf8()].trim();
                }
            }
        }
        if value_text.parse::<f64>().map_or(true, |v| !v.is_finite()) {
            parts.push(trimmed.to_string());
            continue;
        }
        let mut time_text = left.trim();
        let mut suffix = "";
        if let Some(last) = time_text.chars().last() {
            if !last.is_ascii_digit() && !last.is_ascii_whitespace() {
                if Interpolation::from_separator(last).is_some() {
                    suffix = &time_text[time_text.len() - last.len_utf8()..];
                    time_text = time_text[..time_text.len() - last.len_utf8()].trim();
                }
            }
        }
        let clock = time_text.contains(':');
        let old_frame = if clock {
            match rate.mlt_clock_to_frame(time_text) {
                Ok(frame) => frame,
                Err(_) => {
                    parts.push(trimmed.to_string());
                    continue;
                }
            }
        } else {
            match time_text.parse::<i64>() {
                Ok(frame) => Frame(frame),
                Err(_) => {
                    parts.push(trimmed.to_string());
                    continue;
                }
            }
        };
        let new_frame = Frame(map(old_frame.get() as f64).round() as i64);
        if new_frame != old_frame {
            changed = true;
        }
        let new_time = if clock {
            rate.frame_to_mlt_clock(new_frame)
        } else {
            new_frame.get().to_string()
        };
        parts.push(format!("{new_time}{suffix}={right}"));
    }
    if !changed {
        return text.to_string();
    }
    parts.join(";")
}

/// Re-time a clip-relative keyframe list through `map` (old clip frame →
/// new clip frame, both in frames) and clamp it to `duration`. `unmap` is the
/// inverse mapping used to sample the old curve at the new clip edges. Keys
/// whose mapped frame falls outside the new clip are dropped; when that
/// happens at an edge the old curve's value is pinned there (like
/// [`split_keyframes`]/[`truncate_keyframes`]). When rounding collapses two
/// keys onto one frame, the key closest to its unrounded mapped position wins.
pub fn retime_keyframes<M, U>(
    keyframes: &[Keyframe],
    map: M,
    unmap: U,
    duration: Frame,
) -> Vec<Keyframe>
where
    M: Fn(f64) -> f64,
    U: Fn(f64) -> f64,
{
    if keyframes.is_empty() || duration <= Frame::ZERO {
        return Vec::new();
    }
    let last = duration - Frame(1);
    let mut dropped_before = false;
    let mut dropped_after = false;
    // (keyframe, distance from its rounded frame)
    let mut mapped: Vec<(Keyframe, f64)> = Vec::with_capacity(keyframes.len() + 2);
    for keyframe in keyframes {
        let position = map(keyframe.frame.get() as f64);
        let rounded = position.round();
        let target = rounded as i64;
        if target < 0 {
            dropped_before = true;
            continue;
        }
        if target >= duration.get() {
            dropped_after = true;
            continue;
        }
        let frame = Frame(target);
        let distance = (position - rounded).abs();
        let candidate = Keyframe {
            frame,
            value: keyframe.value,
            interpolation: keyframe.interpolation,
        };
        match mapped.last_mut() {
            Some((prev, prev_distance)) if prev.frame == frame => {
                if distance + 1e-9 < *prev_distance {
                    *prev = candidate;
                    *prev_distance = distance;
                }
            }
            _ => mapped.push((candidate, distance)),
        }
    }
    let mut result: Vec<Keyframe> = mapped.into_iter().map(|(k, _)| k).collect();
    if result.is_empty() {
        let old_at = unmap(0.0);
        let value = evaluate_keyframes_at(keyframes, old_at).unwrap_or(keyframes[0].value);
        return vec![Keyframe {
            frame: Frame::ZERO,
            value,
            interpolation: Interpolation::Linear,
        }];
    }
    if dropped_before && result.first().map(|k| k.frame) != Some(Frame::ZERO) {
        let old_at = unmap(0.0);
        let value = evaluate_keyframes_at(keyframes, old_at).unwrap_or(keyframes[0].value);
        result.insert(
            0,
            Keyframe {
                frame: Frame::ZERO,
                value,
                interpolation: interpolation_at_position(keyframes, old_at),
            },
        );
    }
    if dropped_after && result.last().map(|k| k.frame) != Some(last) {
        let old_at = unmap(last.get() as f64);
        let value = evaluate_keyframes_at(keyframes, old_at).unwrap_or(keyframes[0].value);
        result.push(Keyframe {
            frame: last,
            value,
            interpolation: interpolation_at_position(keyframes, old_at),
        });
    }
    result
}

/// Validate an effect's animation invariants. Shared by model validation and
/// the engine so failures read the same everywhere.
pub fn validate_effect_animation(effect: &Effect) -> Result<(), String> {
    match (&effect.keyframe_param, effect.keyframes.is_empty()) {
        (Some(param), _) if param.trim().is_empty() => {
            return Err(format!("effect {} has an empty keyframe parameter", effect.id));
        }
        (Some(param), true) => {
            return Err(format!(
                "effect {} names keyframe_param '{param}' but has no keyframes",
                effect.id
            ));
        }
        (None, false) => {
            return Err(format!(
                "effect {} has keyframes but no keyframe_param",
                effect.id
            ));
        }
        (Some(param), false) => {
            if effect.params.contains_key(param) {
                return Err(format!(
                    "effect {} stores '{param}' both as a param and as keyframes",
                    effect.id
                ));
            }
        }
        (None, true) => {}
    }
    let mut previous: Option<Frame> = None;
    for keyframe in &effect.keyframes {
        if !keyframe.value.is_finite() {
            return Err(format!(
                "effect {} has a non-finite keyframe value",
                effect.id
            ));
        }
        if let Some(prev) = previous {
            if keyframe.frame <= prev {
                return Err(format!(
                    "effect {} keyframe frames must be strictly increasing",
                    effect.id
                ));
            }
        }
        previous = Some(keyframe.frame);
    }
    if let Some(range) = effect.in_range {
        if !range.is_valid() {
            return Err(format!("effect {} has an invalid in_range", effect.id));
        }
    }
    Ok(())
}

impl Interpolation {
    /// Separator written between a keyframe frame and `=` in MLT/Kdenlive.
    pub fn separator(self) -> &'static str {
        match self {
            Interpolation::Linear => "",
            Interpolation::Discrete => "!",
            Interpolation::Smooth => "~",
            Interpolation::SmoothLoose => "~",
            Interpolation::SmoothNatural => "$",
            Interpolation::SmoothTight => "-",
            Interpolation::SinusoidalIn => "a",
            Interpolation::SinusoidalOut => "b",
            Interpolation::SinusoidalInOut => "c",
            Interpolation::QuadraticIn => "d",
            Interpolation::QuadraticOut => "e",
            Interpolation::QuadraticInOut => "f",
            Interpolation::CubicIn => "g",
            Interpolation::CubicOut => "h",
            Interpolation::CubicInOut => "i",
            Interpolation::QuarticIn => "j",
            Interpolation::QuarticOut => "k",
            Interpolation::QuarticInOut => "l",
            Interpolation::QuinticIn => "m",
            Interpolation::QuinticOut => "n",
            Interpolation::QuinticInOut => "o",
            Interpolation::ExponentialIn => "p",
            Interpolation::ExponentialOut => "q",
            Interpolation::ExponentialInOut => "r",
            Interpolation::CircularIn => "s",
            Interpolation::CircularOut => "t",
            Interpolation::CircularInOut => "u",
            Interpolation::BackIn => "v",
            Interpolation::BackOut => "w",
            Interpolation::BackInOut => "x",
            Interpolation::ElasticIn => "y",
            Interpolation::ElasticOut => "z",
            Interpolation::ElasticInOut => "A",
            Interpolation::BounceIn => "B",
            Interpolation::BounceOut => "C",
            Interpolation::BounceInOut => "D",
        }
    }

    pub fn from_separator(ch: char) -> Option<Self> {
        Some(match ch {
            '|' | '!' => Interpolation::Discrete,
            '~' => Interpolation::Smooth,
            '$' => Interpolation::SmoothNatural,
            '-' => Interpolation::SmoothTight,
            'a' => Interpolation::SinusoidalIn,
            'b' => Interpolation::SinusoidalOut,
            'c' => Interpolation::SinusoidalInOut,
            'd' => Interpolation::QuadraticIn,
            'e' => Interpolation::QuadraticOut,
            'f' => Interpolation::QuadraticInOut,
            'g' => Interpolation::CubicIn,
            'h' => Interpolation::CubicOut,
            'i' => Interpolation::CubicInOut,
            'j' => Interpolation::QuarticIn,
            'k' => Interpolation::QuarticOut,
            'l' => Interpolation::QuarticInOut,
            'm' => Interpolation::QuinticIn,
            'n' => Interpolation::QuinticOut,
            'o' => Interpolation::QuinticInOut,
            'p' => Interpolation::ExponentialIn,
            'q' => Interpolation::ExponentialOut,
            'r' => Interpolation::ExponentialInOut,
            's' => Interpolation::CircularIn,
            't' => Interpolation::CircularOut,
            'u' => Interpolation::CircularInOut,
            'v' => Interpolation::BackIn,
            'w' => Interpolation::BackOut,
            'x' => Interpolation::BackInOut,
            'y' => Interpolation::ElasticIn,
            'z' => Interpolation::ElasticOut,
            'A' => Interpolation::ElasticInOut,
            'B' => Interpolation::BounceIn,
            'C' => Interpolation::BounceOut,
            'D' => Interpolation::BounceInOut,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Interpolation::Linear => "linear",
            Interpolation::Discrete => "discrete",
            Interpolation::Smooth => "smooth",
            Interpolation::SmoothLoose => "smooth_loose",
            Interpolation::SmoothNatural => "smooth_natural",
            Interpolation::SmoothTight => "smooth_tight",
            Interpolation::SinusoidalIn => "sinusoidal_in",
            Interpolation::SinusoidalOut => "sinusoidal_out",
            Interpolation::SinusoidalInOut => "sinusoidal_in_out",
            Interpolation::QuadraticIn => "quadratic_in",
            Interpolation::QuadraticOut => "quadratic_out",
            Interpolation::QuadraticInOut => "quadratic_in_out",
            Interpolation::CubicIn => "cubic_in",
            Interpolation::CubicOut => "cubic_out",
            Interpolation::CubicInOut => "cubic_in_out",
            Interpolation::QuarticIn => "quartic_in",
            Interpolation::QuarticOut => "quartic_out",
            Interpolation::QuarticInOut => "quartic_in_out",
            Interpolation::QuinticIn => "quintic_in",
            Interpolation::QuinticOut => "quintic_out",
            Interpolation::QuinticInOut => "quintic_in_out",
            Interpolation::ExponentialIn => "exponential_in",
            Interpolation::ExponentialOut => "exponential_out",
            Interpolation::ExponentialInOut => "exponential_in_out",
            Interpolation::CircularIn => "circular_in",
            Interpolation::CircularOut => "circular_out",
            Interpolation::CircularInOut => "circular_in_out",
            Interpolation::BackIn => "back_in",
            Interpolation::BackOut => "back_out",
            Interpolation::BackInOut => "back_in_out",
            Interpolation::ElasticIn => "elastic_in",
            Interpolation::ElasticOut => "elastic_out",
            Interpolation::ElasticInOut => "elastic_in_out",
            Interpolation::BounceIn => "bounce_in",
            Interpolation::BounceOut => "bounce_out",
            Interpolation::BounceInOut => "bounce_in_out",
        }
    }
}

impl std::fmt::Display for Interpolation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Interpolation {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let key = text.trim().to_ascii_lowercase();
        let kind = match key.as_str() {
            "linear" => Interpolation::Linear,
            "discrete" => Interpolation::Discrete,
            "smooth" => Interpolation::Smooth,
            "smooth_loose" => Interpolation::SmoothLoose,
            "smooth_natural" => Interpolation::SmoothNatural,
            "smooth_tight" => Interpolation::SmoothTight,
            "sinusoidal_in" => Interpolation::SinusoidalIn,
            "sinusoidal_out" => Interpolation::SinusoidalOut,
            "sinusoidal_in_out" => Interpolation::SinusoidalInOut,
            "quadratic_in" => Interpolation::QuadraticIn,
            "quadratic_out" => Interpolation::QuadraticOut,
            "quadratic_in_out" => Interpolation::QuadraticInOut,
            "cubic_in" => Interpolation::CubicIn,
            "cubic_out" => Interpolation::CubicOut,
            "cubic_in_out" => Interpolation::CubicInOut,
            "quartic_in" => Interpolation::QuarticIn,
            "quartic_out" => Interpolation::QuarticOut,
            "quartic_in_out" => Interpolation::QuarticInOut,
            "quintic_in" => Interpolation::QuinticIn,
            "quintic_out" => Interpolation::QuinticOut,
            "quintic_in_out" => Interpolation::QuinticInOut,
            "exponential_in" => Interpolation::ExponentialIn,
            "exponential_out" => Interpolation::ExponentialOut,
            "exponential_in_out" => Interpolation::ExponentialInOut,
            "circular_in" => Interpolation::CircularIn,
            "circular_out" => Interpolation::CircularOut,
            "circular_in_out" => Interpolation::CircularInOut,
            "back_in" => Interpolation::BackIn,
            "back_out" => Interpolation::BackOut,
            "back_in_out" => Interpolation::BackInOut,
            "elastic_in" => Interpolation::ElasticIn,
            "elastic_out" => Interpolation::ElasticOut,
            "elastic_in_out" => Interpolation::ElasticInOut,
            "bounce_in" => Interpolation::BounceIn,
            "bounce_out" => Interpolation::BounceOut,
            "bounce_in_out" => Interpolation::BounceInOut,
            other => {
                return Err(format!(
                    "unknown interpolation '{other}' (linear, discrete, smooth, ...)"
                ))
            }
        };
        Ok(kind)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rate() -> FrameRate {
        FrameRate::new(25, 1).unwrap()
    }

    #[test]
    fn parses_and_formats_clock_keyframes_with_offset() {
        let text = "00:00:00.000=1;00:00:00.040=2.17;00:00:00.080=1.48;00:00:00.160=0.86";
        let parsed = parse_keyframe_string(text, rate(), Frame::ZERO).unwrap();
        assert_eq!(parsed.len(), 4);
        assert_eq!(parsed[0].frame, Frame(0));
        assert_eq!(parsed[1].frame, Frame(1));
        assert_eq!(parsed[1].value, 2.17);
        assert_eq!(parsed[3].frame, Frame(4));
        assert_eq!(format_keyframe_string(&parsed, rate(), Frame::ZERO, true), text);
        assert_eq!(
            format_keyframe_string(&parsed, rate(), Frame::ZERO, false),
            "0=1;1=2.17;2=1.48;4=0.86"
        );
        // With a clip source_in offset the stored frames shift by offset and
        // come back unchanged when formatted.
        let shifted = format_keyframe_string(&parsed, rate(), Frame(10), true);
        assert_eq!(
            shifted,
            "00:00:00.400=1;00:00:00.440=2.17;00:00:00.480=1.48;00:00:00.560=0.86"
        );
        let reparsed = parse_keyframe_string(&shifted, rate(), Frame(10)).unwrap();
        assert_eq!(reparsed, parsed);
    }

    #[test]
    fn parses_interpolation_markers_and_rejects_bad_keyframes() {
        let parsed = parse_keyframe_string("0=1;10~=2;20!=3;30$=4;40-=5", rate(), Frame::ZERO).unwrap();
        let kinds: Vec<Interpolation> = parsed.iter().map(|k| k.interpolation).collect();
        assert_eq!(
            kinds,
            vec![
                Interpolation::Linear,
                Interpolation::Smooth,
                Interpolation::Discrete,
                Interpolation::SmoothNatural,
                Interpolation::SmoothTight
            ]
        );
        let formatted = format_keyframe_string(&parsed, rate(), Frame::ZERO, false);
        assert_eq!(formatted, "0=1;10~=2;20!=3;30$=4;40-=5");
        assert!(parse_keyframe_string("10=1;5=2", rate(), Frame::ZERO).is_err());
        assert!(parse_keyframe_string("0=x", rate(), Frame::ZERO).is_err());
        assert!(parse_keyframe_string("0", rate(), Frame::ZERO).is_err());
    }

    #[test]
    fn splits_keyframes_with_boundary_values() {
        let kfs = vec![
            Keyframe {
                frame: Frame(0),
                value: 0.0,
                interpolation: Interpolation::Linear,
            },
            Keyframe {
                frame: Frame(10),
                value: 10.0,
                interpolation: Interpolation::Linear,
            },
            Keyframe {
                frame: Frame(20),
                value: 20.0,
                interpolation: Interpolation::Linear,
            },
        ];
        let (left, right) = split_keyframes(&kfs, Frame(5));
        assert_eq!(left.len(), 2);
        assert_eq!(left[0].frame, Frame(0));
        assert_eq!(left[1].frame, Frame(4));
        assert_eq!(left[1].value, 4.0);
        assert_eq!(right.len(), 3);
        assert_eq!(right[0].frame, Frame(0));
        assert_eq!(right[0].value, 5.0);
        assert_eq!(right[1].frame, Frame(5));
        assert_eq!(right[1].value, 10.0);
        assert_eq!(right[2].frame, Frame(15));

        // Splitting exactly on a keyframe keeps it as the right start.
        let (left, right) = split_keyframes(&kfs, Frame(10));
        assert_eq!(left.last().unwrap().frame, Frame(9));
        assert_eq!(left.last().unwrap().value, 9.0);
        assert_eq!(right[0].frame, Frame(0));
        assert_eq!(right[0].value, 10.0);
        assert_eq!(right[1].frame, Frame(10));
    }

    #[test]
    fn truncation_pins_the_cut_value() {
        let kfs = vec![
            Keyframe {
                frame: Frame(0),
                value: 0.0,
                interpolation: Interpolation::Linear,
            },
            Keyframe {
                frame: Frame(10),
                value: 10.0,
                interpolation: Interpolation::Linear,
            },
        ];
        let cut = truncate_keyframes(&kfs, Frame(5));
        assert_eq!(cut.len(), 2);
        assert_eq!(cut[1].frame, Frame(4));
        assert_eq!(cut[1].value, 4.0);
        assert_eq!(truncate_keyframes(&kfs, Frame(20)), kfs);
    }

    #[test]
    fn discrete_keys_hand_their_value_to_the_next_key_at_its_exact_frame() {
        let kfs = vec![
            Keyframe {
                frame: Frame(0),
                value: 1.0,
                interpolation: Interpolation::Discrete,
            },
            Keyframe {
                frame: Frame(10),
                value: 5.0,
                interpolation: Interpolation::Linear,
            },
            Keyframe {
                frame: Frame(20),
                value: 9.0,
                interpolation: Interpolation::Linear,
            },
        ];
        assert_eq!(evaluate_keyframes(&kfs, Frame(0)), Some(1.0));
        assert_eq!(evaluate_keyframes(&kfs, Frame(9)), Some(1.0));
        // At the next keyframe's own frame its value wins over the held
        // discrete value.
        assert_eq!(evaluate_keyframes(&kfs, Frame(10)), Some(5.0));
        assert_eq!(evaluate_keyframes(&kfs, Frame(15)), Some(7.0));
        assert_eq!(evaluate_keyframes_at(&kfs, 12.5), Some(6.0));

        let (left, right) = split_keyframes(&kfs, Frame(10));
        assert_eq!(left.last().unwrap().frame, Frame(9));
        assert_eq!(left.last().unwrap().value, 1.0);
        assert_eq!(right[0].frame, Frame::ZERO);
        assert_eq!(right[0].value, 5.0, "the right half starts on the new key");
        assert_eq!(right[1].frame, Frame(10));
        assert_eq!(right[1].value, 9.0);
        // Truncating exactly on the next keyframe pins that key's value.
        let cut = truncate_keyframes(&kfs, Frame(11));
        assert_eq!(cut.last().unwrap().frame, Frame(10));
        assert_eq!(cut.last().unwrap().value, 5.0);
    }

    #[test]
    fn retiming_animation_strings_preserves_raw_values_and_time_style() {
        let text = "0=1.0;10~=2.17;20!=0.86";
        assert_eq!(
            retime_animation_string(text, rate(), |frame| frame * 0.5),
            "0=1.0;5~=2.17;10!=0.86"
        );
        let clock = "00:00:00.000=1;00:00:00.400=2.17";
        assert_eq!(
            retime_animation_string(clock, rate(), |frame| frame * 2.0),
            "00:00:00.000=1;00:00:00.800=2.17"
        );
        assert_eq!(
            retime_animation_string(clock, rate(), |frame| frame + 25.0),
            "00:00:01.000=1;00:00:01.400=2.17"
        );
        // Identity mapping and non-animation text are returned untouched.
        assert_eq!(retime_animation_string(text, rate(), |frame| frame), text);
        assert_eq!(
            retime_animation_string("D:/luts/warm.cube", rate(), |frame| frame + 5.0),
            "D:/luts/warm.cube"
        );
        assert_eq!(
            retime_animation_string("label=1;other=x", rate(), |frame| frame + 5.0),
            "label=1;other=x"
        );
    }

    #[test]
    fn retiming_keyframes_scales_pins_edges_and_resolves_collisions() {
        let kfs = vec![
            Keyframe {
                frame: Frame(0),
                value: 0.0,
                interpolation: Interpolation::Linear,
            },
            Keyframe {
                frame: Frame(10),
                value: 10.0,
                interpolation: Interpolation::Linear,
            },
            Keyframe {
                frame: Frame(20),
                value: 20.0,
                interpolation: Interpolation::Linear,
            },
        ];
        // At 2x speed: keys 0/10 map to 0/5; key 20 maps to 10, past a
        // 5-frame duration, so the value at the old frame 8 is pinned at 4.
        let fast = retime_keyframes(&kfs, |f| f * 0.5, |f| f * 2.0, Frame(5));
        assert_eq!(fast.len(), 2);
        assert_eq!(fast[0].frame, Frame(0));
        assert_eq!(fast[0].value, 0.0);
        assert_eq!(fast[1].frame, Frame(4));
        assert_eq!(fast[1].value, 8.0);

        // At 4x speed keys 0/1/4 round to 0/0/1: the key nearest its unrounded
        // position (key 0 at 0.0) wins the collision.
        let dense = vec![
            Keyframe {
                frame: Frame(0),
                value: 0.0,
                interpolation: Interpolation::Linear,
            },
            Keyframe {
                frame: Frame(1),
                value: 1.0,
                interpolation: Interpolation::Linear,
            },
            Keyframe {
                frame: Frame(4),
                value: 4.0,
                interpolation: Interpolation::Linear,
            },
        ];
        let squeezed = retime_keyframes(&dense, |f| f * 0.25, |f| f * 4.0, Frame(10));
        assert_eq!(squeezed.len(), 2);
        assert_eq!(squeezed[0].frame, Frame(0));
        assert_eq!(squeezed[0].value, 0.0);
        assert_eq!(squeezed[1].frame, Frame(1));
        assert_eq!(squeezed[1].value, 4.0);

        // Mapping past the final key drops everything; the old start value
        // is held at frame 0.
        let late = retime_keyframes(&kfs, |f| f - 50.0, |f| f + 50.0, Frame(10));
        assert_eq!(late.len(), 1);
        assert_eq!(late[0].frame, Frame(0));
        assert_eq!(late[0].value, 20.0);
    }
}
