//! AAF (Advanced Authoring Format) interchange: a self-contained MS-CFB
//! compound-file writer/reader, the AAF stored-format object graph, and the
//! timeline export/import built on them. No external AAF library is needed.

pub mod cfb;
pub mod export;
pub mod import;
pub mod store;
pub mod tables;
pub mod util;

pub use export::{export_aaf, AafResult, AAF_EDIT_PROTOCOL, AAF_USAGE_TOP_LEVEL};
pub use import::{import_aaf, AafImport, AAF_IMPORT_CLIP_PREFIX, AAF_IMPORT_SOURCE_PREFIX};
pub use util::AAF_AUDIO_SAMPLE_RATE;
