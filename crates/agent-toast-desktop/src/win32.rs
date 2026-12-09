use log::debug;
use std::sync::{Arc, Mutex};

/// (hwnd, pid) pair identifying a window candidate.
pub type WindowCandidate = (isize, u32);

#[cfg(windows)]
use windows::core::BOOL;
use windows::Win32::Devices::Display::{
    DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QueryDisplayConfig,
    DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
    DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SOURCE_DEVICE_NAME,
    DISPLAYCONFIG_TARGET_DEVICE_NAME, QDC_ONLY_ACTIVE_PATHS,
};
use windows::Win32::Foundation::RECT;
#[cfg(windows)]
use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW,
};
#[cfg(windows)]
use windows::Win32::System::Console::{AttachConsole, FreeConsole, GetConsoleWindow};
#[cfg(windows)]
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
#[cfg(windows)]
use windows::Win32::UI::Accessibility::SetWinEventHook;
#[cfg(windows)]
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP,
    VK_MENU,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, EnumWindows, GetAncestor, GetCursorPos, GetForegroundWindow, GetMessageW,
    GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible,
    SetForegroundWindow, ShowWindow, SystemParametersInfoW, EVENT_SYSTEM_FOREGROUND, GA_ROOT, MSG,
    SPI_GETWORKAREA, SW_RESTORE, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS,
};

/// Walk up the process tree from `start_pid`, collecting all ancestor PIDs.
/// Returns vec including start_pid itself.
#[cfg(windows)]
pub fn get_process_tree(start_pid: u32) -> Vec<u32> {
    let mut tree = vec![start_pid];
    let mut current = start_pid;

    let Ok(snapshot) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
        return tree;
    };

    const BLOCKED_EXES: &[&str] = &[
        "explorer.exe",
        "winlogon.exe",
        "csrss.exe",
        "services.exe",
        "svchost.exe",
    ];

    // Build a pid -> (parent_pid, exe_name) map
    let mut entries: Vec<(u32, u32, String)> = Vec::new();
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };

    unsafe {
        if Process32FirstW(snapshot, &mut entry).is_ok() {
            let exe = String::from_utf16_lossy(
                &entry.szExeFile[..entry
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.szExeFile.len())],
            );
            entries.push((entry.th32ProcessID, entry.th32ParentProcessID, exe));
            while Process32NextW(snapshot, &mut entry).is_ok() {
                let exe = String::from_utf16_lossy(
                    &entry.szExeFile[..entry
                        .szExeFile
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(entry.szExeFile.len())],
                );
                entries.push((entry.th32ProcessID, entry.th32ParentProcessID, exe));
            }
        }
    }

    // Walk up parent chain, stop at blocked shell/system processes
    for _ in 0..20 {
        if let Some((_, parent, _)) = entries.iter().find(|(pid, _, _)| *pid == current) {
            if *parent == 0 || *parent == current {
                break;
            }
            // Check if parent is a blocked process
            if let Some((_, _, ref parent_exe)) = entries.iter().find(|(pid, _, _)| *pid == *parent)
            {
                let parent_lower = parent_exe.to_lowercase();
                if BLOCKED_EXES.iter().any(|b| parent_lower == *b) {
                    debug!(
                        "get_process_tree: stopped at blocked process '{}' (pid={})",
                        parent_exe, parent
                    );
                    break;
                }
            }
            tree.push(*parent);
            current = *parent;
        } else {
            break;
        }
    }

    debug!("get_process_tree: start_pid={}, tree={:?}", start_pid, tree);

    tree
}

/// Score how well a window title matches the hint.
///
/// Returns 0 if no match; higher = better.
/// VS Code titles like "file.ts - folder - Visual Studio Code" must NOT match a hint
/// of "studio" via the "Visual Studio Code" suffix — only the folder segment counts.
///
/// Strategy: split by " - ", drop the last segment (typically app name), and prefer
/// matches in the remaining "content" segments. Exact segment match > word-boundary
/// match > substring. Substring in the dropped suffix only counts as a last-resort
/// score of 1, so any real folder match outranks it.
pub fn score_title_match(title: &str, hint: &str) -> u32 {
    let hint_lower = hint.to_lowercase();
    if hint_lower.is_empty() {
        return 0;
    }
    let title_lower = normalize_separators(&title.to_lowercase());
    let segments: Vec<&str> = title_lower.split(" - ").collect();
    let content_segments: &[&str] = if segments.len() > 1 {
        &segments[..segments.len() - 1]
    } else {
        &segments[..]
    };

    if content_segments.iter().any(|s| s.trim() == hint_lower) {
        return 100;
    }
    if content_segments
        .iter()
        .any(|s| contains_word(s, &hint_lower))
    {
        return 50;
    }
    if content_segments.iter().any(|s| s.contains(&hint_lower)) {
        return 10;
    }
    if title_lower.contains(&hint_lower) {
        return 1;
    }
    0
}

/// Rewrite title separators to the plain `" - "` that segment splitting expects.
///
/// VS Code and most Win32 apps use a hyphen, but JetBrains IDEs use an en dash
/// (`api – Foo.java [api]`). Without this the whole IntelliJ title stays one
/// segment, so the project name never gets an exact-segment match.
fn normalize_separators(title: &str) -> String {
    title.replace(" – ", " - ").replace(" — ", " - ")
}

/// True if `needle` appears in `haystack` flanked by non-alphanumeric (or string edge)
/// characters on both sides. Treats `_` and `-` differently: `-` is a boundary,
/// `_` is not (so `my_studio` does not match `studio`, but `my-studio` does).
fn contains_word(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() || haystack.len() < needle.len() {
        return false;
    }
    let hb = haystack.as_bytes();
    let nb = needle.as_bytes();
    let is_word_byte = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || (b & 0x80) != 0;
    for i in 0..=hb.len() - nb.len() {
        if &hb[i..i + nb.len()] != nb {
            continue;
        }
        let before_ok = i == 0 || !is_word_byte(hb[i - 1]);
        let after_idx = i + nb.len();
        let after_ok = after_idx >= hb.len() || !is_word_byte(hb[after_idx]);
        if before_ok && after_ok {
            return true;
        }
    }
    false
}

/// Pick the source window from `titled` (candidate paired with its window
/// title, in z-order) using every hint in `title_hints`, falling back to
/// process-tree distance when no title matches.
///
/// Split out of `find_source_window` so the selection rules can be tested
/// without Win32.
pub fn select_source_window(
    titled: &[(WindowCandidate, String)],
    title_hints: &[&str],
    process_tree: &[u32],
) -> Option<WindowCandidate> {
    // A window scores as its best hint; highest score wins, ties keep the
    // first (top of z-order). Empty hints score 0, so they drop out on their own.
    let mut best: Option<(u32, WindowCandidate)> = None;
    for (candidate, title) in titled {
        let score = title_hints
            .iter()
            .map(|hint| score_title_match(title, hint))
            .max()
            .unwrap_or(0);
        if score == 0 {
            continue;
        }
        if best.map(|(s, _)| score > s).unwrap_or(true) {
            best = Some((score, *candidate));
        }
    }

    best.map(|(_, c)| c).or_else(|| {
        // Nothing matched: fall back to the PID closest to the start of the
        // process tree (child-first). Note that windows sharing one PID — every
        // frame of a JetBrains IDE does — tie here and collapse to z-order,
        // which is why the title hints above have to carry the real work.
        titled
            .iter()
            .map(|(c, _)| c)
            .min_by_key(|(_, pid)| {
                process_tree
                    .iter()
                    .position(|p| p == pid)
                    .unwrap_or(usize::MAX)
            })
            .copied()
    })
}

/// Find the best visible window owned by any PID in the process tree.
/// Windows whose title matches any of `title_hints` win (see
/// `score_title_match`); otherwise PIDs closer to the start PID (child-first)
/// win, then z-order.
/// Returns (all_candidates, best_match).
#[cfg(windows)]
pub fn find_source_window(
    process_tree: &[u32],
    title_hints: &[&str],
) -> (Vec<WindowCandidate>, Option<WindowCandidate>) {
    let candidates: Arc<Mutex<Vec<(isize, u32)>>> = Arc::new(Mutex::new(Vec::new()));
    let tree: Vec<u32> = process_tree.to_vec();
    let candidates_clone = candidates.clone();

    unsafe {
        let _ = EnumWindows(
            Some(enum_windows_callback),
            LPARAM(&(tree.clone(), candidates_clone) as *const _ as isize),
        );
    }

    let candidates = candidates.lock().unwrap();

    let titled: Vec<(WindowCandidate, String)> = candidates
        .iter()
        .map(|c| (*c, get_window_title(c.0)))
        .collect();
    let best = select_source_window(&titled, title_hints, process_tree);
    (candidates.clone(), best)
}

#[cfg(windows)]
unsafe extern "system" fn enum_windows_callback(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let data = &*(lparam.0 as *const (Vec<u32>, Arc<Mutex<Vec<(isize, u32)>>>));
    let (tree, candidates) = data;

    if IsWindowVisible(hwnd).as_bool() {
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if tree.contains(&pid) {
            let mut lock = candidates.lock().unwrap();
            lock.push((hwnd.0 as isize, pid));
        }
    }
    BOOL(1) // continue all
}

/// Get window title text
#[cfg(windows)]
pub fn get_window_title(hwnd: isize) -> String {
    let hwnd = HWND(hwnd as *mut _);
    let mut buf = [0u16; 512];
    let len = unsafe { GetWindowTextW(hwnd, &mut buf) } as usize;
    String::from_utf16_lossy(&buf[..len])
}

/// Get the PID that owns a given HWND. Returns 0 if invalid.
#[cfg(windows)]
pub fn get_window_pid(hwnd: isize) -> u32 {
    if hwnd == 0 {
        return 0;
    }
    let hwnd = HWND(hwnd as *mut _);
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    pid
}

#[cfg(not(windows))]
pub fn get_window_pid(_hwnd: isize) -> u32 {
    0
}

/// Get the root ancestor (top-level) window of a given HWND.
/// XAML child windows (e.g., Windows Terminal internals) resolve to the main window.
/// A top-level window returns itself.
#[cfg(windows)]
pub fn get_root_hwnd(hwnd: isize) -> isize {
    if hwnd == 0 {
        return 0;
    }
    let root = unsafe { GetAncestor(HWND(hwnd as *mut _), GA_ROOT) };
    if root.0.is_null() {
        hwnd
    } else {
        root.0 as isize
    }
}

#[cfg(not(windows))]
pub fn get_root_hwnd(hwnd: isize) -> isize {
    hwnd
}

/// Find the actual terminal window when the source window is a hidden conhost.
/// On Windows 11 with Windows Terminal as default terminal, the shell process tree
/// does NOT include WindowsTerminal.exe (they communicate via ConPTY, not parent-child).
///
/// Strategy:
/// 1. Try AttachConsole + GetConsoleWindow (works for legacy conhost)
/// 2. Fall back to scanning for WindowsTerminal.exe visible windows
///    (EnumWindows returns z-order, so the topmost/most-recent WT window comes first)
#[cfg(windows)]
pub fn find_console_window(pid: u32, exclude_hwnd: isize) -> Option<isize> {
    if pid == 0 {
        return None;
    }

    // Strategy 1: Console API
    unsafe {
        if AttachConsole(pid).is_ok() {
            let console_hwnd = GetConsoleWindow();
            let _ = FreeConsole();
            if !console_hwnd.0.is_null() {
                let hwnd_val = console_hwnd.0 as isize;
                if hwnd_val != exclude_hwnd && IsWindowVisible(console_hwnd).as_bool() {
                    let title = get_window_title(hwnd_val);
                    debug!(
                        "find_console_window: Console API found hwnd={}, title={:?}",
                        hwnd_val, title
                    );
                    return Some(hwnd_val);
                }
            }
        }
    }

    // Strategy 2: Find WindowsTerminal.exe windows directly
    find_windows_terminal_window()
}

/// Scan for visible WindowsTerminal.exe windows.
/// Returns the first (topmost in z-order) visible window with a non-empty title.
#[cfg(windows)]
fn find_windows_terminal_window() -> Option<isize> {
    // Step 1: Find all WindowsTerminal.exe PIDs
    let Ok(snapshot) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
        return None;
    };

    let mut wt_pids: Vec<u32> = Vec::new();
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };

    unsafe {
        if Process32FirstW(snapshot, &mut entry).is_ok() {
            loop {
                let exe = String::from_utf16_lossy(
                    &entry.szExeFile[..entry
                        .szExeFile
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(entry.szExeFile.len())],
                );
                if exe.eq_ignore_ascii_case("WindowsTerminal.exe") {
                    wt_pids.push(entry.th32ProcessID);
                }
                if Process32NextW(snapshot, &mut entry).is_err() {
                    break;
                }
            }
        }
    }

    if wt_pids.is_empty() {
        debug!("find_windows_terminal_window: no WindowsTerminal.exe processes found");
        return None;
    }

    debug!(
        "find_windows_terminal_window: found WindowsTerminal.exe PIDs: {:?}",
        wt_pids
    );

    let found = find_visible_window_for_pids(&wt_pids);
    if let Some(hwnd) = found {
        let title = get_window_title(hwnd);
        debug!(
            "find_windows_terminal_window: found hwnd={}, title={:?}",
            hwnd, title
        );
    }
    found
}

/// First visible window with a non-empty title owned by any of `pids`.
///
/// `EnumWindows` walks z-order, so the topmost (most recently used) window of
/// a multi-window app comes first. Used for app hosts that own their window in
/// a process outside the notifying session's parent chain: Windows Terminal
/// (ConPTY) and Orca (detached terminal daemon).
#[cfg(windows)]
pub fn find_visible_window_for_pids(pids: &[u32]) -> Option<isize> {
    if pids.is_empty() {
        return None;
    }
    let result: Arc<Mutex<Option<isize>>> = Arc::new(Mutex::new(None));
    let payload = (pids.to_vec(), result.clone());

    unsafe {
        let _ = EnumWindows(
            Some(enum_pid_windows_callback),
            LPARAM(&payload as *const _ as isize),
        );
    }

    let found = *result.lock().unwrap();
    found
}

#[cfg(windows)]
unsafe extern "system" fn enum_pid_windows_callback(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let data = &*(lparam.0 as *const (Vec<u32>, Arc<Mutex<Option<isize>>>));
    let (pids, result) = data;

    if IsWindowVisible(hwnd).as_bool() {
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pids.contains(&pid) {
            // Check non-empty title (skip hidden/helper windows)
            let title = get_window_title(hwnd.0 as isize);
            if !title.is_empty() {
                let mut lock = result.lock().unwrap();
                if lock.is_none() {
                    *lock = Some(hwnd.0 as isize);
                    return BOOL(0); // Stop enumeration — first (topmost) match is best
                }
            }
        }
    }
    BOOL(1) // Continue
}

#[cfg(not(windows))]
pub fn find_console_window(_pid: u32, _exclude_hwnd: isize) -> Option<isize> {
    None
}

/// Check if the given HWND is currently the foreground window.
#[cfg(windows)]
pub fn is_hwnd_focused(hwnd: isize) -> bool {
    if hwnd == 0 {
        return false;
    }
    let fg = unsafe { GetForegroundWindow() };
    if fg.0.is_null() {
        return false;
    }
    fg.0 as isize == hwnd
}

/// Bring the source window to foreground.
#[cfg(windows)]
pub fn activate_window(hwnd: isize) {
    debug!("activate_window: hwnd={}", hwnd);
    if hwnd == 0 {
        debug!("activate_window: hwnd is 0, skipping");
        return;
    }
    let hwnd = HWND(hwnd as *mut _);
    unsafe {
        if !IsWindow(Some(hwnd)).as_bool() {
            return;
        }
        // Simulate Alt key press/release to bypass focus stealing prevention
        let inputs = [
            INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VK_MENU,
                        wScan: 0,
                        dwFlags: KEYBD_EVENT_FLAGS(0),
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            },
            INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VK_MENU,
                        wScan: 0,
                        dwFlags: KEYEVENTF_KEYUP,
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            },
        ];
        SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
        // Only restore if minimized, to preserve maximized state
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        let _ = SetForegroundWindow(hwnd);
    }
}

/// Start foreground change listener using SetWinEventHook.
/// Calls `on_foreground_change(hwnd)` whenever the foreground window changes.
/// Must be called from a dedicated thread (spawns its own message loop).
#[cfg(windows)]
pub fn start_foreground_listener(on_foreground_change: impl Fn(isize) + Send + 'static) {
    use std::sync::mpsc;

    let (tx, rx) = mpsc::channel::<isize>();

    // Thread 1: message loop with SetWinEventHook
    std::thread::spawn(move || {
        // Store sender in thread-local for the callback
        FOREGROUND_TX.with(|cell| {
            *cell.borrow_mut() = Some(tx);
        });

        let _hook = unsafe {
            SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                None,
                Some(foreground_event_callback),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            )
        };

        // Run message loop (required for out-of-context hooks)
        let mut msg = MSG::default();
        unsafe {
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                DispatchMessageW(&msg);
            }
        }
    });

    // Thread 2: receive HWND changes and invoke callback
    std::thread::spawn(move || {
        crate::watchdog::register(crate::watchdog::Thread::Foreground);
        while let Ok(hwnd) = rx.recv() {
            on_foreground_change(hwnd);
        }
    });
}

thread_local! {
    static FOREGROUND_TX: std::cell::RefCell<Option<std::sync::mpsc::Sender<isize>>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(windows)]
unsafe extern "system" fn foreground_event_callback(
    _hook: windows::Win32::UI::Accessibility::HWINEVENTHOOK,
    _event: u32,
    hwnd: HWND,
    _id_object: i32,
    _id_child: i32,
    _id_event_thread: u32,
    _event_time: u32,
) {
    FOREGROUND_TX.with(|cell| {
        if let Some(tx) = cell.borrow().as_ref() {
            let _ = tx.send(hwnd.0 as isize);
        }
    });
}

#[cfg(not(windows))]
pub fn start_foreground_listener(_on_foreground_change: impl Fn(isize) + Send + 'static) {}

/// Get work area (screen minus taskbar) in physical pixels: (x, y, width, height)
#[cfg(windows)]
pub fn get_work_area() -> (f64, f64, f64, f64) {
    let mut rect = RECT::default();
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(&mut rect as *mut _ as *mut _),
            Default::default(),
        )
    };
    if ok.is_ok() {
        (
            rect.left as f64,
            rect.top as f64,
            (rect.right - rect.left) as f64,
            (rect.bottom - rect.top) as f64,
        )
    } else {
        (0.0, 0.0, 1920.0, 1080.0)
    }
}

/// Cursor position in physical screen pixels.
#[cfg(windows)]
pub fn cursor_pos() -> Option<(i32, i32)> {
    let mut pt = windows::Win32::Foundation::POINT::default();
    unsafe { GetCursorPos(&mut pt) }.ok()?;
    Some((pt.x, pt.y))
}

/// Window bounds in physical screen pixels: (x, y, width, height).
/// `None` once the window is gone. Unlike Tauri's position getters this never
/// round-trips through the main thread, so a worker can call it in a loop.
#[cfg(windows)]
pub fn window_rect(hwnd: isize) -> Option<(i32, i32, i32, i32)> {
    let mut rect = RECT::default();
    unsafe { GetWindowRect(HWND(hwnd as *mut _), &mut rect) }.ok()?;
    Some((
        rect.left,
        rect.top,
        rect.right - rect.left,
        rect.bottom - rect.top,
    ))
}

/// Display scale of the monitor a window is on (1.0 = 96 DPI).
#[cfg(windows)]
pub fn window_scale(hwnd: isize) -> f64 {
    let dpi = unsafe { windows::Win32::UI::HiDpi::GetDpiForWindow(HWND(hwnd as *mut _)) };
    if dpi == 0 {
        1.0
    } else {
        dpi as f64 / 96.0
    }
}

/// Work area of the monitor a window is on, physical pixels: (x, y, width, height).
#[cfg(windows)]
pub fn window_work_area(hwnd: isize) -> Option<(f64, f64, f64, f64)> {
    use windows::Win32::Graphics::Gdi::{MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
    let monitor = unsafe { MonitorFromWindow(HWND(hwnd as *mut _), MONITOR_DEFAULTTONEAREST) };
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
        return None;
    }
    let rc = info.rcWork;
    Some((
        rc.left as f64,
        rc.top as f64,
        (rc.right - rc.left) as f64,
        (rc.bottom - rc.top) as f64,
    ))
}

/// Another process's window that sits above `hwnd` in the z-order and overlaps it.
#[derive(Debug, Clone, PartialEq)]
pub struct CoveringWindow {
    pub exe: String,
    pub class: String,
    pub title: String,
    pub rect: (i32, i32, i32, i32),
    pub topmost: bool,
}

/// Visible windows of other processes above `hwnd` that overlap it, nearest
/// first. The taskbar is left out: the mate rests right above it and the
/// shell keeps the taskbar on top on its own.
#[cfg(windows)]
pub fn windows_covering(hwnd: isize) -> Vec<CoveringWindow> {
    use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetClassNameW, GetWindow, GetWindowLongW, GWL_EXSTYLE, GW_HWNDPREV, WS_EX_TOPMOST,
    };
    let Some(me) = window_rect(hwnd) else {
        return Vec::new();
    };
    let overlaps = |r: (i32, i32, i32, i32)| {
        r.0 < me.0 + me.2 && me.0 < r.0 + r.2 && r.1 < me.1 + me.3 && me.1 < r.1 + r.3
    };
    let own = std::process::id();
    let mut found = Vec::new();
    let mut current = HWND(hwnd as *mut _);
    unsafe {
        while let Ok(prev) = GetWindow(current, GW_HWNDPREV) {
            if prev.0.is_null() {
                break;
            }
            current = prev;
            if !IsWindowVisible(prev).as_bool() || IsIconic(prev).as_bool() {
                continue;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(prev, Some(&mut pid));
            if pid == own {
                continue;
            }
            let mut cloaked = 0u32;
            let _ = DwmGetWindowAttribute(
                prev,
                DWMWA_CLOAKED,
                &mut cloaked as *mut _ as *mut _,
                std::mem::size_of::<u32>() as u32,
            );
            if cloaked != 0 {
                continue;
            }
            let Some(rect) = window_rect(prev.0 as isize).filter(|r| overlaps(*r)) else {
                continue;
            };
            let mut class = [0u16; 128];
            let len = GetClassNameW(prev, &mut class) as usize;
            let class = String::from_utf16_lossy(&class[..len]);
            if matches!(class.as_str(), "Shell_TrayWnd" | "Shell_SecondaryTrayWnd") {
                continue;
            }
            let mut title = [0u16; 128];
            let len = GetWindowTextW(prev, &mut title) as usize;
            found.push(CoveringWindow {
                exe: process_exe_name(pid).unwrap_or_else(|| format!("pid {pid}")),
                class,
                title: String::from_utf16_lossy(&title[..len]),
                rect,
                topmost: GetWindowLongW(prev, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0,
            });
        }
    }
    found
}

/// File name of a process's executable, e.g. `Orca.exe`.
#[cfg(windows)]
fn process_exe_name(pid: u32) -> Option<String> {
    use windows::core::PWSTR;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 260];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        );
        let _ = CloseHandle(handle);
        ok.ok()?;
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        path.rsplit('\\').next().map(str::to_string)
    }
}

#[cfg(not(windows))]
pub fn windows_covering(_hwnd: isize) -> Vec<CoveringWindow> {
    Vec::new()
}

/// Whether the primary mouse button is held right now.
#[cfg(windows)]
pub fn left_button_down() -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON};
    // The high bit is set while the key is down.
    unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) < 0 }
}

#[cfg(not(windows))]
pub fn left_button_down() -> bool {
    false
}

/// Clear tao's "OS drag in progress" flag on `hwnd`.
///
/// tao's `drag_window` sets that flag before posting `WM_NCLBUTTONDOWN` and
/// clears it only on `WM_EXITSIZEMOVE`. When the move loop never opens (the
/// button was already up by the time the main thread got to the message),
/// the flag stays set and every later `startDragging` is silently dropped.
/// Posting `WM_EXITSIZEMOVE` is what tao waits for; when no drag is stuck its
/// handler does nothing.
#[cfg(windows)]
pub fn end_os_drag(hwnd: isize) {
    use windows::Win32::Foundation::WPARAM;
    use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_EXITSIZEMOVE};
    let _ = unsafe {
        PostMessageW(
            Some(HWND(hwnd as *mut _)),
            WM_EXITSIZEMOVE,
            WPARAM(0),
            LPARAM(0),
        )
    };
}

#[cfg(not(windows))]
pub fn end_os_drag(_hwnd: isize) {}

#[cfg(not(windows))]
pub fn window_scale(_hwnd: isize) -> f64 {
    1.0
}

#[cfg(not(windows))]
pub fn window_work_area(_hwnd: isize) -> Option<(f64, f64, f64, f64)> {
    None
}

#[cfg(not(windows))]
pub fn cursor_pos() -> Option<(i32, i32)> {
    None
}

#[cfg(not(windows))]
pub fn window_rect(_hwnd: isize) -> Option<(i32, i32, i32, i32)> {
    None
}

/// Monitor information for multi-monitor support
#[derive(Debug, Clone, serde::Serialize)]
pub struct MonitorInfo {
    pub name: String,
    pub work_area: (f64, f64, f64, f64), // (x, y, w, h) physical pixels
    pub is_primary: bool,
}

/// Enumerate all monitors, primary first
#[cfg(windows)]
pub fn get_monitor_list() -> Vec<MonitorInfo> {
    let monitors: Arc<Mutex<Vec<MonitorInfo>>> = Arc::new(Mutex::new(Vec::new()));
    let monitors_clone = monitors.clone();

    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(enum_monitors_callback),
            LPARAM(&monitors_clone as *const _ as isize),
        );
    }

    let mut list = monitors.lock().unwrap().clone();

    // QueryDisplayConfig으로 GDI device name → friendly name 맵 구축
    let friendly_map = get_friendly_monitor_names();
    for m in &mut list {
        if let Some(friendly) = friendly_map.get(&m.name) {
            m.name = friendly.clone();
        }
    }

    // Sort: primary first, then by name
    list.sort_by(|a, b| b.is_primary.cmp(&a.is_primary).then(a.name.cmp(&b.name)));
    list
}

/// QueryDisplayConfig API로 GDI 디바이스 이름 → 모니터 실제 이름 맵 생성
#[cfg(windows)]
fn get_friendly_monitor_names() -> std::collections::HashMap<String, String> {
    use std::collections::HashMap;
    let mut map = HashMap::new();

    unsafe {
        let mut num_paths: u32 = 0;
        let mut num_modes: u32 = 0;
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut num_paths, &mut num_modes)
            != windows::Win32::Foundation::WIN32_ERROR(0)
        {
            return map;
        }

        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); num_paths as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); num_modes as usize];

        if QueryDisplayConfig(
            QDC_ONLY_ACTIVE_PATHS,
            &mut num_paths,
            paths.as_mut_ptr(),
            &mut num_modes,
            modes.as_mut_ptr(),
            None,
        ) != windows::Win32::Foundation::WIN32_ERROR(0)
        {
            return map;
        }
        paths.truncate(num_paths as usize);

        for path in &paths {
            // Get target friendly name
            let mut target_name = DISPLAYCONFIG_TARGET_DEVICE_NAME::default();
            target_name.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME;
            target_name.header.size =
                std::mem::size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32;
            target_name.header.adapterId = path.targetInfo.adapterId;
            target_name.header.id = path.targetInfo.id;

            if DisplayConfigGetDeviceInfo(&mut target_name.header) != 0i32 {
                continue;
            }

            let friendly = {
                let raw = &target_name.monitorFriendlyDeviceName;
                let len = raw.iter().position(|&c| c == 0).unwrap_or(raw.len());
                String::from_utf16_lossy(&raw[..len])
            };

            if friendly.is_empty() {
                continue;
            }

            // Get source GDI device name (e.g. "\\.\DISPLAY1")
            let mut source_name = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
            source_name.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
            source_name.header.size =
                std::mem::size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32;
            source_name.header.adapterId = path.sourceInfo.adapterId;
            source_name.header.id = path.sourceInfo.id;

            if DisplayConfigGetDeviceInfo(&mut source_name.header) != 0i32 {
                continue;
            }

            let gdi_name = {
                let raw = &source_name.viewGdiDeviceName;
                let len = raw.iter().position(|&c| c == 0).unwrap_or(raw.len());
                String::from_utf16_lossy(&raw[..len])
            };

            map.insert(gdi_name, friendly);
        }
    }

    map
}

#[cfg(windows)]
unsafe extern "system" fn enum_monitors_callback(
    hmonitor: HMONITOR,
    _hdc: HDC,
    _lprc: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    let monitors = &*(lparam.0 as *const Arc<Mutex<Vec<MonitorInfo>>>);

    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;

    if GetMonitorInfoW(hmonitor, &mut info as *mut _ as *mut _).as_bool() {
        let rc = info.monitorInfo.rcWork;
        let is_primary = (info.monitorInfo.dwFlags & 0x00000001) != 0;
        let device_name_raw = &info.szDevice[..info
            .szDevice
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(info.szDevice.len())];
        let device_path = String::from_utf16_lossy(device_name_raw);

        let mut lock = monitors.lock().unwrap();
        lock.push(MonitorInfo {
            name: device_path,
            work_area: (
                rc.left as f64,
                rc.top as f64,
                (rc.right - rc.left) as f64,
                (rc.bottom - rc.top) as f64,
            ),
            is_primary,
        });
    }

    BOOL(1)
}

/// Get work area for a specific monitor by value ("primary", "0", "1", ...)
#[cfg(windows)]
pub fn get_monitor_work_area(monitor_value: &str) -> (f64, f64, f64, f64) {
    if monitor_value == "primary" || monitor_value.is_empty() {
        return get_work_area();
    }

    if let Ok(index) = monitor_value.parse::<usize>() {
        let list = get_monitor_list();
        if let Some(m) = list.get(index) {
            return m.work_area;
        }
    }

    // Fallback to primary
    get_work_area()
}

#[cfg(not(windows))]
pub fn get_monitor_list() -> Vec<MonitorInfo> {
    vec![]
}

#[cfg(not(windows))]
pub fn get_monitor_work_area(_monitor_value: &str) -> (f64, f64, f64, f64) {
    (0.0, 0.0, 1920.0, 1080.0)
}

/// PID of the desktop shell (`explorer.exe`), or `None` when this session has
/// no shell window (a service session, or Explorer is restarting).
#[cfg(windows)]
fn shell_pid() -> Option<u32> {
    use windows::Win32::UI::WindowsAndMessaging::GetShellWindow;

    let hwnd = unsafe { GetShellWindow() };
    if hwnd.0.is_null() {
        return None;
    }
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    (pid != 0).then_some(pid)
}

/// `CreateProcessW` with no window and none of our handles. With `parent`, the
/// new process is created as that process's child instead of ours. Returns the
/// new PID.
///
/// `bInheritHandles` stays FALSE: Rust's `Command::spawn()` always passes TRUE,
/// and a daemon holding Claude Code's pipe handles keeps the hook from finishing.
#[cfg(windows)]
fn create_process(
    command_line: &str,
    parent: Option<&windows::Win32::Foundation::HANDLE>,
) -> Option<u32> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        CreateProcessW, DeleteProcThreadAttributeList, InitializeProcThreadAttributeList,
        UpdateProcThreadAttribute, CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW,
        EXTENDED_STARTUPINFO_PRESENT, LPPROC_THREAD_ATTRIBUTE_LIST, PROCESS_INFORMATION,
        PROC_THREAD_ATTRIBUTE_PARENT_PROCESS, STARTUPINFOEXW, STARTUPINFOW,
    };

    let mut cmd: Vec<u16> = command_line
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut si = STARTUPINFOEXW::default();
    si.StartupInfo.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
    let mut flags = CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW;
    // Memory behind the attribute list. `usize` cells keep it pointer-aligned,
    // and it has to stay alive until the process is created.
    let mut list_cells: Vec<usize> = Vec::new();

    unsafe {
        if let Some(parent) = parent {
            // The sizing call always reports failure; only `size` matters
            let mut size = 0usize;
            let _ = InitializeProcThreadAttributeList(None, 1, None, &mut size);
            list_cells.resize(size.div_ceil(std::mem::size_of::<usize>()), 0);
            let list = LPPROC_THREAD_ATTRIBUTE_LIST(list_cells.as_mut_ptr().cast());
            InitializeProcThreadAttributeList(Some(list), 1, None, &mut size).ok()?;
            si.lpAttributeList = list;
            si.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
            flags |= EXTENDED_STARTUPINFO_PRESENT;
            if UpdateProcThreadAttribute(
                list,
                0,
                PROC_THREAD_ATTRIBUTE_PARENT_PROCESS as usize,
                Some(std::ptr::from_ref(parent).cast()),
                std::mem::size_of_val(parent),
                None,
                None,
            )
            .is_err()
            {
                DeleteProcThreadAttributeList(list);
                return None;
            }
        }

        let mut pi = PROCESS_INFORMATION::default();
        let created = CreateProcessW(
            None,
            Some(windows::core::PWSTR(cmd.as_mut_ptr())),
            None,
            None,
            false,
            flags,
            None,
            None,
            &si.StartupInfo,
            &mut pi,
        );
        if !si.lpAttributeList.0.is_null() {
            DeleteProcThreadAttributeList(si.lpAttributeList);
        }
        created.ok()?;
        let _ = CloseHandle(pi.hProcess);
        let _ = CloseHandle(pi.hThread);
        Some(pi.dwProcessId)
    }
}

/// Start `command_line` as a process that outlives whatever launched us, and
/// return its PID.
///
/// A process is born into its parent's job objects, and a hook runs inside the
/// job of its terminal session. Orca ends that job when the session is closed
/// (`TerminateJobObject`), so a daemon started by a `SessionStart` hook died
/// with the session that happened to start it, and no toast showed until some
/// other session started. The job refuses `CREATE_BREAKAWAY_FROM_JOB`, which
/// leaves naming another parent: the desktop shell is in no job. Environment
/// and working directory still come from this process.
///
/// Without a shell to borrow (none in this session, or it cannot be opened),
/// this falls back to an ordinary child.
#[cfg(windows)]
pub fn spawn_detached(command_line: &str) -> Option<u32> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_CREATE_PROCESS};

    let under_shell = shell_pid()
        .and_then(|pid| unsafe { OpenProcess(PROCESS_CREATE_PROCESS, false, pid) }.ok())
        .and_then(|shell| {
            let pid = create_process(command_line, Some(&shell));
            unsafe {
                let _ = CloseHandle(shell);
            }
            pid
        });
    under_shell.or_else(|| create_process(command_line, None))
}

// Non-windows stubs
#[cfg(not(windows))]
pub fn get_process_tree(_start_pid: u32) -> Vec<u32> {
    vec![]
}
#[cfg(not(windows))]
pub fn find_source_window(
    _process_tree: &[u32],
    _title_hints: &[&str],
) -> (Vec<WindowCandidate>, Option<WindowCandidate>) {
    (vec![], None)
}
#[cfg(not(windows))]
pub fn get_window_title(_hwnd: isize) -> String {
    String::new()
}
#[cfg(not(windows))]
pub fn is_hwnd_focused(_hwnd: isize) -> bool {
    false
}
#[cfg(not(windows))]
pub fn find_visible_window_for_pids(_pids: &[u32]) -> Option<isize> {
    None
}
#[cfg(not(windows))]
pub fn activate_window(_hwnd: isize) {}
#[cfg(not(windows))]
pub fn get_work_area() -> (f64, f64, f64, f64) {
    (0.0, 0.0, 1920.0, 1080.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Parent PID of `pid` as the system's process list has it.
    #[cfg(windows)]
    fn parent_of(pid: u32) -> Option<u32> {
        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }.ok()?;
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut found = None;
        unsafe {
            let mut more = Process32FirstW(snapshot, &mut entry).is_ok();
            while more {
                if entry.th32ProcessID == pid {
                    found = Some(entry.th32ParentProcessID);
                    break;
                }
                more = Process32NextW(snapshot, &mut entry).is_ok();
            }
            let _ = windows::Win32::Foundation::CloseHandle(snapshot);
        }
        found
    }

    #[cfg(windows)]
    #[test]
    fn spawn_detached_makes_the_desktop_shell_the_parent() {
        // A CI runner has no desktop shell to borrow, so there is nothing to check
        let Some(shell) = shell_pid() else { return };
        // ping keeps itself alive for about two seconds, then goes away on its own
        let pid = spawn_detached("ping.exe -n 3 127.0.0.1").expect("process starts");
        assert_ne!(pid, std::process::id());
        assert_eq!(parent_of(pid), Some(shell));
    }

    #[cfg(windows)]
    #[test]
    fn create_process_without_a_parent_stays_our_child() {
        let pid = create_process("ping.exe -n 3 127.0.0.1", None).expect("process starts");
        assert_eq!(parent_of(pid), Some(std::process::id()));
    }

    #[test]
    fn score_exact_segment_beats_app_suffix() {
        // Real bug from logs: hint="studio", multiple VS Code windows where the
        // "Visual Studio Code" suffix substring-matches every window. The window
        // whose folder segment is exactly "studio" must win.
        let studio = "Foo.ts - studio - Visual Studio Code";
        let siljeok = "Bar.ts - siljeok-tracker - Visual Studio Code";
        let vchat = "qa.md - vchatcloud-desk-frontend - Visual Studio Code";
        assert!(score_title_match(studio, "studio") > score_title_match(siljeok, "studio"));
        assert!(score_title_match(studio, "studio") > score_title_match(vchat, "studio"));
    }

    #[test]
    fn score_zero_when_hint_absent() {
        assert_eq!(score_title_match("Notepad", "studio"), 0);
    }

    #[test]
    fn score_zero_when_hint_empty() {
        assert_eq!(score_title_match("Anything", ""), 0);
    }

    #[test]
    fn score_word_boundary_match_in_dashed_folder() {
        // hint="tracker" should match folder "siljeok-tracker" via word boundary.
        let title = "Bar.ts - siljeok-tracker - Visual Studio Code";
        assert!(score_title_match(title, "tracker") >= 50);
    }

    #[test]
    fn score_substring_only_in_app_suffix_is_lowest() {
        // "studio" appearing only inside the dropped app-name segment ranks below
        // a content-segment substring match.
        let only_suffix = "Foo.ts - mybar - Visual Studio Code";
        let in_content = "Foo.ts - studiothing - SomeApp";
        assert!(score_title_match(in_content, "studio") > score_title_match(only_suffix, "studio"));
    }

    #[test]
    fn score_case_insensitive() {
        assert_eq!(
            score_title_match("Foo - STUDIO - Visual Studio Code", "studio"),
            score_title_match("Foo - studio - Visual Studio Code", "studio"),
        );
    }

    #[test]
    fn score_unicode_folder() {
        let title = "파일.txt - 프로젝트 - Visual Studio Code";
        assert_eq!(score_title_match(title, "프로젝트"), 100);
    }

    #[test]
    fn score_intellij_en_dash_title_splits_into_segments() {
        // IntelliJ separates with an en dash, so "api" is a whole segment and must
        // score an exact-segment match, not a bare substring.
        let title = "api – HomeShoppingNowDao.java [api]";
        assert_eq!(score_title_match(title, "api"), 100);
    }

    #[test]
    fn score_em_dash_title_splits_into_segments() {
        assert_eq!(score_title_match("adm — TODO.md [svc]", "adm"), 100);
    }

    /// The three IntelliJ frames from the bug report, all owned by one PID.
    fn intellij_frames() -> Vec<(WindowCandidate, String)> {
        vec![
            (
                (2035292, 30716),
                "api – HomeShoppingNowDao.java [api]".into(),
            ),
            ((263206, 30716), "adm – TODO.md [svc]".into()),
            (
                (6883904, 30716),
                "kt-bom-cms-cug – hsnSchdList.html [kt-bom-cms-cug.main]".into(),
            ),
        ]
    }

    #[test]
    fn select_uses_ide_project_name_when_folder_name_misses() {
        // Folder is `bmp_api` but IntelliJ titles the frame `api` (.idea/.name),
        // so the folder hint alone scores 0 on every frame and z-order decides.
        // The project name passed as a second hint has to pin the right frame.
        let frames = intellij_frames();
        let tree = [45148, 50148, 48624, 34352, 13004, 38552, 30716, 32348];

        let folder_only = select_source_window(&frames, &["bmp_api"], &tree);
        assert_eq!(
            folder_only,
            Some((2035292, 30716)),
            "folder-only hint falls back to z-order, which happens to be `api` here"
        );

        // Reorder so z-order no longer favours the right frame: the folder-only
        // hint now picks the wrong window, the project-name hint still picks `api`.
        let mut reordered = frames.clone();
        reordered.rotate_left(1);
        assert_eq!(
            select_source_window(&reordered, &["bmp_api"], &tree),
            Some((263206, 30716)),
            "regression guard: without the project name this lands on `adm`"
        );
        assert_eq!(
            select_source_window(&reordered, &["bmp_api", "api"], &tree),
            Some((2035292, 30716)),
        );
    }

    #[test]
    fn select_picks_adm_frame_for_its_own_project_name() {
        let frames = intellij_frames();
        let tree = [1, 30716];
        assert_eq!(
            select_source_window(&frames, &["bmp_adm", "adm"], &tree),
            Some((263206, 30716)),
        );
    }

    #[test]
    fn select_folder_hint_still_wins_when_no_ide_name_exists() {
        // bmp_open_api has no .idea/.name, so the folder name is the only hint
        // and the title carries it verbatim.
        let frames = vec![
            ((1, 30716), "api – Foo.java [api]".to_string()),
            (
                (2, 30716),
                "bmp_open_api – OpenApiController.java [bmp_open_api]".to_string(),
            ),
        ];
        assert_eq!(
            select_source_window(&frames, &["bmp_open_api"], &[30716]),
            Some((2, 30716)),
        );
    }

    #[test]
    fn select_falls_back_to_process_tree_when_no_title_matches() {
        let frames = vec![
            ((10, 200), "Unrelated Window".to_string()),
            ((11, 100), "Also Unrelated".to_string()),
        ];
        // pid 100 sits closer to the start of the tree than pid 200.
        assert_eq!(
            select_source_window(&frames, &["nothing-matches"], &[100, 200]),
            Some((11, 100)),
        );
    }

    #[test]
    fn select_empty_hints_falls_back_without_panicking() {
        let frames = vec![((7, 42), "Foo - bar - Visual Studio Code".to_string())];
        assert_eq!(select_source_window(&frames, &[], &[42]), Some((7, 42)));
        assert_eq!(select_source_window(&frames, &[""], &[42]), Some((7, 42)));
    }

    #[test]
    fn select_none_when_no_candidates() {
        assert_eq!(select_source_window(&[], &["api"], &[1, 2]), None);
    }

    #[test]
    fn select_vs_code_windows_unaffected() {
        // The VS Code path from the same log must keep working unchanged.
        let windows = vec![
            (
                (199022, 26228),
                "✳ 프로젝트 코드리뷰 - comiq-mate - Visual Studio Code".to_string(),
            ),
            (
                (264454, 26228),
                "TODO.md - vchatcloud-desk-frontend - Visual Studio Code".to_string(),
            ),
            (
                (5639112, 26228),
                "◐ 앱 아이콘 디자인 - new-volume-app - Visual Studio Code".to_string(),
            ),
        ];
        assert_eq!(
            select_source_window(&windows, &["comiq-mate"], &[26228]),
            Some((199022, 26228)),
        );
        assert_eq!(
            select_source_window(&windows, &["new-volume-app"], &[26228]),
            Some((5639112, 26228)),
        );
    }

    #[test]
    fn contains_word_respects_dashes_and_alphanumerics() {
        assert!(contains_word("siljeok-tracker", "tracker"));
        assert!(contains_word("siljeok-tracker", "siljeok"));
        assert!(!contains_word("studiox", "studio"));
        assert!(!contains_word("xstudio", "studio"));
        assert!(contains_word("a studio b", "studio"));
    }
}
