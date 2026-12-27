//! Colour grading model: lift/gamma/gain values, validation, presets and the
//! MLT `lift_gamma_gain` effect mapping used by `set_clip_grade`.

use crate::model::{Effect, ParamValue};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Deterministic model id of the lift/gamma/gain effect on a clip.
pub const COLOR_GRADE_EFFECT_ID: &str = "grade-lgg";
/// MLT/Kdenlive service id of the lift/gamma/gain filter.
pub const COLOR_GRADE_SERVICE: &str = "lift_gamma_gain";

/// Deterministic model id of the 3D LUT effect on a clip.
pub const LUT_EFFECT_ID: &str = "grade-lut";
/// MLT service id of the FFmpeg 3D LUT filter.
pub const LUT_EFFECT_SERVICE: &str = "avfilter.lut3d";
/// Parameter naming the LUT file (`avfile` on FFmpeg filters is exposed as `av.file` by MLT).
pub const LUT_FILE_PARAM: &str = "av.file";
/// Accepted LUT file extensions (lower-case).
pub const LUT_EXTENSIONS: &[&str] = &["cube", "3dl", "dat", "m3d"];

/// Validate a LUT file path: non-empty and a supported extension. Returns the
/// trimmed path. File existence is checked by the caller (CLI / shell / host).
pub fn validate_lut_path(path: &str) -> Result<String, String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err("LUT path must not be empty".to_string());
    }
    let extension = std::path::Path::new(trimmed)
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
        .unwrap_or_default();
    if !LUT_EXTENSIONS.contains(&extension.as_str()) {
        return Err(format!(
            "LUT file must be .cube, .3dl, .dat or .m3d: '{trimmed}'"
        ));
    }
    Ok(trimmed.to_string())
}

/// Build the model effect that applies the LUT at `path`.
pub fn lut_effect(path: &str) -> Effect {
    let mut params = BTreeMap::new();
    params.insert(
        LUT_FILE_PARAM.to_string(),
        ParamValue::Text(path.to_string()),
    );
    Effect {
        id: LUT_EFFECT_ID.to_string(),
        service: LUT_EFFECT_SERVICE.to_string(),
        params,
        keyframe_param: None,
        keyframes: Vec::new(),
        disabled: false,
        in_range: None,
    }
}

/// Path of the LUT applied by `effect`, if the effect is a LUT with a file.
pub fn lut_path_from_effect(effect: &Effect) -> Option<String> {
    match effect.params.get(LUT_FILE_PARAM) {
        Some(ParamValue::Text(path)) if !path.trim().is_empty() => Some(path.clone()),
        _ => None,
    }
}

pub const MIN_LIFT: f64 = -1.0;
pub const MAX_LIFT: f64 = 1.0;
pub const MIN_GAMMA: f64 = 0.1;
pub const MAX_GAMMA: f64 = 5.0;
pub const MIN_GAIN: f64 = 0.0;
pub const MAX_GAIN: f64 = 5.0;

fn default_lift() -> [f64; 3] {
    [0.0, 0.0, 0.0]
}

fn default_gamma() -> [f64; 3] {
    [1.0, 1.0, 1.0]
}

fn default_gain() -> [f64; 3] {
    [1.0, 1.0, 1.0]
}

/// A clip's colour grade as three RGB triples: lift (shadows), gamma
/// (midtones) and gain (highlights), matching MLT's `lift_gamma_gain` filter.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ColorGrade {
    #[serde(default = "default_lift")]
    pub lift: [f64; 3],
    #[serde(default = "default_gamma")]
    pub gamma: [f64; 3],
    #[serde(default = "default_gain")]
    pub gain: [f64; 3],
}

impl Default for ColorGrade {
    fn default() -> Self {
        Self::neutral()
    }
}

impl ColorGrade {
    /// No grading: zero lift, unity gamma and unity gain.
    pub const fn neutral() -> Self {
        Self {
            lift: [0.0, 0.0, 0.0],
            gamma: [1.0, 1.0, 1.0],
            gain: [1.0, 1.0, 1.0],
        }
    }

    /// True when every value matches the neutral grade within 1e-9.
    pub fn is_neutral(&self) -> bool {
        const EPS: f64 = 1e-9;
        self.lift.iter().all(|v| v.abs() < EPS)
            && self.gamma.iter().all(|v| (v - 1.0).abs() < EPS)
            && self.gain.iter().all(|v| (v - 1.0).abs() < EPS)
    }

    /// Check finiteness and the allowed ranges per channel.
    pub fn validate(&self) -> Result<(), String> {
        let lift_ok = self
            .lift
            .iter()
            .all(|v| v.is_finite() && (MIN_LIFT..=MAX_LIFT).contains(v));
        if !lift_ok {
            return Err(format!(
                "lift values must be finite and between {MIN_LIFT} and {MAX_LIFT}"
            ));
        }
        let gamma_ok = self
            .gamma
            .iter()
            .all(|v| v.is_finite() && (MIN_GAMMA..=MAX_GAMMA).contains(v));
        if !gamma_ok {
            return Err(format!(
                "gamma values must be finite and between {MIN_GAMMA} and {MAX_GAMMA}"
            ));
        }
        let gain_ok = self
            .gain
            .iter()
            .all(|v| v.is_finite() && (MIN_GAIN..=MAX_GAIN).contains(v));
        if !gain_ok {
            return Err(format!(
                "gain values must be finite and between {MIN_GAIN} and {MAX_GAIN}"
            ));
        }
        Ok(())
    }

    /// Map to the nine MLT `lift_gamma_gain` filter parameters.
    pub fn params(&self) -> BTreeMap<String, ParamValue> {
        let mut params = BTreeMap::new();
        let channels = ["r", "g", "b"];
        for (i, ch) in channels.iter().enumerate() {
            params.insert(format!("lift_{ch}"), ParamValue::Number(self.lift[i]));
            params.insert(format!("gamma_{ch}"), ParamValue::Number(self.gamma[i]));
            params.insert(format!("gain_{ch}"), ParamValue::Number(self.gain[i]));
        }
        params
    }

    /// Build the model effect that represents this grade.
    pub fn effect(&self) -> Effect {
        Effect {
            id: COLOR_GRADE_EFFECT_ID.to_string(),
            service: COLOR_GRADE_SERVICE.to_string(),
            params: self.params(),
            keyframe_param: None,
            keyframes: Vec::new(),
            disabled: false,
            in_range: None,
        }
    }

    /// Recover a grade from an effect's params (missing params take neutral
    /// defaults). Returns `None` when a value is not numeric.
    pub fn from_effect(effect: &Effect) -> Option<Self> {
        let number = |name: &str, fallback: f64| -> Option<f64> {
            match effect.params.get(name) {
                Some(ParamValue::Number(v)) => Some(*v),
                Some(ParamValue::Text(text)) => text.trim().parse::<f64>().ok(),
                Some(ParamValue::Bool(_)) => None,
                None => Some(fallback),
            }
        };
        let channel = |prefix: &str, fallback: f64| -> Option<[f64; 3]> {
            Some([
                number(&format!("{prefix}_r"), fallback)?,
                number(&format!("{prefix}_g"), fallback)?,
                number(&format!("{prefix}_b"), fallback)?,
            ])
        };
        Some(Self {
            lift: channel("lift", 0.0)?,
            gamma: channel("gamma", 1.0)?,
            gain: channel("gain", 1.0)?,
        })
    }
}

/// A named starting point for grading.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ColorGradePreset {
    pub name: &'static str,
    pub label: &'static str,
    pub grade: ColorGrade,
}

const PRESETS: &[ColorGradePreset] = &[
    ColorGradePreset {
        name: "neutral",
        label: "Neutral",
        grade: ColorGrade::neutral(),
    },
    ColorGradePreset {
        name: "warm",
        label: "Warm Film",
        grade: ColorGrade {
            lift: [0.02, 0.01, 0.0],
            gamma: [1.02, 1.0, 0.97],
            gain: [1.08, 1.03, 0.94],
        },
    },
    ColorGradePreset {
        name: "cool",
        label: "Cool",
        grade: ColorGrade {
            lift: [-0.01, 0.0, 0.02],
            gamma: [0.97, 1.0, 1.03],
            gain: [0.94, 1.02, 1.1],
        },
    },
    ColorGradePreset {
        name: "teal-orange",
        label: "Teal & Orange",
        grade: ColorGrade {
            lift: [-0.01, 0.02, 0.03],
            gamma: [1.05, 1.0, 0.98],
            gain: [1.1, 1.02, 0.92],
        },
    },
    ColorGradePreset {
        name: "film-fade",
        label: "Film Fade",
        grade: ColorGrade {
            lift: [0.06, 0.05, 0.04],
            gamma: [0.95, 0.97, 1.0],
            gain: [0.95, 0.95, 0.98],
        },
    },
    ColorGradePreset {
        name: "high-contrast",
        label: "High Contrast",
        grade: ColorGrade {
            lift: [-0.03, -0.03, -0.03],
            gamma: [1.12, 1.12, 1.12],
            gain: [1.08, 1.08, 1.08],
        },
    },
];

/// All built-in colour grade presets in menu order.
pub fn presets() -> &'static [ColorGradePreset] {
    PRESETS
}

/// Look up a preset by name (`warm`, `teal-orange`, case-insensitive, `_`
/// accepted for `-`).
pub fn lookup_preset(name: &str) -> Option<ColorGradePreset> {
    let key = name.trim().to_ascii_lowercase().replace('_', "-");
    PRESETS.iter().copied().find(|preset| preset.name == key)
}
