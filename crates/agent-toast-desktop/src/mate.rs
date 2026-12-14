//! Desktop mate: a small always-on-top character window that mirrors the
//! notifications currently on screen.
//!
//! The mate never owns notification state. It takes the pose of the newest
//! live toast and goes back to idle when the stack empties, so every rule that
//! decides whether a toast exists (focus skip, auto-close, session replace)
//! applies to it for free. While it is on screen the toasts themselves stack
//! next to it (`toast_anchor`) instead of in the configured corner, which is
//! why the character shows no text of its own.
//!
//! The window is a transparent rectangle much larger than the drawn character.
//! To keep the empty part from eating clicks it stays click-through
//! (`set_ignore_cursor_events`) and a worker thread flips that off only while
//! the cursor is over an opaque cell of the mask the frontend reports. The
//! frontend cannot do this itself: a click-through window receives no mouse
//! events, so it would never learn the cursor came back.

use crate::notification::{NotificationData, NotificationManagerState};
use crate::{setup, watchdog, win32};
use once_cell::sync::Lazy;
use serde::Serialize;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::menu::MenuBuilder;
use tauri::window::Color;
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

pub const LABEL: &str = "mate";

/// Window size in logical pixels at scale 1.0: exactly the 2:3 character,
/// nothing around it. The `mate_scale` setting multiplies both.
const WIDTH: f64 = 200.0;
const HEIGHT: f64 = 300.0;
/// Gap between the window and the work-area edge at the default position, physical px.
const EDGE_MARGIN: i32 = 16;
/// Cursor poll interval. 25 Hz keeps hover latency under a frame or two while
/// costing two cheap Win32 calls per tick.
const POLL_INTERVAL: Duration = Duration::from_millis(40);
/// A moved window is saved once it has stayed put this long, so a drag writes
/// the settings file once instead of on every pixel.
const MOVE_SETTLE: Duration = Duration::from_secs(1);
/// Upper bound on mask cells accepted from the frontend.
const MAX_MASK_CELLS: usize = 100_000;

/// What the character is showing. Serialized to the `mate` window.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MateState {
    /// "idle" | "working" | "done" | "ask" | "error"
    pub mood: &'static str,
    /// Toast this state mirrors: the one nearest the character. A click on the
    /// character activates it.
    pub id: Option<String>,
    pub source_hwnd: isize,
    /// Every mirrored toast, oldest (nearest the character) first. The window
    /// spots new arrivals in it and briefly shows the newest one's mood.
    pub toasts: Vec<MirroredToast>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MirroredToast {
    pub id: String,
    pub mood: &'static str,
}

fn mood_for(event: &str) -> &'static str {
    match event {
        "user_input_required" => "ask",
        "error" => "error",
        _ => "done",
    }
}

/// The app's own toasts (update available, watchdog recovery) have no source
/// window to go back to, and the update toast needs its own buttons, so the
/// character does not mirror them.
fn is_mirrored(n: &NotificationData) -> bool {
    !matches!(n.source.as_str(), "updater" | "watchdog")
}

/// Derive the character's state from the live toasts, newest last. A toast
/// always wins: it is something the user has to look at. With none on screen
/// the character shows whether any agent turn is running (`working`).
///
/// The oldest toast drives it: the stack grows away from the character, so the
/// oldest one sits right above its head, and a click on the character is
/// expected to handle the toast nearest to it.
pub fn state_from(notifications: &[NotificationData], working: bool) -> MateState {
    let toasts: Vec<MirroredToast> = notifications
        .iter()
        .filter(|n| is_mirrored(n))
        .map(|n| MirroredToast {
            id: n.id.clone(),
            mood: mood_for(&n.event_display),
        })
        .collect();
    match notifications.iter().find(|n| is_mirrored(n)) {
        Some(n) => MateState {
            mood: mood_for(&n.event_display),
            id: Some(n.id.clone()),
            source_hwnd: n.source_hwnd,
            toasts,
        },
        None => MateState {
            mood: if working { "working" } else { "idle" },
            id: None,
            source_hwnd: 0,
            toasts,
        },
    }
}

/// A turn with no end signal is forgotten after this long. Claude fires no
/// hook when the user interrupts a turn, so without it one Esc would leave the
/// character busy forever.
const WORKING_TIMEOUT: Duration = Duration::from_secs(20 * 60);

/// Agent turns in progress, keyed by session id, with when each started.
/// Requests without a session id (manual calls) share the empty key.
#[derive(Default)]
struct WorkingSessions(std::collections::HashMap<String, Instant>);

impl WorkingSessions {
    fn start(&mut self, session: &str, now: Instant) {
        self.0.insert(session.to_string(), now);
    }

    fn end(&mut self, session: &str) {
        self.0.remove(session);
    }

    /// Drop turns older than the timeout. Returns whether any was dropped.
    fn expire(&mut self, now: Instant) -> bool {
        let before = self.0.len();
        self.0
            .retain(|_, started| now.duration_since(*started) < WORKING_TIMEOUT);
        self.0.len() != before
    }

    fn any(&self) -> bool {
        !self.0.is_empty()
    }
}

static WORKING: Lazy<Mutex<WorkingSessions>> = Lazy::new(Default::default);

/// Take a mate signal out of the notification path. Returns true when the
/// request was one, meaning it must not become a toast. Signals are swallowed
/// even while the mate is off, so a stale hook can never pop a toast.
pub fn handle_signal(
    app: &AppHandle,
    state: &NotificationManagerState,
    request: &crate::cli::NotifyRequest,
) -> bool {
    let session = request.session_id.as_deref().unwrap_or_default();
    let changed = {
        let mut working = WORKING.lock().unwrap();
        let before = working.any();
        match request.event.as_str() {
            setup::MATE_EVENT_WORKING => working.start(session, Instant::now()),
            setup::MATE_EVENT_IDLE => working.end(session),
            _ => return false,
        }
        before != working.any()
    };
    if changed {
        refresh(app, state);
    }
    true
}

/// Coarse grid of the window's opaque area, row-major, reported by the frontend.
struct HitMask {
    cols: usize,
    rows: usize,
    cells: Vec<bool>,
    /// Empty space above the drawing (over the head) and below it (under the
    /// feet), as fractions of the window height. The frontend measures these
    /// at pixel resolution: the grid is too coarse for them, and it is also
    /// widened by a cell so the outline stays clickable, which would lift the
    /// feet a few pixels off whatever they stand on.
    top_inset: f64,
    bottom_inset: f64,
}

/// An inset reported by the frontend, made safe to do arithmetic with.
fn sane_inset(value: f64) -> f64 {
    if value.is_finite() {
        value.clamp(0.0, 0.9)
    } else {
        0.0
    }
}

impl HitMask {
    /// `cells` is one char per cell, `'1'` = opaque.
    fn parse(cols: usize, rows: usize, cells: &str) -> Option<Self> {
        let len = cols.checked_mul(rows)?;
        if len == 0 || len > MAX_MASK_CELLS || cells.len() != len {
            return None;
        }
        Some(Self {
            cols,
            rows,
            cells: cells.bytes().map(|b| b == b'1').collect(),
            top_inset: 0.0,
            bottom_inset: 0.0,
        })
    }

    fn with_insets(mut self, top: f64, bottom: f64) -> Self {
        self.top_inset = sane_inset(top);
        self.bottom_inset = sane_inset(bottom);
        self
    }

    fn top_inset(&self) -> f64 {
        self.top_inset
    }

    fn bottom_inset(&self) -> f64 {
        self.bottom_inset
    }

    /// Whether `cursor` lands on an opaque cell of a window at `rect`
    /// (x, y, w, h). Both are physical screen pixels; the grid is mapped
    /// proportionally, so the display scale never enters into it.
    fn hit(&self, rect: (i32, i32, i32, i32), cursor: (i32, i32)) -> bool {
        let (x, y, w, h) = rect;
        let (dx, dy) = (cursor.0 - x, cursor.1 - y);
        if w <= 0 || h <= 0 || dx < 0 || dy < 0 || dx >= w || dy >= h {
            return false;
        }
        let col = dx as usize * self.cols / w as usize;
        let row = dy as usize * self.rows / h as usize;
        self.cells[row * self.cols + col]
    }
}

struct Runtime {
    /// 0 while no mate window exists.
    hwnd: isize,
    /// Bumped on every open and close so a poller from an earlier window exits.
    generation: u64,
    mask: Option<HitMask>,
    /// The frontend draws something whose eyes follow the cursor (a 3D model)
    /// and wants `mate-cursor` events. Off for the 2D sprites.
    tracks_cursor: bool,
    /// Window width / height. A 3D model widens it so outstretched arms fit.
    aspect: f64,
    /// Head and feet insets fixed by the frontend (a 3D model, from its rest
    /// pose). They win over the mask's, which follow every pose of a motion:
    /// a crouch would otherwise drop the toast stack onto the body and a jump
    /// would bounce the window.
    fixed_insets: Option<(f64, f64)>,
    /// The insets come from the outline again (a 2D character replaced what
    /// was drawn), but the mask on hand is still the previous drawing's. The
    /// next mask is a new outline, not another pose of the known one.
    outline_stale: bool,
}

impl Runtime {
    /// The page says what shape it draws.
    fn set_shape(&mut self, aspect: f64, fixed_insets: Option<(f64, f64)>) {
        self.aspect = aspect;
        self.fixed_insets = fixed_insets;
        self.outline_stale = fixed_insets.is_none();
    }

    /// Take the frontend's latest mask. True when toasts should move to it:
    /// it is the first look at an outline, which tells where the head is, so
    /// toasts placed before it arrived belong at another height. That is the
    /// first mask of a window, the first after the character was replaced,
    /// and one measured after the window was resized under the drawing (its
    /// grid changes size). Any other mask is another pose of the same
    /// drawing, and the stack must not bob along with those. Fixed insets
    /// never follow the mask at all: a 3D character's outline changes all the
    /// time (a raised hand).
    fn replace_mask(&mut self, mask: Option<HitMask>) -> bool {
        let new_outline = match (&self.mask, &mask) {
            (_, None) => false,
            (None, Some(_)) => true,
            (Some(old), Some(new)) => {
                self.outline_stale || (old.cols, old.rows) != (new.cols, new.rows)
            }
        };
        if mask.is_some() {
            self.outline_stale = false;
        }
        self.mask = mask;
        new_outline && self.fixed_insets.is_none()
    }

    /// (top, bottom) insets as fractions of the window height.
    fn insets(&self) -> (f64, f64) {
        self.fixed_insets.unwrap_or_else(|| {
            self.mask
                .as_ref()
                .map_or((0.0, 0.0), |m| (m.top_inset(), m.bottom_inset()))
        })
    }

    /// Back to a fresh window: no outline known yet, the 2D shape.
    fn reset_layout(&mut self) {
        self.mask = None;
        self.aspect = DEFAULT_ASPECT;
        self.fixed_insets = None;
        self.outline_stale = false;
    }
}

/// The 2D character's shape, and every window's until the page says otherwise.
const DEFAULT_ASPECT: f64 = WIDTH / HEIGHT;

static RUNTIME: Lazy<Mutex<Runtime>> = Lazy::new(|| {
    Mutex::new(Runtime {
        hwnd: 0,
        generation: 0,
        mask: None,
        tracks_cursor: false,
        aspect: DEFAULT_ASPECT,
        fixed_insets: None,
        outline_stale: false,
    })
});

/// Cursor position for the character's gaze: relative to the window center, in
/// units of the window height, +x right and +y down. Serialized to the frontend.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
struct CursorOffset {
    x: f64,
    y: f64,
}

fn cursor_offset(rect: (i32, i32, i32, i32), cursor: (i32, i32)) -> CursorOffset {
    let (x, y, w, h) = rect;
    let height = f64::from(h.max(1));
    CursorOffset {
        x: (f64::from(cursor.0) - (f64::from(x) + f64::from(w) / 2.0)) / height,
        y: (f64::from(cursor.1) - (f64::from(y) + f64::from(h) / 2.0)) / height,
    }
}

/// How fast the window is being dragged, in window heights per second, +x
/// right and +y down. Sent to the frontend as `mate-drag`, which plays the
/// drag gestures from it; `null` there means the button was released.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
struct DragVelocity {
    vx: f64,
    vy: f64,
}

/// Tells a drag of the window apart from the app's own moves and measures it.
/// The page cannot: the drag is the OS move loop (`startDragging`), which
/// keeps every pointer event from the webview until the button goes up.
#[derive(Default)]
struct DragTracker {
    active: bool,
    last: Option<DragVelocity>,
}

impl DragTracker {
    /// One poll tick. `step` is how far the window moved since the previous
    /// tick (physical pixels) over `dt` seconds. A drag starts with a move
    /// while the left button is down and ends when it is released;
    /// `Some(None)` reports that end. A resize is not a drag: its position
    /// change keeps the feet in place (`resized_position`). Velocities are
    /// reported only when they change, so a held but still character sends
    /// one zero and then nothing.
    fn tick(
        &mut self,
        left_down: bool,
        step: (i32, i32),
        resized: bool,
        height: i32,
        dt: f64,
    ) -> Option<Option<DragVelocity>> {
        if !left_down {
            if !self.active {
                return None;
            }
            *self = Self::default();
            return Some(None);
        }
        if !self.active {
            if step == (0, 0) || resized {
                return None;
            }
            self.active = true;
        }
        let per_second = f64::from(height.max(1)) * dt.max(0.01);
        let v = if resized {
            DragVelocity { vx: 0.0, vy: 0.0 }
        } else {
            DragVelocity {
                vx: f64::from(step.0) / per_second,
                vy: f64::from(step.1) / per_second,
            }
        };
        if self.last == Some(v) {
            return None;
        }
        self.last = Some(v);
        Some(Some(v))
    }
}

#[tauri::command]
pub fn set_mate_tracks_cursor(enabled: bool) {
    RUNTIME.lock().unwrap().tracks_cursor = enabled;
}

fn is_open() -> bool {
    RUNTIME.lock().unwrap().hwnd != 0
}

/// Where the toast stack attaches while the mate is on screen, logical pixels.
pub struct ToastAnchor {
    /// The mate window: (x, y, w, h).
    pub rect: (f64, f64, f64, f64),
    /// Work area of the monitor the mate is on: (x, y, w, h).
    pub work_area: (f64, f64, f64, f64),
}

/// `None` while the mate is off, so toasts fall back to the configured corner.
/// Reads the window through Win32 only: this runs on notification threads and
/// must not wait on the main thread.
pub fn toast_anchor() -> Option<ToastAnchor> {
    let (hwnd, top_inset) = {
        let rt = RUNTIME.lock().unwrap();
        (rt.hwnd, rt.insets().0)
    };
    if hwnd == 0 {
        return None;
    }
    let (x, y, w, h) = win32::window_rect(hwnd)?;
    let work_area = win32::window_work_area(hwnd)?;
    let scale = win32::window_scale(hwnd);
    let logical = |v: f64| v / scale;
    // Characters do not all reach the top of the window (a wide one leaves a
    // band of empty space above its head), so the stack attaches to where the
    // drawing actually starts, not to the window edge.
    let head_gap = h as f64 * top_inset;
    Some(ToastAnchor {
        rect: (
            logical(x as f64),
            logical(y as f64 + head_gap),
            logical(w as f64),
            logical(h as f64 - head_gap),
        ),
        work_area: (
            logical(work_area.0),
            logical(work_area.1),
            logical(work_area.2),
            logical(work_area.3),
        ),
    })
}

/// Toasts already on screen move between the corner and the mate when it
/// opens or closes, and follow it while it is dragged.
fn restack_toasts(app: &AppHandle) {
    let state = app.state::<NotificationManagerState>();
    crate::notification::reposition_all(app, &state);
}

/// Push the current state to the character. Called after every change to the
/// toast list; a no-op while the mate is off.
pub fn refresh(app: &AppHandle, state: &NotificationManagerState) {
    if !is_open() {
        return;
    }
    let mate_state = current_state(state);
    if let Err(e) = app.emit_to(LABEL, "mate-state", &mate_state) {
        log::debug!("[MATE] emit failed: {e}");
    }
}

fn current_state(state: &NotificationManagerState) -> MateState {
    let working = WORKING.lock().unwrap().any();
    state_from(&crate::notification::snapshot(state), working)
}

#[tauri::command]
pub fn get_mate_state(app: AppHandle) -> MateState {
    current_state(&app.state::<NotificationManagerState>())
}

#[tauri::command]
pub fn set_mate_hit_mask(
    app: AppHandle,
    cols: usize,
    rows: usize,
    cells: String,
    top_inset: f64,
    bottom_inset: f64,
) {
    let mask = HitMask::parse(cols, rows, &cells).map(|m| m.with_insets(top_inset, bottom_inset));
    if mask.is_none() {
        log::warn!(
            "[MATE] rejected hit mask: {cols}x{rows}, len={}",
            cells.len()
        );
    }
    let new_outline = RUNTIME.lock().unwrap().replace_mask(mask);
    if new_outline {
        restack_toasts(&app);
    }
}

/// How the character looks, as chosen in the mate tab.
#[derive(Debug, Clone, Serialize)]
pub struct MateAppearance {
    /// A built-in character ("toast") or a user one
    /// (`user:<name>`, see `mate_characters`).
    character: String,
    /// How much of a 3D model is shown: "full" or "upper".
    framing: String,
}

#[tauri::command]
pub fn get_mate_appearance() -> MateAppearance {
    MateAppearance {
        character: setup::read_mate_character(),
        framing: setup::read_mate_model_framing(),
    }
}

/// Pick the character or the 3D framing from the mate tab. Applied and saved
/// at once, apart from the settings window's save button (like the size), and
/// the mate window is told to redraw.
#[tauri::command]
pub fn set_mate_appearance(
    app: AppHandle,
    character: Option<String>,
    framing: Option<String>,
) -> Result<MateAppearance, String> {
    if let Some(character) = character {
        setup::write_mate_character(&character)?;
    }
    if let Some(framing) = framing {
        setup::write_mate_model_framing(&framing)?;
    }
    let _ = app.emit_to(LABEL, "mate-config", ());
    Ok(get_mate_appearance())
}

/// Tell the mate window its saved appearance changed behind its back (a moved
/// model, see `mate_characters::migrate_bare_models`).
pub fn reload_appearance(app: &AppHandle) {
    let _ = app.emit_to(LABEL, "mate-config", ());
}

#[tauri::command]
pub fn get_mate_scale() -> f64 {
    setup::read_mate_scale()
}

/// Resize the character, from the settings slider or Ctrl+wheel over it.
/// Applied and saved at once, apart from the settings window's save button,
/// so the two never overwrite each other. Returns the scale actually applied
/// and tells every window (`mate-scale`) so the slider follows the wheel.
#[tauri::command]
pub fn set_mate_scale(app: AppHandle, scale: f64) -> f64 {
    let scale = setup::sane_mate_scale(scale);
    if let Err(e) = setup::write_mate_scale(scale) {
        log::warn!("[MATE] failed to save scale: {e}");
    }
    let feet = RUNTIME.lock().unwrap().insets().1;
    resize_window(&app, scale, feet);
    let _ = app.emit("mate-scale", scale);
    scale
}

#[tauri::command]
pub fn get_mate_opacity() -> f64 {
    setup::read_mate_opacity()
}

/// How see-through the character is while the cursor is away from it (it
/// turns opaque under the cursor, see `mate-hover`). Applied and saved at
/// once like the scale, and told to every window (`mate-opacity`).
#[tauri::command]
pub fn set_mate_opacity(app: AppHandle, opacity: f64) -> f64 {
    let opacity = setup::sane_mate_opacity(opacity);
    if let Err(e) = setup::write_mate_opacity(opacity) {
        log::warn!("[MATE] failed to save opacity: {e}");
    }
    let _ = app.emit("mate-opacity", opacity);
    opacity
}

#[derive(Debug, Clone, Serialize)]
struct BrightnessChange {
    character: String,
    brightness: f64,
}

#[tauri::command]
pub fn get_mate_brightness(character: String) -> f64 {
    setup::read_mate_brightness(&character)
}

/// Brightness of one character, remembered per character: models light up
/// very differently under the same lights. Applied and saved at once, and
/// told to every window (`mate-brightness`) with the character it is for.
#[tauri::command]
pub fn set_mate_brightness(app: AppHandle, character: String, brightness: f64) -> f64 {
    let brightness = setup::sane_mate_brightness(brightness);
    if let Err(e) = setup::write_mate_brightness(&character, brightness) {
        log::warn!("[MATE] failed to save brightness: {e}");
    }
    let _ = app.emit(
        "mate-brightness",
        BrightnessChange {
            character,
            brightness,
        },
    );
    brightness
}

/// Menu ids of the character's right-click menu. Prefixed so the tray's
/// handler, which sees every menu event too, never mistakes them for its own.
const MENU_SETTINGS: &str = "mate-menu-settings";
const MENU_TURN_OFF: &str = "mate-menu-turn-off";
const MENU_QUIT: &str = "mate-menu-quit";

/// (settings, turn the mate off, quit)
fn menu_labels(locale: &str) -> (&'static str, &'static str, &'static str) {
    match locale {
        "en" => ("Settings", "Turn Off Mate", "Quit"),
        _ => ("설정", "메이트 끄기", "종료"),
    }
}

/// Right-click on the character: a native menu, since the window is barely
/// bigger than the character and a page menu would be cut off at its edges.
#[tauri::command]
pub fn show_mate_menu(app: AppHandle) -> Result<(), String> {
    let win = app
        .get_webview_window(LABEL)
        .ok_or("the mate window is closed")?;
    let (settings, turn_off, quit) = menu_labels(&setup::read_locale());
    let menu = MenuBuilder::new(&app)
        .text(MENU_SETTINGS, settings)
        .text(MENU_TURN_OFF, turn_off)
        .separator()
        .text(MENU_QUIT, quit)
        .build()
        .map_err(|e| e.to_string())?;
    win.popup_menu(&menu).map_err(|e| e.to_string())
}

/// Every menu event of the app passes through here; only the mate menu's are handled.
pub fn on_menu_event(app: &AppHandle, id: &str) {
    match id {
        MENU_SETTINGS => crate::open_setup_window_with_tab(app, Some("mate")),
        MENU_TURN_OFF => turn_off(app),
        MENU_QUIT => app.exit(0),
        _ => {}
    }
}

/// Same as the settings switch: the hooks are saved again with the mate off,
/// which closes the window. An open settings window hears `mate-enabled` so
/// its switch, and the config its save button writes, follow.
fn turn_off(app: &AppHandle) {
    let mut config = setup::get_hook_config();
    config.mate_enabled = false;
    match setup::save_hook_config(app.clone(), app.state::<NotificationManagerState>(), config) {
        Ok(_) => {
            let _ = app.emit("mate-enabled", false);
        }
        Err(e) => log::warn!("[MATE] failed to turn the mate off: {e}"),
    }
}

/// Window shapes the frontend may ask for. Wider than any humanoid's arm span
/// in the upper-body view, with room to spare.
const MIN_ASPECT: f64 = 0.4;
const MAX_ASPECT: f64 = 3.0;

/// What the page draws decides the window's shape: a 3D model widens it so
/// outstretched arms fit, and fixes the head and feet insets from its rest
/// pose (see `Runtime::fixed_insets`). The 2D sprites send their own 2:3 and
/// no insets, which hands the insets back to the mask.
#[tauri::command]
pub fn set_mate_layout(
    app: AppHandle,
    aspect: f64,
    top_inset: Option<f64>,
    bottom_inset: Option<f64>,
) {
    let aspect = if aspect.is_finite() {
        aspect.clamp(MIN_ASPECT, MAX_ASPECT)
    } else {
        DEFAULT_ASPECT
    };
    let old_feet = {
        let mut rt = RUNTIME.lock().unwrap();
        let old_feet = rt.insets().1;
        rt.set_shape(
            aspect,
            top_inset
                .zip(bottom_inset)
                .map(|(top, bottom)| (sane_inset(top), sane_inset(bottom))),
        );
        old_feet
    };
    resize_window(&app, setup::read_mate_scale(), old_feet);
    // The head may now be somewhere else even when the size did not change.
    restack_toasts(&app);
}

/// Physical window size for `scale` and the current shape.
fn window_size(scale: f64, aspect: f64, dpi: f64) -> (i32, i32) {
    let height = HEIGHT * scale * dpi;
    ((height * aspect).round() as i32, height.round() as i32)
}

/// Resize an open mate window to `scale` and the current shape, keeping the
/// feet where they were. `old_feet` is the feet inset the window was laid out
/// with; the new one is read from the runtime.
fn resize_window(app: &AppHandle, scale: f64, old_feet: f64) {
    let Some(win) = app.get_webview_window(LABEL) else {
        return;
    };
    let (hwnd, aspect, new_feet) = {
        let rt = RUNTIME.lock().unwrap();
        (rt.hwnd, rt.aspect, rt.insets().1)
    };
    let Some(rect) = win32::window_rect(hwnd) else {
        return;
    };
    let size = window_size(scale, aspect, win32::window_scale(hwnd));
    if size == (rect.2, rect.3) && old_feet == new_feet {
        return;
    }
    let (x, y) = resized_position(rect, size, old_feet, new_feet);
    // The poller pulls the window back into the work area if it grew past it.
    let _ = win.set_position(tauri::Position::Physical(tauri::PhysicalPosition::new(
        x, y,
    )));
    let _ = win.set_size(tauri::Size::Physical(tauri::PhysicalSize::new(
        size.0 as u32,
        size.1 as u32,
    )));
}

/// Top-left corner for a window at `rect` resized to `size` so that the
/// bottom center of the drawing (the feet) stays put. A character standing on
/// the floor or on a window keeps standing there instead of sinking or
/// floating. The feet inset may change with the resize (a 3D model replacing
/// the 2D sprite), hence one for before and one for after.
fn resized_position(rect: WinRect, (w, h): (i32, i32), old_feet: f64, new_feet: f64) -> (i32, i32) {
    let (x, y, old_w, old_h) = rect;
    let feet = f64::from(y) + f64::from(old_h) * (1.0 - old_feet);
    (
        x + (old_w - w) / 2,
        (feet - f64::from(h) * (1.0 - new_feet)).round() as i32,
    )
}

/// Open or close the mate window to match the `mate_enabled` setting, and tell
/// an already open one to pick up a changed model.
/// Call from a thread other than the main one (see `dispatch_build`).
pub fn sync_window(app: &AppHandle) {
    let want = setup::read_mate_enabled();
    let open = app.get_webview_window(LABEL).is_some();
    if want && !open {
        dispatch_build(app, true);
    } else if !want && open {
        close(app);
    } else if open {
        let _ = app.emit_to(LABEL, "mate-config", ());
    }
}

fn close(app: &AppHandle) {
    {
        let mut rt = RUNTIME.lock().unwrap();
        rt.hwnd = 0;
        rt.generation += 1;
        rt.reset_layout();
    }
    if let Some(win) = app.get_webview_window(LABEL) {
        let _ = win.destroy();
    }
    restack_toasts(app);
    log::info!("[MATE] closed");
}

/// Queue the window build on the main thread, for the same reasons toast
/// windows are built there (`notification::dispatch_build`): the result is
/// known on return, and the build is bracketed by a main-thread breadcrumb the
/// watchdog can recognize.
fn dispatch_build(app: &AppHandle, retry: bool) {
    let build_app = app.clone();
    if let Err(e) = app.run_on_main_thread(move || build_window(&build_app, retry)) {
        log::warn!("[MATE] main-thread dispatch failed: {e}");
    }
}

/// Main thread only.
fn build_window(app: &AppHandle, retry: bool) {
    if app.get_webview_window(LABEL).is_some() {
        return;
    }

    let unsticks_before = watchdog::unstick_count();
    watchdog::mark(watchdog::Step::MateBuildWindow);
    let scale = setup::read_mate_scale();
    let window = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("index.html".into()))
        .title("Agent Toast Mate")
        .inner_size(WIDTH * scale, HEIGHT * scale)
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
    watchdog::mark(watchdog::Step::Idle);

    // Same two failure shapes as a toast window: the watchdog canceled the
    // webview mid-build, or the build "succeeded" without a real window.
    let canceled = watchdog::unstick_count() != unsticks_before;
    let hwnd = match &window {
        Ok(win) if !canceled => win.hwnd().ok().map(|h| h.0 as isize),
        _ => None,
    };
    let (Ok(win), Some(hwnd)) = (window, hwnd) else {
        log::warn!("[MATE] window build failed (canceled={canceled}, retry={retry})");
        if let Some(win) = app.get_webview_window(LABEL) {
            let _ = win.destroy();
        }
        if retry {
            // Off the main thread so events queued during the stall run first.
            let app = app.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(3));
                if setup::read_mate_enabled() && app.get_webview_window(LABEL).is_none() {
                    dispatch_build(&app, false);
                }
            });
        }
        return;
    };

    // Click-through until the frontend reports where the character is.
    let _ = win.set_ignore_cursor_events(true);

    let size = win32::window_rect(hwnd)
        .map(|(_, _, w, h)| (w, h))
        .unwrap_or((WIDTH as i32, HEIGHT as i32));
    let (mut x, mut y) = setup::read_mate_position().unwrap_or_else(|| {
        default_position(
            win32::get_monitor_work_area(&setup::load_notification_monitor()),
            size,
            &setup::load_notification_position(),
        )
    });
    let _ = win.set_position(tauri::Position::Physical(tauri::PhysicalPosition::new(
        x, y,
    )));
    // A saved spot goes stale when a monitor is unplugged or rearranged. Now
    // that the window is there, pull it into the nearest monitor's work area.
    if let Some(area) = win32::window_work_area(hwnd) {
        let clamped = clamp_into((x, y), size, area);
        if clamped != (x, y) {
            (x, y) = clamped;
            let _ = win.set_position(tauri::Position::Physical(tauri::PhysicalPosition::new(
                x, y,
            )));
        }
    }
    let _ = win.show();

    let generation = {
        let mut rt = RUNTIME.lock().unwrap();
        rt.hwnd = hwnd;
        rt.generation += 1;
        // The window was built in the 2D shape. The new page asks again for
        // its shape and insets once it knows what it draws.
        rt.reset_layout();
        rt.tracks_cursor = false;
        rt.generation
    };
    spawn_poller(app.clone(), hwnd, generation, (x, y));
    restack_toasts(app);
    log::info!("[MATE] opened at ({x}, {y})");
}

/// Bottom corner of the work area on the side toasts do not stack on, so the
/// character and the toast stack start out apart.
fn default_position(
    work_area: (f64, f64, f64, f64),
    (w, h): (i32, i32),
    toast_position: &str,
) -> (i32, i32) {
    let (wa_x, wa_y, wa_w, wa_h) = (
        work_area.0 as i32,
        work_area.1 as i32,
        work_area.2 as i32,
        work_area.3 as i32,
    );
    let x = if toast_position.ends_with("left") {
        wa_x + wa_w - w - EDGE_MARGIN
    } else {
        wa_x + EDGE_MARGIN
    };
    (x, wa_y + wa_h - h)
}

/// Nearest position that keeps the whole window inside `area` (x, y, w, h).
///
/// Used when the window opens at a saved spot, which may lie on a monitor that
/// has since been unplugged. Once open, only the vertical edges are guarded
/// (`clamp_vertical`): the taskbar is a topmost window too, and whichever of
/// the two was activated last wins, so a character dropped behind it can no
/// longer be grabbed to drag it back out.
fn clamp_into((x, y): (i32, i32), (w, h): (i32, i32), area: (f64, f64, f64, f64)) -> (i32, i32) {
    let (ax, ay, aw, ah) = (area.0 as i32, area.1 as i32, area.2 as i32, area.3 as i32);
    // `max` last: a window larger than the area keeps its top-left corner in.
    (x.min(ax + aw - w).max(ax), y.min(ay + ah - h).max(ay))
}

/// Gap (logical pixels) kept between a character's head and the screen top:
/// the floating effect (`--animate-mate-bob`) lifts the drawing 3px, and the
/// head must not bob over the edge.
const HEAD_ROOM: f64 = 4.0;

/// Feet this close (physical pixels) to the bottom of the work area settle
/// exactly onto it, and a head this close to the top onto that.
const FLOOR_SNAP: i32 = 24;

/// Nearest y that keeps the window between the top and bottom of `area`.
/// The vertical edges are guarded in full: the taskbar and the screen top are
/// where a character gets lost.
fn clamp_vertical(y: i32, h: i32, area: (f64, f64, f64, f64)) -> i32 {
    let (ay, ah) = (area.1 as i32, area.3 as i32);
    // `max` last: a window taller than the area keeps its top edge in.
    y.min(ay + ah - h).max(ay)
}

/// Nearest x that keeps the window's center inside `area`. The sides are
/// guarded loosely, so a character in a window wider than its drawing (a 3D
/// model with room for its arms) can still be pushed up to the screen edge
/// and even hang over it, but never vanish past it: half of the window, and
/// with it the drawing at its center, always stays on screen.
fn clamp_center_x(x: i32, w: i32, area: (f64, f64, f64, f64)) -> i32 {
    let (ax, aw) = (area.0 as i32, area.2 as i32);
    x.min(ax + aw - w / 2).max(ax - w / 2)
}

/// `area` grown by the empty bands above and below the drawing, so that a
/// window held inside it keeps the drawing itself, not the window, between the
/// top and bottom of the work area. A negative `head_gap` (a drawing reaching
/// the window top, less `HEAD_ROOM`) shrinks it instead.
fn standing_area(area: (f64, f64, f64, f64), head_gap: i32, feet_gap: i32) -> (f64, f64, f64, f64) {
    let (head, feet) = (f64::from(head_gap), f64::from(feet_gap));
    (area.0, area.1 - head, area.2, area.3 + head + feet)
}

/// Where a character that is not sitting on a window comes to rest: between
/// the top and bottom of the work area (`clamp_vertical`), except that the
/// empty bands above the head and under the feet (`gaps`) may hang past it, or
/// the head would stop short of the screen top and the feet would hover above
/// the taskbar, and with its center on screen (`clamp_center_x`). Feet near the
/// floor settle on it, which also drops a character that was placed before its
/// outline was known.
fn rest_position(
    pos: (i32, i32),
    size: (i32, i32),
    area: (f64, f64, f64, f64),
    (head_gap, feet_gap): (i32, i32),
) -> (i32, i32) {
    let (ceiling, floor) = (area.1 as i32, (area.1 + area.3) as i32);
    let x = clamp_center_x(pos.0, size.0, area);
    let y = clamp_vertical(pos.1, size.1, standing_area(area, head_gap, feet_gap));
    let feet = y + size.1 - feet_gap;
    if (feet - floor).abs() <= FLOOR_SNAP {
        return (x, floor - size.1 + feet_gap);
    }
    // The head settles onto the screen top the same way. A window whose own top
    // edge sits on the screen top was pushed there (opening at a saved spot
    // clamps the whole window in), so its head goes up too.
    if y <= ceiling || y + head_gap - ceiling <= FLOOR_SNAP {
        return (x, ceiling - head_gap);
    }
    (x, y)
}

/// How often (in poll ticks, about every two seconds) the character checks
/// whether another window has ended up over it.
const COVER_CHECK_TICKS: u32 = 50;

type WinRect = (i32, i32, i32, i32);

/// Follow the cursor to toggle click-through, keep the toast stack attached
/// while the window moves, and persist the position once a drag settles. Exits when the window is closed
/// or replaced.
fn spawn_poller(app: AppHandle, hwnd: isize, generation: u64, opened_at: (i32, i32)) {
    std::thread::spawn(move || {
        let mut ignoring = true;
        let mut saved = opened_at;
        let mut last_rect = (opened_at, (0, 0));
        let mut ticks: u32 = 0;
        let mut last_offset: Option<CursorOffset> = None;
        let mut moved: Option<((i32, i32), Instant)> = None;
        let mut was_left_down = false;
        let mut last_cover: Option<String> = None;
        let mut drag = DragTracker::default();
        let mut last_tick = Instant::now();

        loop {
            std::thread::sleep(POLL_INTERVAL);
            let Some(rect) = win32::window_rect(hwnd) else {
                break;
            };
            let now = Instant::now();
            let dt = now.duration_since(last_tick).as_secs_f64();
            last_tick = now;
            let cursor = win32::cursor_pos();
            let (over, tracks_cursor, head_gap, feet_gap) = {
                let rt = RUNTIME.lock().unwrap();
                if rt.generation != generation {
                    return;
                }
                let over = match (&rt.mask, cursor) {
                    (Some(mask), Some(cursor)) => mask.hit(rect, cursor),
                    _ => false,
                };
                let (top_inset, bottom_inset) = rt.insets();
                // The head may rise to the screen top, less the room the
                // floating effect needs.
                let head_room = (HEAD_ROOM * win32::window_scale(hwnd)).round() as i32;
                (
                    over,
                    rt.tracks_cursor,
                    (f64::from(rect.3) * top_inset) as i32 - head_room,
                    (f64::from(rect.3) * bottom_inset) as i32,
                )
            };
            // Gaze: every third tick (~8 Hz) and only when the offset changed. The
            // frontend smooths it, so a higher rate would buy nothing. The offset
            // is compared, not the cursor: dragging the character under a still
            // cursor changes where it has to look just the same.
            if tracks_cursor && ticks.is_multiple_of(3) {
                let offset = cursor.map(|c| cursor_offset(rect, c));
                if let Some(offset) = offset.filter(|o| Some(*o) != last_offset) {
                    last_offset = Some(offset);
                    let _ = app.emit_to(LABEL, "mate-cursor", offset);
                }
            }
            if over == ignoring {
                ignoring = !over;
                if let Some(win) = app.get_webview_window(LABEL) {
                    let _ = win.set_ignore_cursor_events(ignoring);
                }
                // A see-through character turns opaque under the cursor. The
                // page cannot tell by itself: it hears nothing while click-through.
                let _ = app.emit_to(LABEL, "mate-hover", over);
            }

            // About once a second: forget turns that never reported their end.
            ticks = ticks.wrapping_add(1);
            if ticks.is_multiple_of(25) && WORKING.lock().unwrap().expire(Instant::now()) {
                refresh(&app, &app.state::<NotificationManagerState>());
            }

            // Another always-on-top window can end up over the character and
            // hide it outright: seen twice on 2026-11-25. Log who is over it
            // each time the culprit changes so the cause can be found. The
            // mate is not put back on top: nearly every cover is a window
            // that leaves by itself (the task switcher, a messenger popup, a
            // capture overlay, Orca's quarter-second always-on-top flip when
            // it takes focus), and raising the mate over those got in the way.
            if ticks.is_multiple_of(COVER_CHECK_TICKS) {
                let covering = win32::windows_covering(hwnd);
                if covering.is_empty() {
                    last_cover = None;
                } else {
                    let cover = covering
                        .iter()
                        .map(|w| {
                            format!(
                                "{} [{}] '{}' at {:?} topmost={}",
                                w.exe, w.class, w.title, w.rect, w.topmost
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("; ");
                    if last_cover.as_ref() != Some(&cover) {
                        log::warn!("[MATE] covered by {cover}");
                        last_cover = Some(cover);
                    }
                }
            }

            // A resize moves the head too, so the stack follows size changes as well.
            let pos = (rect.0, rect.1);
            let size = (rect.2, rect.3);
            let left_down = win32::left_button_down();
            let step = (pos.0 - last_rect.0 .0, pos.1 - last_rect.0 .1);
            if let Some(v) = drag.tick(left_down, step, size != last_rect.1, size.1, dt) {
                let _ = app.emit_to(LABEL, "mate-drag", v);
            }
            if (pos, size) != last_rect {
                last_rect = (pos, size);
                restack_toasts(&app);
            }
            // A quick flick can release the button before the drag the page
            // asked for starts, and tao then ignores every later drag request
            // (`end_os_drag`). Clear that on every release, not only after a
            // press seen over the character: a whole flick fits between ticks.
            if was_left_down && !left_down {
                win32::end_os_drag(hwnd);
            }
            was_left_down = left_down;
            let area = win32::window_work_area(hwnd);
            let move_to = |target: (i32, i32)| {
                if let Some(win) = app.get_webview_window(LABEL) {
                    let _ = win.set_position(tauri::Position::Physical(
                        tauri::PhysicalPosition::new(target.0, target.1),
                    ));
                }
            };

            // Dropped outside the work area, or near the floor: move it to where
            // it rests as soon as the button is released. Not during the drag,
            // or the window would fight the cursor at the screen edge.
            if !left_down {
                if let Some(area) = area {
                    let rest = rest_position(pos, size, area, (head_gap, feet_gap));
                    if rest != pos {
                        move_to(rest);
                    }
                }
            }
            if pos == saved {
                moved = None;
            } else {
                match moved {
                    Some((p, since)) if p == pos => {
                        if since.elapsed() >= MOVE_SETTLE {
                            if let Err(e) = setup::write_mate_position(pos) {
                                log::warn!("[MATE] failed to save position: {e}");
                            }
                            saved = pos;
                            moved = None;
                        }
                    }
                    _ => moved = Some((pos, Instant::now())),
                }
            }
        }

        // The window went away without `close` (destroyed some other way).
        let mut rt = RUNTIME.lock().unwrap();
        if rt.generation == generation {
            rt.hwnd = 0;
            rt.reset_layout();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nd(id: &str, source: &str, event: &str) -> NotificationData {
        NotificationData {
            id: id.to_string(),
            window_title: format!("title-{id}"),
            event_display: event.to_string(),
            message: Some(format!("msg-{id}")),
            source_hwnd: 42,
            process_tree: vec![],
            auto_dismiss_seconds: 0,
            source: source.to_string(),
            hostname: None,
            show_hostname: false,
            orca: None,
            session_id: None,
        }
    }

    #[test]
    fn empty_list_is_idle() {
        let s = state_from(&[], false);
        assert_eq!(s.mood, "idle");
        assert_eq!(s.id, None);
        assert_eq!(s.source_hwnd, 0);
    }

    #[test]
    fn oldest_toast_nearest_the_character_drives_the_state() {
        let toasts = [
            nd("notify-1", "claude", "task_complete"),
            nd("notify-2", "codex", "user_input_required"),
        ];
        let s = state_from(&toasts, false);
        assert_eq!(s.mood, "done");
        assert_eq!(s.id.as_deref(), Some("notify-1"));
        assert_eq!(s.source_hwnd, 42);
        // Every mirrored toast goes along, oldest first, so the window can react
        // to the newest arrival.
        assert_eq!(
            s.toasts,
            vec![
                MirroredToast {
                    id: "notify-1".into(),
                    mood: "done"
                },
                MirroredToast {
                    id: "notify-2".into(),
                    mood: "ask"
                },
            ]
        );
        // A toast needs the user, so it wins over a turn still running elsewhere.
        assert_eq!(state_from(&toasts, true).mood, "done");
    }

    #[test]
    fn working_shows_only_while_no_toast_is_up() {
        let s = state_from(&[], true);
        assert_eq!(s.mood, "working");
        assert_eq!(s.id, None);
        // The app's own toasts are not mirrored, so they do not hide it either.
        let internal = [nd("notify-1", "updater", "update_available")];
        assert_eq!(state_from(&internal, true).mood, "working");
    }

    #[test]
    fn working_sessions_end_one_by_one_and_expire() {
        let t0 = Instant::now();
        let mut sessions = WorkingSessions::default();
        assert!(!sessions.any());
        sessions.start("a", t0);
        sessions.start("b", t0 + Duration::from_secs(60));
        sessions.end("a");
        assert!(sessions.any(), "b is still running");
        // Ending a turn that was never started is harmless.
        sessions.end("zzz");
        assert!(sessions.any());

        // Just short of the timeout nothing is dropped.
        let almost = t0 + Duration::from_secs(60) + WORKING_TIMEOUT - Duration::from_secs(1);
        assert!(!sessions.expire(almost));
        assert!(sessions.any());
        assert!(sessions.expire(almost + Duration::from_secs(1)));
        assert!(!sessions.any());
    }

    #[test]
    fn moods_follow_event_kind() {
        assert_eq!(mood_for("task_complete"), "done");
        assert_eq!(mood_for("user_input_required"), "ask");
        assert_eq!(mood_for("error"), "error");
        assert_eq!(mood_for("session_start"), "done");
    }

    #[test]
    fn internal_toasts_are_not_mirrored() {
        let only_internal = state_from(
            &[
                nd("notify-1", "updater", "update_available"),
                nd("notify-2", "watchdog", "error"),
            ],
            false,
        );
        assert_eq!(only_internal.mood, "idle");

        // An update toast nearer the character must not hide the session toast.
        let mixed = state_from(
            &[
                nd("notify-1", "updater", "update_available"),
                nd("notify-2", "claude", "error"),
            ],
            false,
        );
        assert_eq!(mixed.mood, "error");
        assert_eq!(mixed.id.as_deref(), Some("notify-2"));
        assert_eq!(mixed.toasts.len(), 1);
    }

    #[test]
    fn cursor_offset_is_relative_to_the_window_center_in_window_heights() {
        // 200x300 window at (1000, 500): center (1100, 650).
        let rect = (1000, 500, 200, 300);
        assert_eq!(
            cursor_offset(rect, (1100, 650)),
            CursorOffset { x: 0.0, y: 0.0 }
        );
        // One window height to the right, half a height up.
        assert_eq!(
            cursor_offset(rect, (1400, 500)),
            CursorOffset { x: 1.0, y: -0.5 }
        );
        // A degenerate window must not divide by zero.
        assert!(cursor_offset((0, 0, 0, 0), (10, 10)).x.is_finite());
    }

    #[test]
    fn drag_starts_on_a_move_with_the_button_down_and_ends_on_release() {
        let mut drag = DragTracker::default();
        // Moves without the button (the app snapping it to the floor) are no drag.
        assert_eq!(drag.tick(false, (5, 0), false, 300, 0.04), None);
        // Button down over a still window: nothing yet.
        assert_eq!(drag.tick(true, (0, 0), false, 300, 0.04), None);
        // 12px right in 40ms on a 300px window: 1 window height per second.
        let v = drag
            .tick(true, (12, -6), false, 300, 0.04)
            .flatten()
            .unwrap();
        assert!((v.vx - 1.0).abs() < 1e-9 && (v.vy + 0.5).abs() < 1e-9);
        // Held still: one zero, then quiet.
        assert_eq!(
            drag.tick(true, (0, 0), false, 300, 0.04),
            Some(Some(DragVelocity { vx: 0.0, vy: 0.0 }))
        );
        assert_eq!(drag.tick(true, (0, 0), false, 300, 0.04), None);
        assert_eq!(drag.tick(false, (0, 0), false, 300, 0.04), Some(None));
        assert_eq!(drag.tick(false, (0, 0), false, 300, 0.04), None);
    }

    #[test]
    fn a_resize_under_the_button_is_not_a_drag() {
        let mut drag = DragTracker::default();
        assert_eq!(drag.tick(true, (0, -40), true, 340, 0.04), None);
        assert_eq!(drag.tick(false, (0, 0), false, 340, 0.04), None);
    }

    #[test]
    fn mask_parse_rejects_bad_shapes() {
        assert!(HitMask::parse(2, 2, "0110").is_some());
        assert!(HitMask::parse(2, 2, "011").is_none());
        assert!(HitMask::parse(0, 2, "").is_none());
        assert!(HitMask::parse(1000, 1000, "").is_none());
    }

    #[test]
    fn mask_hit_maps_cursor_proportionally() {
        // 2x2 grid, only the bottom-right cell opaque, on a 200x400 window at (100, 50).
        let mask = HitMask::parse(2, 2, "0001").unwrap();
        let rect = (100, 50, 200, 400);
        assert!(mask.hit(rect, (250, 300)));
        assert!(!mask.hit(rect, (150, 300))); // bottom-left
        assert!(!mask.hit(rect, (250, 100))); // top-right
        assert!(mask.hit(rect, (200, 250))); // first pixel of the cell
        assert!(mask.hit(rect, (299, 449))); // last pixel of the window
    }

    #[test]
    fn mask_insets_come_from_the_frontend_and_are_made_safe() {
        let mask = HitMask::parse(2, 2, "0110").unwrap();
        assert_eq!((mask.top_inset(), mask.bottom_inset()), (0.0, 0.0));
        let mask = mask.with_insets(0.205, 0.049);
        assert_eq!((mask.top_inset(), mask.bottom_inset()), (0.205, 0.049));
        // Garbage must not turn into a window flung off the screen.
        let mask = mask.with_insets(f64::NAN, -3.0);
        assert_eq!((mask.top_inset(), mask.bottom_inset()), (0.0, 0.0));
        assert_eq!(mask.with_insets(7.0, 0.0).top_inset(), 0.9);
    }

    #[test]
    fn resizing_keeps_the_feet_in_place() {
        // 200x300 window at (1000, 500), feet 30px above its bottom: (1100, 770).
        let rect = (1000, 500, 200, 300);
        // Doubled: centered on the same x, feet still at y 770 (60px gap now).
        assert_eq!(resized_position(rect, (400, 600), 0.1, 0.1), (900, 230));
        // Halved.
        assert_eq!(resized_position(rect, (100, 150), 0.1, 0.1), (1050, 635));
        // Without an outline yet the window bottom is the anchor.
        assert_eq!(resized_position(rect, (400, 600), 0.0, 0.0), (900, 200));
        // Widened for a 3D model whose drawing reaches the window bottom: same
        // height, feet still at 770, so the window drops by the old 30px gap.
        assert_eq!(resized_position(rect, (570, 300), 0.1, 0.0), (815, 470));
    }

    #[test]
    fn window_size_follows_scale_shape_and_display_scale() {
        assert_eq!(window_size(1.0, DEFAULT_ASPECT, 1.0), (200, 300));
        assert_eq!(window_size(1.0, 1.9, 1.0), (570, 300));
        assert_eq!(window_size(1.5, 1.0, 1.25), (563, 563));
    }

    #[test]
    fn fixed_insets_win_over_the_mask() {
        let mut rt = Runtime {
            hwnd: 0,
            generation: 0,
            mask: Some(HitMask::parse(1, 1, "1").unwrap().with_insets(0.4, 0.2)),
            tracks_cursor: false,
            aspect: DEFAULT_ASPECT,
            fixed_insets: None,
            outline_stale: false,
        };
        assert_eq!(rt.insets(), (0.4, 0.2));
        rt.fixed_insets = Some((0.05, 0.0));
        assert_eq!(rt.insets(), (0.05, 0.0));
        rt.reset_layout();
        assert_eq!(rt.insets(), (0.0, 0.0));
        assert_eq!(rt.aspect, DEFAULT_ASPECT);
    }

    #[test]
    fn only_a_new_outline_restacks_toasts() {
        let mask = |cols: usize, top: f64| {
            HitMask::parse(cols, 1, &"1".repeat(cols)).map(|m| m.with_insets(top, 0.0))
        };
        let mut rt = Runtime {
            hwnd: 0,
            generation: 0,
            mask: None,
            tracks_cursor: false,
            aspect: DEFAULT_ASPECT,
            fixed_insets: None,
            outline_stale: false,
        };
        // The first mask of a window tells where the head is.
        assert!(rt.replace_mask(mask(2, 0.1)));
        // Another pose of the same drawing: the stack stays put.
        assert!(!rt.replace_mask(mask(2, 0.3)));

        // A 2D character replaced it. The mask on hand was the old one's, so
        // the next one restacks, once.
        rt.set_shape(DEFAULT_ASPECT, None);
        assert!(rt.replace_mask(mask(2, 0.2)));
        assert_eq!(rt.insets(), (0.2, 0.0));
        assert!(!rt.replace_mask(mask(2, 0.25)));

        // A mask measured before the resize to the new shape landed uses the
        // marker up; the one measured after it has a different grid.
        rt.set_shape(1.0, None);
        assert!(rt.replace_mask(mask(2, 0.4)));
        assert!(rt.replace_mask(mask(3, 0.1)));

        // A rejected mask moves nothing and leaves the marker for the next.
        rt.set_shape(1.0, None);
        assert!(!rt.replace_mask(None));
        assert!(rt.replace_mask(mask(3, 0.1)));

        // A 3D model fixes its insets: no mask restacks, not even the first
        // after it replaced the 2D character.
        rt.set_shape(1.9, Some((0.05, 0.0)));
        assert!(!rt.replace_mask(mask(4, 0.3)));
        assert!(!rt.replace_mask(mask(4, 0.5)));
        assert_eq!(rt.insets(), (0.05, 0.0));
    }

    #[test]
    fn rest_position_lets_the_feet_reach_the_floor() {
        let area = (0.0, 0.0, 1920.0, 1032.0);
        let size = (200, 300);
        // 14px of empty space under the feet. Standing with the window bottom on
        // the work-area edge (the old clamp) leaves the feet 14px in the air: the
        // window is lowered so the feet touch.
        let gaps = (0, 14);
        assert_eq!(rest_position((1300, 732), size, area, gaps), (1300, 746));
        // Dropped a little above the floor, or pushed below it: settles on it.
        assert_eq!(rest_position((1300, 725), size, area, gaps), (1300, 746));
        assert_eq!(rest_position((1300, 900), size, area, gaps), (1300, 746));
        // Well above the floor it stays where it was put.
        assert_eq!(rest_position((1300, 400), size, area, gaps), (1300, 400));
        // The top edge keeps a drawing that reaches the window top in; the sides
        // only keep the window's center on screen, so it may hang half over them.
        assert_eq!(rest_position((-50, -20), size, area, gaps), (-50, 0));
        assert_eq!(rest_position((1850, 400), size, area, gaps), (1820, 400));
        assert_eq!(rest_position((-500, 400), size, area, gaps), (-100, 400));
        // A window flung far off (the off-screen position Windows gives a
        // hidden window) comes back instead of staying lost.
        assert_eq!(rest_position((-32000, 400), size, area, gaps), (-100, 400));
    }

    #[test]
    fn rest_position_lets_the_head_reach_the_screen_top() {
        let area = (0.0, 0.0, 1920.0, 1032.0);
        let size = (200, 300);
        // 60px of empty space above the head: pushed up, the window hangs that
        // far over the top so the head touches it, and no further.
        assert_eq!(rest_position((800, -200), size, area, (60, 14)), (800, -60));
        // Opened at a saved spot, the whole window was clamped in: the head
        // goes back up. Dropped with the head just under the top: same.
        assert_eq!(rest_position((800, 0), size, area, (60, 14)), (800, -60));
        assert_eq!(rest_position((800, -40), size, area, (60, 14)), (800, -60));
        // Well below the top it stays where it was put.
        assert_eq!(rest_position((800, 100), size, area, (60, 14)), (800, 100));
        // A drawing that reaches the window top, less the floating room: the
        // window itself stays that far below the screen top.
        assert_eq!(rest_position((800, -50), size, area, (-4, 14)), (800, 4));
    }

    #[test]
    fn mask_hit_outside_window_is_false() {
        let mask = HitMask::parse(1, 1, "1").unwrap();
        let rect = (100, 50, 200, 400);
        assert!(!mask.hit(rect, (99, 100)));
        assert!(!mask.hit(rect, (300, 100)));
        assert!(!mask.hit(rect, (150, 450)));
        assert!(!mask.hit((0, 0, 0, 0), (0, 0)));
    }

    #[test]
    fn default_position_takes_the_side_opposite_the_toasts() {
        let wa = (0.0, 0.0, 1920.0, 1040.0);
        let size = (200, 300);
        assert_eq!(default_position(wa, size, "bottom_right"), (16, 740));
        assert_eq!(default_position(wa, size, "top_right"), (16, 740));
        assert_eq!(default_position(wa, size, "bottom_left"), (1704, 740));
        // Secondary monitor to the left of the primary.
        let left = (-1920.0, 0.0, 1920.0, 1080.0);
        assert_eq!(default_position(left, size, "bottom_right"), (-1904, 780));
    }

    #[test]
    fn clamp_keeps_the_whole_window_in_the_work_area() {
        let area = (0.0, 0.0, 1920.0, 1032.0);
        let size = (200, 300);
        // Already inside: untouched.
        assert_eq!(clamp_into((1500, 500), size, area), (1500, 500));
        // Dropped behind the taskbar (the case that made it unreachable).
        assert_eq!(clamp_into((1394, 1044), size, area), (1394, 732));
        // Past each other edge.
        assert_eq!(clamp_into((-80, -40), size, area), (0, 0));
        assert_eq!(clamp_into((1850, 500), size, area), (1720, 500));
        // A second monitor to the right with its own origin.
        let right = (1920.0, 0.0, 1280.0, 1024.0);
        assert_eq!(clamp_into((3150, 900), size, right), (3000, 724));
    }

    #[test]
    fn clamp_of_an_oversized_window_keeps_its_top_left_in() {
        assert_eq!(
            clamp_into((50, 50), (400, 600), (0.0, 0.0, 300.0, 300.0)),
            (0, 0)
        );
    }
}
