//! SubRip (`.srt`) caption parsing and formatting.
//!
//! Captions are plain text with frame-accurate start/end times. SRT itself
//! stores millisecond timestamps, so conversion rounds to the nearest frame at
//! the project frame rate. Only text is carried (simple inline HTML tags and
//! the common entities are unwrapped) because native title clips hold plain
//! text; positioning and styling extensions in SRT timing lines are ignored.

use crate::time::{Frame, FrameRate};

/// A single caption cue. `end` is exclusive, matching `TimeRange` semantics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptionCue {
    pub start: Frame,
    pub end: Frame,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SrtError {
    #[error("SRT timing line is malformed: {0}")]
    BadTiming(String),
    #[error("SRT cue {cue} ends at or before it starts")]
    EmptyRange { cue: usize },
    #[error("SRT cue {cue} has no text")]
    EmptyText { cue: usize },
    #[error("SRT cue {cue} time is out of range")]
    OutOfRange { cue: usize },
}

/// Convert a frame index to SRT milliseconds (`HH:MM:SS,mmm`).
pub fn srt_timestamp(frame: Frame, rate: FrameRate) -> String {
    let total_ms = rounded_div(
        i128::from(frame.get()) * 1000 * i128::from(rate.den),
        i128::from(rate.num),
    )
    .max(0);
    let ms = total_ms % 1000;
    let total_secs = total_ms / 1000;
    let secs = total_secs % 60;
    let mins = (total_secs / 60) % 60;
    let hours = total_secs / 3600;
    format!("{hours:02}:{mins:02}:{secs:02},{ms:03}")
}

/// Parse an SRT timestamp (`HH:MM:SS,mmm`; a dot is accepted for the
/// milliseconds separator) into milliseconds since the start.
pub fn parse_srt_timestamp(raw: &str) -> Option<i64> {
    let raw = raw.trim();
    let (clock, ms_part) = raw.rsplit_once([',', '.'])?;
    let mut parts = clock.split(':');
    let hours: i64 = parts.next()?.trim().parse().ok()?;
    let minutes: i64 = parts.next()?.trim().parse().ok()?;
    let seconds: i64 = parts.next()?.trim().parse().ok()?;
    if parts.next().is_some() || hours < 0 || !(0..60).contains(&minutes) || !(0..60).contains(&seconds) {
        return None;
    }
    let ms_text = ms_part.trim();
    if ms_text.len() != 3 || !ms_text.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let ms: i64 = ms_text.parse().ok()?;
    Some(((hours * 60 + minutes) * 60 + seconds) * 1000 + ms)
}

fn rounded_div(num: i128, den: i128) -> i128 {
    if den == 0 {
        return 0;
    }
    if num >= 0 {
        (num + den / 2) / den
    } else {
        -((-num + den / 2) / den)
    }
}

fn ms_to_frame(ms: i64, rate: FrameRate) -> Option<Frame> {
    let frame = rounded_div(
        i128::from(ms) * i128::from(rate.num),
        1000 * i128::from(rate.den),
    );
    i64::try_from(frame).ok().map(Frame)
}

fn is_simple_markup_tag(inner: &str) -> bool {
    let trimmed = inner.trim();
    let lower = trimmed.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix('/') {
        return matches!(rest.trim(), "i" | "b" | "u" | "font");
    }
    matches!(lower.as_str(), "i" | "b" | "u" | "font") || lower.starts_with("font ")
}

/// Unwrap the limited inline markup SRT files commonly use (`<i>`, `<b>`,
/// `<u>`, `<font ...>` tags and `&amp;`/`&lt;`/`&gt;` entities). Any other
/// angle-bracketed text (like `a < b` or `<angle>`) is kept literally.
fn clean_caption_text(raw: &str) -> String {
    let mut without_tags = String::with_capacity(raw.len());
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] == '<' {
            if let Some(close) = chars[i + 1..].iter().position(|&c| c == '>') {
                let inner: String = chars[i + 1..i + 1 + close].iter().collect();
                if is_simple_markup_tag(&inner) {
                    i += close + 2;
                    continue;
                }
            }
        }
        without_tags.push(chars[i]);
        i += 1;
    }
    without_tags
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// Parse an SRT document into cues expressed in frames at `rate`.
///
/// Blocks are separated by blank lines; the numeric index line is optional,
/// and cues may arrive out of order (they are kept in file order). Text lines
/// are joined with `\n`, inline tags are stripped and empty cues are rejected.
pub fn parse_srt(input: &str, rate: FrameRate) -> Result<Vec<CaptionCue>, SrtError> {
    let input = input.strip_prefix('\u{feff}').unwrap_or(input);
    let normalized = input.replace("\r\n", "\n").replace('\r', "\n");
    let mut cues = Vec::new();
    let mut block: Vec<&str> = Vec::new();
    let mut cue_index = 0usize;

    fn flush(
        block: &mut Vec<&str>,
        rate: FrameRate,
        cue_index: &mut usize,
        cues: &mut Vec<CaptionCue>,
    ) -> Result<(), SrtError> {
        while block.last().is_some_and(|line| line.trim().is_empty()) {
            block.pop();
        }
        if block.is_empty() {
            return Ok(());
        }
        *cue_index += 1;
        let cue_no = *cue_index;
        let mut lines = block.iter().map(|line| line.trim_end()).collect::<Vec<_>>();
        if let Some((line_index, _)) = lines
            .iter()
            .enumerate()
            .find(|(_, line)| line.contains("-->"))
        {
            let timing = lines[line_index].trim();
            let (start_raw, rest) = timing
                .split_once("-->")
                .ok_or_else(|| SrtError::BadTiming(timing.to_string()))?;
            let end_raw = rest.split_whitespace().next().unwrap_or("");
            let start_ms =
                parse_srt_timestamp(start_raw).ok_or_else(|| SrtError::BadTiming(timing.to_string()))?;
            let end_ms =
                parse_srt_timestamp(end_raw).ok_or_else(|| SrtError::BadTiming(timing.to_string()))?;
            let start = ms_to_frame(start_ms, rate).ok_or(SrtError::OutOfRange { cue: cue_no })?;
            let end = ms_to_frame(end_ms, rate).ok_or(SrtError::OutOfRange { cue: cue_no })?;
            if end <= start {
                return Err(SrtError::EmptyRange { cue: cue_no });
            }
            let text = lines
                .drain(line_index + 1..)
                .map(clean_caption_text)
                .collect::<Vec<_>>()
                .join("\n");
            let text = text.trim_matches('\n').trim_end().to_string();
            if text.trim().is_empty() {
                return Err(SrtError::EmptyText { cue: cue_no });
            }
            cues.push(CaptionCue { start, end, text });
            block.clear();
            Ok(())
        } else {
            Err(SrtError::BadTiming(block.join(" / ")))
        }
    }

    for line in normalized.split('\n') {
        if line.trim().is_empty() {
            flush(&mut block, rate, &mut cue_index, &mut cues)?;
        } else {
            block.push(line);
        }
    }
    flush(&mut block, rate, &mut cue_index, &mut cues)?;
    Ok(cues)
}

/// Format cues as an SRT document, numbered sequentially in the given order.
/// Cue ranges must be positive (an invalid range is clamped to one frame).
pub fn format_srt(cues: &[CaptionCue], rate: FrameRate) -> String {
    let mut out = String::new();
    for (index, cue) in cues.iter().enumerate() {
        let end = if cue.end > cue.start {
            cue.end
        } else {
            cue.start + Frame(1)
        };
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&format!(
            "{}\n{} --> {}\n{}\n",
            index + 1,
            srt_timestamp(cue.start, rate),
            srt_timestamp(end, rate),
            cue.text
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rate() -> FrameRate {
        FrameRate::new(25, 1).unwrap()
    }

    #[test]
    fn format_then_parse_round_trips_cues_exactly() {
        let cues = vec![
            CaptionCue {
                start: Frame(0),
                end: Frame(50),
                text: "Héllo Ω — 世界".into(),
            },
            CaptionCue {
                start: Frame(75),
                end: Frame(125),
                text: "Second line\nwith <angle> & amp".into(),
            },
        ];
        let srt = format_srt(&cues, rate());
        assert!(srt.starts_with("1\n00:00:00,000 --> 00:00:02,000\nHéllo Ω — 世界\n"));
        assert!(srt.contains("2\n00:00:03,000 --> 00:00:05,000\nSecond line\nwith <angle> & amp\n"));
        let parsed = parse_srt(&srt, rate()).unwrap();
        assert_eq!(parsed, cues);
    }

    #[test]
    fn parse_accepts_optional_index_crlf_bom_dot_timestamps_and_markup() {
        let input = "\u{feff}1\r\n00:00:01.000 --> 00:00:02.500 X1:10 X2:20\r\n<i>Italic</i> &amp; <b>bold</b>\r\n\r\n\r\n00:00:03,000 --> 00:00:04,000\r\nNo index line\r\n";
        let cues = parse_srt(input, rate()).unwrap();
        assert_eq!(cues.len(), 2);
        assert_eq!(cues[0].start, Frame(25));
        assert_eq!(cues[0].end, Frame(63)); // 2.5 s * 25 = 62.5 -> 63 (nearest)
        assert_eq!(cues[0].text, "Italic & bold");
        assert_eq!(cues[1].start, Frame(75));
        assert_eq!(cues[1].end, Frame(100));
        assert_eq!(cues[1].text, "No index line");
    }

    #[test]
    fn parse_rejects_malformed_empty_and_reversed_cues() {
        assert!(matches!(
            parse_srt("1\n00:00:00 --> 00:00:01\nBad\n", rate()),
            Err(SrtError::BadTiming(_))
        ));
        assert_eq!(
            parse_srt("1\n00:00:02,000 --> 00:00:02,000\nZero\n", rate()),
            Err(SrtError::EmptyRange { cue: 1 })
        );
        assert_eq!(
            parse_srt("1\n00:00:01,000 --> 00:00:02,000\n\n", rate()),
            Err(SrtError::EmptyText { cue: 1 })
        );
        assert_eq!(
            parse_srt("1\n00:00:01,000 --> 00:00:02,000\n   \n", rate()),
            Err(SrtError::EmptyText { cue: 1 })
        );
        // Angle-bracketed text that is not simple markup stays literal.
        let literal = parse_srt("1\n00:00:01,000 --> 00:00:02,000\na < b and <angle>\n", rate()).unwrap();
        assert_eq!(literal[0].text, "a < b and <angle>");
        assert!(parse_srt("", rate()).unwrap().is_empty());
        assert_eq!(parse_srt_timestamp("00:01:02,500"), Some(62_500));
        assert_eq!(parse_srt_timestamp("00:61:02,500"), None);
        assert_eq!(parse_srt_timestamp("garbage"), None);
    }

    #[test]
    fn ntsc_rates_round_trip_within_one_frame() {
        let rate = FrameRate::new(30_000, 1001).unwrap();
        let cues = vec![CaptionCue {
            start: Frame(30),
            end: Frame(90),
            text: "Cue".into(),
        }];
        let srt = format_srt(&cues, rate);
        let parsed = parse_srt(&srt, rate).unwrap();
        assert_eq!(parsed, cues);
    }
}
