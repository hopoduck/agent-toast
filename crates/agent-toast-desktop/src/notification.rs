use crate::cli::NotifyRequest;
use crate::win32;
use agent_toast_core::OrcaSource;
use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tauri::window::Color;
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

/// Token-bucket rate limiter. `refill_per_sec` tokens per second, up to
/// `capacity` tokens stored. Returns `false` when the bucket is empty.
pub struct RateLimiter {
    inner: Mutex<BucketInner>,
    capacity: f64,
    refill_per_sec: f64,
}

struct BucketInner {
    tokens: f64,
    last: Instant,
}

impl RateLimiter {
    pub fn new(refill_per_sec: u32, capacity: u32) -> Self {
        Self {
            inner: Mutex::new(BucketInner {
                tokens: capacity as f64,
                last: Instant::now(),
            }),
            capacity: capacity as f64,
            refill_per_sec: refill_per_sec as f64,
        }
    }

    pub fn try_consume(&self) -> bool {
        let mut g = self.inner.lock().unwrap();
        let now = Instant::now();
        let elapsed = now.duration_since(g.last).as_secs_f64();
        g.tokens = (g.tokens + elapsed * self.refill_per_sec).min(self.capacity);
        g.last = now;
        if g.tokens >= 1.0 {
            g.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

/// Shared across local (pipe) and remote (HTTP) notification paths.
/// Spec §3.3: 10/s refill, burst 10.
static GLOBAL_RATE_LIMITER: Lazy<RateLimiter> = Lazy::new(|| RateLimiter::new(10, 10));

/// Notification window width in logical pixels.
/// Sized to fit title + message comfortably (min 200, max 600 for readability).
const NOTIFICATION_WIDTH: f64 = 380.0;
/// Notification window height in logical pixels.
/// Sized to fit 2-3 lines of text with padding (min 80, max 300).
const NOTIFICATION_HEIGHT: f64 = 140.0;
/// Margin between notification windows and screen edges in logical pixels.
const NOTIFICATION_MARGIN: f64 = 10.0;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotificationData {
    pub id: String,
    pub window_title: String,
    pub event_display: String,
    pub message: Option<String>,
    pub source_hwnd: isize,
    pub process_tree: Vec<u32>,
    pub auto_dismiss_seconds: u32,
    pub source: String,
    /// Remote sender host label. `None` for local (pipe) notifications.
    #[serde(default)]
    pub hostname: Option<String>,
    /// Settings toggle — even if hostname is Some, UI may hide it.
    #[serde(default = "default_show_hostname")]
    pub show_hostname: bool,
    /// Orca session this notification came from, when it runs in Orca.
    /// `source_hwnd` then points at the shared Orca window, so this is what
    /// tells one session's toast from another's: it decides whether the user
    /// is looking at the session, and a click hands it back to Orca.
    #[serde(default)]
    pub orca: Option<OrcaSource>,

    /// Agent session this toast belongs to. A newer toast from the same
    /// session replaces this one (see [`NotificationManager::remove_session`]).
    #[serde(default)]
    pub session_id: Option<String>,
}

fn default_show_hostname() -> bool {
    true
}

/// update_available 알림은 클릭해야 설치가 진행되므로 자동 닫힘에서 제외(0=sticky).
/// 그 외에는 설정값(`configured`)을 그대로 쓴다.
fn resolve_auto_dismiss(source: &str, event: &str, configured: u32) -> u32 {
    if source == "updater" && event == "update_available" {
        0
    } else {
        configured
    }
}

/// 현재 화면에 update_available 알림이 떠 있는지. 주기 체크가 중복 생성하지 않도록 사용.
fn has_active_update_toast(notifications: &[NotificationData]) -> bool {
    notifications
        .iter()
        .any(|n| n.source == "updater" && n.event_display == "update_available")
}

pub struct NotificationManager {
    notifications: Vec<NotificationData>,
    heights: HashMap<String, f64>,
    counter: u32,
}

impl Default for NotificationManager {
    fn default() -> Self {
        Self::new()
    }
}

impl NotificationManager {
    pub fn new() -> Self {
        Self {
            notifications: Vec::new(),
            heights: HashMap::new(),
            counter: 0,
        }
    }

    /// 현재 살아 있는 토스트 id 목록. 워치독 스냅샷용.
    pub fn live_ids(&self) -> Vec<String> {
        self.notifications.iter().map(|n| n.id.clone()).collect()
    }

    fn next_id(&mut self) -> String {
        self.counter += 1;
        format!("notify-{}", self.counter)
    }

    /// `id` 항목에 새 id 를 붙여 돌려준다. 쌓인 순서는 제자리에서 유지된다.
    /// 그 사이 항목이 닫혔으면 `None`.
    fn reassign_id(&mut self, id: &str) -> Option<NotificationData> {
        let index = self.notifications.iter().position(|n| n.id == id)?;
        let new_id = self.next_id();
        self.heights.remove(id);
        let entry = &mut self.notifications[index];
        entry.id = new_id;
        Some(entry.clone())
    }

    /// 같은 세션의 토스트를 목록에서 빼고 그 id 를 돌려준다. 새 알림이 맨 끝
    /// 자리로 들어가야 "방금 온 알림"이 보이므로, 기존 것은 제자리 갱신하지 않고
    /// 닫는다. `session_id` 가 없으면 아무것도 빼지 않는다.
    fn remove_session(&mut self, session_id: Option<&str>) -> Vec<String> {
        let Some(sid) = session_id else {
            return Vec::new();
        };
        let ids: Vec<String> = self
            .notifications
            .iter()
            .filter(|n| n.session_id.as_deref() == Some(sid))
            .map(|n| n.id.clone())
            .collect();
        self.notifications.retain(|n| !ids.contains(&n.id));
        for id in &ids {
            self.heights.remove(id);
        }
        ids
    }
}

pub type NotificationManagerState = Arc<Mutex<NotificationManager>>;

pub fn create_manager() -> NotificationManagerState {
    Arc::new(Mutex::new(NotificationManager::new()))
}

/// Every live toast, oldest first.
pub fn snapshot(state: &NotificationManagerState) -> Vec<NotificationData> {
    state.lock().unwrap().notifications.clone()
}

/// Returns notification data for a specific window label
pub fn get_notification_for_window(
    state: &NotificationManagerState,
    window_label: &str,
) -> Option<NotificationData> {
    let mgr = state.lock().unwrap();
    mgr.notifications
        .iter()
        .find(|n| n.id == window_label)
        .cloned()
}

/// Toast title for a resolved source window, honoring the `title_display_mode`
/// setting: the project folder when set to `project`, otherwise the window's
/// own title, with the PID as the last resort when no window was found.
fn resolve_display_title(request: &NotifyRequest, hwnd: isize) -> String {
    let window_title = || {
        if hwnd != 0 {
            win32::get_window_title(hwnd)
        } else {
            format!("PID {}", request.pid)
        }
    };
    if crate::setup::get_hook_config().title_display_mode == "project" {
        request.title_hint.clone().unwrap_or_else(window_title)
    } else {
        window_title()
    }
}

pub fn show_notification(
    app: &AppHandle,
    state: &NotificationManagerState,
    request: NotifyRequest,
) {
    // Turn start/end signals for the desktop mate are not notifications: no
    // toast, no stats, and they must not eat into the rate limit.
    if crate::mate::handle_signal(app, state, &request) {
        return;
    }

    let stats_state = app.state::<crate::stats::StatsState>().inner().clone();
    let ev = request.event.clone();
    let src = request.source.clone();
    let remote = request.hostname.is_some();

    if !GLOBAL_RATE_LIMITER.try_consume() {
        log::warn!(
            "[RATE] dropped notification: event={} hostname={:?}",
            request.event,
            request.hostname
        );
        crate::stats::record_skipped_ratelimit(&stats_state, &ev, &src, remote);
        return;
    }

    log::debug!(
        "[NOTIFY] show_notification called: event={}, pid={}, source={}",
        request.event,
        request.pid,
        request.source
    );

    // 업데이트 가능 알림은 sticky(자동 닫힘 없음)이므로, 이미 화면에 떠 있으면
    // 주기 체크가 또 띄우지 않도록 중복 생성을 막는다.
    if request.source == "updater" && request.event == "update_available" {
        let already_shown = {
            let mgr = state.lock().unwrap();
            has_active_update_toast(&mgr.notifications)
        };
        if already_shown {
            log::debug!("[NOTIFY] update_available already on screen, skip duplicate");
            return;
        }
    }

    // 앱이 스스로 띄우는 알림(업데이터, 워치독 복구)은 띄운 주인이 되는 창이 없다.
    // pid 도 0 이라 프로세스 트리를 걸어봐야 엉뚱한 창을 고를 뿐이므로 건너뛴다.
    let is_internal = matches!(request.source.as_str(), "updater" | "watchdog");

    let (source_hwnd, process_tree, window_title) = if is_internal {
        (
            0isize,
            vec![],
            request
                .title_hint
                .clone()
                .unwrap_or_else(|| "Agent Toast".to_string()),
        )
    } else if let Some(orca) = request.orca.clone() {
        // Orca sessions never appear in the notifying process's parent chain
        // (a terminal's shell hangs off a detached daemon, a chat's agent off
        // the app itself), so the tree walk is skipped entirely: the runtime
        // hands us the app PID that owns the window, and `orca` carries the
        // identity the shared window and its constant "Orca" title cannot.
        let hwnd = crate::orca::app_window().unwrap_or(0);
        log::debug!(
            "[DEBUG] orca session: {:?}, app_hwnd={}, event={}",
            orca,
            hwnd,
            request.event
        );

        // FR-2, per session: the window being focused is not enough. The user
        // has to be looking at this very tab or chat, otherwise a session
        // elsewhere in Orca would be silenced while its notification is
        // exactly what is wanted.
        if hwnd != 0 && win32::is_hwnd_focused(hwnd) && crate::orca::is_on_screen(&orca) {
            log::debug!("[DEBUG] orca session is on screen, skipping");
            crate::stats::record_skipped_focused(&stats_state, &ev, &src, remote);
            crate::watchdog::mark(crate::watchdog::Step::Idle);
            return;
        }

        let tree = request.process_tree.clone().unwrap_or_default();
        (hwnd, tree, resolve_display_title(&request, hwnd))
    } else {
        crate::watchdog::mark(crate::watchdog::Step::NotifyWin32Lookup);
        let tree = request
            .process_tree
            .clone()
            .filter(|t| t.len() > 1)
            .unwrap_or_else(|| win32::get_process_tree(request.pid));

        // Folder name first, then the IDE project name (`.idea/.name`) when the
        // two differ — JetBrains frames are titled with the latter.
        let title_hints: Vec<&str> = [
            request.title_hint.as_deref(),
            request.alt_title_hint.as_deref(),
        ]
        .into_iter()
        .flatten()
        .collect();

        let (all_candidates, found) = win32::find_source_window(&tree, &title_hints);
        log::debug!(
            "[DEBUG] event={}, title_hints={:?}, process_tree={:?}, find_source_window={:?}",
            request.event,
            title_hints,
            tree,
            found
        );
        for (h, p) in &all_candidates {
            let title = win32::get_window_title(*h);
            log::debug!("[DEBUG]   candidate hwnd={} pid={} title={:?}", h, p, title);
        }
        let (mut hwnd, _) = found.unwrap_or((0, 0));

        // If the found window has an empty title, it's likely a hidden conhost window
        // (Windows 11 default terminal architecture). Try to find the real terminal window.
        if hwnd != 0 && win32::get_window_title(hwnd).is_empty() {
            if let Some(console_hwnd) = win32::find_console_window(request.pid, hwnd) {
                log::debug!(
                    "[DEBUG] Replacing empty-title source_hwnd={} with console_hwnd={}",
                    hwnd,
                    console_hwnd
                );
                hwnd = console_hwnd;
            }
        }

        // FR-2: Skip if source window is already focused (compare by HWND, not PID)
        let focused = win32::is_hwnd_focused(hwnd);
        log::debug!("[DEBUG] is_hwnd_focused({})={}", hwnd, focused);
        if focused {
            crate::stats::record_skipped_focused(&stats_state, &ev, &src, remote);
            crate::watchdog::mark(crate::watchdog::Step::Idle);
            return;
        }

        (hwnd, tree, resolve_display_title(&request, hwnd))
    };

    let mut mgr = state.lock().unwrap();
    // 새 토스트 자리를 계산하기 전에 빼야, 닫힐 기존 것이 그 앞 칸을 차지하지 않는다.
    let replaced = mgr.remove_session(request.session_id.as_deref());
    let id = mgr.next_id();

    let auto_dismiss_seconds = resolve_auto_dismiss(
        &request.source,
        &request.event,
        crate::setup::get_hook_config().auto_dismiss_seconds,
    );

    let data = NotificationData {
        id,
        window_title,
        event_display: request.event_display().to_string(),
        message: request.message,
        source_hwnd,
        process_tree,
        auto_dismiss_seconds,
        source: request.source.clone(),
        hostname: request.hostname.clone(),
        show_hostname: crate::setup::read_show_hostname(),
        orca: request.orca.clone(),
        session_id: request.session_id.clone(),
    };

    // Calculate position: stack from bottom-right
    let index = mgr.notifications.len();
    mgr.notifications.push(data.clone());
    let y_offset = cumulative_offset(&mgr.notifications, &mgr.heights, index);
    let restack = (!replaced.is_empty()).then(|| (mgr.notifications.clone(), mgr.heights.clone()));
    drop(mgr);
    crate::mate::refresh(app, state);

    // 대체된 토스트는 사용자가 처리한 게 아니므로 닫힘 사유 통계에 넣지 않는다.
    if let Some((remaining, heights)) = restack {
        for old in &replaced {
            log::debug!("[NOTIFY] replaced by same session: id={}", old);
            if let Some(win) = app.get_webview_window(old) {
                let _ = win.destroy();
            }
        }
        reposition_notifications(app, &remaining, &heights);
    }

    // Create notification window
    {
        let placement = Placement::current();
        // primary_monitor()/available_monitors() 는 메인 스레드에 왕복 질의하고
        // 응답 대기에 타임아웃이 없다. 먹통이면 여기서 못 빠져나온다.
        crate::watchdog::mark(crate::watchdog::Step::NotifyCalcPosition);
        let (x, y) = placement.position(app, y_offset, NOTIFICATION_HEIGHT);

        dispatch_build(app, state, data, (x, y), true);
    }
    crate::watchdog::mark(crate::watchdog::Step::Idle);
}

/// 토스트 창 생성을 메인 스레드에 맡긴다. 이 함수는 메인 스레드 밖에서 부른다.
/// `retry` 는 웹뷰가 취소되거나 실패했을 때 한 번 더 만들어 볼지 여부.
///
/// `build()` 를 메인 스레드에서 부르는 이유:
/// - 워커 스레드에서 부르면 생성 메시지만 던지고 결과를 안 기다린 채 Ok 를 준다.
///   메인 스레드에서는 반환 시점에 생성이 끝나 있어 결과를 바로 확인할 수 있다.
/// - 웹뷰 생성이 중첩 메시지 루프에 갇히는 구간이 메인 스레드 breadcrumb 으로
///   남아, 워치독이 그 상태를 구분할 수 있다.
///
/// 이 함수 자체를 메인 스레드에서 부르면 `run_on_main_thread` 가 큐를 거치지 않고
/// 그 자리에서 실행한다(tauri-runtime-wry `send_user_message`).
fn dispatch_build(
    app: &AppHandle,
    state: &NotificationManagerState,
    data: NotificationData,
    pos: (f64, f64),
    retry: bool,
) {
    let id = data.id.clone();
    let (build_app, build_state) = (app.clone(), state.clone());
    let dispatched = app.run_on_main_thread(move || {
        build_window(&build_app, &build_state, data, pos, retry);
    });

    // 메인 스레드에 태스크조차 못 넣은 경우(이벤트 루프 종료 등)도 되돌린다.
    if let Err(e) = dispatched {
        log::warn!("[NOTIFY] main-thread dispatch failed: id={}, err={}", id, e);
        rollback_pending(app, state, &id);
    }
}

/// 토스트 창을 만든다. 메인 스레드 전용.
fn build_window(
    app: &AppHandle,
    state: &NotificationManagerState,
    data: NotificationData,
    (x, y): (f64, f64),
    retry: bool,
) {
    // 큐에서 기다리는 사이 닫혔으면(포커스 복귀 등) 만들지 않는다. 만들면 백업
    // 이벤트가 내용을 채워서, 이미 본 토스트가 다시 뜬다.
    let still_open = state
        .lock()
        .unwrap()
        .notifications
        .iter()
        .any(|n| n.id == data.id);
    if !still_open {
        log::debug!(
            "[NOTIFY] closed before its window was built: id={}",
            data.id
        );
        return;
    }

    let unsticks_before = crate::watchdog::unstick_count();
    crate::watchdog::mark(crate::watchdog::Step::NotifyBuildWindow);
    let window = WebviewWindowBuilder::new(app, &data.id, WebviewUrl::App("index.html".into()))
        .title("Agent Toast")
        .inner_size(NOTIFICATION_WIDTH, NOTIFICATION_HEIGHT)
        .position(x, y)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .background_color(Color(0, 0, 0, 0))
        .always_on_top(true)
        .resizable(false)
        .skip_taskbar(true)
        .focused(false)
        .visible(false)
        .build();
    crate::watchdog::mark(crate::watchdog::Step::NotifyAfterBuild);

    // WebView creation pumps messages. Another hook or a focus change may
    // remove this entry while no registered window exists to destroy yet.
    // Dispose of that late window before scheduling content, sound, or show.
    if get_notification_for_window(state, &data.id).is_none() {
        if let Ok(win) = &window {
            let _ = win.destroy();
        }
        log::debug!("[NOTIFY] closed during window creation: id={}", data.id);
        crate::watchdog::mark(crate::watchdog::Step::Idle);
        return;
    }

    // 워치독이 이 생성을 깨웠다면 웹뷰는 취소됐고, 창은 떠도 영영 그려지지 않는다.
    if crate::watchdog::unstick_count() != unsticks_before {
        if let Ok(win) = &window {
            let _ = win.destroy();
        }
        retry_canceled_build(app, state, &data.id, (x, y), retry, "canceled by watchdog");
        crate::watchdog::mark(crate::watchdog::Step::Idle);
        return;
    }

    // 웹뷰 생성이 실패해도 build() 는 Ok 를 준다. tauri-runtime-wry 는 실패를
    // 로그로만 남기고 창을 런타임에 등록하지 않을 뿐이라, 실제 창이 있는지는
    // hwnd() 로만 알 수 있다. 메인 스레드라 생성은 이미 끝나 있다.
    if let Ok(win) = &window {
        if win.hwnd().is_err() {
            let _ = win.destroy();
            retry_canceled_build(app, state, &data.id, (x, y), retry, "failed");
            crate::watchdog::mark(crate::watchdog::Step::Idle);
            return;
        }
    }

    match window {
        Ok(win) => {
            log::debug!("[NOTIFY] Window created: id={}", data.id);
            let stats_state = app.state::<crate::stats::StatsState>().inner().clone();
            crate::stats::record_shown(
                &stats_state,
                &data.event_display,
                &data.source,
                data.hostname.is_some(),
            );
            // Explicitly set position with Logical coordinates (builder may use Physical)
            let _ = win.set_position(tauri::Position::Logical(tauri::LogicalPosition::new(x, y)));

            // 알림 소리 재생 (둘 다 비동기라 메인 스레드를 잡지 않는다)
            if crate::setup::load_notification_sound() {
                crate::sound::play_notification_sound();
            }
            // Also emit event as backup (frontend primarily uses invoke)
            let label = data.id.clone();
            let app_clone = app.clone();
            let emit_state = state.clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(500));
                if get_notification_for_window(&emit_state, &label).is_none() {
                    return;
                }
                match app_clone.emit_to(&label, "notification-data", &data) {
                    Ok(_) => log::debug!("[NOTIFY] Event emitted: id={}", label),
                    Err(e) => {
                        log::debug!("[NOTIFY] Event emit failed: id={}, err={}", label, e)
                    }
                }
            });
            // 폴백: 400ms 내 resize_notify가 안 오면 기본 높이로 표시 (프론트 실패 대비).
            // `is_visible()` 은 메인 스레드에 응답을 요구하는 왕복 호출이라
            // 먹통일 때 이 스레드가 영영 대기했다. 이미 보이는 창에 show() 를
            // 다시 불러도 무해하므로 확인 없이 그냥 부른다.
            let fallback_label = win.label().to_string();
            let fallback_app = app.clone();
            let fallback_state = state.clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(400));
                if get_notification_for_window(&fallback_state, &fallback_label).is_none() {
                    return;
                }
                if let Some(win) = fallback_app.get_webview_window(&fallback_label) {
                    let _ = win.show();
                }
            });
        }
        Err(e) => {
            log::warn!("[NOTIFY] Window creation FAILED: id={}, err={}", data.id, e);
            rollback_pending(app, state, &data.id);
        }
    }
    crate::watchdog::mark(crate::watchdog::Step::Idle);
}

/// 웹뷰가 취소되거나 생성에 실패한 토스트를 한 번만 다시 만든다. `cause` 는 로그용.
///
/// 멈춰 있던 동안 사용자가 그 창이나 탭으로 돌아갔다면 포커스 복귀 자동 닫기가
/// 항목을 이미 지웠으므로, 항목이 남아 있을 때만 다시 만든다. 창 라벨은 새 id 로
/// 받는다. 방금 파기한 창의 라벨이 언제 풀리는지 보장이 없다. 다시 만들다 또
/// 실패하면 포기한다. 연달아 걸리는 경우는 워치독이 재시작으로 처리한다.
fn retry_canceled_build(
    app: &AppHandle,
    state: &NotificationManagerState,
    id: &str,
    pos: (f64, f64),
    retry: bool,
    cause: &str,
) {
    if !retry {
        log::warn!("[NOTIFY] webview {cause} again, dropping: id={id}");
        rollback_pending(app, state, id);
        return;
    }
    let reassigned = state.lock().unwrap().reassign_id(id);
    // 메이트가 들고 있는 id 도 새 것으로 바꿔야 클릭이 이 토스트를 찾는다.
    crate::mate::refresh(app, state);
    let Some(data) = reassigned else {
        log::warn!("[NOTIFY] webview {cause}, toast already closed: id={id}");
        return;
    };
    log::warn!("[NOTIFY] webview {cause}, retrying: id={id} -> {}", data.id);
    // 멈춘 동안 쌓인 이벤트가 먼저 처리되도록 다른 스레드에서 큐 뒤에 넣는다.
    let (app, state) = (app.clone(), state.clone());
    std::thread::spawn(move || dispatch_build(&app, &state, data, pos, false));
}

/// 창이 실제로 안 만들어졌을 때 예약해 둔 자리를 되돌린다.
fn rollback_pending(app: &AppHandle, state: &NotificationManagerState, id: &str) {
    {
        let mut mgr = state.lock().unwrap();
        mgr.notifications.retain(|n| n.id != id);
        mgr.heights.remove(id);
    }
    crate::mate::refresh(app, state);
}

pub fn close_notification(
    app: &AppHandle,
    state: &NotificationManagerState,
    id: &str,
    reason: crate::stats::CloseReason,
) {
    log::debug!("[DEBUG] close_notification called: id={}", id);
    crate::watchdog::mark(crate::watchdog::Step::NotifyClose);
    let mut mgr = state.lock().unwrap();
    let found = mgr.notifications.iter().find(|n| n.id == id).cloned();
    mgr.notifications.retain(|n| n.id != id);
    mgr.heights.remove(id);
    let remaining: Vec<NotificationData> = mgr.notifications.clone();
    let heights = mgr.heights.clone();
    drop(mgr);
    crate::mate::refresh(app, state);

    // Record exactly once per toast: only the first close (the one that actually
    // removed the entry) sees `found`. A racing second close finds nothing.
    if let Some(nd) = found {
        let stats_state = app.state::<crate::stats::StatsState>().inner().clone();
        crate::stats::record_terminal(
            &stats_state,
            reason,
            &nd.event_display,
            &nd.source,
            nd.hostname.is_some(),
        );
    }

    // Close the window
    if let Some(win) = app.get_webview_window(id) {
        log::debug!("[DEBUG] closing window: id={}", id);
        match win.destroy() {
            Ok(_) => log::debug!("[DEBUG] window closed ok: id={}", id),
            Err(e) => log::debug!("[DEBUG] window close failed: id={}, err={}", id, e),
        }
    } else {
        log::debug!("[DEBUG] window not found: id={}", id);
    }

    // Reposition remaining notifications
    reposition_notifications(app, &remaining, &heights);
    crate::watchdog::mark(crate::watchdog::Step::Idle);
}

pub fn reposition_all(app: &AppHandle, state: &NotificationManagerState) {
    let mgr = state.lock().unwrap();
    let notifications: Vec<NotificationData> = mgr.notifications.clone();
    let heights = mgr.heights.clone();
    drop(mgr);
    reposition_notifications(app, &notifications, &heights);
}

/// 프론트 측정 높이를 받아 창 크기·위치를 확정하고 표시한다.
pub fn resize_notification(
    app: &AppHandle,
    state: &NotificationManagerState,
    id: &str,
    height: f64,
) {
    crate::watchdog::mark(crate::watchdog::Step::NotifyResize);
    let (notifications, heights) = {
        let mut mgr = state.lock().unwrap();
        // 이미 닫힌 알림이면 무시
        if !mgr.notifications.iter().any(|n| n.id == id) {
            crate::watchdog::mark(crate::watchdog::Step::Idle);
            return;
        }
        mgr.heights.insert(id.to_string(), height);
        (mgr.notifications.clone(), mgr.heights.clone())
    };

    // 표시 전에 크기·위치를 모두 확정해야 함 (특히 bottom 앵커: 기본 140 기준 y로
    // 생성됐으므로, 측정 높이로 키운 뒤 reposition 으로 위치를 다시 잡고 나서 show).
    if let Some(win) = app.get_webview_window(id) {
        let _ = win.set_size(tauri::Size::Logical(tauri::LogicalSize::new(
            NOTIFICATION_WIDTH,
            height,
        )));
    }
    reposition_notifications(app, &notifications, &heights);
    crate::watchdog::mark(crate::watchdog::Step::Idle);
    if let Some(win) = app.get_webview_window(id) {
        let _ = win.show();
    }
}

fn reposition_notifications(
    app: &AppHandle,
    notifications: &[NotificationData],
    heights: &HashMap<String, f64>,
) {
    if notifications.is_empty() {
        return;
    }
    let placement = Placement::current();

    for (i, n) in notifications.iter().enumerate() {
        let y_offset = cumulative_offset(notifications, heights, i);
        let h = heights.get(&n.id).copied().unwrap_or(NOTIFICATION_HEIGHT);
        let (x, y) = placement.position(app, y_offset, h);

        if let Some(win) = app.get_webview_window(&n.id) {
            let _ = win.set_position(tauri::Position::Logical(tauri::LogicalPosition::new(x, y)));
        }
    }
}

/// `index` 앞에 쌓인 모든 알림의 (높이 + 여백) 합.
/// 아직 측정되지 않은 알림은 `NOTIFICATION_HEIGHT` 기본값을 쓴다.
fn cumulative_offset(
    notifications: &[NotificationData],
    heights: &HashMap<String, f64>,
    index: usize,
) -> f64 {
    notifications
        .iter()
        .take(index)
        .map(|n| heights.get(&n.id).copied().unwrap_or(NOTIFICATION_HEIGHT) + NOTIFICATION_MARGIN)
        .sum()
}

/// Where the toast stack lives. Resolved once per layout pass so a pass reads
/// the settings file and the mate window once, not once per toast.
enum Placement {
    /// The desktop mate is on screen: toasts stack above it and follow it.
    Mate(crate::mate::ToastAnchor),
    /// The configured screen corner.
    Corner { position: String, monitor: String },
}

impl Placement {
    fn current() -> Self {
        match crate::mate::toast_anchor() {
            Some(anchor) => Placement::Mate(anchor),
            None => Placement::Corner {
                position: crate::setup::load_notification_position(),
                monitor: crate::setup::load_notification_monitor(),
            },
        }
    }

    /// Top-left of a toast `height` tall with `y_offset` of stack before it, logical px.
    fn position(&self, app: &AppHandle, y_offset: f64, height: f64) -> (f64, f64) {
        match self {
            Placement::Mate(anchor) => {
                position_near_mate(anchor.rect, anchor.work_area, y_offset, height)
            }
            Placement::Corner { position, monitor } => {
                calculate_notification_position(app, position, monitor, y_offset, height)
            }
        }
    }
}

/// Stack toasts against the mate window: upward from its top edge, centered
/// on it. A mate parked near the top of the screen has no room above, so the
/// stack then runs downward beside it, on whichever side still fits.
///
/// `mate` and `work_area` are (x, y, w, h) in logical pixels. Which of the two
/// layouts applies depends only on where the mate is, never on the toast, so
/// every toast of one stack lands in the same column.
fn position_near_mate(
    mate: (f64, f64, f64, f64),
    work_area: (f64, f64, f64, f64),
    y_offset: f64,
    height: f64,
) -> (f64, f64) {
    let (mx, my, mw, _) = mate;
    let (wa_x, wa_y, wa_w, wa_h) = work_area;
    let wa_right = wa_x + wa_w;

    if my - wa_y >= NOTIFICATION_HEIGHT + 2.0 * NOTIFICATION_MARGIN {
        let min_x = wa_x + NOTIFICATION_MARGIN;
        let max_x = (wa_right - NOTIFICATION_WIDTH - NOTIFICATION_MARGIN).max(min_x);
        let x = (mx + mw / 2.0 - NOTIFICATION_WIDTH / 2.0).clamp(min_x, max_x);
        // Same overflow rule as the corner stack: park just off-screen.
        let y =
            (my - NOTIFICATION_MARGIN - y_offset - height).max(wa_y - height - NOTIFICATION_MARGIN);
        (x, y)
    } else {
        let right_of_mate = mx + mw + NOTIFICATION_MARGIN;
        let x = if right_of_mate + NOTIFICATION_WIDTH + NOTIFICATION_MARGIN <= wa_right {
            right_of_mate
        } else {
            mx - NOTIFICATION_MARGIN - NOTIFICATION_WIDTH
        };
        let top = my.max(wa_y + NOTIFICATION_MARGIN);
        let y = (top + y_offset).min(wa_y + wa_h + height + NOTIFICATION_MARGIN);
        (x, y)
    }
}

/// `height` is this window's OWN height — it drives the bottom-edge anchor and
/// the overflow clamp. Callers must recompute the position after a window's
/// height is measured (see `reposition_all` from the resize path).
fn calculate_notification_position(
    app: &AppHandle,
    position: &str,
    monitor_value: &str,
    y_offset: f64,
    height: f64,
) -> (f64, f64) {
    let (wa_x, wa_y, wa_w, wa_h) = win32::get_monitor_work_area(monitor_value);

    // Find scale factor for the selected monitor
    let scale = if monitor_value == "primary" || monitor_value.is_empty() {
        app.primary_monitor()
            .ok()
            .flatten()
            .map(|m| m.scale_factor())
            .unwrap_or(1.0)
    } else if let Ok(index) = monitor_value.parse::<usize>() {
        app.available_monitors()
            .ok()
            .and_then(|monitors| {
                let list: Vec<_> = monitors.into_iter().collect();
                list.get(index).map(|m| m.scale_factor())
            })
            .unwrap_or(1.0)
    } else {
        1.0
    };

    let logical_x = wa_x / scale;
    let logical_y = wa_y / scale;
    let logical_w = wa_w / scale;
    let logical_h = wa_h / scale;

    position_in_work_area(
        position, logical_x, logical_y, logical_w, logical_h, y_offset, height,
    )
}

/// Pure coordinate math: given a logical-pixel work area, the stacking
/// `y_offset`, and the window's own `height`, return the top-left `(x, y)`.
///
/// Split out from `calculate_notification_position` (which does the monitor
/// lookup + DPI scaling) so the corner anchoring, height-based bottom anchor,
/// and off-screen clamping can be unit-tested without a live window.
fn position_in_work_area(
    position: &str,
    logical_x: f64,
    logical_y: f64,
    logical_w: f64,
    logical_h: f64,
    y_offset: f64,
    height: f64,
) -> (f64, f64) {
    // Stack notifications, clamping to just off-screen when overflowing.
    // This prevents Windows from repositioning to weird locations on negative coordinates.
    let min_y = logical_y - height - NOTIFICATION_MARGIN;
    let max_y = logical_y + logical_h + height + NOTIFICATION_MARGIN;

    match position {
        "top_left" => {
            let x = logical_x + NOTIFICATION_MARGIN;
            let y = (logical_y + NOTIFICATION_MARGIN + y_offset).min(max_y);
            (x, y)
        }
        "top_right" => {
            let x = logical_x + logical_w - NOTIFICATION_WIDTH - NOTIFICATION_MARGIN;
            let y = (logical_y + NOTIFICATION_MARGIN + y_offset).min(max_y);
            (x, y)
        }
        "bottom_left" => {
            let x = logical_x + NOTIFICATION_MARGIN;
            let y = (logical_y + logical_h - height - NOTIFICATION_MARGIN - y_offset).max(min_y);
            (x, y)
        }
        _ => {
            // bottom_right (default)
            let x = logical_x + logical_w - NOTIFICATION_WIDTH - NOTIFICATION_MARGIN;
            let y = (logical_y + logical_h - height - NOTIFICATION_MARGIN - y_offset).max(min_y);
            (x, y)
        }
    }
}

/// Whether a foreground switch to `focused_hwnd` (top-level `focused_root`)
/// means the user went back to this notification's source.
///
/// Matching strategies (in order):
/// 1. Exact HWND match
/// 2. Root ancestor match — resolves XAML child windows (e.g., Windows Terminal internals)
///    to their top-level parent, without false-matching other windows of the same process
fn closes_on_foreground(n: &NotificationData, focused_hwnd: isize, focused_root: isize) -> bool {
    // A foreground event can carry a null window when the desktop itself takes
    // focus. Remote toasts never resolve a window either, and closing every one
    // of them on that coincidence is not a focus return.
    if focused_hwnd == 0 {
        return false;
    }
    // Orca stacks every session into one window, so an HWND match here would
    // close all of its toasts the moment that window is focused, no matter
    // which tab the user actually went to. Those are left to
    // `start_orca_tab_watcher`, which closes only the tab on screen.
    if n.orca.is_some() {
        return false;
    }
    // Strategy 1: exact HWND match
    if n.source_hwnd == focused_hwnd {
        return true;
    }
    // Strategy 2: root ancestor match
    // Handles XAML child windows in Windows Terminal — the focused child
    // resolves to the same root as the source window. Different top-level
    // windows (e.g., separate VS Code windows) have distinct roots.
    if n.source_hwnd != 0 {
        let source_root = win32::get_root_hwnd(n.source_hwnd);
        if source_root != 0 && source_root == focused_root {
            return true;
        }
    }
    false
}

/// FR-3: Auto-close notifications whose source window matches the newly
/// focused window.
pub fn on_foreground_changed(
    app: &AppHandle,
    state: &NotificationManagerState,
    focused_hwnd: isize,
) {
    crate::watchdog::mark(crate::watchdog::Step::ForegroundChange);
    if !crate::setup::load_auto_close_on_focus() {
        crate::watchdog::mark(crate::watchdog::Step::Idle);
        return;
    }

    let focused_root = win32::get_root_hwnd(focused_hwnd);

    let mgr = state.lock().unwrap();
    if mgr.notifications.is_empty() {
        crate::watchdog::mark(crate::watchdog::Step::Idle);
        return;
    }

    let to_close: Vec<String> = mgr
        .notifications
        .iter()
        .filter(|n| closes_on_foreground(n, focused_hwnd, focused_root))
        .map(|n| n.id.clone())
        .collect();

    if !to_close.is_empty() {
        log::debug!(
            "[DEBUG] on_foreground_changed: focused_hwnd={}, focused_root={}, closing={:?}",
            focused_hwnd,
            focused_root,
            to_close
        );
    }
    drop(mgr);

    for id in to_close {
        close_notification(app, state, &id, crate::stats::CloseReason::Focus);
    }
    crate::watchdog::mark(crate::watchdog::Step::Idle);
}

/// How often the Orca watcher asks the runtime which tab is on screen.
///
/// Switching tabs inside Orca changes nothing at the OS level — the window
/// stays foreground and no `EVENT_SYSTEM_FOREGROUND` fires — so returning to a
/// session is invisible to the focus hook and can only be noticed by asking.
/// Each ask is two runtime round trips of a few milliseconds, and the poll only
/// runs while Orca toasts are actually on screen. The runtime itself follows
/// the screen in 0.1 to 0.2s, so asking more often than this gains nothing.
const ORCA_TAB_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(150);

/// Close Orca toasts once the user is looking at the tab that raised them.
pub fn start_orca_tab_watcher(app: AppHandle, state: NotificationManagerState) {
    std::thread::spawn(move || loop {
        std::thread::sleep(ORCA_TAB_POLL_INTERVAL);

        // (id, target, window) for every Orca toast currently on screen.
        // Checked before anything else: this is an in-memory read, while the
        // settings lookup below parses a file, and the common case is an idle
        // screen with nothing to close.
        let pending: Vec<(String, OrcaSource, isize)> = {
            let mgr = state.lock().unwrap();
            mgr.notifications
                .iter()
                .filter_map(|n| n.orca.clone().map(|o| (n.id.clone(), o, n.source_hwnd)))
                .collect()
        };
        if pending.is_empty() {
            continue;
        }
        if !crate::setup::load_auto_close_on_focus() {
            continue;
        }

        // The active tab is UI state and stays set while Orca sits in the
        // background, so the window has to hold focus for it to mean the user
        // is actually reading that session.
        let Some(hwnd) = pending.iter().map(|(_, _, h)| *h).find(|h| *h != 0) else {
            continue;
        };
        if !win32::is_hwnd_focused(hwnd) {
            continue;
        }
        // Read once per poll: every pending toast compares against the same
        // answer, and each read is two runtime round trips.
        let active = crate::orca::active_tabs();
        for (id, orca, _) in pending {
            if crate::orca::shows(&active, &orca) {
                log::debug!("[ORCA] {:?} is on screen, closing toast {}", orca, id);
                close_notification(&app, &state, &id, crate::stats::CloseReason::Focus);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nd(id: &str) -> NotificationData {
        NotificationData {
            id: id.to_string(),
            window_title: String::new(),
            event_display: String::new(),
            message: None,
            source_hwnd: 0,
            process_tree: vec![],
            auto_dismiss_seconds: 0,
            source: String::new(),
            hostname: None,
            show_hostname: false,
            orca: None,
            session_id: None,
        }
    }

    fn nd_kind(source: &str, event_display: &str) -> NotificationData {
        NotificationData {
            source: source.to_string(),
            event_display: event_display.to_string(),
            ..nd("notify-x")
        }
    }

    // ── position_near_mate tests ──

    const WA: (f64, f64, f64, f64) = (0.0, 0.0, 1920.0, 1032.0);

    #[test]
    fn near_mate_stacks_upward_centered_on_it() {
        // Mate 200x300 standing at the bottom, mid-screen.
        let mate = (800.0, 732.0, 200.0, 300.0);
        // Centered: 800 + 100 - 190 = 710. Bottom edge 10 above the mate's top.
        assert_eq!(position_near_mate(mate, WA, 0.0, 140.0), (710.0, 582.0));
        // The next toast sits above the first (140 + 10 of stack before it).
        assert_eq!(position_near_mate(mate, WA, 150.0, 100.0), (710.0, 472.0));
    }

    #[test]
    fn near_mate_keeps_the_stack_inside_the_screen_edges() {
        // Mate in the bottom-left corner: centering would put the toast at x = -74.
        let left = (16.0, 732.0, 200.0, 300.0);
        assert_eq!(position_near_mate(left, WA, 0.0, 140.0).0, 10.0);
        // Bottom-right corner: clamped to the right margin.
        let right = (1704.0, 732.0, 200.0, 300.0);
        assert_eq!(position_near_mate(right, WA, 0.0, 140.0).0, 1530.0);
    }

    #[test]
    fn near_mate_at_the_top_stacks_downward_beside_it() {
        // No room above: the stack runs down the mate's right side.
        let top_left = (16.0, 20.0, 200.0, 300.0);
        assert_eq!(position_near_mate(top_left, WA, 0.0, 140.0), (226.0, 20.0));
        assert_eq!(
            position_near_mate(top_left, WA, 150.0, 140.0),
            (226.0, 170.0)
        );
        // Against the right edge the right side does not fit, so it goes left.
        let top_right = (1704.0, 20.0, 200.0, 300.0);
        assert_eq!(
            position_near_mate(top_right, WA, 0.0, 140.0),
            (1314.0, 20.0)
        );
    }

    #[test]
    fn near_mate_uses_one_layout_for_the_whole_stack() {
        // Just enough room above for a default toast: stays in the upward layout
        // even for a taller toast, which then overflows off the top like the
        // corner stack does rather than jumping to the side.
        let mate = (800.0, 160.0, 200.0, 300.0);
        let (x, y) = position_near_mate(mate, WA, 0.0, 200.0);
        assert_eq!(x, 710.0);
        assert_eq!(y, -50.0);
        // Far overflow parks just off-screen instead of running away.
        assert_eq!(position_near_mate(mate, WA, 900.0, 140.0).1, -150.0);
    }

    // ── remove_session tests ──

    fn nd_session(id: &str, session: Option<&str>) -> NotificationData {
        NotificationData {
            session_id: session.map(str::to_string),
            ..nd(id)
        }
    }

    fn manager_with(items: Vec<NotificationData>) -> NotificationManager {
        let mut mgr = NotificationManager::new();
        for n in items {
            mgr.heights.insert(n.id.clone(), 100.0);
            mgr.notifications.push(n);
        }
        mgr
    }

    #[test]
    fn remove_session_drops_only_that_session() {
        let mut mgr = manager_with(vec![
            nd_session("notify-1", Some("a")),
            nd_session("notify-2", Some("b")),
            nd_session("notify-3", Some("a")),
        ]);
        let removed = mgr.remove_session(Some("a"));
        assert_eq!(removed, vec!["notify-1", "notify-3"]);
        assert_eq!(mgr.live_ids(), vec!["notify-2"]);
        assert!(!mgr.heights.contains_key("notify-1"));
        assert!(!mgr.heights.contains_key("notify-3"));
        assert!(mgr.heights.contains_key("notify-2"));
    }

    #[test]
    fn remove_session_without_id_keeps_everything() {
        // 세션을 모르는 알림(수동 호출, 구버전 sender)끼리는 서로 대체하지 않는다.
        let mut mgr = manager_with(vec![
            nd_session("notify-1", None),
            nd_session("notify-2", None),
        ]);
        assert!(mgr.remove_session(None).is_empty());
        assert_eq!(mgr.live_ids(), vec!["notify-1", "notify-2"]);
    }

    #[test]
    fn remove_session_ignores_toasts_without_session() {
        let mut mgr = manager_with(vec![
            nd_session("notify-1", None),
            nd_session("notify-2", Some("a")),
        ]);
        assert_eq!(mgr.remove_session(Some("a")), vec!["notify-2"]);
        assert_eq!(mgr.live_ids(), vec!["notify-1"]);
    }

    // ── closes_on_foreground tests ──

    #[test]
    fn foreground_closes_matching_window() {
        let n = NotificationData {
            source_hwnd: 4242,
            ..nd("notify-1")
        };
        assert!(closes_on_foreground(&n, 4242, 4242));
    }

    #[test]
    fn foreground_ignores_other_windows() {
        let n = NotificationData {
            source_hwnd: 4242,
            ..nd("notify-1")
        };
        assert!(!closes_on_foreground(&n, 9999, 9999));
    }

    #[test]
    fn foreground_ignores_windowless_notification() {
        // Remote toasts never resolve a window, so a null foreground window
        // must not read as "the user went back to it".
        assert!(!closes_on_foreground(&nd("notify-1"), 0, 0));
        assert!(!closes_on_foreground(&nd("notify-1"), 4242, 4242));
    }

    #[test]
    fn foreground_never_closes_orca_toasts() {
        // Every Orca session, terminal tab or chat, shares one window, so
        // honoring the HWND match here would close all of them at once. The
        // tab watcher owns these.
        for orca in [
            OrcaSource::Terminal {
                handle: "term_abc".into(),
                tab_id: Some("tab-abc".into()),
            },
            OrcaSource::Chat {
                session_id: "s1".into(),
            },
        ] {
            let n = NotificationData {
                source_hwnd: 4242,
                orca: Some(orca),
                ..nd("notify-1")
            };
            assert!(!closes_on_foreground(&n, 4242, 4242));
        }
    }

    // ── resolve_auto_dismiss tests ──

    #[test]
    fn resolve_auto_dismiss_update_available_is_sticky() {
        // 업데이트 가능 알림은 설정과 무관하게 0(sticky)
        assert_eq!(resolve_auto_dismiss("updater", "update_available", 10), 0);
    }

    #[test]
    fn resolve_auto_dismiss_update_completed_uses_config() {
        // 설치 완료 알림(task_complete)은 설정값 그대로
        assert_eq!(resolve_auto_dismiss("updater", "task_complete", 10), 10);
    }

    #[test]
    fn resolve_auto_dismiss_normal_uses_config() {
        assert_eq!(resolve_auto_dismiss("claude", "task_complete", 7), 7);
        assert_eq!(resolve_auto_dismiss("claude", "user_input_required", 0), 0);
    }

    // ── has_active_update_toast tests ──

    #[test]
    fn has_active_update_toast_empty() {
        assert!(!has_active_update_toast(&[]));
    }

    #[test]
    fn has_active_update_toast_present() {
        let v = vec![nd_kind("updater", "update_available")];
        assert!(has_active_update_toast(&v));
    }

    #[test]
    fn has_active_update_toast_ignores_other_kinds() {
        // 일반 알림과 설치완료(task_complete)는 중복 방지 대상이 아님
        let v = vec![
            nd_kind("claude", "task_complete"),
            nd_kind("updater", "task_complete"),
        ];
        assert!(!has_active_update_toast(&v));
    }

    #[test]
    fn cumulative_offset_first_item_is_zero() {
        let notifs = vec![nd("a"), nd("b")];
        let heights = HashMap::new();
        assert!((cumulative_offset(&notifs, &heights, 0) - 0.0).abs() < 0.001);
    }

    #[test]
    fn cumulative_offset_uses_default_when_unmeasured() {
        let notifs = vec![nd("a"), nd("b"), nd("c")];
        let heights = HashMap::new();
        let expected = 2.0 * (140.0 + 10.0); // 앞 2개가 기본 140 + 여백 10
        assert!((cumulative_offset(&notifs, &heights, 2) - expected).abs() < 0.001);
    }

    #[test]
    fn cumulative_offset_mixed_heights() {
        let notifs = vec![nd("a"), nd("b"), nd("c")];
        let mut heights = HashMap::new();
        heights.insert("a".to_string(), 140.0);
        heights.insert("b".to_string(), 180.0);
        let expected = (140.0 + 10.0) + (180.0 + 10.0);
        assert!((cumulative_offset(&notifs, &heights, 2) - expected).abs() < 0.001);
    }

    #[test]
    fn cumulative_offset_partial_measured_falls_back() {
        let notifs = vec![nd("a"), nd("b"), nd("c")];
        let mut heights = HashMap::new();
        heights.insert("b".to_string(), 200.0); // a=미측정, b=측정, c=범위 밖
        let expected = (140.0 + 10.0) // a: 미측정 → 기본 140
            + (200.0 + 10.0); // b: 측정값 200
        assert!((cumulative_offset(&notifs, &heights, 2) - expected).abs() < 0.001);
    }

    // ── 위치 계산 (position_in_work_area) ──
    // 기준 작업영역: 원점 (0,0), 1920x1040 논리 픽셀. WIDTH=380, MARGIN=10, 기본 HEIGHT=140.

    fn approx(a: (f64, f64), b: (f64, f64)) {
        assert!(
            (a.0 - b.0).abs() < 0.001 && (a.1 - b.1).abs() < 0.001,
            "got {:?}, expected {:?}",
            a,
            b
        );
    }

    #[test]
    fn position_top_left_first_item() {
        // x = 0 + MARGIN, y = 0 + MARGIN + 0
        approx(
            position_in_work_area("top_left", 0.0, 0.0, 1920.0, 1040.0, 0.0, 140.0),
            (10.0, 10.0),
        );
    }

    #[test]
    fn position_top_right_first_item() {
        // x = 0 + 1920 - 380 - 10 = 1530, y = 10
        approx(
            position_in_work_area("top_right", 0.0, 0.0, 1920.0, 1040.0, 0.0, 140.0),
            (1530.0, 10.0),
        );
    }

    #[test]
    fn position_bottom_left_first_item() {
        // x = 10, y = 1040 - 140 - 10 - 0 = 890
        approx(
            position_in_work_area("bottom_left", 0.0, 0.0, 1920.0, 1040.0, 0.0, 140.0),
            (10.0, 890.0),
        );
    }

    #[test]
    fn position_bottom_right_first_item() {
        // x = 1530, y = 890
        approx(
            position_in_work_area("bottom_right", 0.0, 0.0, 1920.0, 1040.0, 0.0, 140.0),
            (1530.0, 890.0),
        );
    }

    #[test]
    fn position_unknown_falls_back_to_bottom_right() {
        // 알 수 없는 문자열은 bottom_right(기본)와 동일해야 함
        let a = position_in_work_area("garbage", 0.0, 0.0, 1920.0, 1040.0, 0.0, 140.0);
        let b = position_in_work_area("bottom_right", 0.0, 0.0, 1920.0, 1040.0, 0.0, 140.0);
        approx(a, b);
    }

    #[test]
    fn position_bottom_right_stacked_offset() {
        // y_offset=150 만큼 위로 쌓임: y = 1040 - 140 - 10 - 150 = 740
        approx(
            position_in_work_area("bottom_right", 0.0, 0.0, 1920.0, 1040.0, 150.0, 140.0),
            (1530.0, 740.0),
        );
    }

    #[test]
    fn position_bottom_anchor_uses_own_height() {
        // 더 높은 창은 하단 정렬되어 y가 더 작아짐: y = 1040 - 200 - 10 = 830 (< 140일 때의 890)
        approx(
            position_in_work_area("bottom_right", 0.0, 0.0, 1920.0, 1040.0, 0.0, 200.0),
            (1530.0, 830.0),
        );
    }

    #[test]
    fn position_top_overflow_clamped_to_max_y() {
        // 큰 y_offset이 화면 아래로 넘치면 max_y = 0 + 1040 + 140 + 10 = 1190 으로 클램프
        let (_, y) = position_in_work_area("top_left", 0.0, 0.0, 1920.0, 1040.0, 5000.0, 140.0);
        assert!((y - 1190.0).abs() < 0.001, "y={}", y);
    }

    #[test]
    fn position_bottom_overflow_clamped_to_min_y() {
        // 큰 y_offset이 화면 위로 넘치면 min_y = 0 - 140 - 10 = -150 으로 클램프
        let (_, y) = position_in_work_area("bottom_right", 0.0, 0.0, 1920.0, 1040.0, 5000.0, 140.0);
        assert!((y - (-150.0)).abs() < 0.001, "y={}", y);
    }

    #[test]
    fn position_respects_work_area_origin() {
        // 보조 모니터처럼 원점이 (1920, 0)인 작업영역: top_left x = 1920 + MARGIN
        approx(
            position_in_work_area("top_left", 1920.0, 0.0, 1920.0, 1040.0, 0.0, 140.0),
            (1930.0, 10.0),
        );
    }

    // ── NotificationData tests ──

    #[test]
    fn notification_data_serde_roundtrip() {
        let data = NotificationData {
            id: "notify-1".to_string(),
            window_title: "My Terminal".to_string(),
            event_display: "task_complete".to_string(),
            message: Some("빌드 완료".to_string()),
            source_hwnd: 12345,
            process_tree: vec![100, 200, 300],
            auto_dismiss_seconds: 30,
            source: "claude".to_string(),
            hostname: None,
            show_hostname: false,
            orca: None,
            session_id: None,
        };
        let json = serde_json::to_string(&data).unwrap();
        let deserialized: NotificationData = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized.id, "notify-1");
        assert_eq!(deserialized.window_title, "My Terminal");
        assert_eq!(deserialized.event_display, "task_complete");
        assert_eq!(deserialized.message.as_deref(), Some("빌드 완료"));
        assert_eq!(deserialized.source_hwnd, 12345);
        assert_eq!(deserialized.process_tree, vec![100, 200, 300]);
        assert_eq!(deserialized.auto_dismiss_seconds, 30);
        assert_eq!(deserialized.source, "claude");
    }

    #[test]
    fn notification_data_without_message() {
        let data = NotificationData {
            id: "notify-2".to_string(),
            window_title: "VSCode".to_string(),
            event_display: "error".to_string(),
            message: None,
            source_hwnd: 0,
            process_tree: vec![],
            auto_dismiss_seconds: 0,
            source: "codex".to_string(),
            hostname: None,
            show_hostname: false,
            orca: None,
            session_id: None,
        };
        let json = serde_json::to_string(&data).unwrap();
        let deserialized: NotificationData = serde_json::from_str(&json).unwrap();
        assert!(deserialized.message.is_none());
        assert_eq!(deserialized.source, "codex");
    }

    #[test]
    fn notification_data_empty_process_tree() {
        let data = NotificationData {
            id: "notify-3".to_string(),
            window_title: "Test".to_string(),
            event_display: "user_input_required".to_string(),
            message: None,
            source_hwnd: 0,
            process_tree: vec![],
            auto_dismiss_seconds: 0,
            source: "updater".to_string(),
            hostname: None,
            show_hostname: false,
            orca: None,
            session_id: None,
        };
        assert!(data.process_tree.is_empty());
    }

    #[test]
    fn notification_data_unicode_content() {
        let data = NotificationData {
            id: "notify-4".to_string(),
            window_title: "한글 터미널 🚀".to_string(),
            event_display: "task_complete".to_string(),
            message: Some("テスト完了 ✅".to_string()),
            source_hwnd: 999,
            process_tree: vec![1, 2, 3],
            auto_dismiss_seconds: 10,
            source: "claude".to_string(),
            hostname: None,
            show_hostname: false,
            orca: None,
            session_id: None,
        };
        let json = serde_json::to_string(&data).unwrap();
        let deserialized: NotificationData = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized.window_title, "한글 터미널 🚀");
        assert_eq!(deserialized.message.as_deref(), Some("テスト完了 ✅"));
    }

    // ── NotificationManager tests ──

    #[test]
    fn notification_manager_new_empty() {
        let mgr = NotificationManager::new();
        assert!(mgr.notifications.is_empty());
        assert_eq!(mgr.counter, 0);
    }

    #[test]
    fn notification_manager_default_same_as_new() {
        let new_mgr = NotificationManager::new();
        let default_mgr = NotificationManager::default();
        assert_eq!(new_mgr.notifications.len(), default_mgr.notifications.len());
        assert_eq!(new_mgr.counter, default_mgr.counter);
    }

    #[test]
    fn create_manager_returns_arc_mutex() {
        let state = create_manager();
        let mgr = state.lock().unwrap();
        assert!(mgr.notifications.is_empty());
        assert_eq!(mgr.counter, 0);
    }

    #[test]
    fn get_notification_for_window_not_found() {
        let state = create_manager();
        let result = get_notification_for_window(&state, "nonexistent-id");
        assert!(result.is_none());
    }

    #[test]
    fn get_notification_for_window_found() {
        let state = create_manager();
        {
            let mut mgr = state.lock().unwrap();
            mgr.notifications.push(NotificationData {
                id: "notify-1".to_string(),
                window_title: "Test Window".to_string(),
                event_display: "task_complete".to_string(),
                message: Some("Done".to_string()),
                source_hwnd: 123,
                process_tree: vec![],
                auto_dismiss_seconds: 0,
                source: "claude".to_string(),
                hostname: None,
                show_hostname: false,
                orca: None,
                session_id: None,
            });
        }
        let result = get_notification_for_window(&state, "notify-1");
        assert!(result.is_some());
        let data = result.unwrap();
        assert_eq!(data.id, "notify-1");
        assert_eq!(data.window_title, "Test Window");
    }

    #[test]
    fn get_notification_for_window_multiple_notifications() {
        let state = create_manager();
        {
            let mut mgr = state.lock().unwrap();
            mgr.notifications.push(NotificationData {
                id: "notify-1".to_string(),
                window_title: "First".to_string(),
                event_display: "task_complete".to_string(),
                message: None,
                source_hwnd: 100,
                process_tree: vec![],
                auto_dismiss_seconds: 0,
                source: "claude".to_string(),
                hostname: None,
                show_hostname: false,
                orca: None,
                session_id: None,
            });
            mgr.notifications.push(NotificationData {
                id: "notify-2".to_string(),
                window_title: "Second".to_string(),
                event_display: "error".to_string(),
                message: Some("Error occurred".to_string()),
                source_hwnd: 200,
                process_tree: vec![],
                auto_dismiss_seconds: 0,
                source: "claude".to_string(),
                hostname: None,
                show_hostname: false,
                orca: None,
                session_id: None,
            });
        }

        let first = get_notification_for_window(&state, "notify-1");
        let second = get_notification_for_window(&state, "notify-2");
        let third = get_notification_for_window(&state, "notify-3");

        assert!(first.is_some());
        assert_eq!(first.unwrap().window_title, "First");
        assert!(second.is_some());
        assert_eq!(second.unwrap().window_title, "Second");
        assert!(third.is_none());
    }

    // ── NotificationManager counter tests ──

    #[test]
    fn notification_manager_counter_increments() {
        let state = create_manager();
        {
            let mut mgr = state.lock().unwrap();
            assert_eq!(mgr.counter, 0);
            mgr.counter += 1;
            assert_eq!(mgr.counter, 1);
            mgr.counter += 1;
            assert_eq!(mgr.counter, 2);
        }
    }

    #[test]
    fn notification_id_format() {
        // ID 형식: "notify-{counter}"
        let mut mgr = NotificationManager::new();
        assert_eq!(mgr.next_id(), "notify-1");
        assert_eq!(mgr.next_id(), "notify-2");
    }

    // ── reassign_id (웹뷰 취소 후 재생성) ──

    #[test]
    fn reassign_id_keeps_stack_position() {
        let mut mgr = NotificationManager::new();
        for _ in 0..3 {
            let id = mgr.next_id();
            mgr.notifications.push(nd(&id));
        }
        let data = mgr.reassign_id("notify-2").expect("entry exists");
        assert_eq!(data.id, "notify-4");
        assert_eq!(mgr.live_ids(), ["notify-1", "notify-4", "notify-3"]);
    }

    #[test]
    fn reassign_id_drops_stale_height() {
        let mut mgr = NotificationManager::new();
        let id = mgr.next_id();
        mgr.notifications.push(nd(&id));
        mgr.heights.insert(id.clone(), 200.0);
        let data = mgr.reassign_id(&id).unwrap();
        assert!(mgr.heights.is_empty());
        assert!(!mgr.heights.contains_key(&data.id));
    }

    #[test]
    fn reassign_id_skips_closed_toast() {
        // 먹통 동안 포커스 복귀로 이미 닫힌 토스트는 다시 만들지 않는다.
        let mut mgr = NotificationManager::new();
        mgr.notifications.push(nd("notify-1"));
        mgr.counter = 1;
        assert!(mgr.reassign_id("notify-9").is_none());
        assert_eq!(mgr.counter, 1, "no id should be spent on a closed toast");
    }

    // ── NotificationData source field tests ──

    #[test]
    fn notification_data_sources() {
        for source in ["claude", "codex", "updater"] {
            let data = NotificationData {
                id: "test".to_string(),
                window_title: "Test".to_string(),
                event_display: "test".to_string(),
                message: None,
                source_hwnd: 0,
                process_tree: vec![],
                auto_dismiss_seconds: 0,
                source: source.to_string(),
                hostname: None,
                show_hostname: false,
                orca: None,
                session_id: None,
            };
            assert_eq!(data.source, source);
        }
    }

    #[test]
    fn notification_data_auto_dismiss_values() {
        for seconds in [0, 5, 10, 30, 60] {
            let data = NotificationData {
                id: "test".to_string(),
                window_title: "Test".to_string(),
                event_display: "test".to_string(),
                message: None,
                source_hwnd: 0,
                process_tree: vec![],
                auto_dismiss_seconds: seconds,
                source: "claude".to_string(),
                hostname: None,
                show_hostname: false,
                orca: None,
                session_id: None,
            };
            assert_eq!(data.auto_dismiss_seconds, seconds);
        }
    }

    #[test]
    fn notification_data_clone_deep() {
        let data = NotificationData {
            id: "notify-1".to_string(),
            window_title: "Terminal".to_string(),
            event_display: "task_complete".to_string(),
            message: Some("Done".to_string()),
            source_hwnd: 12345,
            process_tree: vec![100, 200, 300],
            auto_dismiss_seconds: 30,
            source: "claude".to_string(),
            hostname: None,
            show_hostname: false,
            orca: None,
            session_id: None,
        };
        let cloned = data.clone();
        assert_eq!(cloned.id, data.id);
        assert_eq!(cloned.process_tree, data.process_tree);
        // Modifying clone doesn't affect original (deep copy)
        // Note: Rust's clone is always deep for Vec
    }

    // ── NotificationManager mutation tests ──

    #[test]
    fn notification_manager_add_and_remove() {
        let state = create_manager();
        let data = NotificationData {
            id: "notify-1".to_string(),
            window_title: "Test".to_string(),
            event_display: "task_complete".to_string(),
            message: None,
            source_hwnd: 0,
            process_tree: vec![],
            auto_dismiss_seconds: 0,
            source: "claude".to_string(),
            hostname: None,
            show_hostname: false,
            orca: None,
            session_id: None,
        };

        {
            let mut mgr = state.lock().unwrap();
            mgr.notifications.push(data);
            assert_eq!(mgr.notifications.len(), 1);
        }

        // 제거
        {
            let mut mgr = state.lock().unwrap();
            mgr.notifications.retain(|n| n.id != "notify-1");
            assert!(mgr.notifications.is_empty());
        }
    }

    #[test]
    fn notification_manager_remove_specific_from_many() {
        let state = create_manager();
        {
            let mut mgr = state.lock().unwrap();
            for i in 1..=5 {
                mgr.notifications.push(NotificationData {
                    id: format!("notify-{}", i),
                    window_title: format!("Win {}", i),
                    event_display: "test".to_string(),
                    message: None,
                    source_hwnd: i as isize,
                    process_tree: vec![],
                    auto_dismiss_seconds: 0,
                    source: "claude".to_string(),
                    hostname: None,
                    show_hostname: false,
                    orca: None,
                    session_id: None,
                });
            }
            assert_eq!(mgr.notifications.len(), 5);
        }

        // 중간 항목 제거
        {
            let mut mgr = state.lock().unwrap();
            mgr.notifications.retain(|n| n.id != "notify-3");
            assert_eq!(mgr.notifications.len(), 4);
            assert!(mgr.notifications.iter().all(|n| n.id != "notify-3"));
        }

        // 나머지 확인
        assert!(get_notification_for_window(&state, "notify-1").is_some());
        assert!(get_notification_for_window(&state, "notify-2").is_some());
        assert!(get_notification_for_window(&state, "notify-3").is_none());
        assert!(get_notification_for_window(&state, "notify-4").is_some());
        assert!(get_notification_for_window(&state, "notify-5").is_some());
    }

    #[test]
    fn notification_manager_counter_id_generation() {
        let state = create_manager();
        let mut ids = Vec::new();
        {
            let mut mgr = state.lock().unwrap();
            for _ in 0..10 {
                mgr.counter += 1;
                ids.push(format!("notify-{}", mgr.counter));
            }
        }
        // 모든 ID가 고유해야 함
        let unique: std::collections::HashSet<_> = ids.iter().collect();
        assert_eq!(unique.len(), ids.len());
    }

    #[test]
    fn notification_manager_concurrent_access() {
        let state = create_manager();
        let state2 = state.clone();

        // 첫 번째 잠금에서 추가
        {
            let mut mgr = state.lock().unwrap();
            mgr.notifications.push(NotificationData {
                id: "notify-1".to_string(),
                window_title: "Test".to_string(),
                event_display: "test".to_string(),
                message: None,
                source_hwnd: 0,
                process_tree: vec![],
                auto_dismiss_seconds: 0,
                source: "claude".to_string(),
                hostname: None,
                show_hostname: false,
                orca: None,
                session_id: None,
            });
        }

        // 두 번째 참조로 읽기
        let result = get_notification_for_window(&state2, "notify-1");
        assert!(result.is_some());
    }

    // ── NotificationData Debug trait ──

    #[test]
    fn notification_data_debug_format() {
        let data = NotificationData {
            id: "test".to_string(),
            window_title: "Win".to_string(),
            event_display: "ev".to_string(),
            message: None,
            source_hwnd: 0,
            process_tree: vec![],
            auto_dismiss_seconds: 0,
            source: "claude".to_string(),
            hostname: None,
            show_hostname: false,
            orca: None,
            session_id: None,
        };
        let debug = format!("{:?}", data);
        assert!(debug.contains("test"));
        assert!(debug.contains("Win"));
    }

    // ── Constants tests ──

    #[test]
    fn notification_dimensions_values() {
        assert_eq!(NOTIFICATION_WIDTH, 380.0);
        assert_eq!(NOTIFICATION_HEIGHT, 140.0);
        assert_eq!(NOTIFICATION_MARGIN, 10.0);
    }

    // ── NotificationData deserialization edge cases ──

    #[test]
    fn notification_data_deserialize_from_json() {
        let json = r#"{
            "id": "notify-99",
            "window_title": "Test Terminal",
            "event_display": "error",
            "message": "오류 발생",
            "source_hwnd": 9999,
            "process_tree": [1, 2, 3],
            "auto_dismiss_seconds": 15,
            "source": "codex"
        }"#;
        let data: NotificationData = serde_json::from_str(json).unwrap();
        assert_eq!(data.id, "notify-99");
        assert_eq!(data.source_hwnd, 9999);
        assert_eq!(data.auto_dismiss_seconds, 15);
        assert_eq!(data.source, "codex");
    }

    #[test]
    fn notification_data_negative_hwnd() {
        // isize이므로 음수도 가능 (Windows HWND는 실제로 포인터 크기)
        let data = NotificationData {
            id: "test".to_string(),
            window_title: "Test".to_string(),
            event_display: "test".to_string(),
            message: None,
            source_hwnd: -1,
            process_tree: vec![],
            auto_dismiss_seconds: 0,
            source: "claude".to_string(),
            hostname: None,
            show_hostname: false,
            orca: None,
            session_id: None,
        };
        let json = serde_json::to_string(&data).unwrap();
        let deserialized: NotificationData = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized.source_hwnd, -1);
    }

    #[test]
    fn notification_data_large_process_tree() {
        let large_tree: Vec<u32> = (0..1000).collect();
        let data = NotificationData {
            id: "test".to_string(),
            window_title: "Test".to_string(),
            event_display: "test".to_string(),
            message: None,
            source_hwnd: 0,
            process_tree: large_tree.clone(),
            auto_dismiss_seconds: 0,
            source: "claude".to_string(),
            hostname: None,
            show_hostname: false,
            orca: None,
            session_id: None,
        };
        let json = serde_json::to_string(&data).unwrap();
        let deserialized: NotificationData = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized.process_tree.len(), 1000);
    }

    // ── Boundary value tests ──

    #[test]
    fn notification_data_source_hwnd_isize_max() {
        let data = NotificationData {
            id: "test".to_string(),
            window_title: "Test".to_string(),
            event_display: "test".to_string(),
            message: None,
            source_hwnd: isize::MAX,
            process_tree: vec![],
            auto_dismiss_seconds: 0,
            source: "claude".to_string(),
            hostname: None,
            show_hostname: false,
            orca: None,
            session_id: None,
        };
        let json = serde_json::to_string(&data).unwrap();
        let deserialized: NotificationData = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized.source_hwnd, isize::MAX);
    }

    #[test]
    fn notification_data_source_hwnd_isize_min() {
        let data = NotificationData {
            id: "test".to_string(),
            window_title: "Test".to_string(),
            event_display: "test".to_string(),
            message: None,
            source_hwnd: isize::MIN,
            process_tree: vec![],
            auto_dismiss_seconds: 0,
            source: "claude".to_string(),
            hostname: None,
            show_hostname: false,
            orca: None,
            session_id: None,
        };
        let json = serde_json::to_string(&data).unwrap();
        let deserialized: NotificationData = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized.source_hwnd, isize::MIN);
    }

    #[test]
    fn notification_data_auto_dismiss_u32_max() {
        let data = NotificationData {
            id: "test".to_string(),
            window_title: "Test".to_string(),
            event_display: "test".to_string(),
            message: None,
            source_hwnd: 0,
            process_tree: vec![],
            auto_dismiss_seconds: u32::MAX,
            source: "claude".to_string(),
            hostname: None,
            show_hostname: false,
            orca: None,
            session_id: None,
        };
        let json = serde_json::to_string(&data).unwrap();
        let deserialized: NotificationData = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized.auto_dismiss_seconds, u32::MAX);
    }

    #[test]
    fn notification_data_empty_strings() {
        let data = NotificationData {
            id: "".to_string(),
            window_title: "".to_string(),
            event_display: "".to_string(),
            message: Some("".to_string()),
            source_hwnd: 0,
            process_tree: vec![],
            auto_dismiss_seconds: 0,
            source: "".to_string(),
            hostname: None,
            show_hostname: false,
            orca: None,
            session_id: None,
        };
        let json = serde_json::to_string(&data).unwrap();
        let deserialized: NotificationData = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized.id, "");
        assert_eq!(deserialized.window_title, "");
        assert_eq!(deserialized.event_display, "");
        assert_eq!(deserialized.message.as_deref(), Some(""));
        assert_eq!(deserialized.source, "");
    }

    #[test]
    fn notification_manager_counter_u32_max() {
        let state = create_manager();
        {
            let mut mgr = state.lock().unwrap();
            mgr.counter = u32::MAX - 1;
            mgr.counter += 1;
            assert_eq!(mgr.counter, u32::MAX);
            let id = format!("notify-{}", mgr.counter);
            assert_eq!(id, format!("notify-{}", u32::MAX));
        }
    }

    #[test]
    fn get_notification_for_window_empty_id() {
        let state = create_manager();
        {
            let mut mgr = state.lock().unwrap();
            mgr.notifications.push(NotificationData {
                id: "".to_string(),
                window_title: "Test".to_string(),
                event_display: "test".to_string(),
                message: None,
                source_hwnd: 0,
                process_tree: vec![],
                auto_dismiss_seconds: 0,
                source: "claude".to_string(),
                hostname: None,
                show_hostname: false,
                orca: None,
                session_id: None,
            });
        }
        // 빈 ID로도 조회 가능
        let result = get_notification_for_window(&state, "");
        assert!(result.is_some());
    }

    #[test]
    fn notification_manager_retain_none_matching() {
        let state = create_manager();
        {
            let mut mgr = state.lock().unwrap();
            mgr.notifications.push(NotificationData {
                id: "notify-1".to_string(),
                window_title: "Test".to_string(),
                event_display: "test".to_string(),
                message: None,
                source_hwnd: 0,
                process_tree: vec![],
                auto_dismiss_seconds: 0,
                source: "claude".to_string(),
                hostname: None,
                show_hostname: false,
                orca: None,
                session_id: None,
            });
            // 존재하지 않는 ID로 retain → 변화 없음
            mgr.notifications.retain(|n| n.id != "nonexistent");
            assert_eq!(mgr.notifications.len(), 1);
        }
    }

    #[test]
    fn notification_manager_retain_all_matching() {
        let state = create_manager();
        {
            let mut mgr = state.lock().unwrap();
            for i in 0..5 {
                mgr.notifications.push(NotificationData {
                    id: format!("same-{}", i),
                    window_title: "Test".to_string(),
                    event_display: "test".to_string(),
                    message: None,
                    source_hwnd: 100,
                    process_tree: vec![],
                    auto_dismiss_seconds: 0,
                    source: "claude".to_string(),
                    hostname: None,
                    show_hostname: false,
                    orca: None,
                    session_id: None,
                });
            }
            // source_hwnd 기준 필터 (모든 항목이 100)
            let to_close: Vec<String> = mgr
                .notifications
                .iter()
                .filter(|n| n.source_hwnd == 100)
                .map(|n| n.id.clone())
                .collect();
            assert_eq!(to_close.len(), 5);
        }
    }

    #[test]
    fn notification_data_process_tree_with_duplicates() {
        let data = NotificationData {
            id: "test".to_string(),
            window_title: "Test".to_string(),
            event_display: "test".to_string(),
            message: None,
            source_hwnd: 0,
            process_tree: vec![100, 100, 100],
            auto_dismiss_seconds: 0,
            source: "claude".to_string(),
            hostname: None,
            show_hostname: false,
            orca: None,
            session_id: None,
        };
        let json = serde_json::to_string(&data).unwrap();
        let deserialized: NotificationData = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized.process_tree, vec![100, 100, 100]);
    }
}

#[cfg(test)]
mod rate_limit_tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn token_bucket_allows_burst_of_ten() {
        let bucket = RateLimiter::new(10, 10);
        for _ in 0..10 {
            assert!(bucket.try_consume());
        }
        assert!(!bucket.try_consume(), "11번째는 드롭되어야 함");
    }

    #[test]
    fn token_bucket_refills_over_time() {
        let bucket = RateLimiter::new(10, 10);
        for _ in 0..10 {
            bucket.try_consume();
        }
        std::thread::sleep(Duration::from_millis(120));
        assert!(bucket.try_consume(), "100ms 지나면 1 토큰 리필되어야 함");
    }

    #[test]
    fn token_bucket_does_not_exceed_capacity() {
        let bucket = RateLimiter::new(10, 10);
        std::thread::sleep(Duration::from_millis(1500));
        // 1.5초 동안 15 토큰 리필 시도했지만 capacity=10 초과 불가
        for _ in 0..10 {
            assert!(bucket.try_consume());
        }
        assert!(!bucket.try_consume());
    }
}
