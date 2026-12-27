//! Local IPC transport: newline-delimited JSON-RPC 2.0 over loopback TCP.
//!
//! Security model for this first cut: bind to `127.0.0.1` only, require a
//! per-server random token as the first handshake line on each connection
//! (`{"token":"..."}\n` -> `{"ok":true}\n`), and write the endpoint + token to
//! `<session>/server.json` so local clients can discover it. The file is
//! removed when the server shuts down cleanly. (The roadmap's named-pipe/Unix
//! socket transport and OS access controls are a later hardening step.)

use crate::control::{self, Caller};
use crate::error::HostError;
use crate::rpc::{handle_json_rpc, parse_error, Host};
use crate::session::atomic_write;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::hash_map::RandomState;
use std::fs;
use std::hash::{BuildHasher, Hasher};
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

pub const DISCOVERY_FILE: &str = "server.json";
pub const IPC_FORMAT: &str = "widevideo-ipc/1";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Discovery {
    pub format: String,
    pub host: String,
    pub port: u16,
    pub token: String,
    pub pid: u32,
}

pub struct IpcServer {
    addr: SocketAddr,
    token: String,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    discovery_path: PathBuf,
    /// Exclusive authority lock for the lifetime of the server. Released on
    /// drop, which also frees it automatically if the process crashes.
    authority: Option<crate::lock::SessionLock>,
}

impl IpcServer {
    /// Start serving `dir` on `127.0.0.1:port` (`port = 0` picks a free port).
    /// Takes the session's exclusive authority lock: if another live server,
    /// editor or CLI write holds it, startup is refused with a locked error.
    pub fn start(dir: &Path, port: u16) -> Result<Self, HostError> {
        Host::new(dir)?;
        let authority = crate::lock::acquire_authority(
            dir,
            &format!("widevideo serve on port {port}"),
        )?;
        let listener = TcpListener::bind(("127.0.0.1", port))
            .map_err(|err| HostError::io("failed to bind IPC listener", err))?;
        let addr = listener
            .local_addr()
            .map_err(|err| HostError::io("failed to read IPC listener address", err))?;
        listener
            .set_nonblocking(true)
            .map_err(|err| HostError::io("failed to configure IPC listener", err))?;

        let token = generate_token();
        let discovery_path = dir.join(DISCOVERY_FILE);
        let discovery = Discovery {
            format: IPC_FORMAT.into(),
            host: "127.0.0.1".into(),
            port: addr.port(),
            token: token.clone(),
            pid: std::process::id(),
        };
        atomic_write(
            &discovery_path,
            serde_json::to_vec_pretty(&discovery)
                .map_err(|err| HostError::Session(format!("failed to serialise discovery: {err}")))?
                .as_slice(),
        )?;

        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = stop.clone();
        let token_thread = token.clone();
        let dir_thread = dir.to_path_buf();
        let handle = thread::spawn(move || {
            while !stop_thread.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let token = token_thread.clone();
                        let dir = dir_thread.clone();
                        thread::spawn(move || {
                            let _ = handle_client(stream, &dir, &token);
                        });
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });

        Ok(Self {
            addr,
            token,
            stop,
            handle: Some(handle),
            discovery_path,
            authority: Some(authority),
        })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    pub fn discovery_path(&self) -> &Path {
        &self.discovery_path
    }

    pub fn discovery(&self) -> Discovery {
        Discovery {
            format: IPC_FORMAT.into(),
            host: "127.0.0.1".into(),
            port: self.addr.port(),
            token: self.token.clone(),
            pid: std::process::id(),
        }
    }
}

impl Drop for IpcServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
        let _ = fs::remove_file(&self.discovery_path);
        // Drop the authority lock last, after the endpoint is gone.
        self.authority.take();
    }
}

fn handle_client(mut stream: TcpStream, dir: &Path, token: &str) -> std::io::Result<()> {
    // On Windows an accepted socket inherits the listener's non-blocking mode,
    // so switch the client connection back to blocking I/O explicitly.
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(300)))?;
    // Validate the session before accepting the connection.
    Host::new(dir)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::Other, err.to_string()))?;
    let mut reader = BufReader::new(stream.try_clone()?);

    // Handshake: first line must be {"token": "..."}. The server's discovery
    // token grants owner (human, all scopes) access; tokens created through
    // `token.create` grant only their registered actor, origin and scopes.
    let mut line = String::new();
    if reader.read_line(&mut line)? == 0 {
        return Ok(());
    }
    let provided = serde_json::from_str::<Value>(line.trim())
        .ok()
        .and_then(|value| value.get("token").and_then(Value::as_str).map(str::to_string));
    let caller: Option<Caller> = match provided {
        Some(provided)
            if constant_time_eq(provided.as_bytes(), token.as_bytes()) =>
        {
            Some(Caller::owner())
        }
        Some(provided) => control::caller_for_token(dir, &provided).ok().flatten(),
        None => None,
    };
    let Some(caller) = caller else {
        let _ = writeln!(stream, "{}", json!({ "ok": false, "error": "unauthorized" }));
        let _ = stream.flush();
        return Ok(());
    };
    let host = Host::with_caller(dir, caller)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::Other, err.to_string()))?;
    writeln!(stream, "{}", json!({ "ok": true }))?;
    stream.flush()?;

    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {}
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => continue,
            Err(_) => break,
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let request: Value = match serde_json::from_str(trimmed) {
            Ok(value) => value,
            Err(err) => {
                writeln!(stream, "{}", parse_error(format!("parse error: {err}")))?;
                stream.flush()?;
                continue;
            }
        };
        if let Some(response) = handle_json_rpc(&host, &request) {
            writeln!(stream, "{}", response)?;
            stream.flush()?;
        }
    }
    Ok(())
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::Session;
    use std::io::BufWriter;
    use std::net::TcpStream;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn init_session(tag: &str) -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let project = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("tests")
            .join("corpus")
            .join("kdenlive-dataset")
            .join("av.kdenlive");
        let dir = std::env::temp_dir().join(format!("widevideo-ipc-test-{tag}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        Session::init(&project, &dir).unwrap();
        dir
    }

    fn read_line(reader: &mut BufReader<TcpStream>) -> Value {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        serde_json::from_str(line.trim()).unwrap()
    }

    #[test]
    fn serves_json_rpc_with_token_handshake() {
        let dir = init_session("serve");
        let server = IpcServer::start(&dir, 0).unwrap();
        let discovery: Discovery =
            serde_json::from_str(&fs::read_to_string(dir.join(DISCOVERY_FILE)).unwrap()).unwrap();
        assert_eq!(discovery.format, IPC_FORMAT);
        assert_eq!(discovery.port, server.addr().port());
        assert_eq!(discovery.token, server.token());
        assert!(discovery.token.len() >= 32);

        // Unauthorized handshake is refused and no request is served.
        {
            let stream = TcpStream::connect(server.addr()).unwrap();
            let mut writer = BufWriter::new(stream.try_clone().unwrap());
            let mut reader = BufReader::new(stream);
            writeln!(writer, "{}", json!({ "token": "wrong" })).unwrap();
            writer.flush().unwrap();
            let reply = read_line(&mut reader);
            assert_eq!(reply["ok"], false);
            assert_eq!(reply["error"], "unauthorized");
        }

        // Authorized connection: full round trip.
        let stream = TcpStream::connect(("127.0.0.1", discovery.port)).unwrap();
        let mut writer = BufWriter::new(stream.try_clone().unwrap());
        let mut reader = BufReader::new(stream);
        writeln!(writer, "{}", json!({ "token": discovery.token })).unwrap();
        writer.flush().unwrap();
        assert_eq!(read_line(&mut reader)["ok"], true);

        let send = |writer: &mut BufWriter<TcpStream>, value: Value| {
            writeln!(writer, "{value}").unwrap();
            writer.flush().unwrap();
        };

        send(&mut writer, json!({ "jsonrpc": "2.0", "id": 1, "method": "project.inspect" }));
        let status = read_line(&mut reader);
        assert_eq!(status["id"], 1);
        assert_eq!(status["result"]["revision"], 0);
        assert_eq!(status["result"]["tracks"].as_array().unwrap().len(), 4);

        send(
            &mut writer,
            json!({
                "jsonrpc": "2.0", "id": 2, "method": "edit.apply",
                "params": { "transaction": {
                    "label": "split", "actor": "ipc", "base_revision": 0,
                    "operations": [{ "op": "split_clip", "track_id": "v1", "clip_id": "c2-2", "at": 100, "new_clip_id": "right" }]
                }}
            }),
        );
        let commit = read_line(&mut reader);
        assert_eq!(commit["result"]["entry"]["applied_revision"], 1);

        // Notification gets no response; the next request does.
        send(&mut writer, json!({ "jsonrpc": "2.0", "method": "history.list" }));
        send(&mut writer, json!({ "jsonrpc": "2.0", "id": 3, "method": "history.list" }));
        let history = read_line(&mut reader);
        assert_eq!(history["id"], 3);
        assert_eq!(history["result"].as_array().unwrap().len(), 1);

        // Malformed JSON produces a -32700 parse error and the connection survives.
        writeln!(writer, "not json").unwrap();
        writer.flush().unwrap();
        let parse = read_line(&mut reader);
        assert_eq!(parse["error"]["code"], -32700);
        assert!(parse["id"].is_null());

        // Unknown method -> -32601.
        send(&mut writer, json!({ "jsonrpc": "2.0", "id": 4, "method": "nope" }));
        assert_eq!(read_line(&mut reader)["error"]["code"], -32601);

        drop(writer);
        drop(reader);

        // Scoped token: observe-only caller can read but not edit; the token's
        // actor/origin appear in session.context.
        let (info, scoped) = crate::control::create_token(
            &dir,
            "agent:observer",
            crate::control::Origin::Ai,
            &[crate::control::Scope::Observe],
        )
        .unwrap();
        assert_eq!(info.id, "tok-0001");
        {
            let stream = TcpStream::connect(server.addr()).unwrap();
            let mut writer = BufWriter::new(stream.try_clone().unwrap());
            let mut reader = BufReader::new(stream);
            writeln!(writer, "{}", json!({ "token": scoped })).unwrap();
            writer.flush().unwrap();
            assert_eq!(read_line(&mut reader)["ok"], true);

            send(&mut writer, json!({ "jsonrpc": "2.0", "id": 10, "method": "session.context" }));
            let context = read_line(&mut reader);
            assert_eq!(context["result"]["actor"], "agent:observer");
            assert_eq!(context["result"]["origin"], "ai");
            assert_eq!(context["result"]["scopes"], json!(["observe"]));

            send(&mut writer, json!({ "jsonrpc": "2.0", "id": 11, "method": "project.inspect" }));
            assert_eq!(read_line(&mut reader)["result"]["revision"], 1);

            send(
                &mut writer,
                json!({ "jsonrpc": "2.0", "id": 12, "method": "edit.undo" }),
            );
            let forbidden = read_line(&mut reader);
            assert_eq!(forbidden["error"]["code"], -32003);
            assert!(forbidden["error"]["message"].as_str().unwrap().contains("edit"));
        }

        // Revoked tokens are rejected at handshake.
        {
            let host = Host::new(&dir).unwrap();
            host.call("token.revoke", json!({ "id": "tok-0001" })).unwrap();
            let stream = TcpStream::connect(server.addr()).unwrap();
            let mut writer = BufWriter::new(stream.try_clone().unwrap());
            let mut reader = BufReader::new(stream);
            writeln!(writer, "{}", json!({ "token": scoped })).unwrap();
            writer.flush().unwrap();
            assert_eq!(read_line(&mut reader)["ok"], false);
        }
        let discovery_path = server.discovery_path().to_path_buf();
        drop(server);
        assert!(!discovery_path.exists(), "discovery file is removed on clean shutdown");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn authority_lock_refuses_a_second_server_and_is_reported_in_context() {
        let dir = init_session("authority-lock");
        let server = IpcServer::start(&dir, 0).unwrap();

        // A second server for the same session is refused while the first is
        // alive, and the error names the holder.
        let err = IpcServer::start(&dir, 0).err().expect("second server refused").to_string();
        assert!(err.contains("already being served"), "{err}");

        // Read-only views report the live lock and its holder.
        let host = Host::new(&dir).unwrap();
        let lock = host.call("session.lock", json!({})).unwrap();
        assert_eq!(lock["enforced"], true);
        assert_eq!(lock["held"], true);
        assert_eq!(lock["stale"], false);
        assert_eq!(lock["role"], "server");
        assert_eq!(lock["pid"], std::process::id());
        let context = host.call("session.context", json!({})).unwrap();
        assert_eq!(context["project_lock"]["enforced"], true);
        assert_eq!(context["project_lock"]["held"], true);
        assert_eq!(context["project_lock"]["role"], "server");

        // Writes handled by this process while the server holds authority are
        // re-entrant (as an IPC request thread would be).
        let agent_caller = crate::control::Caller {
            actor: "agent:ipc".into(),
            origin: crate::control::Origin::Ai,
            scopes: crate::control::Scope::ALL.to_vec(),
        };
        let agent = Host::with_caller(&dir, agent_caller).unwrap();
        let committed = agent
            .call(
                "edit.apply",
                json!({ "transaction": {
                    "label": "zone", "actor": "agent:ipc", "base_revision": 0,
                    "operations": [{ "op": "set_zone", "zone": { "start": 0, "duration": 10 } }]
                }}),
            )
            .unwrap();
        assert_eq!(committed["status"], "committed");

        drop(server);
        // After a clean shutdown the OS lock is released; the next lock takes it.
        let next = IpcServer::start(&dir, 0).unwrap();
        assert_eq!(crate::lock::lock_status(&dir).held, true);
        drop(next);
        assert_eq!(crate::lock::lock_status(&dir).held, false);
        let _ = fs::remove_dir_all(&dir);
    }
}
