//! Motion model: zoom and repositioning of a clip through MLT's `qtblend`
//! filter, whose `rect` parameter places the frame inside the output raster.

use crate::model::{Effect, ParamValue};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Deterministic model id of the motion effect on a clip.
pub const MOTION_EFFECT_ID: &str = "motion-qtblend";
/// MLT service id of the composite/transform filter.
pub const MOTION_EFFECT_SERVICE: &str = "qtblend";
/// Name of the rectangle parameter carrying position and size.
pub const MOTION_RECT_PARAM: &str = "rect";

pub const MIN_ZOOM: f64 = 0.05;
pub const MAX_ZOOM: f64 = 10.0;

fn default_zoom() -> f64 {
    1.0
}

fn default_center() -> f64 {
    0.5
}

/// A clip's placement in the output frame: `zoom` scales the picture (1.0 is
/// fit to frame, 2.0 is 2x punch-in) and `center_x` / `center_y` give where the
/// centre of the scaled picture lands, as a fraction of output width/height
/// (0.5/0.5 is centred; moving the centre right shows more of the left side).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Motion {
    #[serde(default = "default_zoom")]
    pub zoom: f64,
    #[serde(default = "default_center")]
    pub center_x: f64,
    #[serde(default = "default_center")]
    pub center_y: f64,
}

impl Default for Motion {
    fn default() -> Self {
        Self::neutral()
    }
}

impl Motion {
    /// Fit to frame, centred.
    pub const fn neutral() -> Self {
        Self {
            zoom: 1.0,
            center_x: 0.5,
            center_y: 0.5,
        }
    }

    /// True when the motion matches the neutral placement within 1e-9.
    pub fn is_neutral(&self) -> bool {
        const EPS: f64 = 1e-9;
        (self.zoom - 1.0).abs() < EPS
            && (self.center_x - 0.5).abs() < EPS
            && (self.center_y - 0.5).abs() < EPS
    }

    /// Check finiteness and the allowed ranges.
    pub fn validate(&self) -> Result<(), String> {
        if !self.zoom.is_finite() || !(MIN_ZOOM..=MAX_ZOOM).contains(&self.zoom) {
            return Err(format!(
                "zoom must be finite and between {MIN_ZOOM} and {MAX_ZOOM}"
            ));
        }
        if !self.center_x.is_finite() || !(0.0..=1.0).contains(&self.center_x) {
            return Err("center_x must be finite and between 0 and 1".to_string());
        }
        if !self.center_y.is_finite() || !(0.0..=1.0).contains(&self.center_y) {
            return Err("center_y must be finite and between 0 and 1".to_string());
        }
        Ok(())
    }

    /// MLT `rect` animation string in percentages of the output frame:
    /// `x%/y%:w%xh%:100`.
    pub fn rect_string(&self) -> String {
        let width = 100.0 / self.zoom;
        let height = 100.0 / self.zoom;
        let x = self.center_x * 100.0 - width / 2.0;
        let y = self.center_y * 100.0 - height / 2.0;
        format!("{x:.3}%/{y:.3}%:{width:.3}%x{height:.3}%:100")
    }

    /// Map to the MLT `qtblend` filter parameters.
    pub fn params(&self) -> BTreeMap<String, ParamValue> {
        let mut params = BTreeMap::new();
        params.insert(
            MOTION_RECT_PARAM.to_string(),
            ParamValue::Text(self.rect_string()),
        );
        params
    }

    /// Build the model effect that represents this motion.
    pub fn effect(&self) -> Effect {
        Effect {
            id: MOTION_EFFECT_ID.to_string(),
            service: MOTION_EFFECT_SERVICE.to_string(),
            params: self.params(),
            keyframe_param: None,
            keyframes: Vec::new(),
            disabled: false,
            in_range: None,
        }
    }

    /// Recover motion from a percentage `rect` string (missing parts take
    /// neutral values). Returns `None` for pixel or malformed rectangles.
    pub fn from_rect(rect: &str) -> Option<Self> {
        let mut fields = rect.trim().split(':');
        let position = fields.next()?;
        let size = fields.next()?;
        let (xs, ys) = position.split_once('/')?;
        let (ws, hs) = size.split_once('x')?;
        let parse_pct = |text: &str| -> Option<f64> {
            text.trim().strip_suffix('%')?.trim().parse::<f64>().ok()
        };
        let x = parse_pct(xs)?;
        let y = parse_pct(ys)?;
        let width = parse_pct(ws)?;
        let height = parse_pct(hs)?;
        if width <= 0.0 || height <= 0.0 {
            return None;
        }
        Some(Self {
            zoom: 100.0 / width,
            center_x: (x + width / 2.0) / 100.0,
            center_y: (y + height / 2.0) / 100.0,
        })
    }

    /// Recover motion from a model effect (missing `rect` is neutral).
    pub fn from_effect(effect: &Effect) -> Option<Self> {
        match effect.params.get(MOTION_RECT_PARAM) {
            Some(ParamValue::Text(rect)) => Self::from_rect(rect),
            Some(_) => None,
            None => Some(Self::neutral()),
        }
    }
}

/// A named starting point for motion.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MotionPreset {
    pub name: &'static str,
    pub label: &'static str,
    pub motion: Motion,
}

const PRESETS: &[MotionPreset] = &[
    MotionPreset {
        name: "neutral",
        label: "Fit (Neutral)",
        motion: Motion::neutral(),
    },
    MotionPreset {
        name: "zoom-in",
        label: "Zoom In 1.25x",
        motion: Motion {
            zoom: 1.25,
            center_x: 0.5,
            center_y: 0.5,
        },
    },
    MotionPreset {
        name: "punch-in",
        label: "Punch In 1.6x",
        motion: Motion {
            zoom: 1.6,
            center_x: 0.5,
            center_y: 0.5,
        },
    },
    MotionPreset {
        name: "zoom-out",
        label: "Zoom Out 0.8x",
        motion: Motion {
            zoom: 0.8,
            center_x: 0.5,
            center_y: 0.5,
        },
    },
    MotionPreset {
        name: "left",
        label: "Look Left 1.4x",
        motion: Motion {
            zoom: 1.4,
            center_x: 0.42,
            center_y: 0.5,
        },
    },
    MotionPreset {
        name: "right",
        label: "Look Right 1.4x",
        motion: Motion {
            zoom: 1.4,
            center_x: 0.58,
            center_y: 0.5,
        },
    },
    MotionPreset {
        name: "top",
        label: "Look Up 1.4x",
        motion: Motion {
            zoom: 1.4,
            center_x: 0.5,
            center_y: 0.42,
        },
    },
    MotionPreset {
        name: "bottom",
        label: "Look Down 1.4x",
        motion: Motion {
            zoom: 1.4,
            center_x: 0.5,
            center_y: 0.58,
        },
    },
];

/// All built-in motion presets in menu order.
pub fn motion_presets() -> &'static [MotionPreset] {
    PRESETS
}

/// Look up a preset by name (case-insensitive, `_` accepted for `-`).
pub fn lookup_motion_preset(name: &str) -> Option<MotionPreset> {
    let key = name.trim().to_ascii_lowercase().replace('_', "-");
    PRESETS.iter().copied().find(|preset| preset.name == key)
}
