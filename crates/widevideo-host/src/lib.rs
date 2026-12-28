//! Local host services: edit sessions, the append-only history journal, the
//! hybrid control plane (modes, approvals, scoped tokens, events), render
//! orchestration, proxies, the render queue and the JSON-RPC surface shared by
//! the CLI, GUI and MCP.

pub mod aaf;
pub mod archive;
pub mod captions;
pub use aaf::{
    export_aaf, import_aaf, AafImport, AafResult, AAF_EDIT_PROTOCOL, AAF_IMPORT_CLIP_PREFIX,
    AAF_IMPORT_SOURCE_PREFIX, AAF_USAGE_TOP_LEVEL,
};
pub use archive::{
    create_archive, restore_archive, ArchiveFile, ArchiveManifest, ArchiveMedia, ArchiveResult,
    RestoreResult, ARCHIVE_EXTENSION, ARCHIVE_FORMAT,
};
pub mod control;
pub mod edl;
pub mod error;
pub mod events;
pub mod fcpxml;
pub mod fcpxml_import;
pub mod ipc;
pub mod jobs;
pub mod journal;
pub mod lock;
pub mod mcp;
pub mod media;
mod mlt_native;
pub mod project_templates;
pub mod proxies;
pub mod render_xml;
pub mod rpc;
pub mod scopes;
pub mod session;
pub mod recut;
pub mod style;

pub use control::{
    ApprovalAction, ApprovalRequest, ApprovalStatus, Caller, Origin, Scope, SessionMode, TokenInfo,
};
pub use error::HostError;
pub use events::EventRecord;
pub use fcpxml::{export_fcpxml, FcpxmlResult, FCPXML_VERSION};
pub use fcpxml_import::{
    import_fcpxml, FcpxmlImport, FCPXML_IMPORT_CLIP_PREFIX, FCPXML_IMPORT_SOURCE_PREFIX,
};
pub use ipc::{Discovery, IpcServer};
pub use jobs::RenderJob;
pub use journal::{EntryKind, JournalEntry};
pub use lock::{LockInfo, LockStatus, SessionLock};
pub use media::{
    compare_media, extract_audio_levels, probe_media, render_contact_sheet, render_frame_png,
    render_project, CompareReport, ContactSheetOptions, ContactSheetResult, FrameOptions,
    FrameResult, MediaSummary, RenderFormat, RenderOptions, RenderResult, StereoLevels,
};
pub use project_templates::{
    builtin_project_templates, create_session_from_template, load_project_templates,
    lookup_project_template, project_from_template, project_template_from_project,
    template_project_xml, validate_project_template, ProjectTemplate, ProjectTemplateTrack,
};
pub use proxies::ProxyRecord;pub use rpc::{handle_json_rpc, Host, RpcError};
pub use recut::{
    recut_operations_from_profile, recut_operations_from_template, RecutPlan, RECUT_CLIP_PREFIX,
};
pub use style::{
    analyze_style, builtin_templates, lookup_template, template_from_profile, template_operations,
    StyleCount, StyleProfile, StyleTemplate,
};
pub use session::{
    ApplyOutcome, ApprovalOutcome, CommitResult, SaveResult, Session, SessionStatus,
    SESSION_FORMAT,
};
