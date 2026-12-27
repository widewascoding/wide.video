//! Frame-accurate time types. Seconds exist only at media/API boundaries.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::ops::{Add, Sub};

/// A position or duration on the timeline, measured in whole frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Frame(pub i64);

impl Frame {
    pub const ZERO: Frame = Frame(0);

    pub const fn new(frames: i64) -> Self {
        Frame(frames)
    }

    pub const fn get(self) -> i64 {
        self.0
    }

    pub fn checked_add(self, rhs: Frame) -> Option<Frame> {
        self.0.checked_add(rhs.0).map(Frame)
    }

    pub fn checked_sub(self, rhs: Frame) -> Option<Frame> {
        self.0.checked_sub(rhs.0).map(Frame)
    }
}

impl Add for Frame {
    type Output = Frame;
    fn add(self, rhs: Frame) -> Frame {
        Frame(self.0 + rhs.0)
    }
}

impl Sub for Frame {
    type Output = Frame;
    fn sub(self, rhs: Frame) -> Frame {
        Frame(self.0 - rhs.0)
    }
}

impl fmt::Display for Frame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Half-open timeline range `[start, end)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimeRange {
    pub start: Frame,
    pub duration: Frame,
}

impl TimeRange {
    pub const fn new(start: Frame, duration: Frame) -> Self {
        Self { start, duration }
    }

    pub fn end(self) -> Frame {
        self.start + self.duration
    }

    pub fn contains(self, frame: Frame) -> bool {
        frame >= self.start && frame < self.end()
    }

    pub fn overlaps(self, other: TimeRange) -> bool {
        self.start < other.end() && other.start < self.end()
    }

    pub fn is_valid(self) -> bool {
        self.start >= Frame::ZERO && self.duration > Frame::ZERO
    }
}

/// A positive rational frame rate, e.g. 30000/1001 or 25/1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrameRate {
    pub num: u32,
    pub den: u32,
}

impl FrameRate {
    pub fn new(num: u32, den: u32) -> Result<Self, TimeError> {
        if num == 0 || den == 0 {
            return Err(TimeError::ZeroRate);
        }
        Ok(Self { num, den })
    }

    pub fn fps(self) -> f64 {
        f64::from(self.num) / f64::from(self.den)
    }

    /// Convert a frame index to an MLT clock string (`HH:MM:SS.mmm`).
    ///
    /// MLT stores clock times at millisecond precision. Rounding is done with
    /// integer arithmetic so the result is deterministic on every platform.
    pub fn frame_to_mlt_clock(self, frame: Frame) -> String {
        let total_ms = rounded_div(
            i128::from(frame.0) * 1000 * i128::from(self.den),
            i128::from(self.num),
        )
        .max(0);
        format_clock_ms(total_ms)
    }

    /// Parse an MLT clock string (`HH:MM:SS.mmm`) into the nearest frame.
    pub fn mlt_clock_to_frame(self, clock: &str) -> Result<Frame, TimeError> {
        let ms = parse_clock_ms(clock)?;
        let frame = rounded_div(
            i128::from(ms) * i128::from(self.num),
            1000 * i128::from(self.den),
        );
        i64::try_from(frame)
            .map(Frame)
            .map_err(|_| TimeError::OutOfRange)
    }

    /// Duration in frames for a source length given as milliseconds.
    pub fn ms_to_frames(self, ms: i64) -> Frame {
        let frame = rounded_div(
            i128::from(ms) * i128::from(self.num),
            1000 * i128::from(self.den),
        );
        Frame(frame as i64)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TimeError {
    #[error("frame rate numerator and denominator must be non-zero")]
    ZeroRate,
    #[error("invalid MLT clock string: {0}")]
    InvalidClock(String),
    #[error("time value is out of range")]
    OutOfRange,
}

fn rounded_div(num: i128, den: i128) -> i128 {
    debug_assert!(den > 0);
    if num >= 0 {
        (num + den / 2) / den
    } else {
        (num - den / 2) / den
    }
}

fn format_clock_ms(total_ms: i128) -> String {
    let ms = total_ms % 1000;
    let total_s = total_ms / 1000;
    let s = total_s % 60;
    let total_m = total_s / 60;
    let m = total_m % 60;
    let h = total_m / 60;
    format!("{h:02}:{m:02}:{s:02}.{ms:03}")
}

fn parse_clock_ms(clock: &str) -> Result<i64, TimeError> {
    let invalid = || TimeError::InvalidClock(clock.to_string());
    let (hms, ms_part) = clock.split_once('.').ok_or_else(invalid)?;
    if ms_part.len() > 3 || !ms_part.chars().all(|c| c.is_ascii_digit()) {
        return Err(invalid());
    }
    let millis: i64 = match ms_part.len() {
        0 => return Err(invalid()),
        1 => ms_part.parse::<i64>().map_err(|_| invalid())? * 100,
        2 => ms_part.parse::<i64>().map_err(|_| invalid())? * 10,
        3 => ms_part.parse::<i64>().map_err(|_| invalid())?,
        _ => return Err(invalid()),
    };
    let parts: Vec<&str> = hms.split(':').collect();
    if parts.len() != 3 {
        return Err(invalid());
    }
    let h: i64 = parts[0].parse().map_err(|_| invalid())?;
    let m: i64 = parts[1].parse().map_err(|_| invalid())?;
    let s: i64 = parts[2].parse().map_err(|_| invalid())?;
    if h < 0 || !(0..60).contains(&m) || !(0..60).contains(&s) {
        return Err(invalid());
    }
    let total = ((h * 60 + m) * 60 + s)
        .checked_mul(1000)
        .and_then(|v| v.checked_add(millis))
        .ok_or(TimeError::OutOfRange)?;
    Ok(total)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_roundtrip_25fps() {
        let rate = FrameRate::new(25, 1).unwrap();
        assert_eq!(rate.frame_to_mlt_clock(Frame(0)), "00:00:00.000");
        assert_eq!(rate.frame_to_mlt_clock(Frame(25)), "00:00:01.000");
        assert_eq!(rate.frame_to_mlt_clock(Frame(1500)), "00:01:00.000");
        assert_eq!(rate.mlt_clock_to_frame("00:00:01.000").unwrap(), Frame(25));
        assert_eq!(rate.mlt_clock_to_frame("00:00:00.040").unwrap(), Frame(1));
    }

    #[test]
    fn clock_roundtrip_23976() {
        let rate = FrameRate::new(24000, 1001).unwrap();
        for frame in [0, 1, 24, 239, 2400, 100000] {
            let clock = rate.frame_to_mlt_clock(Frame(frame));
            let back = rate.mlt_clock_to_frame(&clock).unwrap();
            assert!((back.0 - frame).abs() <= 1, "frame {frame} -> {clock} -> {back}");
        }
    }

    #[test]
    fn rejects_bad_rates_and_clocks() {
        assert!(FrameRate::new(0, 1).is_err());
        assert!(FrameRate::new(25, 0).is_err());
        let rate = FrameRate::new(25, 1).unwrap();
        assert!(rate.mlt_clock_to_frame("nope").is_err());
        assert!(rate.mlt_clock_to_frame("00:99:00.000").is_err());
    }

    #[test]
    fn range_overlap_is_half_open() {
        let a = TimeRange::new(Frame(0), Frame(10));
        let b = TimeRange::new(Frame(10), Frame(5));
        assert!(!a.overlaps(b));
        assert!(a.contains(Frame(9)));
        assert!(!a.contains(Frame(10)));
    }
}
