//! Caller identity, capability scopes and scoped tokens.
//!
//! The control plane sits between transports (CLI, IPC) and the session
//! journal. It records who requested an edit through scoped tokens and
//! resolves user-supplied output paths relative to the session directory.

use crate::error::HostError;
use crate::events;
use crate::journal::now_unix;
use crate::session::atomic_write;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::hash_map::RandomState;
use std::fs;
use std::hash::{BuildHasher, Hasher};
use std::path::{Path, PathBuf};

pub const TOKENS_FORMAT: &str = "widevideo-tokens/1";
const TOKENS_FILE: &str = "tokens.json";

/// Capability scopes carried by IPC tokens and callers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Observe,
    Edit,
    Render,
    Export,
    Admin,
}

impl Scope {
    pub const ALL: [Scope; 5] = [
        Scope::Observe,
        Scope::Edit,
        Scope::Render,
        Scope::Export,
        Scope::Admin,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Scope::Observe => "observe",
            Scope::Edit => "edit",
            Scope::Render => "render",
            Scope::Export => "export",
            Scope::Admin => "admin",
        }
    }

    pub fn parse(text: &str) -> Option<Scope> {
        match text.trim().to_ascii_lowercase().as_str() {
            "observe" => Some(Scope::Observe),
            "edit" => Some(Scope::Edit),
            "render" => Some(Scope::Render),
            "export" => Some(Scope::Export),
            "admin" => Some(Scope::Admin),
            _ => None,
        }
    }
}

/// Identity and capabilities of the client making a host call.
#[derive(Debug, Clone)]
pub struct Caller {
    pub actor: String,
    pub scopes: Vec<Scope>,
}

impl Caller {
    /// The local owner (in-process CLI/desktop, discovery-token IPC): allowed
    /// to do everything.
    pub fn owner() -> Self {
        Self {
            actor: "owner".into(),
            scopes: Scope::ALL.to_vec(),
        }
    }

    pub fn has(&self, scope: Scope) -> bool {
        self.scopes.contains(&scope)
    }

    pub fn require(&self, scope: Scope) -> Result<(), String> {
        if self.has(scope) {
            Ok(())
        } else {
            Err(format!(
                "caller '{}' lacks the '{}' scope",
                self.actor,
                scope.as_str()
            ))
        }
    }
}

/// Create the control-plane files for a new session (idempotent).
pub fn init_control(dir: &Path) -> Result<(), HostError> {
    let tokens = dir.join(TOKENS_FILE);
    if !tokens.exists() {
        write_json(
            &tokens,
            &TokensFile {
                format: TOKENS_FORMAT.into(),
                next_id: 1,
                tokens: Vec::new(),
            },
        )?;
    }
    events::ensure_events(dir)?;
    Ok(())
}

fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<(), HostError> {
    let bytes = serde_json::to_vec_pretty(value)
        .map_err(|err| HostError::Session(format!("failed to serialise {}: {err}", path.display())))?;
    atomic_write(path, &bytes)
}

// ---------------------------------------------------------------------------
// Scoped tokens
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
struct TokenRecord {
    id: String,
    actor: String,
    scopes: Vec<Scope>,
    token: String,
    created_at: u64,
}

#[derive(Debug, Serialize, Deserialize)]
struct TokensFile {
    format: String,
    next_id: u64,
    tokens: Vec<TokenRecord>,
}

/// Public token metadata (never includes the secret token string).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TokenInfo {
    pub id: String,
    pub actor: String,
    pub scopes: Vec<Scope>,
    pub created_at: u64,
}

impl From<&TokenRecord> for TokenInfo {
    fn from(record: &TokenRecord) -> Self {
        Self {
            id: record.id.clone(),
            actor: record.actor.clone(),
            scopes: record.scopes.clone(),
            created_at: record.created_at,
        }
    }
}

fn read_tokens_file(dir: &Path) -> Result<TokensFile, HostError> {
    let path = dir.join(TOKENS_FILE);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Ok(TokensFile {
                format: TOKENS_FORMAT.into(),
                next_id: 1,
                tokens: Vec::new(),
            });
        }
        Err(err) => return Err(HostError::io(format!("failed to read {}", path.display()), err)),
    };
    serde_json::from_str(&text)
        .map_err(|err| HostError::Session(format!("invalid {}: {err}", path.display())))
}

fn write_tokens_file(dir: &Path, file: &TokensFile) -> Result<(), HostError> {
    write_json(&dir.join(TOKENS_FILE), file)
}

fn generate_token() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let mut out = String::new();
    for round in 0u8..4 {
        let state = RandomState::new();
        let mut hasher = state.build_hasher();
        hasher.write_u128(now);
        hasher.write_u32(std::process::id());
        hasher.write_u8(round);
        out.push_str(&format!("{:016x}", hasher.finish()));
    }
    out
}

/// Create a scoped token. Returns the public metadata and the secret token.
pub fn create_token(
    dir: &Path,
    actor: &str,
    scopes: &[Scope],
) -> Result<(TokenInfo, String), HostError> {
    let actor = actor.trim();
    if actor.is_empty() {
        return Err(HostError::Session("token actor must not be empty".into()));
    }
    if scopes.is_empty() {
        return Err(HostError::Session("a token needs at least one scope".into()));
    }
    let mut unique: Vec<Scope> = Vec::new();
    for scope in scopes {
        if !unique.contains(scope) {
            unique.push(*scope);
        }
    }
    unique.sort();
    let mut file = read_tokens_file(dir)?;
    let id = format!("tok-{:04}", file.next_id);
    file.next_id += 1;
    let token = generate_token();
    let record = TokenRecord {
        id: id.clone(),
        actor: actor.to_string(),
        scopes: unique,
        token: token.clone(),
        created_at: now_unix(),
    };
    let info = TokenInfo::from(&record);
    file.tokens.push(record);
    write_tokens_file(dir, &file)?;
    events::append_event(
        dir,
        "token.created",
        crate::events::EventFields {
            actor: Some("owner".into()),
            data: json!({ "token_id": id, "token_actor": info.actor, "scopes": info.scopes }),
            ..Default::default()
        },
    )?;
    Ok((info, token))
}

pub fn list_tokens(dir: &Path) -> Result<Vec<TokenInfo>, HostError> {
    Ok(read_tokens_file(dir)?
        .tokens
        .iter()
        .map(TokenInfo::from)
        .collect())
}

pub fn revoke_token(dir: &Path, id: &str) -> Result<TokenInfo, HostError> {
    let mut file = read_tokens_file(dir)?;
    let index = file
        .tokens
        .iter()
        .position(|record| record.id == id)
        .ok_or_else(|| HostError::Session(format!("token '{id}' not found")))?;
    let removed = file.tokens.remove(index);
    write_tokens_file(dir, &file)?;
    events::append_event(
        dir,
        "token.revoked",
        crate::events::EventFields {
            actor: Some("owner".into()),
            data: json!({ "token_id": id, "token_actor": removed.actor }),
            ..Default::default()
        },
    )?;
    Ok(TokenInfo::from(&removed))
}

/// Resolve a presented token to a caller. The server's own discovery token is
/// handled by the IPC layer; this looks in the scoped-token registry.
pub fn caller_for_token(dir: &Path, token: &str) -> Result<Option<Caller>, HostError> {
    let file = read_tokens_file(dir)?;
    Ok(file
        .tokens
        .into_iter()
        .find(|record| record.token == token)
        .map(|record| Caller {
            actor: record.actor,
            scopes: record.scopes,
        }))
}

/// Resolve a user-supplied output path: relative paths are taken against the
/// session directory, absolute paths are used as given.
pub fn resolve_output_path(session_dir: &Path, out: &str) -> PathBuf {
    let raw = PathBuf::from(out);
    if raw.is_relative() {
        session_dir.join(raw)
    } else {
        raw
    }
}

/// Lexical containment check after resolving the session directory as far as
/// it exists. Parent-directory components are collapsed so `..` cannot escape.
pub fn path_is_within(base: &Path, candidate: &Path) -> bool {
    let base = canonicalize_lenient(&normalize_path(base));
    let candidate = canonicalize_lenient(&normalize_path(candidate));
    #[cfg(windows)]
    {
        let base = base.to_string_lossy().replace('/', "\\").to_lowercase();
        let candidate = candidate.to_string_lossy().replace('/', "\\").to_lowercase();
        candidate == base || candidate.starts_with(&format!("{base}\\"))
    }
    #[cfg(not(windows))]
    {
        candidate == base || candidate.starts_with(&base)
    }
}

/// Canonicalise `path` by canonicalising its deepest existing ancestor and
/// re-appending the remaining components. This expands Windows short names
/// and resolves symlinks for paths that do not exist yet.
fn canonicalize_lenient(path: &Path) -> PathBuf {
    let mut tail = Vec::new();
    let mut cursor = path.to_path_buf();
    loop {
        if let Ok(canonical) = fs::canonicalize(&cursor) {
            let mut out = canonical;
            for part in tail.iter().rev() {
                out.push(part);
            }
            return normalize_path(&out);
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

fn normalize_path(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scoped_tokens_roundtrip_and_path_resolution() {
        let dir = std::env::temp_dir().join(format!("widevideo-control-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        init_control(&dir).unwrap();

        let (info, token) = create_token(
            &dir,
            "editor:review",
            &[Scope::Observe, Scope::Edit, Scope::Observe],
        )
        .unwrap();
        assert_eq!(info.id, "tok-0001");
        assert_eq!(info.scopes, vec![Scope::Observe, Scope::Edit]);
        let caller = caller_for_token(&dir, &token).unwrap().unwrap();
        assert_eq!(caller.actor, "editor:review");
        assert!(caller.has(Scope::Edit) && !caller.has(Scope::Admin));
        assert!(caller_for_token(&dir, "nope").unwrap().is_none());
        assert_eq!(list_tokens(&dir).unwrap().len(), 1);

        let revoked = revoke_token(&dir, "tok-0001").unwrap();
        assert_eq!(revoked.id, "tok-0001");
        assert!(caller_for_token(&dir, &token).unwrap().is_none());

        let inside = resolve_output_path(&dir, "out.mp4");
        assert!(path_is_within(&dir, &inside));
        let escape = resolve_output_path(&dir, "../escape.mp4");
        assert!(!path_is_within(&dir, &escape));

        let _ = fs::remove_dir_all(&dir);
    }
}
