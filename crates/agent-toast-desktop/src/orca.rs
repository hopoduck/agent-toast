//! Orca runtime integration.
//!
//! Orca hosts every agent session as a tab inside a single window, and the
//! window belongs to a process that is not in the session's parent chain: the
//! shell's parent is `orca-terminal-daemon.exe`, a detached daemon whose own
//! parent is already gone. So the process-tree walk in [`crate::win32`] finds
//! no window at all, `source_hwnd` stays 0, and both the skip-if-focused and
//! the auto-close-on-focus paths silently stop working. Every tab also shares
//! the same window title (`Orca`), so title matching cannot separate them
//! either.
//!
//! Two files Orca owns carry what is needed. `%APPDATA%\orca\orca-runtime.json`
//! publishes the app PID and a named pipe speaking newline-delimited JSON:
//! write one request object, read frames until the one carrying the request id
//! arrives (`_keepalive` frames may be interleaved). That pipe is how a click
//! on a toast switches to its tab.
//!
//! Which tab is *on screen* is not on the pipe at all. `terminal.resolveActive`
//! reads like the method for it, but called without a worktree it walks the tab
//! map and returns the first entry, so it names whatever tab was created first
//! no matter what the UI is showing. The runtime reads the real value from its
//! own store and exposes it only to plugins, and the RPC envelope permits
//! exactly three frames (success, failure, keepalive), so there is no event to
//! subscribe to either. The active tab therefore comes from Orca's persisted
//! state under `profiles/<active profile>/`. Current Orca keeps it in SQLite,
//! `profile-state.db`; older builds wrote `orca-data.json` instead, and the
//! migration leaves that file behind frozen at its last value, so the database
//! wins whenever it exists. Inside it, Orca 1.4.x moved `workspaceSession` from
//! one whole-document row to per-key rows in `profile_state_document_parts`,
//! freezing the old row the same way.
//!
//! Both are Orca internals rather than a published API, so every lookup here
//! fails soft: a missing file, an unreachable pipe, an unexpected frame or a
//! changed JSON shape all resolve to `None` and leave the caller on the
//! ordinary window-based behavior.

use agent_toast_core::OrcaSource;
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

/// Ceiling for one runtime round trip. The runtime answers in single-digit
/// milliseconds; this only exists so a wedged pipe cannot stall a notification.
const RPC_TIMEOUT: Duration = Duration::from_millis(400);

/// How long a read of Orca's state database waits on a lock. WAL readers do not
/// block on writers, so this only covers Orca recovering the log at startup.
const DB_BUSY_TIMEOUT: Duration = Duration::from_millis(200);

static REQUEST_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Deserialize)]
struct RuntimeTransport {
    kind: String,
    endpoint: String,
}

/// Contents of `orca-runtime.json`, rewritten by Orca on every app start.
#[derive(Debug, Clone, Deserialize)]
pub struct RuntimeMeta {
    /// PID of the Orca app process that owns the window.
    pub pid: u32,
    #[serde(rename = "authToken")]
    auth_token: String,
    transports: Vec<RuntimeTransport>,
}

impl RuntimeMeta {
    /// The named-pipe endpoint. The file also advertises a websocket, which
    /// would need a handshake the pipe does not.
    fn pipe_endpoint(&self) -> Option<&str> {
        self.transports
            .iter()
            .find(|t| t.kind == "named-pipe")
            .map(|t| t.endpoint.as_str())
    }
}

/// Parse `orca-runtime.json` contents. Split from the file read so the shape
/// stays testable off-Windows.
fn parse_runtime_meta(text: &str) -> Option<RuntimeMeta> {
    serde_json::from_str(text).ok()
}

/// Read Orca's runtime metadata, or `None` when Orca has never run on this
/// machine. Re-read per call rather than cached: the file changes on every
/// Orca restart (new pid, pipe and token) and reading ~400 bytes is cheaper
/// than reasoning about staleness.
pub fn read_runtime_meta() -> Option<RuntimeMeta> {
    let path = dirs::config_dir()?.join("orca").join("orca-runtime.json");
    let text = std::fs::read_to_string(path).ok()?;
    parse_runtime_meta(&text)
}

/// Send one RPC and return its `result`, or `None` on any failure.
///
/// The blocking pipe work runs on a throwaway thread so a runtime that accepts
/// the connection and then never answers cannot hold up the caller past
/// [`RPC_TIMEOUT`].
fn call(method: &str, params: serde_json::Value) -> Option<serde_json::Value> {
    let meta = read_runtime_meta()?;
    let endpoint = meta.pipe_endpoint()?.to_string();
    let id = format!(
        "agent-toast-{}-{}",
        std::process::id(),
        REQUEST_SEQ.fetch_add(1, Ordering::Relaxed)
    );
    let request = serde_json::json!({
        "id": id,
        "authToken": meta.auth_token,
        "method": method,
        "params": params,
    });
    let mut line = serde_json::to_string(&request).ok()?;
    line.push('\n');

    let (tx, rx) = std::sync::mpsc::channel();
    let id_for_thread = id.clone();
    std::thread::spawn(move || {
        let _ = tx.send(exchange(&endpoint, &line, &id_for_thread));
    });

    match rx.recv_timeout(RPC_TIMEOUT) {
        Ok(result) => result,
        Err(_) => {
            log::debug!("[ORCA] {} timed out after {:?}", method, RPC_TIMEOUT);
            None
        }
    }
}

/// One blocking request/response exchange over the runtime pipe.
fn exchange(endpoint: &str, line: &str, id: &str) -> Option<serde_json::Value> {
    use std::io::{BufRead, BufReader, Write};

    let mut pipe = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(endpoint)
        .ok()?;
    pipe.write_all(line.as_bytes()).ok()?;
    pipe.flush().ok()?;

    let reader = BufReader::new(pipe);
    for frame in reader.lines() {
        let frame = frame.ok()?;
        if frame.trim().is_empty() {
            continue;
        }
        let value = serde_json::from_str::<serde_json::Value>(&frame).ok()?;
        if let Some(result) = read_frame(&value, id) {
            return result;
        }
    }
    None
}

/// Classify one response frame.
///
/// - `None`: not the frame we are waiting for (keepalive, or another id), keep reading.
/// - `Some(None)`: terminal failure frame.
/// - `Some(Some(result))`: the answer.
fn read_frame(frame: &serde_json::Value, id: &str) -> Option<Option<serde_json::Value>> {
    if frame.get("_keepalive").is_some() {
        return None;
    }
    if frame.get("id").and_then(|v| v.as_str()) != Some(id) {
        return None;
    }
    if frame.get("ok").and_then(|v| v.as_bool()) != Some(true) {
        log::debug!("[ORCA] runtime returned an error frame: {}", frame);
        return Some(None);
    }
    Some(frame.get("result").cloned())
}

/// PID of the Orca app process that owns the window, when Orca is running.
pub fn app_pid() -> Option<u32> {
    read_runtime_meta().map(|m| m.pid)
}

/// The Orca window, found by the runtime's own app PID rather than by walking
/// the notifying process's parents (which never reaches it).
pub fn app_window() -> Option<isize> {
    let pid = app_pid()?;
    crate::win32::find_visible_window_for_pids(&[pid])
}

/// Orca keeps one profile's state per directory and names the live one here.
#[derive(Debug, Clone, Deserialize)]
struct ProfileIndex {
    #[serde(rename = "activeProfileId")]
    active_profile_id: String,
}

/// The slice of the legacy `orca-data.json` this module cares about.
/// Everything else in the file (repos, worktrees, terminal scrollback) is
/// ignored, and unknown fields are dropped, so added keys cannot break the read.
#[derive(Debug, Clone, Deserialize)]
struct AppData {
    #[serde(rename = "workspaceSession")]
    workspace_session: Option<WorkspaceSession>,
}

#[derive(Debug, Clone, Deserialize)]
struct WorkspaceSession {
    #[serde(rename = "activeTabId")]
    active_tab_id: Option<String>,
    #[serde(rename = "activeWorktreeId")]
    active_worktree_id: Option<String>,
}

/// What Orca records as on screen.
#[derive(Debug, Clone, Default, PartialEq)]
struct ActiveView {
    /// The terminal tab the user is looking at, across every workspace.
    /// Matches the `ORCA_TAB_ID` Orca exports into that tab's terminal. Orca
    /// records only terminal tabs here: with a chat on screen it is `None`.
    tab_id: Option<String>,
    /// The workspace on screen, in the form the runtime's tab RPCs use
    /// (`<repo id>::<path>`, or `folder:<id>` for a folder workspace).
    worktree_id: Option<String>,
}

impl From<WorkspaceSession> for ActiveView {
    fn from(s: WorkspaceSession) -> Self {
        ActiveView {
            tab_id: s.active_tab_id.filter(|id| !id.is_empty()),
            worktree_id: s.active_worktree_id.filter(|id| !id.is_empty()),
        }
    }
}

fn parse_active_profile_id(text: &str) -> Option<String> {
    serde_json::from_str::<ProfileIndex>(text)
        .ok()
        .map(|i| i.active_profile_id)
        .filter(|id| !id.is_empty())
}

/// Active view out of the whole legacy `orca-data.json`.
fn parse_active_view(text: &str) -> Option<ActiveView> {
    serde_json::from_str::<AppData>(text)
        .ok()?
        .workspace_session
        .map(ActiveView::from)
}

/// Active view out of the database's `workspaceSession` document, which holds
/// the same object the legacy file nested under that key.
fn parse_session_active_view(text: &str) -> Option<ActiveView> {
    serde_json::from_str::<WorkspaceSession>(text)
        .ok()
        .map(ActiveView::from)
}

/// Where the live profile keeps its state.
#[derive(Debug, Clone, PartialEq)]
enum StateFile {
    /// `profile-state.db`, one JSON document per domain.
    Db(PathBuf),
    /// `orca-data.json`, written by Orca builds from before the SQLite move.
    Json(PathBuf),
}

impl StateFile {
    /// The file whose mtime moves on every write. The database runs in WAL
    /// mode, so commits land in `-wal` and the main file changes only on a
    /// checkpoint. Its length is no signal either: after a checkpoint the log
    /// is rewritten from the start at the same size. When Orca has shut down
    /// and folded the log back in, there is no `-wal` and the main file is it.
    fn change_marker(&self) -> PathBuf {
        match self {
            StateFile::Db(db) => {
                let wal = wal_path(db);
                if wal.exists() {
                    wal
                } else {
                    db.clone()
                }
            }
            StateFile::Json(json) => json.clone(),
        }
    }

    fn read_active_view(&self) -> Option<ActiveView> {
        match self {
            StateFile::Db(db) => read_db_active_view(db),
            // A read that lands mid-write parses to `None` and is cached as
            // such; the completed write moves the mtime again, which retries it.
            StateFile::Json(json) => std::fs::read_to_string(json)
                .ok()
                .and_then(|text| parse_active_view(&text)),
        }
    }
}

fn wal_path(db: &Path) -> PathBuf {
    let mut name = db.as_os_str().to_owned();
    name.push("-wal");
    PathBuf::from(name)
}

fn read_db_active_view(db: &Path) -> Option<ActiveView> {
    use rusqlite::{Connection, OpenFlags};
    let conn = Connection::open_with_flags(
        db,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;
    conn.busy_timeout(DB_BUSY_TIMEOUT).ok()?;
    if let Some(split) = read_split_active_view(&conn) {
        return Some(split);
    }
    let payload: String = conn
        .query_row(
            "SELECT payload FROM profile_state_documents WHERE domain = 'workspaceSession'",
            [],
            |row| row.get(0),
        )
        .ok()?;
    parse_session_active_view(&payload)
}

/// Active view out of the split layout Orca 1.4.x moved `workspaceSession` to:
/// one row per top-level key in `profile_state_document_parts`, each payload
/// that key's JSON value. Once split, the whole-document row stops changing
/// and keeps the value it had at the split, so a `parts_meta` row decides the
/// source. `None` means the database predates the split (tables absent or no
/// meta row); a missing part reads as that field unset.
fn read_split_active_view(conn: &rusqlite::Connection) -> Option<ActiveView> {
    conn.query_row(
        "SELECT 1 FROM profile_state_document_parts_meta WHERE domain = 'workspaceSession'",
        [],
        |_| Ok(()),
    )
    .ok()?;
    let mut stmt = conn
        .prepare(
            "SELECT part_key, payload FROM profile_state_document_parts
             WHERE domain = 'workspaceSession'
               AND part_key IN ('[\"activeTabId\"]', '[\"activeWorktreeId\"]')",
        )
        .ok()?;
    let rows = stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .ok()?;
    let mut view = ActiveView::default();
    for (key, payload) in rows.flatten() {
        let value = serde_json::from_str::<Option<String>>(&payload)
            .ok()
            .flatten()
            .filter(|id| !id.is_empty());
        match key.as_str() {
            "[\"activeTabId\"]" => view.tab_id = value,
            "[\"activeWorktreeId\"]" => view.worktree_id = value,
            _ => {}
        }
    }
    Some(view)
}

/// The live profile's persisted state. The database wins when it exists,
/// because the JSON it was migrated from stays on disk and stops changing.
fn state_file() -> Option<StateFile> {
    let base = dirs::config_dir()?.join("orca");
    let index = std::fs::read_to_string(base.join("orca-profile-index.json")).ok()?;
    let profile = parse_active_profile_id(&index)?;
    let dir = base.join("profiles").join(profile);
    let db = dir.join("profile-state.db");
    Some(if db.exists() {
        StateFile::Db(db)
    } else {
        StateFile::Json(dir.join("orca-data.json"))
    })
}

/// Last read of the active view, keyed by the change marker it came from.
///
/// The tab watcher asks several times a second, so the state is re-read only
/// once Orca has written to it again.
static ACTIVE_VIEW_CACHE: Mutex<Option<CachedActiveView>> = Mutex::new(None);

#[derive(Debug)]
struct CachedActiveView {
    marker: PathBuf,
    modified: SystemTime,
    len: u64,
    view: Option<ActiveView>,
}

/// What Orca records as on screen.
///
/// Orca writes this on a debounce, so it can trail the UI by up to a second.
/// It is also UI state that survives Orca losing focus, and therefore only
/// means the user is reading that tab when the Orca window holds focus too.
fn active_view() -> Option<ActiveView> {
    let state = state_file()?;
    let marker = state.change_marker();
    let meta = std::fs::metadata(&marker).ok()?;
    let modified = meta.modified().ok()?;
    let len = meta.len();

    let mut cache = ACTIVE_VIEW_CACHE.lock().ok()?;
    if let Some(cached) = cache.as_ref() {
        if cached.marker == marker && cached.modified == modified && cached.len == len {
            return cached.view.clone();
        }
    }

    let view = state.read_active_view();
    *cache = Some(CachedActiveView {
        marker,
        modified,
        len,
        view: view.clone(),
    });
    view
}

/// Id of the Orca terminal tab currently on screen. See [`active_view`].
fn active_tab_id() -> Option<String> {
    active_view()?.tab_id
}

/// The id the runtime's tab RPCs give an Orca chat. The persisted state names
/// the same tab `structured-agent-session-<id>`, but the RPCs take this form.
fn agent_session_tab_id(session_id: &str) -> String {
    format!("agent-session:{session_id}")
}

/// Bring an Orca chat on screen.
///
/// No single runtime call does it for every chat, so three run in order:
///
/// 1. `agentSession.reveal` only answers which workspace the chat lives in.
///    It marks the chat active in the runtime's headless tab snapshot (the one
///    `session.tabs.list` returns) and leaves the window's own tabs alone.
/// 2. `terminal.reveal` moves the window to that workspace, where it shows
///    whichever tab was last on screen there. It returns only after the
///    renderer has answered, so the next call needs no wait.
/// 3. `session.tabs.activate` with `navigation: "host"` switches the window's
///    tab to the chat. It reaches the window only while the chat's workspace
///    is the one on screen, hence the order.
///
/// `bots.chats.open` with `focus` does all of it at once, but only for a bot's
/// chats, and the sequence covers those too.
fn reveal_agent_session(session_id: &str) -> bool {
    let Some(revealed) = call(
        "agentSession.reveal",
        serde_json::json!({ "sessionId": session_id }),
    ) else {
        return false;
    };
    let Some(workspace) = revealed.get("workspaceId").and_then(|v| v.as_str()) else {
        return false;
    };
    let tab_id = agent_session_tab_id(session_id);
    if call(
        "terminal.reveal",
        serde_json::json!({ "worktreeId": workspace, "tabId": tab_id }),
    )
    .is_none()
    {
        return false;
    }
    call(
        "session.tabs.activate",
        serde_json::json!({
            "worktree": format!("id:{workspace}"),
            "tabId": tab_id,
            "navigation": "host",
        }),
    )
    .is_some()
}

/// Workspace of each chat already looked up. A chat stays in the workspace it
/// was opened in, and the lookup reads every workspace's tabs, so it runs once
/// per chat rather than on every watcher poll.
static CHAT_WORKSPACES: Mutex<Option<std::collections::HashMap<String, String>>> = Mutex::new(None);

/// The workspace holding an Orca chat. The chat's agent process carries no
/// workspace id of its own, so the runtime's tab snapshots are searched.
fn chat_workspace(session_id: &str) -> Option<String> {
    if let Some(ws) = CHAT_WORKSPACES
        .lock()
        .ok()?
        .as_ref()
        .and_then(|m| m.get(session_id).cloned())
    {
        return Some(ws);
    }
    let all = call("session.tabs.listAll", serde_json::json!({}))?;
    let ws = workspace_holding_tab(&all, &agent_session_tab_id(session_id))?;
    CHAT_WORKSPACES
        .lock()
        .ok()?
        .get_or_insert_with(Default::default)
        .insert(session_id.to_string(), ws.clone());
    Some(ws)
}

/// The workspace whose snapshot lists `tab_id`, from a `session.tabs.listAll`
/// result.
fn workspace_holding_tab(all: &serde_json::Value, tab_id: &str) -> Option<String> {
    all.get("snapshots")?
        .as_array()?
        .iter()
        .find(|snap| {
            snap.get("tabs")
                .and_then(|t| t.as_array())
                .is_some_and(|tabs| {
                    tabs.iter()
                        .any(|t| t.get("id").and_then(|v| v.as_str()) == Some(tab_id))
                })
        })?
        .get("worktree")?
        .as_str()
        .map(str::to_string)
}

/// Whether an Orca chat is what the window shows: its workspace is the one on
/// screen and the chat is that workspace's active tab.
///
/// The persisted state cannot answer this alone. It records the active
/// workspace, but its active tab only ever names terminal tabs and goes `None`
/// while a chat is showing. The workspace's own active tab comes from the
/// runtime, which reads it from the live UI. Like [`active_view`], this is UI
/// state and only means the user is reading the chat while Orca has focus.
fn is_agent_session_on_screen(session_id: &str) -> bool {
    let Some(ws) = chat_workspace(session_id) else {
        return false;
    };
    if active_view().and_then(|v| v.worktree_id).as_deref() != Some(ws.as_str()) {
        return false;
    }
    call(
        "session.tabs.list",
        serde_json::json!({ "worktree": format!("id:{ws}") }),
    )
    .and_then(|snap| {
        snap.get("activeTabId")
            .and_then(|v| v.as_str())
            .map(str::to_string)
    })
    .is_some_and(|active| active == agent_session_tab_id(session_id))
}

/// Whether Orca is showing the session a notification came from.
///
/// UI state that survives Orca losing focus, so it only means the user is
/// reading the session while the Orca window holds focus too. A terminal
/// without a tab id (an older sender) has nothing to compare against and never
/// counts as on screen, which keeps its notification rather than guessing.
pub fn is_on_screen(source: &OrcaSource) -> bool {
    match source {
        OrcaSource::Terminal { tab_id, .. } => tab_id
            .as_deref()
            .is_some_and(|tab| active_tab_id().as_deref() == Some(tab)),
        OrcaSource::Chat { session_id } => is_agent_session_on_screen(session_id),
    }
}

/// Switch Orca to the session a notification came from.
pub fn bring_to_front(source: &OrcaSource) -> bool {
    match source {
        OrcaSource::Terminal { handle, tab_id } => focus_terminal(handle, tab_id.as_deref()),
        OrcaSource::Chat { session_id } => reveal_agent_session(session_id),
    }
}

/// Bring one terminal tab to the front. `navigation: "host"` asks Orca to
/// surface the tab's own window too, which matters when the notification came
/// from a workspace that is not the one on screen.
///
/// The handle comes from `ORCA_TERMINAL_HANDLE`, fixed when the shell started,
/// but Orca can issue the tab a new one while the shell lives on in the
/// detached daemon (seen across an Orca update: the old handle then fails with
/// `terminal_handle_stale`). The tab id survives that, so a failed focus looks
/// the tab's current handle up and tries once more.
fn focus_terminal(handle: &str, tab_id: Option<&str>) -> bool {
    if focus_handle(handle) {
        return true;
    }
    let Some(tab_id) = tab_id else {
        return false;
    };
    let Some(current) = call("terminal.list", serde_json::json!({ "limit": 10000 }))
        .and_then(|list| handle_for_tab(&list, tab_id))
    else {
        return false;
    };
    if current == handle {
        return false;
    }
    log::debug!(
        "[ORCA] handle {} failed, retrying tab {} via {}",
        handle,
        tab_id,
        current
    );
    focus_handle(&current)
}

fn focus_handle(handle: &str) -> bool {
    call(
        "terminal.focus",
        serde_json::json!({ "terminal": handle, "navigation": "host" }),
    )
    .is_some()
}

/// Handle of a live terminal in `tab_id`, from a `terminal.list` result. Any
/// pane of a split tab will do: focusing one switches to the whole tab.
fn handle_for_tab(list: &serde_json::Value, tab_id: &str) -> Option<String> {
    list.get("terminals")?
        .as_array()?
        .iter()
        .find(|t| t.get("tabId").and_then(|v| v.as_str()) == Some(tab_id))?
        .get("handle")?
        .as_str()
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{
      "runtimeId": "23c25aae-0b5d-4025-9d10-7313f18e88d9",
      "pid": 92008,
      "transports": [
        { "kind": "named-pipe", "endpoint": "\\\\.\\pipe\\orca-92008-23c2" },
        { "kind": "websocket", "endpoint": "ws://127.0.0.1:6768" }
      ],
      "authToken": "797ced982fad4f2ba21acdcd618f3cde942ad645f9639205",
      "startedAt": 1788166666375
    }"#;

    #[test]
    fn parses_runtime_metadata() {
        let meta = parse_runtime_meta(SAMPLE).unwrap();
        assert_eq!(meta.pid, 92008);
        assert_eq!(meta.pipe_endpoint(), Some(r"\\.\pipe\orca-92008-23c2"));
    }

    #[test]
    fn prefers_named_pipe_over_websocket() {
        let json = r#"{"pid":1,"authToken":"t","transports":[
            {"kind":"websocket","endpoint":"ws://127.0.0.1:6768"},
            {"kind":"named-pipe","endpoint":"\\\\.\\pipe\\orca-1-aaaa"}
        ]}"#;
        let meta = parse_runtime_meta(json).unwrap();
        assert_eq!(meta.pipe_endpoint(), Some(r"\\.\pipe\orca-1-aaaa"));
    }

    #[test]
    fn missing_named_pipe_transport_yields_none() {
        let json = r#"{"pid":1,"authToken":"t","transports":[
            {"kind":"websocket","endpoint":"ws://127.0.0.1:6768"}
        ]}"#;
        let meta = parse_runtime_meta(json).unwrap();
        assert!(meta.pipe_endpoint().is_none());
    }

    #[test]
    fn garbage_metadata_is_not_fatal() {
        assert!(parse_runtime_meta("not json").is_none());
        assert!(parse_runtime_meta("{}").is_none());
    }

    #[test]
    fn keepalive_frames_are_skipped() {
        let frame = serde_json::json!({ "_keepalive": true });
        assert!(read_frame(&frame, "req-1").is_none());
    }

    #[test]
    fn frames_for_another_request_are_skipped() {
        let frame = serde_json::json!({ "id": "req-2", "ok": true, "result": {} });
        assert!(read_frame(&frame, "req-1").is_none());
    }

    #[test]
    fn error_frame_resolves_to_failure() {
        let frame = serde_json::json!({
            "id": "req-1",
            "ok": false,
            "error": { "code": "method_not_found", "message": "Unknown method" }
        });
        assert_eq!(read_frame(&frame, "req-1"), Some(None));
    }

    #[test]
    fn success_frame_yields_result() {
        let frame = serde_json::json!({
            "id": "req-1",
            "ok": true,
            "result": { "handle": "term_58587268" }
        });
        let result = read_frame(&frame, "req-1").unwrap().unwrap();
        assert_eq!(result["handle"], "term_58587268");
    }

    #[test]
    fn finds_the_current_handle_of_a_tab() {
        let list = serde_json::json!({
            "terminals": [
                { "handle": "term_other", "tabId": "tab-1" },
                { "handle": "term_fresh", "tabId": "tab-2", "title": "x" }
            ]
        });
        assert_eq!(
            handle_for_tab(&list, "tab-2").as_deref(),
            Some("term_fresh")
        );
    }

    #[test]
    fn unknown_tab_or_odd_list_yields_none() {
        let list = serde_json::json!({ "terminals": [{ "handle": "term_a", "tabId": "tab-1" }] });
        assert_eq!(handle_for_tab(&list, "tab-9"), None);
        assert_eq!(handle_for_tab(&serde_json::json!({}), "tab-1"), None);
    }

    const PROFILE_INDEX: &str = r#"{
      "schemaVersion": 1,
      "activeProfileId": "local-default",
      "profiles": [{ "id": "local-default", "name": "Personal" }]
    }"#;

    #[test]
    fn reads_the_live_profile_id() {
        assert_eq!(
            parse_active_profile_id(PROFILE_INDEX).as_deref(),
            Some("local-default")
        );
    }

    #[test]
    fn profile_index_without_an_active_id_yields_none() {
        assert!(parse_active_profile_id(r#"{"profiles":[]}"#).is_none());
        assert!(parse_active_profile_id(r#"{"activeProfileId":""}"#).is_none());
        assert!(parse_active_profile_id("not json").is_none());
    }

    #[test]
    fn reads_the_active_tab_id() {
        let data = r#"{
          "schemaVersion": 1,
          "repos": [{ "id": "r1" }],
          "workspaceSession": {
            "activeRepoId": "8a6cbd96",
            "activeWorktreeId": "8a6cbd96::C:/git/rust_project/claude-notify",
            "activeTabId": "62fb1a1d-81be-4eab-ba3b-72930068b1c7",
            "tabsByWorktree": {}
          }
        }"#;
        assert_eq!(
            parse_active_view(data),
            Some(ActiveView {
                tab_id: Some("62fb1a1d-81be-4eab-ba3b-72930068b1c7".into()),
                worktree_id: Some("8a6cbd96::C:/git/rust_project/claude-notify".into()),
            })
        );
    }

    #[test]
    fn unknown_keys_do_not_break_the_read() {
        let data = r#"{
          "workspaceSession": { "activeTabId": "tab-1", "somethingNew": 42 },
          "featureAddedLater": { "nested": true }
        }"#;
        assert_eq!(
            parse_active_view(data).and_then(|v| v.tab_id).as_deref(),
            Some("tab-1")
        );
    }

    #[test]
    fn missing_or_empty_active_tab_yields_none() {
        let tab = |text: &str| parse_active_view(text).and_then(|v| v.tab_id);
        assert!(tab(r#"{"workspaceSession":{}}"#).is_none());
        assert!(tab(r#"{"workspaceSession":{"activeTabId":null}}"#).is_none());
        assert!(tab(r#"{"workspaceSession":{"activeTabId":""}}"#).is_none());
        assert!(tab("{}").is_none());
        // A read that lands mid-write sees truncated JSON.
        assert!(parse_active_view(r#"{"workspaceSession":{"activeTa"#).is_none());
    }

    #[test]
    fn reads_the_active_view_from_a_session_document() {
        let doc = r#"{ "activeRepoId": "r1", "activeWorktreeId": "folder:f1",
                       "activeTabId": "tab-9", "tabsByWorktree": {} }"#;
        assert_eq!(
            parse_session_active_view(doc),
            Some(ActiveView {
                tab_id: Some("tab-9".into()),
                worktree_id: Some("folder:f1".into()),
            })
        );
        assert_eq!(
            parse_session_active_view(r#"{"activeTabId":""}"#),
            Some(ActiveView::default())
        );
        assert!(parse_session_active_view("not json").is_none());
    }

    #[test]
    fn finds_the_workspace_holding_a_chat() {
        let all = serde_json::json!({
            "snapshots": [
                { "worktree": "r1::C:/a", "tabs": [{ "id": "t1::l1" }] },
                { "worktree": "folder:f1", "tabs": [
                    { "id": "agent-session:s1", "type": "agent-session" },
                    { "id": "agent-session:s2", "type": "agent-session" }
                ] }
            ]
        });
        assert_eq!(
            workspace_holding_tab(&all, "agent-session:s2").as_deref(),
            Some("folder:f1")
        );
        assert_eq!(workspace_holding_tab(&all, "agent-session:s9"), None);
        assert_eq!(workspace_holding_tab(&serde_json::json!({}), "x"), None);
    }

    #[test]
    fn chat_tab_ids_use_the_runtime_form() {
        assert_eq!(agent_session_tab_id("s1"), "agent-session:s1");
    }

    #[test]
    fn wal_file_sits_next_to_the_database() {
        let db = Path::new(r"C:\x\profiles\p\profile-state.db");
        assert_eq!(
            wal_path(db),
            PathBuf::from(r"C:\x\profiles\p\profile-state.db-wal")
        );
    }

    /// Mirrors Orca's live setup: a writer holding the database open in WAL
    /// mode, so commits sit in `-wal` while the reader opens read-only.
    #[test]
    fn reads_uncheckpointed_commits_from_the_database() {
        let dir = std::env::temp_dir().join(format!("agent-toast-orca-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("profile-state.db");

        let writer = rusqlite::Connection::open(&db).unwrap();
        writer
            .execute_batch(
                "PRAGMA journal_mode = WAL;
                 PRAGMA wal_autocheckpoint = 0;
                 CREATE TABLE profile_state_documents (
                   domain TEXT PRIMARY KEY NOT NULL, payload TEXT NOT NULL
                 );
                 INSERT INTO profile_state_documents VALUES
                   ('ui', '{}'),
                   ('workspaceSession', '{\"activeTabId\":\"tab-1\"}');",
            )
            .unwrap();
        assert!(wal_path(&db).exists());
        assert_eq!(
            read_db_active_view(&db).and_then(|v| v.tab_id).as_deref(),
            Some("tab-1")
        );

        writer
            .execute(
                "UPDATE profile_state_documents SET payload = ?1 WHERE domain = 'workspaceSession'",
                [r#"{"activeTabId":"tab-2"}"#],
            )
            .unwrap();
        assert_eq!(
            read_db_active_view(&db).and_then(|v| v.tab_id).as_deref(),
            Some("tab-2")
        );

        drop(writer);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Orca 1.4.x splits `workspaceSession` into one row per top-level key in
    /// `profile_state_document_parts` and stops updating the whole-document
    /// row, which keeps the value it had at the split.
    #[test]
    fn split_document_parts_win_over_the_frozen_document() {
        let dir = std::env::temp_dir().join(format!("agent-toast-orca-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("profile-state.db");

        let writer = rusqlite::Connection::open(&db).unwrap();
        writer
            .execute_batch(
                "PRAGMA journal_mode = WAL;
                 CREATE TABLE profile_state_documents (
                   domain TEXT PRIMARY KEY NOT NULL, payload TEXT NOT NULL
                 );
                 CREATE TABLE profile_state_document_parts_meta (
                   domain TEXT PRIMARY KEY NOT NULL, revision INTEGER NOT NULL
                 );
                 CREATE TABLE profile_state_document_parts (
                   domain TEXT NOT NULL, part_key TEXT NOT NULL,
                   ordinal INTEGER NOT NULL, payload TEXT NOT NULL,
                   PRIMARY KEY (domain, part_key)
                 );
                 INSERT INTO profile_state_documents VALUES
                   ('workspaceSession', '{\"activeTabId\":\"frozen\"}');
                 INSERT INTO profile_state_document_parts_meta VALUES ('workspaceSession', 1);
                 INSERT INTO profile_state_document_parts VALUES
                   ('workspaceSession', '[\"activeRepoId\"]', 1024, '\"r1\"'),
                   ('workspaceSession', '[\"activeTabId\"]', 3072, '\"tab-live\"'),
                   ('workspaceSession', '[\"activeWorktreeId\"]', 4096, '\"folder:f1\"');",
            )
            .unwrap();
        assert_eq!(
            read_db_active_view(&db),
            Some(ActiveView {
                tab_id: Some("tab-live".into()),
                worktree_id: Some("folder:f1".into()),
            })
        );

        // Once split, a missing part means no active tab, not "ask the document".
        // A chat on screen leaves exactly this: a workspace and no tab.
        writer
            .execute(
                "DELETE FROM profile_state_document_parts WHERE part_key = '[\"activeTabId\"]'",
                [],
            )
            .unwrap();
        assert_eq!(
            read_db_active_view(&db),
            Some(ActiveView {
                tab_id: None,
                worktree_id: Some("folder:f1".into()),
            })
        );

        drop(writer);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_database_or_document_yields_none() {
        let dir = std::env::temp_dir().join(format!("agent-toast-orca-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("profile-state.db");
        assert!(read_db_active_view(&db).and_then(|v| v.tab_id).is_none());

        let writer = rusqlite::Connection::open(&db).unwrap();
        writer
            .execute_batch(
                "CREATE TABLE profile_state_documents (
                   domain TEXT PRIMARY KEY NOT NULL, payload TEXT NOT NULL
                 );",
            )
            .unwrap();
        assert!(read_db_active_view(&db).and_then(|v| v.tab_id).is_none());

        drop(writer);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
