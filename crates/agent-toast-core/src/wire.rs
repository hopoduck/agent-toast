use serde::{Deserialize, Serialize};

/// Diagnostic version string reflecting the `agent-toast-core` crate version.
///
/// Surfaced by `agent-toast-send --version` so users can check whether the
/// sender and desktop share compatible build versions when debugging
/// cross-host notification issues.
///
/// This is NOT a stable wire-schema version identifier. The wire format
/// evolves via `#[serde(default)]` on new fields for forward/backward
/// compatibility, without bumping this constant's meaning.
pub const WIRE_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotifyRequest {
    pub pid: u32,
    pub event: String,
    pub message: Option<String>,
    pub title_hint: Option<String>,

    /// Extra window-title hint used for matching only, never for display.
    ///
    /// JetBrains IDEs title each frame with the project name from
    /// `.idea/.name`, which often differs from the folder name carried by
    /// `title_hint` (folder `bmp_api` shows as `api – Foo.java [api]`). All
    /// frames of one IDE also share a single process, so the title is the only
    /// way to tell them apart. Sent alongside `title_hint` so matching can try
    /// both; `title_hint` stays the folder name the toast displays.
    #[serde(default)]
    pub alt_title_hint: Option<String>,

    /// Pre-resolved process tree from CLI side (avoids race with dead process)
    #[serde(default)]
    pub process_tree: Option<Vec<u32>>,
    /// Source of the notification: "claude" or "codex"
    #[serde(default = "default_source")]
    pub source: String,

    /// Sender host identifier for remote notifications.
    ///
    /// - `None`: delivered via local named pipe (Windows-only path).
    /// - `Some(label)`: delivered via HTTP from a remote host. `label` is
    ///   either the result of `hostname::get()` or a user-provided override.
    /// - Used by the desktop UI to distinguish remote from local notifications
    ///   and render a host badge.
    #[serde(default)]
    pub hostname: Option<String>,

    /// The Orca session the hook ran in, `None` outside Orca.
    ///
    /// Orca runs every session in a single window owned by a process that is
    /// not in the session's parent chain, and every tab shares that one window
    /// with the constant title `Orca`. Neither the process tree nor the window
    /// title can tell two Orca sessions apart, so this is the only thing that
    /// identifies the exact session.
    ///
    /// The CLI and the desktop app are the same executable, so both ends of
    /// the pipe always agree on this shape. A remote sender never sets it.
    #[serde(default)]
    pub orca: Option<OrcaSource>,

    /// Agent session id (`session_id` from the hook's stdin JSON, sent by both
    /// Claude Code and Codex).
    ///
    /// Sessions opened in the same folder share the title hint, and terminal
    /// tabs share one window, so neither tells two sessions apart. This does:
    /// a new toast replaces the one already on screen for the same session.
    /// `None` when the sender had no hook JSON (manual call, legacy `--codex`,
    /// older sender), and then every toast stands on its own.
    #[serde(default)]
    pub session_id: Option<String>,
}

/// Where inside Orca a notification came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OrcaSource {
    /// A terminal tab, from the env vars Orca exports into every managed
    /// terminal.
    Terminal {
        /// `ORCA_TERMINAL_HANDLE`: names the terminal, and is what a toast
        /// click hands back to the runtime to switch to it.
        handle: String,
        /// `ORCA_TAB_ID`: names the tab holding that terminal. Orca records
        /// the tab on screen by this id, so it decides whether the user is
        /// already looking at the session. A split tab shows both of its
        /// terminals at once, which makes the tab the right granularity.
        #[serde(default)]
        tab_id: Option<String>,
    },
    /// A chat tab. A chat runs its agent with no terminal behind it, so
    /// neither terminal var exists there.
    Chat {
        /// `ORCA_AGENT_SESSION_ID`: the chat's tab is `agent-session:<id>`,
        /// and this is what the runtime takes to bring the chat on screen.
        session_id: String,
    },
}

impl OrcaSource {
    /// Read the session from Orca's env vars through `get`, so the caller
    /// decides where they come from (the process environment in the CLI).
    ///
    /// A terminal wins over a chat: Orca strips the chat var from every
    /// terminal it spawns, so seeing both would only mean a leaked variable,
    /// and the terminal is the narrower identity. Empty values count as unset.
    pub fn from_vars(get: impl Fn(&str) -> Option<String>) -> Option<Self> {
        let var = |key: &str| get(key).filter(|v| !v.is_empty());
        if let Some(handle) = var("ORCA_TERMINAL_HANDLE") {
            return Some(OrcaSource::Terminal {
                handle,
                tab_id: var("ORCA_TAB_ID"),
            });
        }
        var("ORCA_AGENT_SESSION_ID").map(|session_id| OrcaSource::Chat { session_id })
    }
}

fn default_source() -> String {
    "claude".into()
}

impl NotifyRequest {
    pub fn event_display(&self) -> &str {
        // Return the event key as-is; frontend translates via i18n
        &self.event
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_request(event: &str) -> NotifyRequest {
        NotifyRequest {
            pid: 1234,
            event: event.to_string(),
            message: None,
            title_hint: None,
            alt_title_hint: None,
            process_tree: None,
            source: "claude".into(),
            hostname: None,
            orca: None,
            session_id: None,
        }
    }

    #[test]
    fn event_display_returns_key_as_is() {
        assert_eq!(
            make_request("task_complete").event_display(),
            "task_complete"
        );
        assert_eq!(
            make_request("user_input_required").event_display(),
            "user_input_required"
        );
        assert_eq!(make_request("error").event_display(), "error");
        assert_eq!(make_request("custom_event").event_display(), "custom_event");
    }

    #[test]
    fn notify_request_serde_roundtrip() {
        let req = NotifyRequest {
            pid: 42,
            event: "task_complete".to_string(),
            message: Some("빌드 완료".to_string()),
            title_hint: Some("my-project".to_string()),
            alt_title_hint: None,
            process_tree: Some(vec![100, 200, 300]),
            source: "claude".into(),
            hostname: None,
            orca: None,
            session_id: None,
        };
        let json = serde_json::to_string(&req).unwrap();
        let deserialized: NotifyRequest = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized.pid, 42);
        assert_eq!(deserialized.event, "task_complete");
        assert_eq!(deserialized.message.as_deref(), Some("빌드 완료"));
        assert_eq!(deserialized.title_hint.as_deref(), Some("my-project"));
        assert_eq!(deserialized.process_tree, Some(vec![100, 200, 300]));
    }

    #[test]
    fn notify_request_deserialize_without_optional_fields() {
        let json = r#"{"pid":1,"event":"error"}"#;
        let req: NotifyRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.pid, 1);
        assert_eq!(req.event, "error");
        assert!(req.message.is_none());
        assert!(req.title_hint.is_none());
        assert!(req.alt_title_hint.is_none());
        assert!(req.process_tree.is_none());
    }

    #[test]
    fn alt_title_hint_defaults_to_none_for_older_senders() {
        // An `agent-toast-send` built before this field must still decode.
        let json = r#"{"pid":1,"event":"error","title_hint":"bmp_api"}"#;
        let req: NotifyRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.title_hint.as_deref(), Some("bmp_api"));
        assert!(req.alt_title_hint.is_none());
    }

    #[test]
    fn session_id_defaults_to_none_for_older_senders() {
        let json = r#"{"pid":1,"event":"task_complete"}"#;
        let req: NotifyRequest = serde_json::from_str(json).unwrap();
        assert!(req.session_id.is_none());
    }

    #[test]
    fn session_id_roundtrip() {
        let mut req = make_request("task_complete");
        req.session_id = Some("abc-123".into());
        let json = serde_json::to_string(&req).unwrap();
        let decoded: NotifyRequest = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded.session_id.as_deref(), Some("abc-123"));
    }

    #[test]
    fn alt_title_hint_roundtrip() {
        let mut req = make_request("task_complete");
        req.title_hint = Some("bmp_api".into());
        req.alt_title_hint = Some("api".into());
        let json = serde_json::to_string(&req).unwrap();
        let decoded: NotifyRequest = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded.title_hint.as_deref(), Some("bmp_api"));
        assert_eq!(decoded.alt_title_hint.as_deref(), Some("api"));
    }

    #[test]
    fn notify_request_default_source() {
        let json = r#"{"pid":1,"event":"test"}"#;
        let req: NotifyRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.source, "claude");
    }

    #[test]
    fn notify_request_custom_source() {
        let json = r#"{"pid":1,"event":"test","source":"codex"}"#;
        let req: NotifyRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.source, "codex");
    }

    #[test]
    fn notify_request_updater_source() {
        let json = r#"{"pid":0,"event":"update_available","source":"updater"}"#;
        let req: NotifyRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.source, "updater");
        assert_eq!(req.pid, 0);
    }

    #[test]
    fn notify_request_empty_process_tree() {
        let json = r#"{"pid":1,"event":"test","process_tree":[]}"#;
        let req: NotifyRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.process_tree, Some(vec![]));
    }

    #[test]
    fn notify_request_large_process_tree() {
        let tree: Vec<u32> = (1..=100).collect();
        let req = NotifyRequest {
            pid: 1,
            event: "test".to_string(),
            message: None,
            title_hint: None,
            alt_title_hint: None,
            process_tree: Some(tree.clone()),
            source: "claude".into(),
            hostname: None,
            orca: None,
            session_id: None,
        };
        let json = serde_json::to_string(&req).unwrap();
        let deserialized: NotifyRequest = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized.process_tree.unwrap().len(), 100);
    }

    #[test]
    fn notify_request_unicode_message() {
        let req = NotifyRequest {
            pid: 1,
            event: "task_complete".to_string(),
            message: Some("한글 메시지 🎉 日本語 العربية".to_string()),
            title_hint: None,
            alt_title_hint: None,
            process_tree: None,
            source: "claude".into(),
            hostname: None,
            orca: None,
            session_id: None,
        };
        let json = serde_json::to_string(&req).unwrap();
        let deserialized: NotifyRequest = serde_json::from_str(&json).unwrap();
        assert_eq!(
            deserialized.message.as_deref(),
            Some("한글 메시지 🎉 日本語 العربية")
        );
    }

    #[test]
    fn notify_request_unicode_title_hint() {
        let req = NotifyRequest {
            pid: 1,
            event: "test".to_string(),
            message: None,
            title_hint: Some("프로젝트-이름".to_string()),
            alt_title_hint: None,
            process_tree: None,
            source: "claude".into(),
            hostname: None,
            orca: None,
            session_id: None,
        };
        let json = serde_json::to_string(&req).unwrap();
        let deserialized: NotifyRequest = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized.title_hint.as_deref(), Some("프로젝트-이름"));
    }

    #[test]
    fn notify_request_max_pid() {
        let req = NotifyRequest {
            pid: u32::MAX,
            event: "test".to_string(),
            message: None,
            title_hint: None,
            alt_title_hint: None,
            process_tree: None,
            source: "claude".into(),
            hostname: None,
            orca: None,
            session_id: None,
        };
        let json = serde_json::to_string(&req).unwrap();
        let deserialized: NotifyRequest = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized.pid, u32::MAX);
    }

    #[test]
    fn notify_request_zero_pid() {
        let req = NotifyRequest {
            pid: 0,
            event: "internal".to_string(),
            message: None,
            title_hint: None,
            alt_title_hint: None,
            process_tree: None,
            source: "updater".into(),
            hostname: None,
            orca: None,
            session_id: None,
        };
        assert_eq!(req.pid, 0);
    }

    #[test]
    fn notify_request_empty_event() {
        let req = NotifyRequest {
            pid: 1,
            event: "".to_string(),
            message: None,
            title_hint: None,
            alt_title_hint: None,
            process_tree: None,
            source: "claude".into(),
            hostname: None,
            orca: None,
            session_id: None,
        };
        assert_eq!(req.event, "");
        assert_eq!(req.event_display(), "");
    }

    #[test]
    fn notify_request_all_event_types() {
        let events = [
            "task_complete",
            "user_input_required",
            "error",
            "session_start",
            "session_end",
            "subagent_start",
            "subagent_stop",
            "update_available",
        ];
        for event in events {
            let req = make_request(event);
            assert_eq!(req.event_display(), event);
        }
    }

    #[test]
    fn notify_request_clone() {
        let req = NotifyRequest {
            pid: 42,
            event: "test".to_string(),
            message: Some("message".to_string()),
            title_hint: Some("hint".to_string()),
            alt_title_hint: Some("alt-hint".to_string()),
            process_tree: Some(vec![1, 2, 3]),
            source: "claude".into(),
            hostname: None,
            orca: None,
            session_id: None,
        };
        let cloned = req.clone();
        assert_eq!(cloned.pid, req.pid);
        assert_eq!(cloned.event, req.event);
        assert_eq!(cloned.message, req.message);
        assert_eq!(cloned.title_hint, req.title_hint);
        assert_eq!(cloned.alt_title_hint, req.alt_title_hint);
        assert_eq!(cloned.process_tree, req.process_tree);
        assert_eq!(cloned.source, req.source);
    }

    #[test]
    fn hostname_field_default_is_none() {
        let json = r#"{"pid":0,"event":"task_complete","source":"claude"}"#;
        let req: NotifyRequest = serde_json::from_str(json).unwrap();
        assert!(req.hostname.is_none());
    }

    #[test]
    fn hostname_field_roundtrip() {
        let req = NotifyRequest {
            pid: 0,
            event: "task_complete".into(),
            message: Some("done".into()),
            title_hint: Some("proj".into()),
            alt_title_hint: None,
            process_tree: None,
            source: "claude".into(),
            orca: None,
            session_id: None,
            hostname: Some("prod-vps-01".into()),
        };
        let json = serde_json::to_string(&req).unwrap();
        assert!(json.contains(r#""hostname":"prod-vps-01""#));
        let decoded: NotifyRequest = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded.hostname.as_deref(), Some("prod-vps-01"));
    }

    #[test]
    fn hostname_field_unicode() {
        let req = NotifyRequest {
            pid: 0,
            event: "task_complete".into(),
            message: None,
            title_hint: None,
            alt_title_hint: None,
            process_tree: None,
            source: "claude".into(),
            orca: None,
            session_id: None,
            hostname: Some("회사-서버-01".into()),
        };
        let json = serde_json::to_string(&req).unwrap();
        let decoded: NotifyRequest = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded.hostname.as_deref(), Some("회사-서버-01"));
    }

    #[test]
    fn hostname_field_empty_string_is_some_empty() {
        let req = NotifyRequest {
            pid: 0,
            event: "task_complete".into(),
            message: None,
            title_hint: None,
            alt_title_hint: None,
            process_tree: None,
            source: "claude".into(),
            orca: None,
            session_id: None,
            hostname: Some(String::new()),
        };
        let json = serde_json::to_string(&req).unwrap();
        let decoded: NotifyRequest = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded.hostname.as_deref(), Some(""));
    }

    #[test]
    fn orca_defaults_to_none_for_requests_without_it() {
        let json = r#"{"pid":1,"event":"task_complete"}"#;
        let req: NotifyRequest = serde_json::from_str(json).unwrap();
        assert!(req.orca.is_none());
    }

    #[test]
    fn orca_terminal_roundtrip() {
        let mut req = make_request("task_complete");
        req.orca = Some(OrcaSource::Terminal {
            handle: "term_58587268-a61f-4403-b66f-f38f080ba252".into(),
            tab_id: Some("62fb1a1d-81be-4eab-ba3b-72930068b1c7".into()),
        });
        let json = serde_json::to_string(&req).unwrap();
        let decoded: NotifyRequest = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded.orca, req.orca);
    }

    #[test]
    fn orca_chat_roundtrip() {
        let mut req = make_request("task_complete");
        req.orca = Some(OrcaSource::Chat {
            session_id: "6921c3f7-00d3-45e1-b380-f1d8cbf2038f".into(),
        });
        let json = serde_json::to_string(&req).unwrap();
        let decoded: NotifyRequest = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded.orca, req.orca);
    }

    #[test]
    fn orca_is_tagged_by_kind_on_the_wire() {
        let chat = serde_json::to_value(OrcaSource::Chat {
            session_id: "s1".into(),
        })
        .unwrap();
        assert_eq!(
            chat,
            serde_json::json!({ "kind": "chat", "session_id": "s1" })
        );

        // A terminal without a tab id still parses (the id is optional).
        let terminal: OrcaSource =
            serde_json::from_str(r#"{"kind":"terminal","handle":"term_a"}"#).unwrap();
        assert_eq!(
            terminal,
            OrcaSource::Terminal {
                handle: "term_a".into(),
                tab_id: None,
            }
        );
    }

    fn vars<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |key| {
            pairs
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| v.to_string())
        }
    }

    #[test]
    fn orca_source_from_terminal_vars() {
        let got = OrcaSource::from_vars(vars(&[
            ("ORCA_TERMINAL_HANDLE", "term_a"),
            ("ORCA_TAB_ID", "tab-1"),
        ]));
        assert_eq!(
            got,
            Some(OrcaSource::Terminal {
                handle: "term_a".into(),
                tab_id: Some("tab-1".into()),
            })
        );
    }

    #[test]
    fn orca_source_from_chat_var() {
        let got = OrcaSource::from_vars(vars(&[("ORCA_AGENT_SESSION_ID", "s1")]));
        assert_eq!(
            got,
            Some(OrcaSource::Chat {
                session_id: "s1".into()
            })
        );
    }

    #[test]
    fn orca_source_prefers_the_terminal_and_ignores_empty_vars() {
        let both = OrcaSource::from_vars(vars(&[
            ("ORCA_TERMINAL_HANDLE", "term_a"),
            ("ORCA_AGENT_SESSION_ID", "s1"),
        ]));
        assert!(matches!(both, Some(OrcaSource::Terminal { .. })));

        let empty = OrcaSource::from_vars(vars(&[
            ("ORCA_TERMINAL_HANDLE", ""),
            ("ORCA_TAB_ID", "tab-1"),
            ("ORCA_AGENT_SESSION_ID", ""),
        ]));
        assert_eq!(empty, None);
        assert_eq!(OrcaSource::from_vars(vars(&[])), None);
    }
}
