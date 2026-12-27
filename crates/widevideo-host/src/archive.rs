//! Main M7: portable project archive (`.widearchive`).
//!
//! One archive collects the session files (base snapshot, journal, working
//! copy, snapshots, backups, control/event logs) plus every referenced media
//! file. Media resources are rewritten to portable `media/<name>` paths in
//! the project XML, the journal and the snapshot/backup project files, so a
//! restored session keeps working after the archive is moved to another
//! directory or machine.
//!
//! Container layout (all integers little-endian):
//!
//! ```text
//! "WDARCH01" | file data ... | manifest JSON | manifest length (u64) | "WDARCH01"
//! ```
//!
//! `files` in the manifest lists the data blobs in storage order with their
//! sizes and CRC32 checksums; `media` maps original resource strings to the
//! archived media paths and `missing_media` reports referenced files that
//! were not found on disk (archive creation still succeeds; those resources
//! are left unchanged).

use crate::control;
use crate::error::HostError;
use crate::journal::now_unix;
use crate::lock;
use crate::session::{self, Session};
use widevideo_project::{XmlDocument, XmlElement, XmlNode};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

pub const ARCHIVE_FORMAT: &str = "widevideo-archive/1";
pub const ARCHIVE_EXTENSION: &str = "widearchive";
const MAGIC: &[u8; 8] = b"WDARCH01";
const MEDIA_DIR: &str = "media";
const COPY_CHUNK: usize = 64 * 1024;
const REQUIRED_ROOT_FILES: [&str; 4] = [
    session::META_FILE,
    session::BASE_FILE,
    session::JOURNAL_FILE,
    session::WORKING_FILE,
];
const OPTIONAL_ROOT_FILES: [&str; 3] = ["control.json", "events.jsonl", "events.1.jsonl"];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ArchiveManifest {
    pub format: String,
    pub created_at: u64,
    pub project: String,
    pub project_id: String,
    pub revision: u64,
    pub journal_entries: usize,
    pub files: Vec<ArchiveFile>,
    #[serde(default)]
    pub media: Vec<ArchiveMedia>,
    #[serde(default)]
    pub missing_media: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ArchiveFile {
    /// Slash-separated path relative to the session root.
    pub path: String,
    pub bytes: u64,
    pub crc32: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ArchiveMedia {
    /// Original resource string as recorded in the session.
    pub original: String,
    /// Portable path inside the archive/session (`media/<name>`).
    pub path: String,
    pub bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ArchiveResult {
    pub archive: String,
    pub format: String,
    pub project: String,
    pub project_id: String,
    pub revision: u64,
    pub journal_entries: usize,
    pub bytes: u64,
    pub files: usize,
    pub media: usize,
    #[serde(default)]
    pub missing_media: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RestoreResult {
    pub archive: String,
    pub session: String,
    pub format: String,
    pub project: String,
    pub project_id: String,
    pub revision: u64,
    pub journal_entries: usize,
    pub files: usize,
    pub media: usize,
    #[serde(default)]
    pub missing_media: Vec<String>,
}

impl Session {
    /// Collect this session and its media into one portable `.widearchive`.
    pub fn create_archive(&self, out: &Path) -> Result<ArchiveResult, HostError> {
        create_archive(self, out)
    }
}

/// Collect the session and every referenced media file into `out`.
pub fn create_archive(session: &Session, out: &Path) -> Result<ArchiveResult, HostError> {
    let _lock = lock::lock_operation(session.dir())?;
    let dir = session.dir();
    let state = session.state()?;
    let project = state.engine.project();
    let revision = state.engine.revision();
    let journal_entries = state.entries.len();
    let project_name = project.name.clone();
    let project_id = project.id.clone();

    let meta_raw = fs::read_to_string(dir.join(session::META_FILE))
        .map_err(|err| HostError::io(format!("failed to read session meta in {}", dir.display()), err))?;
    let base_raw = fs::read_to_string(dir.join(session::BASE_FILE)).map_err(|err| {
        HostError::io(
            format!("failed to read {}", dir.join(session::BASE_FILE).display()),
            err,
        )
    })?;
    let journal_raw = fs::read_to_string(dir.join(session::JOURNAL_FILE)).map_err(|err| {
        HostError::io(
            format!("failed to read {}", dir.join(session::JOURNAL_FILE).display()),
            err,
        )
    })?;
    let working_raw = session::materialize(&state.base_doc, project)?;

    let snapshot_files = collect_tree_files(dir, session::SNAPSHOT_DIR)?;
    let backup_files = collect_tree_files(dir, session::BACKUP_DIR)?;

    // Collect media references from every place undo/restore can revive:
    // base project, current project/bin, journal, snapshots and backups.
    let mut registry = MediaRegistry::new(dir, session.source_dir());
    registry.collect_xml(&base_raw);
    registry.collect_xml(&working_raw);
    for source in &project.bin {
        registry.collect_source(&source.service, &source.resource);
    }
    registry.collect_journal(&journal_raw);
    for (_, path) in snapshot_files.iter().chain(backup_files.iter()) {
        if is_kdenlive(path) {
            if let Ok(text) = fs::read_to_string(path) {
                registry.collect_xml(&text);
            }
        }
    }

    let mut input_paths: Vec<PathBuf> = vec![
        dir.join(session::META_FILE),
        dir.join(session::BASE_FILE),
        dir.join(session::JOURNAL_FILE),
        dir.join(session::WORKING_FILE),
    ];
    input_paths.extend(snapshot_files.iter().map(|(_, path)| path.clone()));
    input_paths.extend(backup_files.iter().map(|(_, path)| path.clone()));
    input_paths.extend(registry.entries.iter().map(|entry| entry.source_path.clone()));
    for name in OPTIONAL_ROOT_FILES {
        let path = dir.join(name);
        if path.is_file() {
            input_paths.push(path);
        }
    }

    let out_key = comparable_path(out);
    if let Some(clash) = input_paths
        .iter()
        .find(|path| comparable_path(path) == out_key)
    {
        return Err(HostError::Session(format!(
            "refusing to overwrite input file {} with the archive",
            clash.display()
        )));
    }

    // Rewrite every project document and the journal to portable media paths.
    let mut planned: Vec<PlannedFile> = Vec::new();
    let session_meta = rewrite_session_meta(&meta_raw)?;
    planned.push(PlannedFile {
        path: session::META_FILE.to_string(),
        data: PlannedData::Bytes(session_meta),
    });
    planned.push(PlannedFile {
        path: session::BASE_FILE.to_string(),
        data: PlannedData::Bytes(rewrite_xml(&base_raw, &registry)?.into_bytes()),
    });
    planned.push(PlannedFile {
        path: session::JOURNAL_FILE.to_string(),
        data: PlannedData::Bytes(rewrite_journal(&journal_raw, &registry)?.into_bytes()),
    });
    planned.push(PlannedFile {
        path: session::WORKING_FILE.to_string(),
        data: PlannedData::Bytes(rewrite_xml(&working_raw, &registry)?.into_bytes()),
    });
    for name in OPTIONAL_ROOT_FILES {
        let path = dir.join(name);
        if path.is_file() {
            planned.push(PlannedFile {
                path: name.to_string(),
                data: PlannedData::Bytes(fs::read(&path).map_err(|err| {
                    HostError::io(format!("failed to read {}", path.display()), err)
                })?),
            });
        }
    }
    for (rel, path) in snapshot_files.iter().chain(backup_files.iter()) {
        let bytes = fs::read(path)
            .map_err(|err| HostError::io(format!("failed to read {}", path.display()), err))?;
        let data = if is_kdenlive(path) {
            match String::from_utf8(bytes) {
                Ok(text) => rewrite_xml(&text, &registry)?.into_bytes(),
                Err(err) => err.into_bytes(),
            }
        } else {
            bytes
        };
        planned.push(PlannedFile {
            path: rel.clone(),
            data: PlannedData::Bytes(data),
        });
    }
    let mut media_entries: Vec<&MediaEntry> = registry.entries.iter().collect();
    media_entries.sort_by(|a, b| a.archive_path.cmp(&b.archive_path));
    for entry in &media_entries {
        planned.push(PlannedFile {
            path: entry.archive_path.clone(),
            data: PlannedData::Disk(entry.source_path.clone()),
        });
    }

    if let Some(parent) = out.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|err| {
                HostError::io(format!("failed to create {}", parent.display()), err)
            })?;
        }
    }
    let mut tmp_name = out.as_os_str().to_os_string();
    tmp_name.push(format!(".tmp-{}", std::process::id()));
    let tmp = PathBuf::from(tmp_name);

    let manifest = match write_archive(
        &tmp,
        &planned,
        &project_name,
        &project_id,
        revision,
        journal_entries,
        &media_entries,
        &registry.missing,
    ) {
        Ok(manifest) => manifest,
        Err(err) => {
            let _ = fs::remove_file(&tmp);
            return Err(err);
        }
    };
    fs::rename(&tmp, out).map_err(|err| {
        let _ = fs::remove_file(&tmp);
        HostError::io(format!("failed to replace {}", out.display()), err)
    })?;
    let bytes = fs::metadata(out).map(|meta| meta.len()).unwrap_or(0);
    Ok(ArchiveResult {
        archive: out.display().to_string(),
        format: ARCHIVE_FORMAT.to_string(),
        project: project_name,
        project_id,
        revision,
        journal_entries,
        bytes,
        files: manifest.files.len(),
        media: manifest.media.len(),
        missing_media: manifest.missing_media,
    })
}

struct PlannedFile {
    path: String,
    data: PlannedData,
}

enum PlannedData {
    Bytes(Vec<u8>),
    Disk(PathBuf),
}

#[allow(clippy::too_many_arguments)]
fn write_archive(
    path: &Path,
    planned: &[PlannedFile],
    project: &str,
    project_id: &str,
    revision: u64,
    journal_entries: usize,
    media_entries: &[&MediaEntry],
    missing_media: &[String],
) -> Result<ArchiveManifest, HostError> {
    let file = File::create(path)
        .map_err(|err| HostError::io(format!("failed to create {}", path.display()), err))?;
    let mut writer = BufWriter::new(file);
    writer
        .write_all(MAGIC)
        .map_err(|err| HostError::io(format!("failed to write {}", path.display()), err))?;
    let mut files = Vec::with_capacity(planned.len());
    for item in planned {
        let (bytes, crc32) = match &item.data {
            PlannedData::Bytes(data) => {
                writer.write_all(data).map_err(|err| {
                    HostError::io(format!("failed to write {}", path.display()), err)
                })?;
                (data.len() as u64, crc32_bytes(data))
            }
            PlannedData::Disk(source) => {
                let mut input = File::open(source).map_err(|err| {
                    HostError::io(format!("failed to read {}", source.display()), err)
                })?;
                let mut crc = Crc32::new();
                let mut total = 0u64;
                let mut buffer = [0u8; COPY_CHUNK];
                loop {
                    let n = input.read(&mut buffer).map_err(|err| {
                        HostError::io(format!("failed to read {}", source.display()), err)
                    })?;
                    if n == 0 {
                        break;
                    }
                    crc.update(&buffer[..n]);
                    writer.write_all(&buffer[..n]).map_err(|err| {
                        HostError::io(format!("failed to write {}", path.display()), err)
                    })?;
                    total += n as u64;
                }
                (total, crc.finish())
            }
        };
        files.push(ArchiveFile {
            path: item.path.clone(),
            bytes,
            crc32,
        });
    }
    let bytes_by_path: HashMap<&str, u64> = files
        .iter()
        .map(|entry| (entry.path.as_str(), entry.bytes))
        .collect();
    let media = media_entries
        .iter()
        .map(|entry| ArchiveMedia {
            original: entry.original.clone(),
            path: entry.archive_path.clone(),
            bytes: *bytes_by_path
                .get(entry.archive_path.as_str())
                .unwrap_or(&entry.bytes),
        })
        .collect();
    let manifest = ArchiveManifest {
        format: ARCHIVE_FORMAT.to_string(),
        created_at: now_unix(),
        project: project.to_string(),
        project_id: project_id.to_string(),
        revision,
        journal_entries,
        files,
        media,
        missing_media: missing_media.to_vec(),
    };
    let manifest_bytes = serde_json::to_vec_pretty(&manifest)
        .map_err(|err| HostError::Session(format!("failed to encode archive manifest: {err}")))?;
    writer
        .write_all(&manifest_bytes)
        .map_err(|err| HostError::io(format!("failed to write {}", path.display()), err))?;
    writer
        .write_all(&(manifest_bytes.len() as u64).to_le_bytes())
        .map_err(|err| HostError::io(format!("failed to write {}", path.display()), err))?;
    writer
        .write_all(MAGIC)
        .map_err(|err| HostError::io(format!("failed to write {}", path.display()), err))?;
    writer
        .flush()
        .map_err(|err| HostError::io(format!("failed to flush {}", path.display()), err))?;
    let file = writer.into_inner().map_err(|err| {
        HostError::io(
            format!("failed to flush {}", path.display()),
            err.into_error(),
        )
    })?;
    file.sync_all()
        .map_err(|err| HostError::io(format!("failed to sync {}", path.display()), err))?;
    Ok(manifest)
}

/// Restore an archive into a new session directory. The destination must not
/// exist (or must be empty); extraction happens in a sibling staging folder
/// and is only moved into place after every checksum and replay check passes.
pub fn restore_archive(
    archive_path: &Path,
    out_dir: &Path,
) -> Result<(Session, RestoreResult), HostError> {
    let file = File::open(archive_path).map_err(|err| {
        HostError::io(
            format!("failed to open archive {}", archive_path.display()),
            err,
        )
    })?;
    let total_len = file
        .metadata()
        .map_err(|err| {
            HostError::io(
                format!("failed to stat archive {}", archive_path.display()),
                err,
            )
        })?
        .len();
    if total_len < 8 + 8 + 8 {
        return Err(HostError::Session(format!(
            "{} is not a valid widevideo archive (too short)",
            archive_path.display()
        )));
    }
    let mut reader = BufReader::new(file);
    let mut magic = [0u8; 8];
    reader.read_exact(&mut magic).map_err(|err| {
        HostError::io(
            format!("failed to read archive {}", archive_path.display()),
            err,
        )
    })?;
    if &magic != MAGIC {
        return Err(HostError::Session(format!(
            "{} is not a valid widevideo archive (bad magic)",
            archive_path.display()
        )));
    }
    let mut trailer = [0u8; 16];
    reader
        .seek(SeekFrom::Start(total_len - 16))
        .and_then(|_| reader.read_exact(&mut trailer))
        .map_err(|err| {
            HostError::io(
                format!("failed to read archive trailer {}", archive_path.display()),
                err,
            )
        })?;
    if &trailer[8..] != MAGIC {
        return Err(HostError::Session(format!(
            "{} is not a valid widevideo archive (missing end marker)",
            archive_path.display()
        )));
    }
    let manifest_len = u64::from_le_bytes(trailer[..8].try_into().unwrap());
    let manifest_start = total_len
        .checked_sub(16)
        .and_then(|end| end.checked_sub(manifest_len))
        .filter(|start| *start >= 8)
        .ok_or_else(|| {
            HostError::Session(format!(
                "{} is not a valid widevideo archive (bad manifest length)",
                archive_path.display()
            ))
        })?;
    let manifest_len = usize::try_from(manifest_len).map_err(|_| {
        HostError::Session(format!(
            "{} has an oversized archive manifest",
            archive_path.display()
        ))
    })?;
    let mut manifest_bytes = vec![0u8; manifest_len];
    reader
        .seek(SeekFrom::Start(manifest_start))
        .and_then(|_| reader.read_exact(&mut manifest_bytes))
        .map_err(|err| {
            HostError::io(
                format!("failed to read archive manifest {}", archive_path.display()),
                err,
            )
        })?;
    let manifest: ArchiveManifest = serde_json::from_slice(&manifest_bytes).map_err(|err| {
        HostError::Session(format!(
            "{} has an invalid archive manifest: {err}",
            archive_path.display()
        ))
    })?;
    let data_len = manifest_start - 8;
    validate_manifest(&manifest, data_len)?;

    if out_dir.exists() {
        let empty = fs::read_dir(out_dir)
            .map(|mut entries| entries.next().is_none())
            .unwrap_or(false);
        if !empty {
            return Err(HostError::Session(format!(
                "destination {} already exists and is not empty",
                out_dir.display()
            )));
        }
    }
    let mut staging_name = out_dir.as_os_str().to_os_string();
    staging_name.push(format!(".staging-{}", std::process::id()));
    let staging = PathBuf::from(staging_name);
    if staging.exists() {
        let _ = fs::remove_dir_all(&staging);
    }
    let extracted = extract_archive(&mut reader, &manifest, manifest_start, &staging);
    if let Err(err) = extracted {
        let _ = fs::remove_dir_all(&staging);
        return Err(err);
    }
    let verified = (|| -> Result<(), HostError> {
        control::init_control(&staging)?;
        let staged = Session::open(&staging)?;
        staged.state()?;
        Ok(())
    })();
    if let Err(err) = verified {
        let _ = fs::remove_dir_all(&staging);
        return Err(err);
    }
    if out_dir.exists() {
        let _ = fs::remove_dir(out_dir);
    }
    if let Some(parent) = out_dir.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|err| {
                let _ = fs::remove_dir_all(&staging);
                HostError::io(format!("failed to create {}", parent.display()), err)
            })?;
        }
    }
    fs::rename(&staging, out_dir).map_err(|err| {
        let _ = fs::remove_dir_all(&staging);
        HostError::io(format!("failed to move restored session into {}", out_dir.display()), err)
    })?;
    let session = Session::open(out_dir)?;
    let status = session.status()?;
    Ok((
        session,
        RestoreResult {
            archive: archive_path.display().to_string(),
            session: out_dir.display().to_string(),
            format: manifest.format.clone(),
            project: manifest.project.clone(),
            project_id: manifest.project_id.clone(),
            revision: status.revision,
            journal_entries: status.journal_entries,
            files: manifest.files.len(),
            media: manifest.media.len(),
            missing_media: manifest.missing_media.clone(),
        },
    ))
}

fn extract_archive(
    reader: &mut BufReader<File>,
    manifest: &ArchiveManifest,
    manifest_start: u64,
    staging: &Path,
) -> Result<(), HostError> {
    reader
        .seek(SeekFrom::Start(8))
        .map_err(|err| HostError::io("failed to seek in archive", err))?;
    fs::create_dir_all(staging)
        .map_err(|err| HostError::io(format!("failed to create {}", staging.display()), err))?;
    let mut position = 8u64;
    for entry in &manifest.files {
        let mut target = staging.to_path_buf();
        for segment in entry.path.split('/') {
            target.push(segment);
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|err| {
                HostError::io(format!("failed to create {}", parent.display()), err)
            })?;
        }
        let mut output = File::create(&target)
            .map_err(|err| HostError::io(format!("failed to create {}", target.display()), err))?;
        let mut crc = Crc32::new();
        let mut remaining = entry.bytes;
        let mut buffer = [0u8; COPY_CHUNK];
        while remaining > 0 {
            let want = remaining.min(buffer.len() as u64) as usize;
            let got = reader.read(&mut buffer[..want]).map_err(|err| {
                HostError::io(format!("failed to read archive entry {}", entry.path), err)
            })?;
            if got == 0 {
                return Err(HostError::Session(format!(
                    "archive is truncated while reading {}",
                    entry.path
                )));
            }
            crc.update(&buffer[..got]);
            output.write_all(&buffer[..got]).map_err(|err| {
                HostError::io(format!("failed to write {}", target.display()), err)
            })?;
            remaining -= got as u64;
        }
        output
            .flush()
            .map_err(|err| HostError::io(format!("failed to flush {}", target.display()), err))?;
        if crc.finish() != entry.crc32 {
            return Err(HostError::Session(format!(
                "archive entry {} failed its CRC32 check",
                entry.path
            )));
        }
        position += entry.bytes;
        if position > manifest_start {
            return Err(HostError::Session(
                "archive data runs past the manifest".into(),
            ));
        }
    }
    if position != manifest_start {
        return Err(HostError::Session(
            "archive data size does not match its manifest".into(),
        ));
    }
    Ok(())
}

fn validate_manifest(manifest: &ArchiveManifest, data_len: u64) -> Result<(), HostError> {
    if manifest.format != ARCHIVE_FORMAT {
        return Err(HostError::Session(format!(
            "unsupported archive format '{}' (expected {ARCHIVE_FORMAT})",
            manifest.format
        )));
    }
    let mut seen: HashSet<String> = HashSet::new();
    let mut total = 0u64;
    for entry in &manifest.files {
        validate_archive_rel_path(&entry.path)?;
        if !is_allowed_archive_path(&entry.path) {
            return Err(HostError::Session(format!(
                "archive contains a file outside the allowed session layout: {}",
                entry.path
            )));
        }
        let key = entry.path.to_ascii_lowercase();
        if !seen.insert(key) {
            return Err(HostError::Session(format!(
                "archive contains a duplicate file path: {}",
                entry.path
            )));
        }
        total = total
            .checked_add(entry.bytes)
            .ok_or_else(|| HostError::Session("archive file sizes overflow".into()))?;
        if total > data_len {
            return Err(HostError::Session(
                "archive file sizes exceed the data region".into(),
            ));
        }
    }
    for required in REQUIRED_ROOT_FILES {
        if !seen.contains(&required.to_ascii_lowercase()) {
            return Err(HostError::Session(format!(
                "archive is missing required session file {required}"
            )));
        }
    }
    for media in &manifest.media {
        validate_archive_rel_path(&media.path)?;
        if !media.path.starts_with(&format!("{MEDIA_DIR}/")) {
            return Err(HostError::Session(format!(
                "archive media entry has an unexpected path: {}",
                media.path
            )));
        }
        if !seen.contains(&media.path.to_ascii_lowercase()) {
            return Err(HostError::Session(format!(
                "archive media entry {} is not in the file list",
                media.path
            )));
        }
    }
    Ok(())
}

fn validate_archive_rel_path(path: &str) -> Result<(), HostError> {
    let bad = |reason: &str| {
        HostError::Session(format!("unsafe archive path '{path}': {reason}"))
    };
    if path.is_empty() {
        return Err(bad("empty path"));
    }
    if path.starts_with('/') || path.starts_with('\\') {
        return Err(bad("absolute path"));
    }
    if path.contains('\\') || path.contains(':') || path.contains('\0') {
        return Err(bad("path separator or drive prefix"));
    }
    for segment in path.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return Err(bad("empty, dot or parent segment"));
        }
        if segment.ends_with('.') || segment.ends_with(' ') {
            return Err(bad("segment ends with a dot or space"));
        }
        if segment
            .chars()
            .any(|ch| ch < ' ' || matches!(ch, '<' | '>' | '"' | '|' | '?' | '*'))
        {
            return Err(bad("reserved character"));
        }
        if is_reserved_windows_name(segment) {
            return Err(bad("reserved device name"));
        }
    }
    Ok(())
}

fn is_allowed_archive_path(path: &str) -> bool {
    if REQUIRED_ROOT_FILES.contains(&path) {
        return true;
    }
    if OPTIONAL_ROOT_FILES.contains(&path) {
        return true;
    }
    let mut parts = path.split('/');
    let first = parts.next().unwrap_or("");
    parts.next().is_some()
        && matches!(
            first,
            "snapshots" | "backups" | "media"
        )
}

fn is_reserved_windows_name(segment: &str) -> bool {
    let stem = segment
        .split('.')
        .next()
        .unwrap_or(segment)
        .trim_end_matches(' ')
        .to_ascii_uppercase();
    matches!(
        stem.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

fn is_kdenlive(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("kdenlive"))
}

fn collect_tree_files(root: &Path, prefix: &str) -> Result<Vec<(String, PathBuf)>, HostError> {
    let base = root.join(prefix);
    let mut out = Vec::new();
    if !base.is_dir() {
        return Ok(out);
    }
    let mut stack = vec![(base, prefix.to_string())];
    while let Some((dir, rel)) = stack.pop() {
        let entries = fs::read_dir(&dir)
            .map_err(|err| HostError::io(format!("failed to read {}", dir.display()), err))?;
        let mut entries = entries
            .collect::<Result<Vec<_>, _>>()
            .map_err(|err| HostError::io(format!("failed to read {}", dir.display()), err))?;
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.contains(".tmp-") {
                continue;
            }
            let path = entry.path();
            let file_type = entry
                .file_type()
                .map_err(|err| HostError::io(format!("failed to inspect {}", path.display()), err))?;
            if file_type.is_dir() {
                stack.push((path, format!("{rel}/{name}")));
            } else if file_type.is_file() {
                out.push((format!("{rel}/{name}"), path));
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

fn rewrite_session_meta(raw: &str) -> Result<Vec<u8>, HostError> {
    let mut value: Value = serde_json::from_str(raw)
        .map_err(|err| HostError::Session(format!("invalid session.json: {err}")))?;
    let object = value
        .as_object_mut()
        .ok_or_else(|| HostError::Session("invalid session.json: expected an object".into()))?;
    // The restored session is self-contained: media resources resolve relative
    // to the restored session directory, never to the original project folder.
    object.remove("source_dir");
    serde_json::to_vec_pretty(&value)
        .map_err(|err| HostError::Session(format!("failed to serialise session meta: {err}")))
}

fn rewrite_xml(xml: &str, registry: &MediaRegistry) -> Result<String, HostError> {
    let body = xml.trim_start_matches('\u{feff}');
    let mut doc = XmlDocument::parse(body)?;
    let mut changed = false;
    rewrite_element(&mut doc.root, registry, &mut changed);
    if changed {
        Ok(doc.serialize())
    } else {
        Ok(xml.to_string())
    }
}

fn rewrite_element(el: &mut XmlElement, registry: &MediaRegistry, changed: &mut bool) {
    if el.name == "producer" || el.name == "chain" {
        let service = el
            .property("mlt_service")
            .unwrap_or("")
            .trim()
            .to_string();
        if !is_generator_service(&service) {
            if let Some(resource) = el.property_owned("resource") {
                if let Some(new_resource) = registry.rewrite_value(&resource, &service) {
                    if new_resource != resource {
                        el.set_property("resource", new_resource);
                        *changed = true;
                    }
                }
            }
            if let Some(warp) = el.property_owned("warp_resource") {
                if let Some(new_warp) = registry.rewrite_plain(&warp) {
                    if new_warp != warp {
                        el.set_property("warp_resource", new_warp);
                        *changed = true;
                    }
                }
            }
        }
    }
    for node in &mut el.children {
        if let XmlNode::Element(child) = node {
            rewrite_element(child, registry, changed);
        }
    }
}

fn rewrite_journal(raw: &str, registry: &MediaRegistry) -> Result<String, HostError> {
    if raw.trim().is_empty() {
        return Ok(String::new());
    }
    let mut out = String::new();
    for line in raw.lines() {
        let line = line.trim_end_matches('\r');
        if line.trim().is_empty() {
            continue;
        }
        let mut value: Value = match serde_json::from_str(line) {
            Ok(value) => value,
            // An unterminated trailing fragment from an interrupted append is
            // not a committed entry; drop it like replay does.
            Err(_) => break,
        };
        let mut changed = false;
        for key in ["operations", "inverse_ops"] {
            if let Some(Value::Array(ops)) = value.get_mut(key) {
                for op in ops {
                    if rewrite_operation(op, registry) {
                        changed = true;
                    }
                }
            }
        }
        if changed {
            let text = serde_json::to_string(&value).map_err(|err| {
                HostError::Session(format!("failed to serialise journal entry: {err}"))
            })?;
            out.push_str(&text);
        } else {
            out.push_str(line);
        }
        out.push('\n');
    }
    Ok(out)
}

fn rewrite_operation(op: &mut Value, registry: &MediaRegistry) -> bool {
    let Some((service, resource)) = source_operation(op) else {
        return false;
    };
    if is_generator_service(&service) {
        return false;
    }
    let Some(new_resource) = registry.rewrite_value(&resource, &service) else {
        return false;
    };
    if new_resource == resource {
        return false;
    }
    match op.get_mut("source").and_then(Value::as_object_mut) {
        Some(source) => {
            source.insert("resource".into(), Value::String(new_resource));
            true
        }
        None => false,
    }
}

fn source_operation(op: &Value) -> Option<(String, String)> {
    let kind = op.get("op").and_then(Value::as_str)?;
    if kind != "add_source" && kind != "restore_source" {
        return None;
    }
    let source = op.get("source")?;
    let service = source
        .get("service")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let resource = source.get("resource").and_then(Value::as_str)?.to_string();
    Some((service, resource))
}

fn is_generator_service(service: &str) -> bool {
    matches!(
        service.trim().to_ascii_lowercase().as_str(),
        "color"
            | "colour"
            | "blipflash"
            | "kdenlivetitle"
            | "pango"
            | "qtext"
            | "count"
            | "noise"
            | "tone"
    )
}

fn is_generator_resource(resource: &str) -> bool {
    let resource = resource.trim();
    if resource.is_empty() || resource.starts_with('<') || resource.contains("://") {
        return true;
    }
    matches!(
        resource.to_ascii_lowercase().as_str(),
        "black"
            | "white"
            | "red"
            | "green"
            | "blue"
            | "yellow"
            | "transparent"
            | "colour"
            | "color"
            | "0"
    )
}

struct MediaEntry {
    original: String,
    source_path: PathBuf,
    archive_path: String,
    bytes: u64,
}

struct MediaRegistry {
    session_dir: PathBuf,
    source_dir: Option<PathBuf>,
    entries: Vec<MediaEntry>,
    by_key: HashMap<String, usize>,
    missing: Vec<String>,
    missing_seen: HashSet<String>,
    used_names: HashSet<String>,
}

impl MediaRegistry {
    fn new(session_dir: &Path, source_dir: Option<PathBuf>) -> Self {
        Self {
            session_dir: session_dir.to_path_buf(),
            source_dir,
            entries: Vec::new(),
            by_key: HashMap::new(),
            missing: Vec::new(),
            missing_seen: HashSet::new(),
            used_names: HashSet::new(),
        }
    }

    fn resolve_path(&self, resource: &str) -> Option<PathBuf> {
        let path = Path::new(resource.trim());
        if path.is_absolute() {
            return path.is_file().then(|| path.to_path_buf());
        }
        if let Some(dir) = &self.source_dir {
            let joined = dir.join(path);
            if joined.is_file() {
                return Some(joined);
            }
        }
        let joined = self.session_dir.join(path);
        joined.is_file().then_some(joined)
    }

    fn register_plain(&mut self, resource: &str) {
        if is_generator_resource(resource) {
            return;
        }
        let resolved = match self.resolve_path(resource) {
            Some(path) => path,
            None => {
                self.note_missing(resource);
                return;
            }
        };
        let key = path_key(&resolved);
        if self.by_key.contains_key(&key) {
            return;
        }
        let bytes = fs::metadata(&resolved).map(|meta| meta.len()).unwrap_or(0);
        let name = unique_media_name(&resolved, &mut self.used_names);
        let archive_path = format!("{MEDIA_DIR}/{name}");
        let index = self.entries.len();
        self.by_key.insert(key, index);
        self.entries.push(MediaEntry {
            original: resource.trim().to_string(),
            source_path: resolved,
            archive_path,
            bytes,
        });
    }

    fn note_missing(&mut self, resource: &str) {
        let display = resource.trim();
        if display.is_empty() {
            return;
        }
        if self.missing_seen.insert(display.to_string()) {
            self.missing.push(display.to_string());
        }
    }

    fn collect_source(&mut self, service: &str, resource: &str) {
        if is_generator_service(service) {
            return;
        }
        self.collect_value(resource, service);
    }

    fn collect_value(&mut self, resource: &str, service: &str) {
        if service.trim() == "timewarp" {
            if let Some((speed, rest)) = resource.split_once(':') {
                if speed.trim().parse::<f64>().is_ok() {
                    self.register_plain(rest);
                    return;
                }
            }
        }
        self.register_plain(resource);
    }

    fn collect_xml(&mut self, xml: &str) {
        if let Ok(doc) = XmlDocument::parse(xml.trim_start_matches('\u{feff}')) {
            self.collect_element(&doc.root);
        }
    }

    fn collect_element(&mut self, el: &XmlElement) {
        if el.name == "producer" || el.name == "chain" {
            let service = el
                .property("mlt_service")
                .unwrap_or("")
                .trim()
                .to_string();
            if !is_generator_service(&service) {
                if let Some(resource) = el.property_owned("resource") {
                    self.collect_value(&resource, &service);
                }
                if let Some(warp) = el.property_owned("warp_resource") {
                    self.register_plain(&warp);
                }
            }
        }
        for child in el.child_elements() {
            self.collect_element(child);
        }
    }

    fn collect_journal(&mut self, raw: &str) {
        for line in raw.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let Ok(value) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            for key in ["operations", "inverse_ops"] {
                if let Some(Value::Array(ops)) = value.get(key) {
                    for op in ops {
                        if let Some((service, resource)) = source_operation(op) {
                            self.collect_source(&service, &resource);
                        }
                    }
                }
            }
        }
    }

    fn rewrite_plain(&self, resource: &str) -> Option<String> {
        if is_generator_resource(resource) {
            return None;
        }
        let resolved = self.resolve_path(resource)?;
        let key = path_key(&resolved);
        self.by_key
            .get(&key)
            .map(|index| self.entries[*index].archive_path.clone())
    }

    fn rewrite_value(&self, resource: &str, service: &str) -> Option<String> {
        if service.trim() == "timewarp" {
            if let Some((speed, rest)) = resource.split_once(':') {
                if speed.trim().parse::<f64>().is_ok() {
                    let rewritten = self.rewrite_plain(rest)?;
                    return Some(format!("{speed}:{rewritten}"));
                }
            }
        }
        self.rewrite_plain(resource)
    }
}

fn unique_media_name(source: &Path, used: &mut HashSet<String>) -> String {
    let raw = source
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "media".into());
    let base = sanitize_media_name(&raw);
    let (stem, extension) = match base.rfind('.') {
        Some(index) if index > 0 => (base[..index].to_string(), base[index..].to_string()),
        _ => (base.clone(), String::new()),
    };
    let mut candidate = base.clone();
    let mut suffix = 2;
    while !used.insert(candidate.to_ascii_lowercase()) {
        candidate = format!("{stem}-{suffix}{extension}");
        suffix += 1;
    }
    candidate
}

fn sanitize_media_name(name: &str) -> String {
    let mut out = String::new();
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_') {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches(|ch| ch == '.' || ch == '_' || ch == ' ');
    let mut cleaned = if trimmed.is_empty() {
        "media".to_string()
    } else {
        trimmed.to_string()
    };
    if cleaned.len() > 120 {
        let (stem, extension) = match cleaned.rfind('.') {
            Some(index) if index > 0 => (cleaned[..index].to_string(), cleaned[index..].to_string()),
            _ => (cleaned.clone(), String::new()),
        };
        let keep = 120usize.saturating_sub(extension.len());
        cleaned = format!("{}{extension}", &stem[..stem.len().min(keep)]);
    }
    if is_reserved_windows_name(&cleaned) {
        cleaned = format!("m-{cleaned}");
    }
    cleaned
}

#[cfg(windows)]
fn path_key(path: &Path) -> String {
    fs::canonicalize(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .replace('/', "\\")
        .to_ascii_lowercase()
}

#[cfg(not(windows))]
fn path_key(path: &Path) -> String {
    fs::canonicalize(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .into_owned()
}

/// Absolute, lexically normalised key for comparing an output path with
/// planned input files (handles relative paths and `.`/`..` segments).
fn comparable_path(path: &Path) -> String {
    use std::path::Component;
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|dir| dir.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    };
    let mut normalised = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalised.pop();
            }
            other => normalised.push(other.as_os_str()),
        }
    }
    let canonical = lenient_canonical(&normalised);
    #[cfg(windows)]
    {
        canonical
            .to_string_lossy()
            .replace('/', "\\")
            .to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        canonical.to_string_lossy().into_owned()
    }
}

fn lenient_canonical(path: &Path) -> PathBuf {
    let mut tail = Vec::new();
    let mut cursor = path.to_path_buf();
    loop {
        if let Ok(canonical) = fs::canonicalize(&cursor) {
            let mut out = canonical;
            for part in tail.iter().rev() {
                out.push(part);
            }
            return out;
        }
        match cursor.file_name() {
            Some(name) => {
                tail.push(name.to_os_string());
                if !cursor.pop() {
                    return path.to_path_buf();
                }
            }
            None => return path.to_path_buf(),
        }
    }
}

const fn crc32_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut index = 0usize;
    while index < 256 {
        let mut crc = index as u32;
        let mut bit = 0;
        while bit < 8 {
            crc = if crc & 1 != 0 {
                0xEDB8_8320 ^ (crc >> 1)
            } else {
                crc >> 1
            };
            bit += 1;
        }
        table[index] = crc;
        index += 1;
    }
    table
}

static CRC32_TABLE: [u32; 256] = crc32_table();

struct Crc32 {
    state: u32,
}

impl Crc32 {
    fn new() -> Self {
        Self { state: !0u32 }
    }

    fn update(&mut self, data: &[u8]) {
        let mut crc = self.state;
        for &byte in data {
            let index = ((crc ^ u32::from(byte)) & 0xFF) as usize;
            crc = (crc >> 8) ^ CRC32_TABLE[index];
        }
        self.state = crc;
    }

    fn finish(&self) -> u32 {
        !self.state
    }
}

fn crc32_bytes(data: &[u8]) -> u32 {
    let mut crc = Crc32::new();
    crc.update(data);
    crc.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use widevideo_core::{Clip, Frame, Operation, Source, Transaction};
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn corpus(name: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("tests")
            .join("corpus")
            .join("kdenlive-dataset")
            .join(name)
    }

    fn fresh_dir(tag: &str) -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "widevideo-archive-test-{tag}-{}-{n}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    fn init_av(tag: &str) -> (PathBuf, Session) {
        let root = fresh_dir(tag);
        fs::create_dir_all(&root).unwrap();
        let session = Session::init(&corpus("av.kdenlive"), &root.join("session")).unwrap();
        (root, session)
    }

    fn apply(session: &Session, label: &str, operations: Vec<Operation>) -> u64 {
        let base = session.state().unwrap().engine.revision();
        let mut tx = Transaction::new(label, "human", operations);
        tx.base_revision = Some(base);
        session.apply(tx).unwrap().entry.applied_revision
    }

    fn media_source(id: &str, resource: &str) -> Source {
        Source {
            id: id.to_string(),
            service: "avformat-novalidate".into(),
            resource: resource.to_string(),
            length: Some(Frame(5)),
            caption: None,
            hash: None,
            extra: Default::default(),
            title: None,
        }
    }

    fn add_clip(track: &str, id: &str, source: &str, start: i64, duration: i64) -> Operation {
        Operation::AddClip {
            track_id: track.to_string(),
            clip: Clip {
                id: id.to_string(),
                source_id: Some(source.to_string()),
                resource: None,
                start: Frame(start),
                duration: Frame(duration),
                source_in: Frame(0),
                speed: 1.0,
                effects: Vec::new(),
                label: None,
                color: None,
            },
        }
    }

    fn read_manifest(path: &Path) -> ArchiveManifest {
        let bytes = fs::read(path).unwrap();
        assert!(bytes.len() >= 24);
        assert_eq!(&bytes[..8], MAGIC);
        assert_eq!(&bytes[bytes.len() - 8..], MAGIC);
        let len = u64::from_le_bytes(
            bytes[bytes.len() - 16..bytes.len() - 8]
                .try_into()
                .unwrap(),
        ) as usize;
        let start = bytes.len() - 16 - len;
        serde_json::from_slice(&bytes[start..start + len]).unwrap()
    }

    fn craft_archive(path: &Path, manifest: &ArchiveManifest, data: &[u8]) {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(MAGIC);
        bytes.extend_from_slice(data);
        let encoded = serde_json::to_vec_pretty(manifest).unwrap();
        bytes.extend_from_slice(&encoded);
        bytes.extend_from_slice(&(encoded.len() as u64).to_le_bytes());
        bytes.extend_from_slice(MAGIC);
        fs::write(path, bytes).unwrap();
    }

    fn empty_manifest(files: Vec<ArchiveFile>) -> ArchiveManifest {
        ArchiveManifest {
            format: ARCHIVE_FORMAT.to_string(),
            created_at: 0,
            project: "test".into(),
            project_id: "test".into(),
            revision: 0,
            journal_entries: 0,
            files,
            media: Vec::new(),
            missing_media: Vec::new(),
        }
    }

    #[test]
    fn crc32_matches_reference_vector() {
        assert_eq!(crc32_bytes(b"123456789"), 0xCBF4_3926);
        let mut crc = Crc32::new();
        crc.update(b"1234");
        crc.update(b"56789");
        assert_eq!(crc.finish(), 0xCBF4_3926);
    }

    #[test]
    fn archive_roundtrip_rewrites_media_and_stays_editable() {
        let (root, session) = init_av("roundtrip");
        let media_dir = root.join("media-src");
        fs::create_dir_all(&media_dir).unwrap();
        let blue = media_dir.join("blue clip.mp4");
        fs::copy(corpus("blue.mp4"), &blue).unwrap();
        let blue_text = blue.display().to_string();

        apply(
            &session,
            "import blue",
            vec![Operation::AddSource {
                source: media_source("s-blue", &blue_text),
            }],
        );
        apply(
            &session,
            "add clip",
            vec![add_clip("v1", "c-blue", "s-blue", 600, 5)],
        );
        apply(
            &session,
            "speed",
            vec![Operation::SetClipSpeed {
                track_id: "v1".into(),
                clip_id: "c-blue".into(),
                speed: 2.0,
            }],
        );
        let snap = session.create_snapshot("with media", "before archive").unwrap();

        let archive = root.join("bundle.widearchive");
        let result = session.create_archive(&archive).unwrap();
        assert_eq!(result.format, ARCHIVE_FORMAT);
        assert_eq!(result.revision, 3);
        assert_eq!(result.journal_entries, 3);
        assert_eq!(result.media, 1);
        assert!(result.missing_media.is_empty(), "{result:?}");
        let manifest = read_manifest(&archive);
        assert_eq!(manifest.media.len(), 1);
        assert_eq!(manifest.media[0].path, "media/blue_clip.mp4");
        assert!(manifest
            .files
            .iter()
            .any(|file| file.path == format!("snapshots/{}.kdenlive", snap.id)));

        // Remove the original media and move the archive elsewhere.
        fs::remove_dir_all(&media_dir).unwrap();
        let moved = root.join("elsewhere").join("bundle.widearchive");
        fs::create_dir_all(moved.parent().unwrap()).unwrap();
        fs::rename(&archive, &moved).unwrap();

        let restored_dir = root.join("restored-session");
        let (restored, restore_result) = restore_archive(&moved, &restored_dir).unwrap();
        assert_eq!(restore_result.revision, 3);
        assert_eq!(restore_result.journal_entries, 3);
        assert_eq!(restore_result.media, 1);
        assert_eq!(restore_result.session, restored_dir.display().to_string());
        assert!(restored.source_dir().is_none());
        assert!(restored_dir.join("media/blue_clip.mp4").is_file());

        let status = restored.status().unwrap();
        assert_eq!(status.revision, 3);
        assert_eq!(status.journal_entries, 3);
        let source = status.sources.iter().find(|s| s.id == "s-blue").unwrap();
        assert_eq!(source.resource, "media/blue_clip.mp4");
        let working = fs::read_to_string(restored.working_path()).unwrap();
        assert!(working.contains("media/blue_clip.mp4"), "{working}");
        assert!(working.contains("2:media/blue_clip.mp4"), "{working}");
        assert!(!working.contains(&blue_text));
        let journal = fs::read_to_string(restored.journal_path()).unwrap();
        assert!(journal.contains("media/blue_clip.mp4"), "{journal}");
        assert!(!journal.contains(&blue_text));
        let snapshot_text =
            fs::read_to_string(restored_dir.join("snapshots").join(format!("{}.kdenlive", snap.id)))
                .unwrap();
        assert!(snapshot_text.contains("media/blue_clip.mp4"));
        assert!(!snapshot_text.contains(&blue_text));

        // Undo/redo history survives, and new edits keep working offline.
        let undo = restored.undo("human").unwrap();
        assert_eq!(undo.entry.applied_revision, 4);
        let redo = restored.redo("human").unwrap();
        assert_eq!(redo.entry.applied_revision, 5);
        apply(
            &restored,
            "second clip",
            vec![add_clip("v1", "c-blue-2", "s-blue", 2000, 5)],
        );
        assert_eq!(restored.status().unwrap().revision, 6);

        let second = restored
            .create_archive(&root.join("restored.widearchive"))
            .unwrap();
        assert_eq!(second.media, 1);
        assert!(second.missing_media.is_empty(), "{second:?}");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn relative_resources_dedupe_and_snapshots_backups_are_rewritten() {
        let root = fresh_dir("relative");
        let project_dir = root.join("project");
        fs::create_dir_all(&project_dir).unwrap();
        fs::copy(corpus("av.kdenlive"), project_dir.join("project.kdenlive")).unwrap();
        fs::copy(corpus("blue.mp4"), project_dir.join("blue.mp4")).unwrap();
        let session_dir = root.join("session");
        let session = Session::init(&project_dir.join("project.kdenlive"), &session_dir).unwrap();

        // One relative and one absolute spelling of the same file dedupe to
        // a single archived media file.
        apply(
            &session,
            "relative source",
            vec![Operation::AddSource {
                source: media_source("s-rel", "blue.mp4"),
            }],
        );
        apply(
            &session,
            "absolute source",
            vec![Operation::AddSource {
                source: media_source(
                    "s-abs",
                    &project_dir.join("blue.mp4").display().to_string(),
                ),
            }],
        );
        apply(
            &session,
            "add clip",
            vec![add_clip("v1", "c-rel", "s-rel", 600, 5)],
        );
        session.create_snapshot("rel", "").unwrap();
        let out = root.join("cut.kdenlive");
        session.save(&out).unwrap();
        let second_save = session.save(&out).unwrap();
        let backup = second_save.backup.expect("rotating backup");
        assert!(Path::new(&backup).is_file());

        let archive = root.join("relative.widearchive");
        let result = session.create_archive(&archive).unwrap();
        assert_eq!(result.media, 1, "{result:?}");
        let manifest = read_manifest(&archive);
        assert_eq!(manifest.media.len(), 1);
        assert_eq!(manifest.media[0].path, "media/blue.mp4");
        assert!(manifest
            .files
            .iter()
            .any(|file| file.path.starts_with("backups/") && file.path.ends_with(".kdenlive")));

        // Delete the whole original project folder, then restore elsewhere.
        fs::remove_dir_all(&project_dir).unwrap();
        let restored_dir = root.join("restored-relative");
        let (restored, restore_result) = restore_archive(&archive, &restored_dir).unwrap();
        assert_eq!(restore_result.media, 1);
        let status = restored.status().unwrap();
        for id in ["s-rel", "s-abs"] {
            let source = status.sources.iter().find(|s| s.id == id).unwrap();
            assert_eq!(source.resource, "media/blue.mp4", "source {id}");
        }
        let backup_name = Path::new(&backup).file_name().unwrap().to_string_lossy().into_owned();
        let restored_backup = fs::read_to_string(restored_dir.join("backups").join(&backup_name)).unwrap();
        assert!(restored_backup.contains(">media/blue.mp4<"), "{restored_backup}");
        assert!(!restored_backup.contains(&project_dir.display().to_string()));
        let snapshots = restored.list_snapshots().unwrap();
        assert_eq!(snapshots.len(), 1);
        let snap_text = fs::read_to_string(&snapshots[0].path).unwrap();
        assert!(snap_text.contains(">media/blue.mp4<"), "{snap_text}");
        // The restored backup reopens as its own session with portable media.
        let reopened = restored.restore_backup(&backup_name, &root.join("reopened")).unwrap();
        let reopened_status = reopened.status().unwrap();
        let source = reopened_status.sources.iter().find(|s| s.id == "s-rel").unwrap();
        assert_eq!(source.resource, "media/blue.mp4");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn media_name_collisions_get_unique_suffixes() {
        let (root, session) = init_av("collide");
        let dir_a = root.join("a");
        let dir_b = root.join("b");
        fs::create_dir_all(&dir_a).unwrap();
        fs::create_dir_all(&dir_b).unwrap();
        fs::copy(corpus("blue.mp4"), dir_a.join("blue.mp4")).unwrap();
        fs::copy(corpus("green.mp4"), dir_b.join("blue.mp4")).unwrap();
        let first = dir_a.join("blue.mp4").display().to_string();
        let second = dir_b.join("blue.mp4").display().to_string();
        apply(
            &session,
            "first",
            vec![Operation::AddSource {
                source: media_source("s-1", &first),
            }],
        );
        apply(
            &session,
            "second",
            vec![Operation::AddSource {
                source: media_source("s-2", &second),
            }],
        );
        let archive = root.join("collide.widearchive");
        let result = session.create_archive(&archive).unwrap();
        assert_eq!(result.media, 2);
        let manifest = read_manifest(&archive);
        let mut paths: Vec<&str> = manifest.media.iter().map(|m| m.path.as_str()).collect();
        paths.sort();
        assert_eq!(paths, vec!["media/blue-2.mp4", "media/blue.mp4"]);
        let restored = restore_archive(&archive, &root.join("restored")).unwrap().0;
        assert!(restored.dir().join("media/blue.mp4").is_file());
        assert!(restored.dir().join("media/blue-2.mp4").is_file());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn archive_reports_missing_media_and_excludes_private_files() {
        let (root, session) = init_av("missing");
        let missing_path = root.join("gone").join("lost.mp4");
        let missing_text = missing_path.display().to_string();
        apply(
            &session,
            "missing source",
            vec![Operation::AddSource {
                source: media_source("s-missing", &missing_text),
            }],
        );
        fs::write(session.dir().join("tokens.json"), b"secret").unwrap();
        fs::create_dir_all(session.dir().join("proxies")).unwrap();
        fs::write(session.dir().join("proxies").join("index.json"), b"{}").unwrap();
        fs::write(session.dir().join("autosave.kdenlive"), b"autosave").unwrap();
        fs::write(session.dir().join("stale.tmp-1"), b"temp").unwrap();

        // The output may not overwrite a planned input file.
        let err = session.create_archive(&session.base_path()).unwrap_err();
        assert!(err.to_string().contains("refusing to overwrite"), "{err}");
        assert!(session.base_path().is_file());

        let archive = root.join("missing.widearchive");
        let result = session.create_archive(&archive).unwrap();
        assert_eq!(result.media, 0);
        assert_eq!(result.missing_media, vec![missing_text.clone()]);
        let manifest = read_manifest(&archive);
        assert!(!manifest.files.iter().any(|file| file.path.contains("tokens.json")
            || file.path.contains("approvals.json")
            || file.path.starts_with("proxies/")
            || file.path.contains("autosave")
            || file.path.contains(".tmp-")));
        assert!(manifest.files.iter().any(|file| file.path == "control.json"));
        assert_eq!(manifest.missing_media, vec![missing_text.clone()]);

        let restored_dir = root.join("restored");
        let (restored, restore_result) = restore_archive(&archive, &restored_dir).unwrap();
        assert_eq!(restore_result.missing_media, vec![missing_text.clone()]);
        let status = restored.status().unwrap();
        let source = status.sources.iter().find(|s| s.id == "s-missing").unwrap();
        assert_eq!(source.resource, missing_text);
        // Tokens and approvals are never carried over: init_control creates
        // fresh empty control files instead of restoring the private ones.
        let tokens = fs::read_to_string(restored_dir.join("tokens.json")).unwrap();
        assert!(!tokens.contains("secret"), "{tokens}");
        assert_eq!(control::pending_approval_count(&restored_dir), 0);
        assert!(!restored_dir.join("proxies").exists());
        assert!(!restored_dir.join("autosave.kdenlive").exists());
        assert!(restored_dir.join("control.json").is_file());
        assert!(restored_dir.join("approvals.json").is_file());

        // A non-empty destination is refused; the existing session is untouched.
        let err = restore_archive(&archive, &restored_dir).unwrap_err();
        assert!(err.to_string().contains("already exists"), "{err}");
        assert_eq!(restored.status().unwrap().revision, 1);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn restore_rejects_bad_magic_tampering_and_unsafe_paths() {
        let (root, session) = init_av("safety");
        let archive = root.join("safe.widearchive");
        session.create_archive(&archive).unwrap();

        // Bad magic and truncated archives are rejected.
        let out = root.join("out");
        let bad = root.join("bad.widearchive");
        let mut bad_bytes = b"NOTANARC".to_vec();
        bad_bytes.extend_from_slice(&[0u8; 24]);
        fs::write(&bad, bad_bytes).unwrap();
        let err = restore_archive(&bad, &out).unwrap_err();
        assert!(err.to_string().contains("bad magic"), "{err}");
        let truncated = root.join("short.widearchive");
        fs::write(&truncated, b"WDARCH01").unwrap();
        let err = restore_archive(&truncated, &out).unwrap_err();
        assert!(err.to_string().contains("too short"), "{err}");
        assert!(!out.exists());

        // Tampered file data fails CRC32 verification and leaves no output.
        let tampered = root.join("tampered.widearchive");
        let mut bytes = fs::read(&archive).unwrap();
        bytes[8] ^= 0xFF;
        fs::write(&tampered, &bytes).unwrap();
        let err = restore_archive(&tampered, &out).unwrap_err();
        assert!(err.to_string().contains("CRC32"), "{err}");
        assert!(!out.exists());
        assert!(!root.join(format!("out.staging-{}", std::process::id())).exists());

        // Traversal, absolute paths, unknown root files and duplicate paths
        // in the manifest are all rejected before any extraction.
        let cases: Vec<(ArchiveFile, &str)> = vec![
            (
                ArchiveFile {
                    path: "../evil.txt".into(),
                    bytes: 1,
                    crc32: crc32_bytes(b"x"),
                },
                "unsafe archive path",
            ),
            (
                ArchiveFile {
                    path: "C:/evil.txt".into(),
                    bytes: 1,
                    crc32: crc32_bytes(b"x"),
                },
                "unsafe archive path",
            ),
            (
                ArchiveFile {
                    path: "snapshots/..\\evil".into(),
                    bytes: 1,
                    crc32: crc32_bytes(b"x"),
                },
                "unsafe archive path",
            ),
            (
                ArchiveFile {
                    path: "tokens.json".into(),
                    bytes: 1,
                    crc32: crc32_bytes(b"x"),
                },
                "outside the allowed session layout",
            ),
        ];
        for (index, (file, needle)) in cases.into_iter().enumerate() {
            let crafted = root.join(format!("crafted-{index}.widearchive"));
            craft_archive(&crafted, &empty_manifest(vec![file]), b"x");
            let err = restore_archive(&crafted, &out).unwrap_err();
            assert!(err.to_string().contains(needle), "case {index}: {err}");
            assert!(!out.exists());
        }
        let duplicate = root.join("duplicate.widearchive");
        craft_archive(
            &duplicate,
            &empty_manifest(vec![
                ArchiveFile {
                    path: "snapshots/a.kdenlive".into(),
                    bytes: 0,
                    crc32: crc32_bytes(b""),
                },
                ArchiveFile {
                    path: "snapshots/A.kdenlive".into(),
                    bytes: 0,
                    crc32: crc32_bytes(b""),
                },
            ]),
            b"",
        );
        let err = restore_archive(&duplicate, &out).unwrap_err();
        assert!(err.to_string().contains("duplicate file path"), "{err}");

        // Wrong format marker is rejected.
        let wrong_format = root.join("wrong-format.widearchive");
        let mut manifest = empty_manifest(Vec::new());
        manifest.format = "widevideo-archive/99".into();
        craft_archive(&wrong_format, &manifest, b"");
        let err = restore_archive(&wrong_format, &out).unwrap_err();
        assert!(err.to_string().contains("unsupported archive format"), "{err}");
        let _ = fs::remove_dir_all(&root);
    }
}
