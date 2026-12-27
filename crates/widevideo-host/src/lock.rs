//! Per-session exclusive authority lock.
//!
//! One process at a time may serve or mutate a session. `widevideo serve` holds
//! an OS file lock on `<session>/session.lock` for its whole lifetime; direct
//! CLI/RPC writes take the same lock for the duration of the write. The lock is
//! advisory (cooperative) but uses the operating system's file locking, so a
//! crashed process releases it automatically. The lock file itself is left
//! behind (with the last holder's info); liveness is decided by trying the OS
//! lock, never by the file's contents alone.
//!
//! Operations running inside the process that already holds the authority lock
//! (a request handled by the IPC server, for example) are re-entrant through an
//! in-process registry keyed by the canonical session directory.

use crate::error::HostError;
use crate::journal::now_unix;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

pub const LOCK_FILE: &str = "session.lock";
/// Human-readable holder record next to the lock file. Kept separate because
/// an exclusive OS lock on Windows also blocks reading the locked byte range
/// from any other handle.
pub const LOCK_OWNER_FILE: &str = "session.lock.owner";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockInfo {
    pub pid: u32,
    pub acquired_at: u64,
    pub role: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

/// JSON-friendly view of the lock for `session.context` / `session.lock`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockStatus {
    pub enforced: bool,
    pub held: bool,
    /// True when a lock file exists but no live process holds the OS lock
    /// (left behind by a crash or a finished command).
    pub stale: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub note: String,
}

/// Holds the exclusive lock on a session for as long as it is alive.
#[derive(Debug)]
pub struct SessionLock {
    info: LockInfo,
    file: Option<File>,
    /// Canonical session directory; `None` for no-op (re-entrant) guards.
    authority_key: Option<PathBuf>,
    /// Set when this guard is the outermost operation lock on its thread.
    thread_key: Option<PathBuf>,
}

impl SessionLock {
    pub fn info(&self) -> &LockInfo {
        &self.info
    }
}

impl Drop for SessionLock {
    fn drop(&mut self) {
        if let Some(key) = self.authority_key.take() {
            if let Some(file) = self.file.take() {
                let _ = file.unlock();
            }
            registry_remove(&key);
        }
        if let Some(key) = self.thread_key.take() {
            if let Some(file) = self.file.take() {
                let _ = file.unlock();
            }
            thread_forget(&key);
        }
    }
}

thread_local! {
    static THREAD_HELD: std::cell::RefCell<HashSet<PathBuf>> =
        std::cell::RefCell::new(HashSet::new());
}

fn thread_held(key: &Path) -> bool {
    THREAD_HELD.with(|set| set.borrow().contains(key))
}

fn thread_remember(key: &Path) -> bool {
    THREAD_HELD.with(|set| set.borrow_mut().insert(key.to_path_buf()))
}

fn thread_forget(key: &Path) {
    THREAD_HELD.with(|set| {
        set.borrow_mut().remove(key);
    });
}

fn registry() -> &'static Mutex<HashSet<PathBuf>> {
    static REGISTRY: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(HashSet::new()))
}

fn registry_key(dir: &Path) -> PathBuf {
    if let Ok(canonical) = fs::canonicalize(dir) {
        return canonical;
    }
    // The directory may not exist yet (first lock creates it): canonicalise the
    // parent so keys stay stable before and after creation (short/long names).
    let absolute = if dir.is_absolute() {
        dir.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(dir))
            .unwrap_or_else(|_| dir.to_path_buf())
    };
    if let (Some(parent), Some(name)) = (absolute.parent(), absolute.file_name()) {
        if let Ok(parent) = fs::canonicalize(parent) {
            return parent.join(name);
        }
    }
    absolute
}

fn registry_contains(key: &Path) -> bool {
    registry()
        .lock()
        .map(|set| set.contains(key))
        .unwrap_or(false)
}

fn registry_insert(key: &Path) -> bool {
    registry()
        .lock()
        .map(|mut set| set.insert(key.to_path_buf()))
        .unwrap_or(false)
}

fn registry_remove(key: &Path) {
    if let Ok(mut set) = registry().lock() {
        set.remove(key);
    }
}

/// Acquire the long-lived authority lock for a server. Fails if this process
/// already serves the session, or another live process holds the lock.
pub fn acquire_authority(dir: &Path, label: &str) -> Result<SessionLock, HostError> {
    let key = registry_key(dir);
    if registry_contains(&key) {
        return Err(HostError::Session(format!(
            "session {} is already being served by this process",
            dir.display()
        )));
    }
    let mut lock = lock_exclusive(dir, "server", Some(label.to_string()))?;
    registry_insert(&key);
    lock.authority_key = Some(key);
    Ok(lock)
}

/// Guard for a single mutation. Re-entrant when this process already holds the
/// session's authority lock (IPC server request thread, same-process tests).
/// Otherwise takes the OS lock, retrying briefly so two short CLI writes do
/// not fail on a momentary overlap.
pub fn lock_operation(dir: &Path) -> Result<SessionLock, HostError> {
    let key = registry_key(dir);
    if registry_contains(&key) || thread_held(&key) {
        return Ok(SessionLock {
            info: LockInfo {
                pid: std::process::id(),
                acquired_at: now_unix(),
                role: "operation".into(),
                label: Some("reentrant".into()),
            },
            file: None,
            authority_key: None,
            thread_key: None,
        });
    }
    let mut last_err = None;
    for attempt in 0..25 {
        match lock_exclusive(dir, "operation", None) {
            Ok(mut lock) => {
                thread_remember(&key);
                lock.thread_key = Some(key);
                return Ok(lock);
            }
            Err(err) => last_err = Some(err),
        }
        if attempt < 24 {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    Err(last_err.unwrap_or_else(|| {
        HostError::Session(format!("could not lock session {}", dir.display()))
    }))
}

fn lock_exclusive(
    dir: &Path,
    role: &str,
    label: Option<String>,
) -> Result<SessionLock, HostError> {
    fs::create_dir_all(dir)
        .map_err(|err| HostError::io(format!("failed to create {}", dir.display()), err))?;
    let path = dir.join(LOCK_FILE);
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .open(&path)
        .map_err(|err| HostError::io(format!("failed to open {}", path.display()), err))?;
    match file.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => {
            let existing = read_info(&dir.join(LOCK_OWNER_FILE));
            let who = match &existing {
                Some(info) => {
                    let label = info
                        .label
                        .as_deref()
                        .map(|l| format!(", {l}"))
                        .unwrap_or_default();
                    format!("pid {} ({}{})", info.pid, info.role, label)
                }
                None => "another process".into(),
            };
            return Err(HostError::Session(format!(
                "session {} is locked by {who}; close the other editor or server first",
                dir.display()
            )));
        }
        Err(TryLockError::Error(err)) => {
            return Err(HostError::io(
                format!("failed to lock {}", path.display()),
                err,
            ))
        }
    }

    let info = LockInfo {
        pid: std::process::id(),
        acquired_at: now_unix(),
        role: role.into(),
        label,
    };
    let bytes = serde_json::to_vec_pretty(&info)
        .map_err(|err| HostError::Session(format!("failed to serialise lock info: {err}")))?;
    let owner_path = dir.join(LOCK_OWNER_FILE);
    fs::write(&owner_path, &bytes)
        .map_err(|err| HostError::io(format!("failed to write {}", owner_path.display()), err))?;
    // Write the holder's PID into the locked file too (we hold the lock, so
    // this handle may write); it is informational only.
    let _ = file.set_len(0);
    let _ = file.seek(SeekFrom::Start(0));
    let _ = file.write_all(format!("{}\n", info.pid).as_bytes());
    let _ = file.sync_all();
    Ok(SessionLock {
        info,
        file: Some(file),
        authority_key: None,
        thread_key: None,
    })
}

fn read_info(path: &Path) -> Option<LockInfo> {
    let mut file = File::open(path).ok()?;
    let mut text = String::new();
    file.read_to_string(&mut text).ok()?;
    serde_json::from_str(&text).ok()
}

/// Inspect the lock without taking it. `held` reflects the live OS lock.
pub fn lock_status(dir: &Path) -> LockStatus {
    let path = dir.join(LOCK_FILE);
    let key = registry_key(dir);
    if registry_contains(&key) || thread_held(&key) {
        let info = read_info(&dir.join(LOCK_OWNER_FILE));
        return LockStatus {
            enforced: true,
            held: true,
            stale: false,
            pid: Some(info.as_ref().map(|i| i.pid).unwrap_or_else(std::process::id)),
            since: info.as_ref().map(|i| i.acquired_at),
            role: Some(info.as_ref().map(|i| i.role.clone()).unwrap_or_else(|| "server".into())),
            label: info.and_then(|i| i.label),
            note: "locked by this process (server authority)".into(),
        };
    }
    if !path.exists() {
        return LockStatus {
            enforced: true,
            held: false,
            stale: false,
            pid: None,
            since: None,
            role: None,
            label: None,
            note: "session is not locked".into(),
        };
    }
    let info = read_info(&dir.join(LOCK_OWNER_FILE));
    match OpenOptions::new().read(true).write(true).open(&path) {
        Ok(file) => match file.try_lock() {
            Ok(()) => {
                let _ = file.unlock();
                LockStatus {
                    enforced: true,
                    held: false,
                    stale: true,
                    pid: info.as_ref().map(|i| i.pid),
                    since: info.as_ref().map(|i| i.acquired_at),
                    role: info.as_ref().map(|i| i.role.clone()),
                    label: info.and_then(|i| i.label),
                    note: "lock file left by a previous holder; the next writer can take it".into(),
                }
            }
            Err(TryLockError::WouldBlock) => LockStatus {
                enforced: true,
                held: true,
                stale: false,
                pid: info.as_ref().map(|i| i.pid),
                since: info.as_ref().map(|i| i.acquired_at),
                role: info.as_ref().map(|i| i.role.clone()),
                label: info.and_then(|i| i.label),
                note: "session is locked by a live process".into(),
            },
            Err(_) => LockStatus {
                enforced: true,
                held: false,
                stale: false,
                pid: info.as_ref().map(|i| i.pid),
                since: info.as_ref().map(|i| i.acquired_at),
                role: info.as_ref().map(|i| i.role.clone()),
                label: info.and_then(|i| i.label),
                note: "could not query the lock state".into(),
            },
        },
        Err(_) => LockStatus {
            enforced: true,
            held: false,
            stale: false,
            pid: None,
            since: None,
            role: None,
            label: None,
            note: "lock file exists but could not be opened".into(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exclusive_lock_blocks_other_holders_and_recovers_after_drop() {
        let dir = std::env::temp_dir().join(format!("widevideo-lock-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let first = lock_operation(&dir).unwrap();
        assert_eq!(first.info.role, "operation");
        let status = lock_status(&dir);
        assert!(status.enforced);
        assert!(status.held, "{status:?}");
        assert_eq!(status.pid, Some(std::process::id()));

        // Same-thread nested operations are re-entrant...
        let nested = lock_operation(&dir).unwrap();
        assert_eq!(nested.info.label.as_deref(), Some("reentrant"));
        drop(nested);
        // ...but a second OS handle (another process's view) is refused.
        let blocked = lock_exclusive(&dir, "operation", None).unwrap_err().to_string();
        assert!(blocked.contains("locked by"), "{blocked}");

        drop(first);
        // The file is left behind for inspection, but its OS lock is released.
        let status = lock_status(&dir);
        assert!(!status.held);
        assert!(status.stale);
        let second = lock_operation(&dir).unwrap();
        assert_eq!(second.info.role, "operation");
        drop(second);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn authority_lock_is_reentrant_only_inside_its_own_process() {
        let dir = std::env::temp_dir().join(format!("widevideo-auth-lock-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let authority = acquire_authority(&dir, "test-server").unwrap();
        assert_eq!(authority.info().role, "server");
        assert!(acquire_authority(&dir, "second-server")
            .unwrap_err()
            .to_string()
            .contains("already being served"));
        // Mutations inside the authority's process are re-entrant.
        let reentrant = lock_operation(&dir).unwrap();
        assert_eq!(reentrant.info.label.as_deref(), Some("reentrant"));
        drop(reentrant);
        let status = lock_status(&dir);
        assert!(status.held);
        assert_eq!(status.label.as_deref(), Some("test-server"));
        drop(authority);
        // Once the authority is gone another holder can take the OS lock.
        let next = lock_operation(&dir).unwrap();
        assert_eq!(next.info.role, "operation");
        drop(next);
        let _ = fs::remove_dir_all(&dir);
    }
}
