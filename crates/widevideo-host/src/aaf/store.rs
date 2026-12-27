//! AAF objects in structured storage (the AAF stored format): every object is
//! a storage whose CLSID is its class AUID and whose `properties` stream lists
//! `(pid, stored form, size)` then the values. Strong references are child
//! storages; vectors and sets of them keep an `<name> index` stream. Weak
//! references name the target by its key and by an entry of the root's
//! `referenced properties` table (the property-id path of the target set).
//!
//! Class names, property ids and type descriptions come from the generated
//! baseline tables (`tables.rs`), which mirror the AAF Object Specification
//! v1.1 / AAF SDK baseline. The writer also declares every class, property and
//! type the file uses in its MetaDictionary, with all their bases and the
//! types those reach, so a reader never meets an object whose class or type it
//! has to guess.

use super::cfb::{self, Storage};
use super::tables::{self, ClassDef, PropDef, TypeDef, TypeKind};

pub type Auid = [u8; 16];
pub type MobId = [u8; 32];

pub const SF_DATA: u16 = 0x82;
pub const SF_DATA_STREAM: u16 = 0x42;
pub const SF_STRONG: u16 = 0x22;
pub const SF_STRONG_VECTOR: u16 = 0x32;
pub const SF_STRONG_SET: u16 = 0x3A;
pub const SF_WEAK: u16 = 0x02;
pub const SF_WEAK_VECTOR: u16 = 0x12;
pub const SF_WEAK_SET: u16 = 0x1A;

const BYTE_ORDER_LE: u8 = 0x4C;
const PROPERTY_VERSION: u8 = 0x20;

/// Property ids used by the classes this module reads and writes (AAF
/// Object Specification local tags).
#[allow(dead_code)]
pub mod pid {
    // Root
    pub const ROOT_META_DICTIONARY: u16 = 0x0001;
    pub const ROOT_HEADER: u16 = 0x0002;
    // MetaDictionary / MetaDefinition
    pub const META_CLASS_DEFINITIONS: u16 = 0x0003;
    pub const META_TYPE_DEFINITIONS: u16 = 0x0004;
    pub const META_IDENTIFICATION: u16 = 0x0005;
    pub const META_NAME: u16 = 0x0006;
    pub const CLASS_PARENT: u16 = 0x0008;
    pub const CLASS_PROPERTIES: u16 = 0x0009;
    pub const CLASS_IS_CONCRETE: u16 = 0x000A;
    pub const PROP_TYPE: u16 = 0x000B;
    pub const PROP_IS_OPTIONAL: u16 = 0x000C;
    pub const PROP_LOCAL_ID: u16 = 0x000D;
    pub const PROP_IS_UNIQUE: u16 = 0x000E;
    pub const TYPEDEF_SIZE: u16 = 0x000F;
    pub const TYPEDEF_IS_SIGNED: u16 = 0x0010;
    pub const TYPEDEF_REFERENCED_TYPE: u16 = 0x0011;
    pub const TYPEDEF_TARGET_SET: u16 = 0x0013;
    pub const TYPEDEF_ELEMENT_TYPE: u16 = 0x0019;
    pub const TYPEDEF_ELEMENT_COUNT: u16 = 0x0018;
    pub const TYPEDEF_ELEMENT_NAMES: u16 = 0x0015;
    pub const TYPEDEF_ELEMENT_VALUES: u16 = 0x0016;
    pub const TYPEDEF_MEMBER_TYPES: u16 = 0x001C;
    pub const TYPEDEF_MEMBER_NAMES: u16 = 0x001D;
    pub const TYPEDEF_RENAMED_TYPE: u16 = 0x001E;
    pub const TYPEDEF_CHAR_SIZE: u16 = 0x0101;
    // Header
    pub const BYTE_ORDER: u16 = 0x3B01;
    pub const LAST_MODIFIED: u16 = 0x3B02;
    pub const CONTENT: u16 = 0x3B03;
    pub const DICTIONARY: u16 = 0x3B04;
    pub const VERSION: u16 = 0x3B05;
    pub const IDENTIFICATION_LIST: u16 = 0x3B06;
    pub const OBJECT_MODEL_VERSION: u16 = 0x3B07;
    pub const OPERATIONAL_PATTERN: u16 = 0x3B09;
    // Identification
    pub const COMPANY_NAME: u16 = 0x3C01;
    pub const PRODUCT_NAME: u16 = 0x3C02;
    pub const PRODUCT_VERSION: u16 = 0x3C03;
    pub const PRODUCT_VERSION_STRING: u16 = 0x3C04;
    pub const PRODUCT_ID: u16 = 0x3C05;
    pub const DATE: u16 = 0x3C06;
    pub const PLATFORM: u16 = 0x3C08;
    pub const GENERATION_AUID: u16 = 0x3C09;
    // ContentStorage
    pub const MOBS: u16 = 0x1901;
    // Dictionary
    pub const OPERATION_DEFINITIONS: u16 = 0x2603;
    pub const PARAMETER_DEFINITIONS: u16 = 0x2604;
    pub const DATA_DEFINITIONS: u16 = 0x2605;
    pub const CONTAINER_DEFINITIONS: u16 = 0x2608;
    pub const INTERPOLATION_DEFINITIONS: u16 = 0x2609;
    // DefinitionObject
    pub const IDENTIFICATION: u16 = 0x1B01;
    pub const NAME: u16 = 0x1B02;
    // OperationDefinition
    pub const OPDEF_DATA_DEFINITION: u16 = 0x1E01;
    pub const OPDEF_IS_TIME_WARP: u16 = 0x1E02;
    pub const OPDEF_NUMBER_INPUTS: u16 = 0x1E07;
    pub const OPDEF_PARAMETERS_DEFINED: u16 = 0x1E09;
    // Mob
    pub const MOB_ID: u16 = 0x4401;
    pub const MOB_NAME: u16 = 0x4402;
    pub const SLOTS: u16 = 0x4403;
    pub const MOB_LAST_MODIFIED: u16 = 0x4404;
    pub const MOB_CREATION_TIME: u16 = 0x4405;
    pub const MOB_USER_COMMENTS: u16 = 0x4406;
    pub const USAGE_CODE: u16 = 0x4408;
    // SourceMob
    pub const ESSENCE_DESCRIPTION: u16 = 0x4701;
    // MobSlot
    pub const SLOT_ID: u16 = 0x4801;
    pub const SLOT_NAME: u16 = 0x4802;
    pub const SEGMENT: u16 = 0x4803;
    pub const PHYSICAL_TRACK_NUMBER: u16 = 0x4804;
    // TimelineMobSlot
    pub const EDIT_RATE: u16 = 0x4B01;
    pub const ORIGIN: u16 = 0x4B02;
    // Component
    pub const DATA_DEFINITION: u16 = 0x0201;
    pub const LENGTH: u16 = 0x0202;
    // Sequence
    pub const COMPONENTS: u16 = 0x1001;
    // SourceReference / SourceClip
    pub const SOURCE_ID: u16 = 0x1101;
    pub const SOURCE_MOB_SLOT_ID: u16 = 0x1102;
    pub const START_TIME: u16 = 0x1201;
    // Timecode
    pub const TC_START: u16 = 0x1501;
    pub const TC_FPS: u16 = 0x1502;
    pub const TC_DROP: u16 = 0x1503;
    // OperationGroup / Transition
    pub const OPERATION_GROUP: u16 = 0x1801;
    pub const CUT_POINT: u16 = 0x1802;
    pub const OPERATION: u16 = 0x0B01;
    pub const INPUT_SEGMENTS: u16 = 0x0B02;
    pub const PARAMETERS: u16 = 0x0B03;
    pub const PARAMETER_DEFINITION: u16 = 0x4C01;
    pub const CONSTANT_VALUE: u16 = 0x4D01;
    // TaggedValue
    pub const TAG_NAME: u16 = 0x5001;
    pub const TAG_VALUE: u16 = 0x5003;
    // EssenceDescriptor / FileDescriptor
    pub const LOCATOR: u16 = 0x2F01;
    pub const SAMPLE_RATE: u16 = 0x3001;
    pub const FILE_LENGTH: u16 = 0x3002;
    pub const CONTAINER_FORMAT: u16 = 0x3004;
    pub const STORED_HEIGHT: u16 = 0x3202;
    pub const STORED_WIDTH: u16 = 0x3203;
    pub const FRAME_LAYOUT: u16 = 0x320C;
    pub const VIDEO_LINE_MAP: u16 = 0x320D;
    pub const IMAGE_ASPECT_RATIO: u16 = 0x320E;
    pub const COMPONENT_WIDTH: u16 = 0x3301;
    pub const HORIZONTAL_SUBSAMPLING: u16 = 0x3302;
    pub const QUANTIZATION_BITS: u16 = 0x3D01;
    pub const AUDIO_SAMPLING_RATE: u16 = 0x3D03;
    pub const CHANNELS: u16 = 0x3D07;
    pub const WAVE_SUMMARY: u16 = 0x3801;
    // NetworkLocator
    pub const URL_STRING: u16 = 0x4001;
}

/// Parse a `xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx` AUID/GUID into its stored
/// (GUID little-endian) 16 bytes.
pub fn parse_auid(text: &str) -> Result<Auid, String> {
    let hex: Vec<u8> = text
        .bytes()
        .filter(|b| *b != b'-')
        .map(|b| match b {
            b'0'..=b'9' => Ok(b - b'0'),
            b'a'..=b'f' => Ok(b - b'a' + 10),
            b'A'..=b'F' => Ok(b - b'A' + 10),
            _ => Err(format!("invalid AUID {text:?}")),
        })
        .collect::<Result<_, _>>()?;
    if hex.len() != 32 || text.bytes().filter(|b| *b == b'-').count() != 4 {
        return Err(format!("invalid AUID {text:?}"));
    }
    let mut raw = [0u8; 16];
    for (index, pair) in hex.chunks_exact(2).enumerate() {
        raw[index] = (pair[0] << 4) | pair[1];
    }
    // Data1 (4 bytes), Data2 (2), Data3 (2) are stored little-endian.
    let mut out = [0u8; 16];
    out[0..4].copy_from_slice(&[raw[3], raw[2], raw[1], raw[0]]);
    out[4..6].copy_from_slice(&[raw[5], raw[4]]);
    out[6..8].copy_from_slice(&[raw[7], raw[6]]);
    out[8..16].copy_from_slice(&raw[8..16]);
    Ok(out)
}

/// Format stored AUID bytes as a GUID text in the canonical
/// `xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx` form used by the baseline tables.
pub fn auid_text(auid: &Auid) -> String {
    let raw = [
        auid[3], auid[2], auid[1], auid[0], auid[5], auid[4], auid[7], auid[6], auid[8], auid[9],
        auid[10], auid[11], auid[12], auid[13], auid[14], auid[15],
    ];
    let mut out = String::with_capacity(36);
    for (index, byte) in raw.iter().enumerate() {
        if matches!(index, 4 | 6 | 8 | 10) {
            out.push('-');
        }
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// A constant AUID from a table definition string.
pub fn auid_of(text: &str) -> Auid {
    parse_auid(text).expect("table AUID is well formed")
}

// ---------------------------------------------------------------------------
// Object graph
// ---------------------------------------------------------------------------

/// One AAF object: its class AUID and property values.
#[derive(Debug, Clone, PartialEq)]
pub struct Obj {
    pub class: Auid,
    pub props: Vec<(u16, Value)>,
}

/// A property value. `Data` holds the encoded bytes of a scalar, string,
/// record or array property.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Data(Vec<u8>),
    Strong(Box<Obj>),
    StrongVec(Vec<Obj>),
    /// A strong-reference set keyed by the data property of each member.
    StrongSet(Vec<Obj>),
    /// Weak reference: the property-id path of the target collection and the
    /// key bytes of the target object.
    Weak { path: Vec<u16>, key: Vec<u8> },
    WeakVec { path: Vec<u16>, keys: Vec<Vec<u8>> },
    Stream(Vec<u8>),
}

impl Obj {
    /// Create an object of a baseline class. The AUID is resolved from the
    /// generated tables.
    pub fn new(class_name: &str) -> Result<Obj, String> {
        let def = model::class(class_name)
            .ok_or_else(|| format!("unknown AAF class {class_name}"))?;
        if !def.concrete {
            return Err(format!("AAF class {class_name} is abstract"));
        }
        Ok(Obj {
            class: auid_of(def.auid),
            props: Vec::new(),
        })
    }

    /// Object created from a raw class AUID (reading).
    pub fn with_class(class: Auid) -> Obj {
        Obj {
            class,
            props: Vec::new(),
        }
    }

    pub fn class_name(&self) -> Option<&'static str> {
        model::class_by_auid(&self.class)
    }

    pub fn is_a(&self, base: &str) -> bool {
        self.class_name()
            .is_some_and(|name| model::is_a(name, base))
    }

    pub fn put(&mut self, pid: u16, value: Value) -> &mut Obj {
        match self.props.iter_mut().find(|(p, _)| *p == pid) {
            Some(slot) => slot.1 = value,
            None => self.props.push((pid, value)),
        }
        self
    }

    pub fn put_data(&mut self, pid: u16, data: Vec<u8>) -> &mut Obj {
        self.put(pid, Value::Data(data))
    }

    pub fn put_text(&mut self, pid: u16, text: &str) -> &mut Obj {
        self.put(pid, Value::Data(enc::text(text)))
    }

    pub fn put_u32(&mut self, pid: u16, value: u32) -> &mut Obj {
        self.put(pid, Value::Data(enc::u32(value)))
    }

    pub fn put_i64(&mut self, pid: u16, value: i64) -> &mut Obj {
        self.put(pid, Value::Data(enc::i64(value)))
    }

    pub fn put_bool(&mut self, pid: u16, value: bool) -> &mut Obj {
        self.put(pid, Value::Data(enc::bool_value(value)))
    }

    pub fn put_rational(&mut self, pid: u16, num: i64, den: i64) -> &mut Obj {
        self.put(pid, Value::Data(enc::rational(num, den)))
    }

    pub fn put_auid(&mut self, pid: u16, auid: &Auid) -> &mut Obj {
        self.put(pid, Value::Data(auid.to_vec()))
    }

    pub fn get(&self, pid: u16) -> Option<&Value> {
        self.props.iter().find(|(p, _)| *p == pid).map(|(_, v)| v)
    }

    pub fn data(&self, pid: u16) -> Option<&[u8]> {
        match self.get(pid)? {
            Value::Data(d) => Some(d),
            _ => None,
        }
    }

    pub fn strong(&self, pid: u16) -> Option<&Obj> {
        match self.get(pid)? {
            Value::Strong(o) => Some(o),
            _ => None,
        }
    }

    /// Members of a strong vector or set (empty when absent).
    pub fn objs(&self, pid: u16) -> &[Obj] {
        match self.get(pid) {
            Some(Value::StrongVec(items)) | Some(Value::StrongSet(items)) => items,
            _ => &[],
        }
    }

    pub fn u8(&self, pid: u16) -> Option<u8> {
        self.data(pid).and_then(|d| d.first().copied())
    }

    pub fn u16(&self, pid: u16) -> Option<u16> {
        self.data(pid)
            .filter(|d| d.len() >= 2)
            .map(|d| u16::from_le_bytes([d[0], d[1]]))
    }

    pub fn u32(&self, pid: u16) -> Option<u32> {
        self.data(pid)
            .filter(|d| d.len() >= 4)
            .map(|d| u32::from_le_bytes([d[0], d[1], d[2], d[3]]))
    }

    pub fn i64(&self, pid: u16) -> Option<i64> {
        let d = self.data(pid)?;
        if d.len() >= 8 {
            let mut b = [0u8; 8];
            b.copy_from_slice(&d[..8]);
            Some(i64::from_le_bytes(b))
        } else if d.len() >= 4 {
            Some(i64::from(i32::from_le_bytes([d[0], d[1], d[2], d[3]])))
        } else {
            None
        }
    }

    pub fn rational(&self, pid: u16) -> Option<(i64, i64)> {
        let d = self.data(pid)?;
        if d.len() < 8 {
            return None;
        }
        Some((
            i64::from(i32::from_le_bytes([d[0], d[1], d[2], d[3]])),
            i64::from(i32::from_le_bytes([d[4], d[5], d[6], d[7]])),
        ))
    }

    pub fn text(&self, pid: u16) -> Option<String> {
        self.data(pid).map(enc::decode_text)
    }

    pub fn auid(&self, pid: u16) -> Option<Auid> {
        let d = self.data(pid)?;
        d.get(..16).map(|s| {
            let mut out = [0u8; 16];
            out.copy_from_slice(s);
            out
        })
    }

    pub fn mob_id(&self, pid: u16) -> Option<MobId> {
        let d = self.data(pid)?;
        d.get(..32).map(|s| {
            let mut out = [0u8; 32];
            out.copy_from_slice(s);
            out
        })
    }
}

// ---------------------------------------------------------------------------
// Data encoding helpers
// ---------------------------------------------------------------------------

/// A UTC wall-clock time as stored in an AAF `TimeStamp`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimeStamp {
    pub year: i16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    pub tenths: u8,
}

impl TimeStamp {
    /// Convert a Unix timestamp in seconds to a UTC AAF `TimeStamp`.
    pub fn from_unix_seconds(seconds: i64) -> TimeStamp {
        let days = seconds.div_euclid(86_400);
        let rem = seconds.rem_euclid(86_400);
        let (year, month, day) = civil_from_days(days);
        TimeStamp {
            year: year as i16,
            month: month as u8,
            day: day as u8,
            hour: (rem / 3600) as u8,
            minute: ((rem % 3600) / 60) as u8,
            second: (rem % 60) as u8,
            tenths: 0,
        }
    }
}

/// Days since 1970-01-01 to a proleptic Gregorian (year, month, day).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m as u32, d as u32)
}

/// Typed property encoders (little-endian, as the AAF stored format requires).
pub mod enc {
    use super::{Auid, MobId, TimeStamp};

    pub fn text(value: &str) -> Vec<u8> {
        let mut out: Vec<u8> = value.encode_utf16().flat_map(u16::to_le_bytes).collect();
        out.extend_from_slice(&[0, 0]);
        out
    }

    pub fn decode_text(data: &[u8]) -> String {
        let units: Vec<u16> = data
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .take_while(|u| *u != 0)
            .collect();
        String::from_utf16_lossy(&units)
    }

    pub fn text_list(values: &[&str]) -> Vec<u8> {
        let mut out = Vec::new();
        for value in values {
            out.extend_from_slice(&text(value));
        }
        out
    }

    pub fn decode_text_list(data: &[u8]) -> Vec<String> {
        data.chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect::<Vec<u16>>()
            .split(|u| *u == 0)
            .filter(|part| !part.is_empty())
            .map(|part| String::from_utf16_lossy(part))
            .collect()
    }

    pub fn u16v(value: u16) -> Vec<u8> {
        value.to_le_bytes().to_vec()
    }

    pub fn u32(value: u32) -> Vec<u8> {
        value.to_le_bytes().to_vec()
    }

    pub fn i64(value: i64) -> Vec<u8> {
        value.to_le_bytes().to_vec()
    }

    pub fn bool_value(value: bool) -> Vec<u8> {
        vec![u8::from(value)]
    }

    pub fn rational(num: i64, den: i64) -> Vec<u8> {
        let mut out = (num as i32).to_le_bytes().to_vec();
        out.extend_from_slice(&(den as i32).to_le_bytes());
        out
    }

    pub fn i64_list(values: &[i64]) -> Vec<u8> {
        let mut out = Vec::with_capacity(values.len() * 8);
        for value in values {
            out.extend_from_slice(&value.to_le_bytes());
        }
        out
    }

    pub fn auid_list(values: &[Auid]) -> Vec<u8> {
        let mut out = Vec::with_capacity(values.len() * 16);
        for value in values {
            out.extend_from_slice(value);
        }
        out
    }

    pub fn timestamp(ts: TimeStamp) -> Vec<u8> {
        let mut out = ts.year.to_le_bytes().to_vec();
        out.extend_from_slice(&[
            ts.month, ts.day, ts.hour, ts.minute, ts.second, ts.tenths,
        ]);
        out
    }

    /// `VersionType`: two signed 8-bit values.
    pub fn version(major: u8, minor: u8) -> Vec<u8> {
        vec![major, minor]
    }

    /// `ProductVersion`: major, minor, tertiary, patch (u16 each) and a
    /// `ProductReleaseType` (1 = VersionReleased).
    pub fn product_version(major: u16, minor: u16, tertiary: u16, patch: u16, release: u8) -> Vec<u8> {
        let mut out = Vec::with_capacity(9);
        out.extend_from_slice(&major.to_le_bytes());
        out.extend_from_slice(&minor.to_le_bytes());
        out.extend_from_slice(&tertiary.to_le_bytes());
        out.extend_from_slice(&patch.to_le_bytes());
        out.push(release);
        out
    }

    pub fn mob_id(id: &MobId) -> Vec<u8> {
        id.to_vec()
    }
}

// ---------------------------------------------------------------------------
// Model lookup over the generated baseline tables
// ---------------------------------------------------------------------------

pub mod model {
    use super::*;

    pub fn class(name: &str) -> Option<&'static ClassDef> {
        tables::CLASSES.iter().find(|c| c.name == name)
    }

    pub fn class_by_auid(auid: &Auid) -> Option<&'static str> {
        tables::CLASSES
            .iter()
            .find(|c| auid_of(c.auid) == *auid)
            .map(|c| c.name)
    }

    /// Class name and its ancestors (most derived first).
    pub fn lineage(name: &str) -> Vec<&'static str> {
        let mut chain = Vec::new();
        let mut current = Some(name);
        while let Some(n) = current {
            let Some(def) = class(n) else { break };
            chain.push(def.name);
            current = def.parent;
        }
        chain
    }

    pub fn is_a(name: &str, base: &str) -> bool {
        lineage(name).contains(&base)
    }

    /// Property definition for `prop` on class `name`, walking the bases.
    pub fn prop(name: &str, prop: &str) -> Option<(usize, &'static PropDef)> {
        for (depth, cls) in lineage(name).into_iter().enumerate() {
            if let Some(def) = class(cls) {
                if let Some(found) = def.props.iter().find(|p| p.name == prop) {
                    return Some((depth, found));
                }
            }
        }
        None
    }

    pub fn prop_by_pid(name: &str, pid: u16) -> Option<(usize, &'static PropDef)> {
        for (depth, cls) in lineage(name).into_iter().enumerate() {
            if let Some(def) = class(cls) {
                if let Some(found) = def.props.iter().find(|p| p.pid == pid) {
                    return Some((depth, found));
                }
            }
        }
        None
    }

    pub fn type_def(name: &str) -> Option<&'static TypeDef> {
        tables::TYPES.iter().find(|t| t.name == name)
    }

    pub fn type_by_auid(auid: &Auid) -> Option<&'static TypeDef> {
        tables::TYPES.iter().find(|t| auid_of(t.auid) == *auid)
    }

    /// Follow `Rename` type aliases to the underlying type.
    pub fn resolve(mut name: &str) -> Option<&'static TypeDef> {
        for _ in 0..16 {
            let def = type_def(name)?;
            match def.kind {
                TypeKind::Rename(inner) => name = inner,
                _ => return Some(def),
            }
        }
        None
    }

    /// The class that owns the unique-identifier property of `class_name`:
    /// returns `(pid, type name)`.
    pub fn unique_key(class_name: &str) -> Result<(u16, &'static str), String> {
        for cls in lineage(class_name) {
            if let Some(def) = class(cls) {
                if let Some(prop) = def.props.iter().find(|p| p.unique) {
                    return Ok((prop.pid, prop.typ));
                }
            }
        }
        Err(format!("AAF class {class_name} has no unique identifier"))
    }

    /// Stored key size in bytes for keys of `type_name` (AUID → 16, MobID → 32).
    pub fn key_size(type_name: &str) -> usize {
        match resolve(type_name).map(|d| &d.kind) {
            Some(TypeKind::Record { members })
                if members
                    .iter()
                    .any(|(name, typ)| *name == "SMPTELabel" && *typ == "aafUInt8Array12") =>
            {
                32
            }
            Some(TypeKind::Fixed { element, count }) => size_of_type(element) * *count as usize,
            Some(TypeKind::Int { size, .. }) => *size as usize,
            Some(TypeKind::VarArray(element)) => size_of_type(element) * 16,
            _ => 16,
        }
    }

    fn size_of_type(type_name: &str) -> usize {
        match resolve(type_name).map(|d| &d.kind) {
            Some(TypeKind::Int { size, .. }) => *size as usize,
            Some(TypeKind::Fixed { element, count }) => size_of_type(element) * *count as usize,
            _ => 1,
        }
    }

    /// Target class and property-id path of a weak-reference type.
    pub fn weak_target(type_name: &str) -> Result<(&'static str, Vec<u16>), String> {
        let Some(def) = type_def(type_name) else {
            return Err(format!("unknown AAF type {type_name}"));
        };
        let TypeKind::WeakRef { target, path } = &def.kind else {
            return Err(format!("AAF type {type_name} is not a weak reference"));
        };
        let mut pids = Vec::new();
        for (cls, prop) in path.iter() {
            if *cls == "Root" {
                let pid = match *prop {
                    "MetaDictionary" => pid::ROOT_META_DICTIONARY,
                    "Header" => pid::ROOT_HEADER,
                    _ => return Err(format!("unknown Root property {prop}")),
                };
                pids.push(pid);
                continue;
            }
            let Some((_, found)) = self::prop(cls, prop) else {
                return Err(format!("weak reference path {cls}.{prop} is not in the baseline"));
            };
            pids.push(found.pid);
        }
        Ok((target, pids))
    }

    /// The stored form of a property of `type_name`.
    pub fn stored_form(type_name: &str) -> Result<u16, String> {
        let Some(def) = resolve(type_name) else {
            return Err(format!("unknown AAF type {type_name}"));
        };
        Ok(match &def.kind {
            TypeKind::StrongRef(_) => SF_STRONG,
            TypeKind::WeakRef { .. } => SF_WEAK,
            TypeKind::VarArray(element) => match type_def(element).map(|d| &d.kind) {
                Some(TypeKind::StrongRef(_)) => SF_STRONG_VECTOR,
                Some(TypeKind::WeakRef { .. }) => SF_WEAK_VECTOR,
                _ => SF_DATA,
            },
            TypeKind::Set(element) => match type_def(element).map(|d| &d.kind) {
                Some(TypeKind::StrongRef(_)) => SF_STRONG_SET,
                Some(TypeKind::WeakRef { .. }) => SF_WEAK_SET,
                _ => 0xDA,
            },
            TypeKind::Stream => SF_DATA_STREAM,
            _ => SF_DATA,
        })
    }

    /// Class definitions needed to describe `type_name` in a MetaDictionary.
    pub fn type_class_name(def: &TypeDef) -> &'static str {
        match def.kind {
            TypeKind::Int { .. } => "TypeDefinitionInteger",
            TypeKind::Enum { .. } => "TypeDefinitionEnumeration",
            TypeKind::ExtEnum { .. } => "TypeDefinitionExtendibleEnumeration",
            TypeKind::Record { .. } => "TypeDefinitionRecord",
            TypeKind::Fixed { .. } => "TypeDefinitionFixedArray",
            TypeKind::VarArray(_) => "TypeDefinitionVariableArray",
            TypeKind::Set(_) => "TypeDefinitionSet",
            TypeKind::String(_) => "TypeDefinitionString",
            TypeKind::Stream => "TypeDefinitionStream",
            TypeKind::Opaque => "TypeDefinitionOpaque",
            TypeKind::Char => "TypeDefinitionCharacter",
            TypeKind::GenericChar(_) => "TypeDefinitionGenericCharacter",
            TypeKind::Indirect => "TypeDefinitionIndirect",
            TypeKind::Rename(_) => "TypeDefinitionRename",
            TypeKind::StrongRef(_) => "TypeDefinitionStrongObjectReference",
            TypeKind::WeakRef { .. } => "TypeDefinitionWeakObjectReference",
        }
    }
}

// ---------------------------------------------------------------------------
// Writer
// ---------------------------------------------------------------------------

fn mangle(name: &str, pid: u16, size: usize) -> String {
    let tag = format!("{pid:x}");
    let budget = size.saturating_sub(tag.len() + 2);
    let base: String = if name.len() <= budget {
        name.to_string()
    } else {
        let half = budget / 2;
        let tail_len = budget.saturating_sub(half).saturating_sub(1);
        format!("{}-{}", &name[..half], &name[name.len() - tail_len..])
    };
    format!("{base}-{tag}")
}

fn utf16z(text: &str) -> Vec<u8> {
    enc::text(text)
}

struct Writer {
    paths: Vec<Vec<u16>>,
    sets: std::collections::HashMap<Vec<u16>, std::collections::HashSet<Vec<u8>>>,
    weak: Vec<(Vec<u16>, Vec<u8>, String)>,
    classes: std::collections::BTreeSet<&'static str>,
}

impl Writer {
    fn tag(&mut self, path: &[u16]) -> u16 {
        if let Some(index) = self.paths.iter().position(|p| p.as_slice() == path) {
            return index as u16;
        }
        self.paths.push(path.to_vec());
        (self.paths.len() - 1) as u16
    }

    fn store(&mut self, obj: &Obj, storage: &mut Storage, path: &[u16]) -> Result<(), String> {
        let class_name = obj
            .class_name()
            .ok_or_else(|| format!("object class {} is not in the baseline tables", auid_text(&obj.class)))?;
        self.classes.insert(class_name);
        // AAF requires every non-optional property to be present.
        for cls in model::lineage(class_name) {
            if let Some(def) = model::class(cls) {
                for prop in def.props {
                    // ObjClass is not a stream property: the object's class
                    // travels in its storage's CLSID, as the AAF SDK does.
                    if prop.name == "ObjClass" {
                        continue;
                    }
                    if !prop.optional && obj.get(prop.pid).is_none() {
                        return Err(format!(
                            "{class_name} is missing its required property {}",
                            prop.name
                        ));
                    }
                }
            }
        }
        let mut entries: Vec<(u16, u16, Vec<u8>)> = Vec::new();
        for (pid, value) in &obj.props {
            let Some((_, prop)) = model::prop_by_pid(class_name, *pid) else {
                return Err(format!(
                    "{class_name} has no property with local id {pid:#06x}"
                ));
            };
            let form = model::stored_form(prop.typ)?;
            let mut here = path.to_vec();
            here.push(*pid);
            let data: Vec<u8> = match (form, value) {
                (SF_DATA, Value::Data(data)) => {
                    if data.len() > 0xFFFF {
                        return Err(format!(
                            "{class_name}.{} is larger than an AAF property can hold (64 KB)",
                            prop.name
                        ));
                    }
                    data.clone()
                }
                (SF_STRONG, Value::Strong(child)) => {
                    let child_name = mangle(prop.name, *pid, 32);
                    let mut child_storage = Storage::new(&child_name, child.class);
                    self.store(child, &mut child_storage, &here)?;
                    storage.add_storage(child_storage)?;
                    utf16z(&child_name)
                }
                (SF_STRONG_VECTOR | SF_STRONG_SET, Value::StrongVec(items) | Value::StrongSet(items)) => {
                    let index_name = mangle(prop.name, *pid, 22);
                    let is_set = form == SF_STRONG_SET;
                    let key_pid = if is_set {
                        let element_class = match model::resolve(prop.typ).map(|d| &d.kind) {
                            Some(TypeKind::Set(element)) => match model::type_def(element).map(|d| &d.kind) {
                                Some(TypeKind::StrongRef(target)) => *target,
                                _ => "",
                            },
                            _ => "",
                        };
                        model::unique_key(element_class)?.0
                    } else {
                        0
                    };
                    let key_size = if is_set {
                        match items.first().and_then(|first| first.data(key_pid)) {
                            Some(key) => key.len(),
                            None => {
                                let element_class = match model::resolve(prop.typ).map(|d| &d.kind) {
                                    Some(TypeKind::Set(element)) => match model::type_def(element).map(|d| &d.kind) {
                                        Some(TypeKind::StrongRef(target)) => *target,
                                        _ => "",
                                    },
                                    _ => "",
                                };
                                model::key_size(model::unique_key(element_class)?.1)
                            }
                        }
                    } else {
                        0
                    };
                    let mut index: Vec<u8> = Vec::new();
                    index.extend_from_slice(&(items.len() as u32).to_le_bytes());
                    index.extend_from_slice(&(items.len() as u32).to_le_bytes());
                    index.extend_from_slice(&u32::MAX.to_le_bytes());
                    if is_set {
                        index.extend_from_slice(&key_pid.to_le_bytes());
                        index.push(key_size as u8);
                    }
                    let mut keys: std::collections::HashSet<Vec<u8>> = Default::default();
                    for (number, item) in items.iter().enumerate() {
                        let child_name = format!("{index_name}{{{number:x}}}");
                        let mut child_storage = Storage::new(&child_name, item.class);
                        self.store(item, &mut child_storage, &here)?;
                        storage.add_storage(child_storage)?;
                        index.extend_from_slice(&(number as u32).to_le_bytes());
                        if is_set {
                            let mut key = item
                                .data(key_pid)
                                .ok_or_else(|| format!("{class_name}.{} item has no key", prop.name))?
                                .to_vec();
                            if key.len() > key_size {
                                return Err(format!("{class_name}.{} key is too long", prop.name));
                            }
                            key.resize(key_size, 0);
                            if !keys.insert(key.clone()) {
                                return Err(format!(
                                    "{class_name}.{} holds two objects with one key",
                                    prop.name
                                ));
                            }
                            index.extend_from_slice(&1u32.to_le_bytes());
                            index.extend_from_slice(&key);
                        }
                    }
                    if is_set {
                        self.sets.entry(here.clone()).or_default().extend(keys);
                    }
                    storage.add_stream(&format!("{index_name} index"), index)?;
                    utf16z(&index_name)
                }
                (SF_WEAK, Value::Weak { path: target, key }) => {
                    let tag = self.tag(target);
                    let element_type = match model::type_def(prop.typ).map(|d| &d.kind) {
                        Some(TypeKind::WeakRef { .. }) => prop.typ,
                        _ => prop.typ,
                    };
                    let (target_class, _) = model::weak_target(element_type)?;
                    let (key_pid, _) = model::unique_key(target_class)?;
                    if key.len() > 255 {
                        return Err(format!("{class_name}.{} weak key is too long", prop.name));
                    }
                    self.weak.push((
                        target.clone(),
                        key.clone(),
                        format!("{class_name}.{}", prop.name),
                    ));
                    let mut out = Vec::with_capacity(5 + key.len());
                    out.extend_from_slice(&tag.to_le_bytes());
                    out.extend_from_slice(&key_pid.to_le_bytes());
                    out.push(key.len() as u8);
                    out.extend_from_slice(key);
                    out
                }
                (SF_WEAK_VECTOR | SF_WEAK_SET, Value::WeakVec { path: target, keys }) => {
                    let element_type = match model::resolve(prop.typ).map(|d| &d.kind) {
                        Some(TypeKind::VarArray(element)) | Some(TypeKind::Set(element)) => *element,
                        _ => prop.typ,
                    };
                    let (target_class, _) = model::weak_target(element_type)?;
                    let (key_pid, _) = model::unique_key(target_class)?;
                    let tag = self.tag(target);
                    let size = keys.first().map_or(0, Vec::len);
                    let index_name = mangle(prop.name, *pid, 22);
                    let mut index = Vec::new();
                    index.extend_from_slice(&(keys.len() as u32).to_le_bytes());
                    index.extend_from_slice(&tag.to_le_bytes());
                    index.extend_from_slice(&key_pid.to_le_bytes());
                    index.push(size as u8);
                    for key in keys {
                        if key.len() != size {
                            return Err(format!(
                                "{class_name}.{} weak keys differ in size",
                                prop.name
                            ));
                        }
                        self.weak.push((target.clone(), key.clone(), format!("{class_name}.{}", prop.name)));
                        index.extend_from_slice(key);
                    }
                    storage.add_stream(&format!("{index_name} index"), index)?;
                    utf16z(&index_name)
                }
                (SF_DATA_STREAM, Value::Stream(data)) => {
                    let stream_name = mangle(prop.name, *pid, 32);
                    storage.add_stream(&stream_name, data.clone())?;
                    let mut out = vec![BYTE_ORDER_LE];
                    out.extend_from_slice(&utf16z(&stream_name));
                    out
                }
                _ => {
                    return Err(format!(
                        "{class_name}.{} has a value that does not match its stored form",
                        prop.name
                    ))
                }
            };
            entries.push((*pid, form, data));
        }
        entries.sort_by_key(|(pid, _, _)| *pid);
        let mut stream: Vec<u8> = vec![BYTE_ORDER_LE, PROPERTY_VERSION];
        stream.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        for (pid, form, data) in &entries {
            if data.len() > 0xFFFF {
                return Err(format!(
                    "{class_name} property {pid:#06x} is larger than 64 KB"
                ));
            }
            stream.extend_from_slice(&pid.to_le_bytes());
            stream.extend_from_slice(&form.to_le_bytes());
            stream.extend_from_slice(&(data.len() as u16).to_le_bytes());
        }
        for (_, _, data) in &entries {
            stream.extend_from_slice(data);
        }
        storage.add_stream("properties", stream)?;
        Ok(())
    }
}

/// Classes (with bases) and types reachable from `classes` through property
/// types.
fn type_closure(seeds: &[&'static str]) -> (Vec<&'static str>, Vec<&'static str>) {
    let mut done_classes: Vec<&'static str> = Vec::new();
    let mut done_types: Vec<&'static str> = Vec::new();
    let mut work: Vec<&'static str> = seeds.to_vec();
    while let Some(cls) = work.pop() {
        for name in model::lineage(cls) {
            if done_classes.contains(&name) {
                continue;
            }
            done_classes.push(name);
            let mut types: Vec<&'static str> = model::class(name)
                .map(|d| d.props.iter().map(|p| p.typ).collect())
                .unwrap_or_default();
            while let Some(typ) = types.pop() {
                if done_types.contains(&typ) {
                    continue;
                }
                done_types.push(typ);
                let Some(row) = model::type_def(typ) else { continue };
                match &row.kind {
                    TypeKind::Enum { element, .. }
                    | TypeKind::Fixed { element, .. }
                    | TypeKind::VarArray(element)
                    | TypeKind::Set(element)
                    | TypeKind::String(element)
                    | TypeKind::Rename(element) => types.push(element),
                    TypeKind::Record { members } => {
                        types.extend(members.iter().map(|(_, t)| *t));
                    }
                    TypeKind::StrongRef(target) => work.push(target),
                    TypeKind::WeakRef { target, path } => {
                        work.push(target);
                        for (cls_name, _prop) in path.iter() {
                            if *cls_name != "Root" {
                                work.push(cls_name);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    (done_classes, done_types)
}

fn type_definition(name: &str) -> Result<Obj, String> {
    let def = model::type_def(name).ok_or_else(|| format!("unknown AAF type {name}"))?;
    let class_name = model::type_class_name(def);
    let mut obj = Obj::new(class_name)?;
    let mut put = |prop: &str, value: Value| -> Result<(), String> {
        let (_, def) = model::prop(class_name, prop)
            .ok_or_else(|| format!("{class_name}.{prop} is not in the baseline"))?;
        obj.put(def.pid, value);
        Ok(())
    };
    put("Identification", Value::Data(auid_of(def.auid).to_vec()))?;
    put("Name", Value::Data(enc::text(def.name)))?;
    match &def.kind {
        TypeKind::Int { size, signed } => {
            put("Size", Value::Data(vec![*size]))?;
            put("IsSigned", Value::Data(enc::bool_value(*signed)))?;
        }
        TypeKind::Enum { element, values } => {
            put("ElementType", weak_type_ref(element)?)?;
            let names: Vec<&str> = values.iter().map(|(_, n)| *n).collect();
            let vals: Vec<i64> = values.iter().map(|(v, _)| *v).collect();
            put("ElementNames", Value::Data(enc::text_list(&names)))?;
            put("ElementValues", Value::Data(enc::i64_list(&vals)))?;
        }
        TypeKind::ExtEnum { values } => {
            let names: Vec<&str> = values.iter().map(|(_, n)| *n).collect();
            let auids: Vec<Auid> = values.iter().map(|(a, _)| auid_of(a)).collect();
            put("ElementNames", Value::Data(enc::text_list(&names)))?;
            put("ElementValues", Value::Data(enc::auid_list(&auids)))?;
        }
        TypeKind::Record { members } => {
            let keys: Vec<Vec<u8>> = members
                .iter()
                .map(|(_, t)| Ok(auid_of(type_auid(t)?).to_vec()))
                .collect::<Result<_, String>>()?;
            put(
                "MemberTypes",
                Value::WeakVec {
                    path: model::weak_target("TypeDefinitionWeakReference")?.1,
                    keys,
                },
            )?;
            let names: Vec<&str> = members.iter().map(|(n, _)| *n).collect();
            put("MemberNames", Value::Data(enc::text_list(&names)))?;
        }
        TypeKind::Fixed { element, count } => {
            put("ElementType", weak_type_ref(element)?)?;
            put("ElementCount", Value::Data(enc::u32(*count)))?;
        }
        TypeKind::VarArray(element) | TypeKind::Set(element) | TypeKind::String(element) => {
            put("ElementType", weak_type_ref(element)?)?;
        }
        TypeKind::GenericChar(size) => {
            put("CharacterSize", Value::Data(vec![*size as u8]))?;
        }
        TypeKind::Rename(inner) => {
            put("RenamedType", weak_type_ref(inner)?)?;
        }
        TypeKind::StrongRef(target) => {
            put("ReferencedType", weak_class_ref(target)?)?;
        }
        TypeKind::WeakRef { target, path } => {
            put("ReferencedType", weak_class_ref(target)?)?;
            let keys: Vec<Auid> = path
                .iter()
                .map(|(cls, prop)| {
                    let (_, def) = model::prop(cls, prop)
                        .ok_or_else(|| format!("weak reference path {cls}.{prop} is not in the baseline"))?;
                    Ok(auid_of(def.auid))
                })
                .collect::<Result<_, String>>()?;
            put("TargetSet", Value::Data(enc::auid_list(&keys)))?;
        }
        TypeKind::Stream | TypeKind::Opaque | TypeKind::Char | TypeKind::Indirect => {}
    }
    Ok(obj)
}

fn type_auid(name: &str) -> Result<&'static str, String> {
    model::type_def(name)
        .map(|d| d.auid)
        .ok_or_else(|| format!("unknown AAF type {name}"))
}

fn weak_type_ref(type_name: &str) -> Result<Value, String> {
    Ok(Value::Weak {
        path: model::weak_target("TypeDefinitionWeakReference")?.1,
        key: auid_of(type_auid(type_name)?).to_vec(),
    })
}

fn weak_class_ref(class_name: &str) -> Result<Value, String> {
    let def = model::class(class_name).ok_or_else(|| format!("unknown AAF class {class_name}"))?;
    Ok(Value::Weak {
        path: model::weak_target("ClassDefinitionWeakReference")?.1,
        key: auid_of(def.auid).to_vec(),
    })
}

fn class_definition(name: &str) -> Result<Obj, String> {
    let def = model::class(name).ok_or_else(|| format!("unknown AAF class {name}"))?;
    let mut obj = Obj::new("ClassDefinition")?;
    obj.put_data(pid::META_IDENTIFICATION, auid_of(def.auid).to_vec());
    obj.put_text(pid::META_NAME, def.name);
    obj.put_bool(pid::CLASS_IS_CONCRETE, def.concrete);
    let parent = def.parent.unwrap_or(def.name);
    obj.put(pid::CLASS_PARENT, weak_class_ref(parent)?);
    if !def.props.is_empty() {
        let mut properties = Vec::new();
        for prop in def.props {
            let mut p = Obj::new("PropertyDefinition")?;
            p.put_data(pid::META_IDENTIFICATION, auid_of(prop.auid).to_vec());
            p.put_text(pid::META_NAME, prop.name);
            p.put_data(pid::PROP_TYPE, auid_of(type_auid(prop.typ)?).to_vec());
            p.put_bool(pid::PROP_IS_OPTIONAL, prop.optional);
            p.put_data(pid::PROP_LOCAL_ID, enc::u16v(prop.pid));
            if prop.unique {
                p.put_bool(pid::PROP_IS_UNIQUE, true);
            }
            properties.push(p);
        }
        obj.put(pid::CLASS_PROPERTIES, Value::StrongSet(properties));
    }
    Ok(obj)
}

fn graph_classes(obj: &Obj, found: &mut std::collections::BTreeSet<&'static str>) -> Result<(), String> {
    let name = obj
        .class_name()
        .ok_or_else(|| format!("object class {} is not in the baseline tables", auid_text(&obj.class)))?;
    found.insert(name);
    for (_, value) in &obj.props {
        match value {
            Value::Strong(child) => graph_classes(child, found)?,
            Value::StrongVec(items) | Value::StrongSet(items) => {
                for item in items {
                    graph_classes(item, found)?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// Serialize the `Header` object graph as AAF structured storage bytes.
pub fn write_file(header: &Obj) -> Result<Vec<u8>, String> {
    if header.class_name() != Some("Header") {
        return Err("an AAF file starts at its Header object".into());
    }
    let mut used: std::collections::BTreeSet<&'static str> = Default::default();
    graph_classes(header, &mut used)?;
    let meta_used = ["MetaDictionary", "ClassDefinition", "PropertyDefinition"];
    let mut seeds: Vec<&'static str> = used.iter().copied().collect();
    seeds.extend(meta_used);
    let (mut classes, mut types) = type_closure(&seeds);
    for _round in 0..8 {
        let type_classes: Vec<&'static str> = types
            .iter()
            .filter_map(|t| model::type_def(t))
            .map(model::type_class_name)
            .collect();
        let mut more_seeds = classes.clone();
        more_seeds.extend(type_classes);
        let (nc, nt) = type_closure(&more_seeds);
        let same = nc.len() == classes.len() && nt.len() == types.len();
        classes = nc;
        types = nt;
        if same {
            break;
        }
    }
    let mut class_names: Vec<&'static str> = classes
        .into_iter()
        .filter(|c| *c != "Root")
        .collect();
    class_names.sort_unstable();
    class_names.dedup();
    let mut type_names: Vec<&'static str> = types
        .into_iter()
        .filter(|t| {
            !matches!(
                model::type_def(t).map(|d| &d.kind),
                Some(TypeKind::StrongRef(target))
                    if matches!(*target, "Header" | "MetaDictionary")
                        && !matches!(*t, "HeaderStrongRefence" | "MetaDictionaryStrongReference")
            )
        })
        .collect();
    type_names.sort_unstable();
    type_names.dedup();

    let mut metadict = Obj::new("MetaDictionary")?;
    let mut class_defs = Vec::new();
    for name in &class_names {
        class_defs.push(class_definition(name)?);
    }
    let mut type_defs = Vec::new();
    for name in &type_names {
        type_defs.push(type_definition(name)?);
    }
    metadict.put(pid::META_CLASS_DEFINITIONS, Value::StrongSet(class_defs));
    metadict.put(pid::META_TYPE_DEFINITIONS, Value::StrongSet(type_defs));

    let mut writer = Writer {
        paths: Vec::new(),
        sets: Default::default(),
        weak: Vec::new(),
        classes: Default::default(),
    };
    let mut root = Storage::new("Root Entry", auid_of(tables::ROOT_CLASS));
    let mut entries: Vec<(u16, u16, Vec<u8>)> = Vec::new();
    for (pid, value, prop) in [
        (pid::ROOT_META_DICTIONARY, &metadict, "MetaDictionary"),
        (pid::ROOT_HEADER, header, "Header"),
    ] {
        let child = format!("{prop}-{pid}");
        let mut storage = Storage::new(&child, value.class);
        writer.store(value, &mut storage, &[pid])?;
        root.add_storage(storage)?;
        entries.push((pid, SF_STRONG, utf16z(&child)));
    }
    entries.sort_by_key(|(pid, _, _)| *pid);
    let mut stream: Vec<u8> = vec![BYTE_ORDER_LE, PROPERTY_VERSION];
    stream.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    for (pid, form, data) in &entries {
        stream.extend_from_slice(&pid.to_le_bytes());
        stream.extend_from_slice(&form.to_le_bytes());
        stream.extend_from_slice(&(data.len() as u16).to_le_bytes());
    }
    for (_, _, data) in &entries {
        stream.extend_from_slice(data);
    }
    root.add_stream("properties", stream)?;

    // Every weak reference must name a member the file actually holds.
    for (path, key, where_) in &writer.weak {
        if !writer
            .sets
            .get(path)
            .is_some_and(|members| members.contains(key))
        {
            return Err(format!(
                "{where_} refers to an object the file does not hold"
            ));
        }
    }
    let pid_count: usize = writer.paths.iter().map(|p| p.len() + 1).sum();
    let mut table: Vec<u8> = vec![BYTE_ORDER_LE];
    table.extend_from_slice(&(writer.paths.len() as u16).to_le_bytes());
    table.extend_from_slice(&(pid_count as u32).to_le_bytes());
    for path in &writer.paths {
        for pid in path {
            table.extend_from_slice(&pid.to_le_bytes());
        }
        table.extend_from_slice(&0u16.to_le_bytes());
    }
    root.add_stream("referenced properties", table)?;
    cfb::write(&root)
}

// ---------------------------------------------------------------------------
// Reader
// ---------------------------------------------------------------------------

const MAX_DEPTH: usize = 128;
const MAX_OBJECTS: usize = 2_000_000;

struct Reader {
    paths: Vec<Vec<u16>>,
    objects: usize,
    owned: std::collections::HashSet<Vec<String>>,
}

impl Reader {
    fn path(&self, tag: u16) -> Vec<u16> {
        self.paths.get(tag as usize).cloned().unwrap_or_default()
    }

    fn obj(&mut self, storage: &Storage, trail: &[String], depth: usize) -> Result<Obj, String> {
        if depth > MAX_DEPTH {
            return Err("AAF objects nested too deeply".into());
        }
        let marker = trail.to_vec();
        if !self.owned.insert(marker) {
            return Err("a compound-file storage is owned by more than one reference".into());
        }
        self.objects += 1;
        if self.objects > MAX_OBJECTS {
            return Err("too many AAF objects".into());
        }
        let mut object = Obj::with_class(storage.clsid);
        let props = storage
            .stream("properties")
            .ok_or_else(|| format!("AAF storage {:?} has no properties stream", storage.name))?;
        if props.len() < 4 {
            return Err(format!("short properties stream in {:?}", storage.name));
        }
        if props[0] != BYTE_ORDER_LE {
            return Err("big-endian AAF files are not supported".into());
        }
        let count = u16::from_le_bytes([props[2], props[3]]) as usize;
        let mut at = 4 + count * 6;
        if at > props.len() {
            return Err(format!("truncated property index in {:?}", storage.name));
        }
        let mut seen = std::collections::HashSet::with_capacity(count);
        for index in 0..count {
            let header = &props[4 + index * 6..4 + index * 6 + 6];
            let pid = u16::from_le_bytes([header[0], header[1]]);
            let form = u16::from_le_bytes([header[2], header[3]]);
            let len = u16::from_le_bytes([header[4], header[5]]) as usize;
            if !seen.insert(pid) {
                return Err(format!("duplicate property id {pid:#06x} in {:?}", storage.name));
            }
            let value = props
                .get(at..at + len)
                .ok_or_else(|| format!("truncated property value in {:?}", storage.name))?;
            at += len;
            let decoded = match form {
                SF_STRONG => {
                    let child_name = enc::decode_text(value);
                    let child = storage
                        .storage(&child_name)
                        .ok_or_else(|| format!("missing child storage {child_name:?}"))?;
                    let mut next = trail.to_vec();
                    next.push(child_name);
                    Value::Strong(Box::new(self.obj(child, &next, depth + 1)?))
                }
                SF_STRONG_VECTOR | SF_STRONG_SET => {
                    let name = enc::decode_text(value);
                    let idx = storage
                        .stream(&format!("{name} index"))
                        .ok_or_else(|| format!("missing collection index {name:?}"))?;
                    if idx.len() < 12 {
                        return Err("short collection index".into());
                    }
                    let count = u32::from_le_bytes([idx[0], idx[1], idx[2], idx[3]]) as usize;
                    if count > 1_000_000 {
                        return Err("collection index is unreasonably large".into());
                    }
                    let mut items = Vec::new();
                    if form == SF_STRONG_VECTOR {
                        for k in 0..count {
                            let at = 12 + k * 4;
                            let key = idx
                                .get(at..at + 4)
                                .ok_or("short vector index")?;
                            let key = u32::from_le_bytes([key[0], key[1], key[2], key[3]]);
                            let child_name = format!("{name}{{{key:x}}}");
                            let child = storage
                                .storage(&child_name)
                                .ok_or_else(|| format!("missing collection member {child_name:?}"))?;
                            let mut next = trail.to_vec();
                            next.push(child_name);
                            items.push(self.obj(child, &next, depth + 1)?);
                        }
                        Value::StrongVec(items)
                    } else {
                        if idx.len() < 15 {
                            return Err("short set index".into());
                        }
                        let key_size = idx[14] as usize;
                        let stride = 8 + key_size;
                        for k in 0..count {
                            let at = 15 + k * stride;
                            let entry = idx.get(at..at + 4).ok_or("short set index")?;
                            let key = u32::from_le_bytes([entry[0], entry[1], entry[2], entry[3]]);
                            let child_name = format!("{name}{{{key:x}}}");
                            let child = storage
                                .storage(&child_name)
                                .ok_or_else(|| format!("missing collection member {child_name:?}"))?;
                            let mut next = trail.to_vec();
                            next.push(child_name);
                            items.push(self.obj(child, &next, depth + 1)?);
                        }
                        Value::StrongSet(items)
                    }
                }
                SF_WEAK => {
                    if value.len() < 5 {
                        return Err("short weak reference".into());
                    }
                    let tag = u16::from_le_bytes([value[0], value[1]]);
                    let size = value[4] as usize;
                    let key = value
                        .get(5..5 + size)
                        .ok_or("short weak reference")?
                        .to_vec();
                    Value::Weak {
                        path: self.path(tag),
                        key,
                    }
                }
                SF_WEAK_VECTOR | SF_WEAK_SET => {
                    let name = enc::decode_text(value);
                    let idx = storage
                        .stream(&format!("{name} index"))
                        .ok_or_else(|| format!("missing weak collection index {name:?}"))?;
                    if idx.len() < 9 {
                        return Err("short weak collection index".into());
                    }
                    let count = u32::from_le_bytes([idx[0], idx[1], idx[2], idx[3]]) as usize;
                    let tag = u16::from_le_bytes([idx[4], idx[5]]);
                    let size = idx[8] as usize;
                    if count > 1_000_000 || count.saturating_mul(size).saturating_add(9) > idx.len() {
                        return Err("short weak collection index".into());
                    }
                    let mut keys = Vec::with_capacity(count);
                    for k in 0..count {
                        keys.push(idx[9 + k * size..9 + (k + 1) * size].to_vec());
                    }
                    Value::WeakVec {
                        path: self.path(tag),
                        keys,
                    }
                }
                SF_DATA_STREAM => {
                    if value.len() < 3 {
                        return Err("short data stream property".into());
                    }
                    let name = enc::decode_text(&value[1..]);
                    let data = storage
                        .stream(&name)
                        .ok_or_else(|| format!("missing data stream {name:?}"))?
                        .to_vec();
                    Value::Stream(data)
                }
                _ => Value::Data(value.to_vec()),
            };
            object.props.push((pid, decoded));
        }
        Ok(object)
    }
}

/// Parse an AAF compound file into its root object (the `Root` object holding
/// the MetaDictionary and the Header).
pub fn read_file(bytes: &[u8]) -> Result<Obj, String> {
    let root_storage = cfb::read(bytes)?;
    let mut paths: Vec<Vec<u16>> = Vec::new();
    if let Some(rp) = root_storage.stream("referenced properties") {
        if rp.len() >= 7 {
            let count = u16::from_le_bytes([rp[1], rp[2]]) as usize;
            let mut current = Vec::new();
            for chunk in rp[7..].chunks_exact(2) {
                let pid = u16::from_le_bytes([chunk[0], chunk[1]]);
                if pid == 0 {
                    paths.push(std::mem::take(&mut current));
                    if paths.len() == count {
                        break;
                    }
                } else {
                    current.push(pid);
                }
            }
        }
    }
    let mut reader = Reader {
        paths,
        objects: 0,
        owned: Default::default(),
    };
    reader.obj(&root_storage, &["Root Entry".to_string()], 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auid_round_trips_and_civil_dates_are_correct() {
        let a = auid_of("0d010101-0101-2f00-060e-2b3402060101");
        assert_eq!(auid_text(&a), "0d010101-0101-2f00-060e-2b3402060101");
        assert_eq!(parse_auid("not-an-auid").is_err(), true);
        let ts = TimeStamp::from_unix_seconds(0);
        assert_eq!((ts.year, ts.month, ts.day), (1970, 1, 1));
        let ts = TimeStamp::from_unix_seconds(1_797_724_799); // 2026-12-19 23:59:59 UTC
        assert_eq!(
            (ts.year, ts.month, ts.day, ts.hour, ts.minute, ts.second),
            (2026, 12, 19, 23, 59, 59)
        );
        let ts = TimeStamp::from_unix_seconds(951_782_400); // 2000-02-29
        assert_eq!((ts.year, ts.month, ts.day), (2000, 2, 29));
    }

    #[test]
    fn minimal_header_round_trips_through_compound_file() {
        let ts = TimeStamp::from_unix_seconds(1_797_724_799);
        let mut identification = Obj::new("Identification").unwrap();
        identification
            .put_text(pid::COMPANY_NAME, "wide.video")
            .put_text(pid::PRODUCT_NAME, "wide.video")
            .put_text(pid::PRODUCT_VERSION_STRING, "0.1.0")
            .put_auid(pid::PRODUCT_ID, &auid_of("a63c3d1d-71b3-4d0c-9b8c-5f0e8c3b6a11"))
            .put_data(pid::DATE, enc::timestamp(ts))
            .put_auid(pid::GENERATION_AUID, &auid_of("11111111-2222-3333-4444-555555555555"));
        let mut content = Obj::new("ContentStorage").unwrap();
        content.put(pid::MOBS, Value::StrongSet(Vec::new()));
        let mut dictionary = Obj::new("Dictionary").unwrap();
        let mut data_def = Obj::new("DataDefinition").unwrap();
        data_def
            .put_auid(pid::IDENTIFICATION, &auid_of(tables::DEF_DATADEF_SOUND))
            .put_text(pid::NAME, "Sound");
        dictionary.put(pid::DATA_DEFINITIONS, Value::StrongSet(vec![data_def]));
        let mut header = Obj::new("Header").unwrap();
        header
            .put_data(pid::BYTE_ORDER, enc::u16v(0x4949))
            .put_data(pid::LAST_MODIFIED, enc::timestamp(ts))
            .put(pid::CONTENT, Value::Strong(Box::new(content)))
            .put(pid::DICTIONARY, Value::Strong(Box::new(dictionary)))
            .put_data(pid::VERSION, enc::version(1, 1))
            .put(pid::IDENTIFICATION_LIST, Value::StrongVec(vec![identification]))
            .put(pid::OBJECT_MODEL_VERSION, Value::Data(enc::u32(1)))
            .put_auid(
                pid::OPERATIONAL_PATTERN,
                &auid_of("0d011201-0100-0000-060e-2b3404010105"),
            );
        let bytes = write_file(&header).unwrap();
        let root = read_file(&bytes).unwrap();
        assert_eq!(root.class_name(), Some("Root"));
        assert_eq!(root.data(pid::ROOT_HEADER).is_none(), true);
        let back = root.strong(pid::ROOT_HEADER).unwrap();
        assert_eq!(back.class_name(), Some("Header"));
        assert_eq!(back.u16(pid::BYTE_ORDER), Some(0x4949));
        let identification = &back.objs(pid::IDENTIFICATION_LIST)[0];
        assert_eq!(identification.text(pid::PRODUCT_NAME).as_deref(), Some("wide.video"));
        let content = back.strong(pid::CONTENT).unwrap();
        assert_eq!(content.objs(pid::MOBS).len(), 0);
        let dictionary = back.strong(pid::DICTIONARY).unwrap();
        let defs = dictionary.objs(pid::DATA_DEFINITIONS);
        assert_eq!(defs.len(), 1);
        assert_eq!(defs[0].text(pid::NAME).as_deref(), Some("Sound"));
        let meta = root.strong(pid::ROOT_META_DICTIONARY).unwrap();
        assert_eq!(meta.class_name(), Some("MetaDictionary"));
        assert!(meta.objs(pid::META_CLASS_DEFINITIONS).len() > 20);
        assert!(meta.objs(pid::META_TYPE_DEFINITIONS).len() > 50);
    }

    #[test]
    fn writer_rejects_missing_required_properties_and_dangling_weak_refs() {
        let header = Obj::new("Header").unwrap();
        let err = write_file(&header).unwrap_err();
        assert!(err.contains("missing its required property"), "{err}");
        // A ContainerDefinition weak reference to a definition that is not in the dictionary.
        let ts = TimeStamp::from_unix_seconds(0);
        let mut identification = Obj::new("Identification").unwrap();
        identification
            .put_text(pid::COMPANY_NAME, "c")
            .put_text(pid::PRODUCT_NAME, "p")
            .put_text(pid::PRODUCT_VERSION_STRING, "1")
            .put_auid(pid::PRODUCT_ID, &[0u8; 16])
            .put_data(pid::DATE, enc::timestamp(ts))
            .put_auid(pid::GENERATION_AUID, &[0u8; 16]);
        let mut descriptor = Obj::new("WAVEDescriptor").unwrap();
        descriptor
            .put_rational(pid::SAMPLE_RATE, 48_000, 1)
            .put_i64(pid::FILE_LENGTH, 100)
            .put_data(pid::WAVE_SUMMARY, vec![0u8; 16])
            .put(pid::CONTAINER_FORMAT, Value::Weak {
                path: model::weak_target("ContainerDefinitionWeakReference").unwrap().1,
                key: auid_of(tables::DEF_CONTAINERDEF_EXTERNAL).to_vec(),
            });
        let mut dictionary = Obj::new("Dictionary").unwrap();
        dictionary.put(pid::DATA_DEFINITIONS, Value::StrongSet(Vec::new()));
        // A descriptor whose ContainerFormat names a definition the file does
        // not hold must be refused rather than written as a dangling reference.
        let mut mob = Obj::new("SourceMob").unwrap();
        mob.put_data(pid::MOB_ID, vec![7u8; 32])
            .put(pid::SLOTS, Value::StrongVec(Vec::new()))
            .put_data(pid::MOB_LAST_MODIFIED, enc::timestamp(ts))
            .put_data(pid::MOB_CREATION_TIME, enc::timestamp(ts))
            .put(pid::ESSENCE_DESCRIPTION, Value::Strong(Box::new(descriptor)));
        let mut content = Obj::new("ContentStorage").unwrap();
        content.put(pid::MOBS, Value::StrongSet(vec![mob]));
        let mut header = Obj::new("Header").unwrap();
        header
            .put_data(pid::BYTE_ORDER, enc::u16v(0x4949))
            .put_data(pid::LAST_MODIFIED, enc::timestamp(ts))
            .put(pid::CONTENT, Value::Strong(Box::new(content)))
            .put(pid::DICTIONARY, Value::Strong(Box::new(dictionary)))
            .put_data(pid::VERSION, enc::version(1, 1))
            .put(pid::IDENTIFICATION_LIST, Value::StrongVec(vec![identification]))
            .put(pid::OBJECT_MODEL_VERSION, Value::Data(enc::u32(1)));
        let err = write_file(&header).unwrap_err();
        assert!(err.contains("refers to an object the file does not hold"), "{err}");
    }
}
