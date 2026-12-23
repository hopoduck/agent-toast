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
//! One file Orca owns carries what is needed. `%APPDATA%\orca\orca-runtime.json`
//! publishes the app PID and a named pipe speaking newline-delimited JSON:
//! write one request object, read frames until the one carrying the request id
//! arrives (`_keepalive` frames may be interleaved). That pipe is how a click
//! on a toast switches to its tab, and how the tab on screen is read.
//!
//! `terminal.resolveActive` reads like the method for the tab on screen, but
//! called without a worktree it walks the tab map and returns the first entry,
//! so it names whatever tab was created first no matter what the UI is
//! showing. The pair that does answer is `window.list` (the workspace each
//! window shows) and `session.tabs.list` (that workspace's active tab). The
//! RPC envelope permits exactly three frames (success, failure, keepalive), so
//! there is no event to subscribe to and the tab watcher polls.
//!
//! These are Orca internals rather than a published API, so every lookup here
//! fails soft: a missing file, an unreachable pipe, an unexpected frame or a
//! changed JSON shape all resolve to `None` and leave the caller on the
//! ordinary window-based behavior.

use agent_toast_core::OrcaSource;
use serde::Deserialize;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// Ceiling for one runtime round trip. The runtime answers in single-digit
/// milliseconds; this only exists so a wedged pipe cannot stall a notification.
const RPC_TIMEOUT: Duration = Duration::from_millis(400);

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

/// The id the runtime's tab RPCs give an Orca chat.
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

/// Active tab of every workspace an Orca window is showing, in the runtime's
/// form: `<tab id>::<pane id>` for a terminal, `agent-session:<id>` for a
/// chat. Usually one entry; a second window adds its own.
///
/// `window.list` names the workspace each window shows and
/// `session.tabs.list` that workspace's active tab. Both follow the screen
/// within about 0.2s. Orca's persisted state (`profile-state.db`) trails by
/// more than a second, and its global `activeTabId` keeps naming the last
/// terminal tab while a chat in the same workspace is showing.
///
/// Empty when Orca is not running or either call fails, which reads as
/// "nothing of ours is on screen" and keeps the notification.
pub fn active_tabs() -> Vec<String> {
    let Some(windows) = call("window.list", serde_json::json!({})) else {
        return Vec::new();
    };
    let mut tabs = Vec::new();
    for workspace in shown_workspaces(&windows) {
        let active = call(
            "session.tabs.list",
            serde_json::json!({ "worktree": format!("id:{workspace}") }),
        )
        .and_then(|snap| {
            snap.get("activeTabId")
                .and_then(|v| v.as_str())
                .map(str::to_string)
        });
        if let Some(active) = active {
            tabs.push(active);
        }
    }
    tabs
}

/// The workspace each live window of a `window.list` result is showing,
/// without repeats.
fn shown_workspaces(windows: &serde_json::Value) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let Some(list) = windows.get("windows").and_then(|w| w.as_array()) else {
        return out;
    };
    for window in list {
        if window.get("live").and_then(|v| v.as_bool()) == Some(false) {
            continue;
        }
        let key = window
            .pointer("/view/activeWorkspace/workspaceKey")
            .and_then(|v| v.as_str())
            .filter(|k| !k.is_empty());
        if let Some(key) = key {
            if !out.iter().any(|k| k == key) {
                out.push(key.to_string());
            }
        }
    }
    out
}

/// Whether one of `active` (from [`active_tabs`]) is the session's tab.
///
/// A terminal without a tab id (an older sender) has nothing to compare
/// against and never counts as on screen, which keeps its notification rather
/// than guessing.
pub fn shows(active: &[String], source: &OrcaSource) -> bool {
    match source {
        OrcaSource::Terminal { tab_id, .. } => tab_id.as_deref().is_some_and(|tab| {
            active.iter().any(|a| {
                a.strip_prefix(tab)
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with("::"))
            })
        }),
        OrcaSource::Chat { session_id } => {
            let tab = agent_session_tab_id(session_id);
            active.contains(&tab)
        }
    }
}

/// Whether Orca is showing the session a notification came from.
///
/// UI state that survives Orca losing focus, so it only means the user is
/// reading the session while the Orca window holds focus too.
pub fn is_on_screen(source: &OrcaSource) -> bool {
    shows(&active_tabs(), source)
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

    #[test]
    fn chat_tab_ids_use_the_runtime_form() {
        assert_eq!(agent_session_tab_id("s1"), "agent-session:s1");
    }

    #[test]
    fn reads_the_workspace_each_live_window_shows() {
        let windows = serde_json::json!({
            "windows": [
                { "windowKey": "main", "live": true,
                  "view": { "activeWorkspace": { "hostId": "local", "workspaceKey": "repo::C:/a" } } },
                { "windowKey": "second", "live": true,
                  "view": { "activeWorkspace": { "hostId": "local", "workspaceKey": "folder:bot" } } },
                { "windowKey": "same", "live": true,
                  "view": { "activeWorkspace": { "hostId": "local", "workspaceKey": "repo::C:/a" } } },
                { "windowKey": "gone", "live": false,
                  "view": { "activeWorkspace": { "hostId": "local", "workspaceKey": "repo::C:/b" } } },
                { "windowKey": "empty", "live": true, "view": {} }
            ]
        });
        assert_eq!(shown_workspaces(&windows), ["repo::C:/a", "folder:bot"]);
        assert!(shown_workspaces(&serde_json::json!({})).is_empty());
    }

    #[test]
    fn terminal_is_on_screen_when_its_tab_or_one_of_its_panes_is_active() {
        let source = OrcaSource::Terminal {
            handle: "term_1".into(),
            tab_id: Some("tab-a".into()),
        };
        assert!(shows(&["tab-a::pane-1".into()], &source));
        assert!(shows(&["tab-a".into()], &source));
        assert!(shows(&["other".into(), "tab-a::pane-2".into()], &source));
        // Another tab whose id merely starts the same way.
        assert!(!shows(&["tab-ab::pane-1".into()], &source));
        assert!(!shows(&["agent-session:tab-a".into()], &source));
        assert!(!shows(&[], &source));
    }

    #[test]
    fn terminal_without_a_tab_id_is_never_on_screen() {
        let source = OrcaSource::Terminal {
            handle: "term_1".into(),
            tab_id: None,
        };
        assert!(!shows(&["tab-a::pane-1".into()], &source));
    }

    #[test]
    fn chat_is_on_screen_only_when_its_own_tab_is_active() {
        let source = OrcaSource::Chat {
            session_id: "abc".into(),
        };
        assert!(shows(&["agent-session:abc".into()], &source));
        assert!(!shows(&["agent-session:abcd".into()], &source));
        // A terminal tab in the chat's workspace is showing instead.
        assert!(!shows(&["tab-a::pane-1".into()], &source));
    }
}
