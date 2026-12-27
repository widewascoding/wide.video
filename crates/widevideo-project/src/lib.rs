//! Kdenlive `.kdenlive` (MLT XML) compatibility layer.

pub mod error;
pub mod import;
pub mod inspect;
pub mod sync;
pub mod title;
pub mod xml;

pub use error::ProjectError;
pub use import::{import_kdenlive, ImportReport, Imported};
pub use inspect::{inspect_kdenlive, KdenliveInspection};
pub use sync::{sync_kdenlive, SyncReport};
pub use title::{parse_title_xmldata, title_xmldata};
pub use xml::{canonicalize, roundtrip, XmlDocument, XmlElement, XmlNode};
