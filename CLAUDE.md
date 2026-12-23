# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Requirements

- Node.js 18+
- pnpm
- Rust (MSVC toolchain on Windows)

## Build & Dev Commands

```bash
pnpm install                # Install dependencies
pnpm tauri dev              # Full dev mode with Vite hot reload (port 1420)
pnpm tauri build            # Production build → target/release/agent-toast.exe (workspace root)
pnpm build                  # vue-tsc --noEmit (type check) + vite build (frontend only)
pnpm release                # Release build with updater artifacts (requires TAURI_SIGNING_PRIVATE_KEY in .env)
```

### Lint & Format (workspace root)

```bash
# Rust (workspace)
cargo fmt --check --all                                    # Format check
cargo clippy --workspace --all-targets -- -D warnings      # Lint check (CI enforces -D warnings)
cargo test --workspace                                     # Run all tests (add `-- --include-ignored` for the 0.0.0.0 ones)
cargo test -p <crate> <test_name>                          # Run a specific test in a specific crate

# TypeScript
pnpm vue-tsc --noEmit                                      # Type check only
```

### CI Checks (GitHub Actions)

On push/PR to `master`, the `check.yml` workflow runs on `windows-latest`: `cargo fmt --check --all`, `cargo clippy --workspace -- -D warnings`, `cargo test --workspace -- --include-ignored`, `pnpm vue-tsc --noEmit`. Tests that listen on `0.0.0.0` are `#[ignore]`d so a local `cargo test` raises no Windows Firewall prompt (the test exe's hashed name and per-worktree path make Windows ask again each time); only CI runs them. A second `check-send-linux` job on `ubuntu-latest` verifies `agent-toast-send` builds for `x86_64-unknown-linux-musl` and runs the `agent-toast-send` / `agent-toast-core` tests on Linux. All must pass before merge.

`release.yml` runs on `v*` tag push (or manual `workflow_dispatch`): builds the signed updater artifacts and publishes a GitHub Release. The release body's changelog is delimited by `<!-- changelog:start -->` / `<!-- changelog:end -->` markers, which the in-app updater (`changelog.rs`) extracts to show "what's new".

## Architecture

**Single-instance Tauri v2 desktop app** for Windows that shows smart notifications for Claude Code events.

### Process Model

- First invocation (`--pid --event`): tries Named Pipe → if no listener, launches Tauri app
- Subsequent invocations: connects to pipe `\\.\pipe\agent-toast`, sends JSON, exits immediately
- No args or `--daemon`: starts app without initial notification
- Singleton enforced via `CreateMutexW("agent-toast-singleton")`
- **Dev/prod coexist**: debug builds (`cfg(debug_assertions)`) use `-dev`-suffixed names — mutex `agent-toast-singleton-dev` and pipe `\\.\pipe\agent-toast-dev` — so a dev instance runs alongside an installed production one. Dev builds also show a "DEV" badge on the taskbar/tray icon, title, and tooltip.

### Backend ↔ Frontend IPC

- **Rust → Frontend**: emits `notification-data` event with `NotificationData` struct
- **Frontend → Rust**: `invoke("close_notify", { id })`, `invoke("activate_source", { hwnd, id })`
- **Initial load**: Frontend calls `invoke("get_notification_data")` on mount (event may arrive before listener is ready)

### Window Routing

Single `index.html` + `main.ts` serves the notification, setup and mate windows. Window label (`setup`, `mate` or `notify-*`) determines which Vue component mounts — no router needed.

## Cargo Workspace Layout

```
Cargo.toml                          # workspace root
crates/
  agent-toast-core/                 # shared types + hook-config JSON merge
    src/lib.rs
    src/wire.rs                     # NotifyRequest (+ hostname, alt_title_hint), WIRE_VERSION
    src/hook_config.rs              # merge_agent_toast_hooks, HookEntry, is_agent_toast_cmd
    src/ide.rs                      # read_ide_project_name: JetBrains `.idea/.name` lookup
    src/dynamic.rs                  # --dynamic: derive toast body from hook stdin JSON (tool_input.description → tool_input.questions[].question → last_assistant_message → static --message)
  agent-toast-desktop/              # Windows-only Tauri app (was src-tauri/)
    src/main.rs, lib.rs, cli.rs, pipe.rs, http_server.rs,
    notification.rs, win32.rs, setup.rs, sound.rs, updater.rs,
    changelog.rs, fonts.rs, orca.rs
    tauri.conf.json, tauri.release.conf.json, icons/, capabilities/
  agent-toast-send/                 # cross-platform CLI for remote Linux servers
    src/main.rs                     # send / init / uninstall subcommands
    tests/send_integration.rs, tests/init_integration.rs
src/                                # Vue 3 + TypeScript frontend (unchanged)
```

### Rust Backend Modules (`crates/agent-toast-desktop/src/`)

| Module            | Purpose                                                                                             |
| ----------------- | --------------------------------------------------------------------------------------------------- |
| `main.rs`         | CLI entry, single-instance routing via pipe, parent PID auto-detection                              |
| `lib.rs`          | Tauri app setup, command registration, tray icon, HTTP server wiring                                |
| `cli.rs`          | clap arg parsing (re-exports `NotifyRequest` from `agent-toast-core`)                               |
| `pipe.rs`         | Named Pipe server/client (Windows-only, stubs for other OS) — local transport                       |
| `http_server.rs`  | `tiny_http` receiver for remote notifications — runs when `http_enabled=true`                       |
| `notification.rs` | Notification lifecycle, window creation, 4-corner positioning with DPI scaling, `RateLimiter` (10/s burst 10) |
| `win32.rs`        | Process tree walking, focus detection, window activation (Windows-only)                             |
| `setup.rs`        | Settings file I/O (`~/.claude/settings.json`), hook config builder (delegates JSON merge to core)   |
| `sound.rs`        | Notification sound — custom file via WinRT `MediaPlayer` (fallback to system sound), default via `PlaySoundW`; preview play/stop |
| `updater.rs`      | Auto-update check via GitHub API (`CHECK_INTERVAL_MINUTES = 60`, i.e. hourly; 24h snooze), update notification with snooze/dedupe/sticky |
| `changelog.rs`    | Extracts changelog from release body markers; `ReleaseInfo` payload sent to frontend                |
| `fonts.rs`        | Enumerates installed system fonts via GDI `EnumFontFamiliesExW` for the toast font picker           |
| `orca.rs`         | Orca integration: app PID, terminal-tab and chat switching over the runtime's named pipe (`orca-runtime.json`), plus the on-screen tab and workspace read from its persisted state (`profiles/<active profile>/profile-state.db`, or `orca-data.json` on older Orca) |
| `watchdog.rs`     | Main-thread stall detection and recovery — heartbeat ACK, per-thread breadcrumbs, health file, `WM_QUIT` unstick, restart escalation |
| `mate.rs`         | Desktop mate window: state derived from live toasts, anchor for the toast stack, click-through hit mask, position persistence |
| `mate_characters.rs` | User mate characters dropped into `%LOCALAPPDATA%\agent-toast\characters`: listing, file reads confined to that folder |
| `mate_gallery.rs` | Sharing mate characters (2D and 3D) through the `hopoduck/agent-toast-mates` repo: zip export for submission, gallery listing and install |

### Critical Win32 Logic

- **Process tree**: walks parent chain from `--pid` up to 20 levels to find the terminal window. Tree is resolved eagerly in `main.rs` before pipe send (avoids race if CLI process exits).
- **Window title matching**: `select_source_window` scores every candidate against each hint in `title_hints` (folder name, then the JetBrains project name) and keeps the best; only when nothing matches does it fall back to process-tree distance and z-order. `score_title_match` normalizes en/em dash separators first, since JetBrains titles read `api – Foo.java [api]` while VS Code uses `Foo.ts - folder - Visual Studio Code`. Every frame of one JetBrains IDE shares a single PID, so the title is the only thing that can tell those windows apart.
- **FR-2**: skip notification if source already focused (`is_hwnd_focused`)
- **FR-3**: auto-close on focus return via `SetWinEventHook(EVENT_SYSTEM_FOREGROUND)` + mpsc channel
- **Window activation**: uses `SendInput` Alt-key simulation to bypass `SetForegroundWindow` restriction; restores minimized windows via `IsIconic` check
- **Orca sessions bypass all of the above**: the shell's parent is a detached `orca-terminal-daemon.exe`, so the process tree reaches no window at all, and every session is a tab in one window titled `Orca`. When `ORCA_TERMINAL_HANDLE` is present (`orca.rs`), the window comes from the runtime's own app PID, and the tab drives the per-tab decisions: skip and auto-close only when Orca's recorded `activeTabId` equals this session's `ORCA_TAB_ID`, and switch to the session on click via `terminal.focus`
- **The on-screen tab is not on the runtime pipe**: `terminal.resolveActive` reads like the method for it, but without a worktree argument it walks the tab map and returns the first entry no matter what the UI shows. The runtime reads the real value from its own store and exposes it only to plugins, and the RPC envelope permits exactly three frames (success, failure, keepalive), so nothing can be subscribed to either. `orca.rs` therefore reads `activeTabId` out of Orca's persisted state, re-reading only when its mtime or length moves. Current Orca keeps that state in SQLite (`profile-state.db`) and leaves the pre-migration `orca-data.json` frozen on disk, so the database wins whenever it exists. Orca 1.4.x splits `workspaceSession` into per-key rows of `profile_state_document_parts` (the value lives under part key `["activeTabId"]`) and freezes the old whole-document row in `profile_state_documents`, so a `profile_state_document_parts_meta` row for the domain decides which one is read. It runs in WAL mode, so the change marker is the `-wal` file: commits never touch the main file's mtime
- **Orca chat tabs have no terminal**: a chat runs `claude.exe` straight under the Orca app process (stream-json, no PTY), so `ORCA_TERMINAL_HANDLE`/`ORCA_TAB_ID` are absent and the process tree lands on the shared `Orca` window. Its agent process carries `ORCA_AGENT_SESSION_ID` instead; the runtime RPCs name that chat's tab `agent-session:<id>` (the persisted state calls the same tab `structured-agent-session-<id>`). Click needs three calls in order. `agentSession.reveal { sessionId }` is only the lookup for the chat's `workspaceId`: it marks the chat active in the runtime's headless tab snapshot and leaves the window's own tabs alone. `terminal.reveal { worktreeId, tabId }` moves the window to that workspace, showing whichever tab was last on screen there, and returns after the renderer has answered. `session.tabs.activate { worktree: "id:<workspace>", tabId, navigation: "host" }` then switches the window's tab to the chat; sent while another workspace is on screen it changes nothing, and without `navigation: "host"` it never reaches the window. No wait is needed between them. `bots.chats.open { botId, chatId, focus: true }` does it in one call but only for a bot's chats, which the sequence covers too. On screen means the persisted `activeWorktreeId` is the chat's workspace (found once via `session.tabs.listAll`, then cached) and `session.tabs.list` for that workspace reports the chat as `activeTabId`. The persisted `activeTabId` cannot tell: it only ever names terminal tabs and goes `null` while a chat is showing

### Thread Model

- Main thread: Tauri runtime + GUI event loop
- Pipe server thread: infinite loop accepting Named Pipe connections
- Foreground listener thread: `SetWinEventHook` message loop → mpsc → foreground change handler
- Orca tab watcher thread: polls Orca's recorded active tab (and, for chat toasts, the chat's workspace tab over RPC) every 400ms while Orca toasts are on screen. Switching tabs inside Orca fires no OS focus event, so it is the only way to notice the user returning to a session
- Watchdog thread: asks the main thread for an ACK every 5s and never calls anything that needs it
- Mate poller thread: only while the mate window is open. Every 40ms it compares the cursor against the hit mask to toggle click-through, and saves the window position once a drag has settled

### Desktop Mate (`mate.rs`, `Mate.vue`)

Opt-in (`agent_toast.mate_enabled`, default off). One always-on-top transparent window labeled `mate` shows a character that mirrors the live toast nearest to it, which is the oldest one because the stack grows away from the character: `state_from` maps the toast list to `idle / working / done / ask / error`, and a click on the character handles that same nearest toast. The state also carries every mirrored toast in order, so when one arrives `Mate.vue` shows the newcomer's mood for 3s (`REACTION_MS`) before settling back, and `mate::refresh` re-emits `mate-state` after every change to that list. The mate owns no notification state, so focus skip, auto-close and session replace apply to it unchanged. The app's own toasts (`updater`, `watchdog`) are not mirrored. A click calls the same `activate_source` a toast click does.

- **Toasts attach to the mate**: the character shows no text. While the mate is on screen the toast stack leaves the configured corner and stacks against the mate window (`Placement::Mate` / `position_near_mate` in `notification.rs`): upward from its top edge and centered on it, or downward beside it when it is parked too close to the top of the screen. The poller restacks on every position change, so the stack follows a drag. `notification_position` and `notification_monitor` then only pick the mate's default spot, and the settings UI greys them out.
- **Working state**: with no toast up, the character shows `working` while any agent turn is running. Turn boundaries come from dedicated hooks registered only while the mate is on (`MATE_SIGNAL_HOOKS` in `setup.rs`): `UserPromptSubmit` sends `--event mate_working`, `Stop` (and Codex `Interrupt`) sends `--event mate_idle`. `mate::handle_signal` swallows them at the top of `show_notification`, so they never become toasts, stats or rate-limit hits. They are separate from the notification rows because those are the user's choice, mostly share one `--event` value, and are skipped while the source window is focused. `extract_agent_toast_cmd` ignores them, or reading the config back would switch the UserPromptSubmit and Stop toast rows on. Turns are tracked per `session_id` and dropped after `WORKING_TIMEOUT`, since Claude fires no hook when a turn is interrupted.
- **Petting**: rubbing the cursor left and right over the head (the top third of the drawing, from the same insets the toast stack uses; five turns within 1.5s, each stroke at least 20px at size 1.0, no button held) makes `Mate.vue` override the mood with `pet`. The stroke length scales with the window height (14px at 0.7), because a smaller character has a narrower head and a fixed distance would need its whole width. The stroke length and head-only rule keep a cursor merely passing over the character from triggering it. `pet` holds for 3s (`PET_HOLD_MS`) after the last counted stroke. When the hold runs out and a 3D character is playing its own `pet.vrma`, the mood stays until that pass of the clip ends (`MateScene.motionRemaining`, minus the cross-fade so the tail overlaps the next motion); a 2D character and a model without that file end on the hold alone, since an `<img>` does not report which frame it is on. A newly arrived toast ends `pet` at once (`stopPetting` in `onStateChange`): a clip can run for many seconds and would hide the reaction. Frontend only; Rust never sends `pet`.
- **Click reaction**: a click (press and release without dragging) bumps a counter that both renderers watch: the sprite swaps to the character's `poke.webp` (a startled face) for 0.7s while playing a squash-and-spring (`--animate-mate-poke`; a character without that file gets only the squash), the 3D model a 0.8s startle (`MateScene.poke`: it leans back, the shoulders and arms jerk up and the whole body pops off the ground for a moment), laid over a playing motion too. It plays whether or not the click also activates a toast's source window.
- **Right-click menu**: `show_mate_menu` pops a native menu (the window is barely bigger than the character, so a page menu would be cut off) with Settings (opens the mate tab), Turn Off Mate and Quit. Its ids are prefixed `mate-menu-` and handled by `mate::on_menu_event`, registered app-wide in `lib.rs`, so the tray's own handler ignores them. Turning off saves the hooks with `mate_enabled = false` like the settings switch, and emits `mate-enabled` so an open settings window's switch, and the config its hooks-tab save button writes, follow.
- **Opacity and brightness**: `agent_toast.mate_opacity` (0.2–1.0) dims the whole window while the cursor is away; the poller emits `mate-hover` whenever its hit-mask test flips, since a click-through page hears no pointer events, and the character turns opaque while it is true. `agent_toast.mate_brightness` maps a character id to a brightness (0.6–1.5) for models whose materials come out too dark or too pale; 1.0 drops the entry. Opacity is a style on the mate page's root. Brightness is a CSS `brightness()` there for a 2D character, but a 3D one scales the light intensities instead (`MateScene.setBrightness`): multiplying the finished pixels blows out the bright parts first and greys the outlines, while more light brightens only the lit side and leaves the shade colours to the material. Neither touches the hit mask.
- **Drag gestures**: dragging is the OS move loop (`startDragging`), which keeps every pointer event from the webview until release, so the poller measures it instead (`DragTracker` in `mate.rs`): while the left button is down and the window moves it emits `mate-drag` with the speed in window heights per second, and `null` on release. `onDrag` in `Mate.vue` turns that into a `MateGesture`. A 3D character, and a 2D one with a walk file (`walk.webp`, drawn facing right and mirrored for leftward drags), walks while dragged sideways fast enough (`WALK_START`, held down to `WALK_STOP` with a 250ms grace for a tick that reads zero); otherwise it tilts with its feet trailing (2D rotates around its upper body, 3D rolls the `rig` group that wraps the model around the chest). A 3D walk turns the model toward the drag. With a `walk.vrma` it scales the clip's `timeScale` to the drag speed, measured against how fast the clip's hips travelled before `pinHipsInPlace` (in-place clips are assumed to walk 1.5 leg lengths per second), so it does not skate. Without one the built-in walk (`walk` in `matePoses.ts`) steps in place: the stride angle grows with the drag speed and the cadence is whatever covers the dragged distance at that stride (`advanceBuiltin`). Release plays a landing squash (`--animate-mate-land`, or the rig's damped squash about the feet). Tilt, turn and squash live on the `rig` and the outer sprite wrappers, never the bones, so they layer over any motion. The built-in toast's `walk.webp` is not drawn: it is `idle.webp` cut into feet, arms and body and moved per frame (a lifted foot slides up behind the body, the body bobs and leans, the arms swing), so it lines up with every other mood exactly. Its lean turns about head height, since the headphones sit 10-14px from the canvas edges and a lean about the feet pushes them out of the canvas.
- **Gaze (3D only)**: while a model is shown the frontend calls `set_mate_tracks_cursor(true)` and the poller emits `mate-cursor` (offset from the window center in window heights, about 8Hz, only when it changes). `mateScene.ts` moves the VRM look-at target there, and while the built-in pose is showing turns the head half as far (a motion file moves the head as part of its motion, so only the eyes follow). The offset is compared rather than the cursor position, because dragging the window under a still cursor changes it too.
- **Head and feet**: no drawing reaches the window edges exactly, so the frontend measures the empty bands above and below it at pixel resolution (`measureInsets` in `Mate.vue`) and sends them with the mask. `top_inset` is where the toast stack attaches; `bottom_inset` is the feet. A free-standing character rests at `rest_position`: the drawing, not the window, stays between the top and bottom of the work area (`standing_area`), so the band above the head may hang over the screen top and the band under the feet below the taskbar. Feet within `FLOOR_SNAP` of the floor settle onto it, and a head that close to the top settles onto that; a window whose own top edge sits on the screen top (opening at a saved spot clamps the whole window in) has its head pulled up as well. The sides are guarded only loosely (`clamp_center_x`, the window's center stays on screen): losing a character behind the taskbar or above the screen is the real problem, and a full side clamp would keep a 3D model's wide window, and the drawing in its middle, well away from the screen edge. The center rule still brings back a window that ends up far off screen. Only opening at a saved spot clamps all four sides (`clamp_into`), for a monitor that has since been unplugged. The mask grid itself is not used for this: it is 4px coarse and widened by a cell, which would leave the feet hovering. A 3D model does not use the measured bands either: a motion that crouches or jumps would drop the toast stack onto the body and bounce the window. `mateScene.ts` computes fixed insets from the rest pose and the camera framing (`MateLayout`), and `set_mate_layout` stores them in `Runtime::fixed_insets`, which win over the mask's.
- **Window shape and size**: a 2D character's window takes the shape of its `idle` image (2:3 for the built-in ones); other mood images with a different shape are fitted inside it like `object-contain`, and the mask and insets are drawn the same way (`drawContained`). A 3D model widens it to its T-pose arm span (`MateLayout.aspect`, sent with `set_mate_layout`): a humanoid cannot reach past that, so in-place motions never clip at the sides, and `pinHipsInPlace` strips the horizontal hips travel from motion files so a step forward cannot walk out of the window either. The size multiplier (`agent_toast.mate_scale`, 0.5–2.0) is set from the settings slider or Ctrl+wheel over the character through `set_mate_scale`, which applies and saves it at once, apart from the settings save button. Every resize keeps the feet in place (`resized_position`).
- **Click-through**: the window is a rectangle around an irregular character, so it stays `set_ignore_cursor_events(true)` and the poller turns that off only while the cursor is over an opaque cell. The frontend builds that mask (the renderer's alpha, 4px cells, coarser on a large window) and sends it with `set_mate_hit_mask`. It has to be polled from Rust: a click-through window gets no mouse events, so the webview can never see the cursor come back.
- **Position**: saved as physical pixels in `agent_toast.mate_position`; ignored when its center is no longer on any monitor. The default is the bottom corner opposite the toast stack.
- **Characters** (`agent_toast.mate_character`): the built-in `toast` (default) or a user one, `user:<entry name>`. Unknown values fall back to `toast`; a user character whose files are gone is kept in settings and drawn as `toast` until it comes back.
  - **User characters** live in `%LOCALAPPDATA%\agent-toast\characters` (`mate_characters.rs`). A folder holding an `idle` image is a 2D character: one image per mood (`idle` required, `working / done / ask / error / pet / poke` optional, missing ones fall back to `idle`), `webp` > `png` > `gif` when a mood has several, animated files play as they are. A folder without `idle` is not listed. A folder holding a `.vrm` (the first by name) is a 3D character, and wins over an `idle` image in the same folder; the `<mood>.vrma` files next to the model are its motions (`motions` in the listing). Every character is a folder: a bare `.vrm` was a character of its own up to v1.8.0, so one found there is moved into a new folder of its name (`migrate_bare_models`, at startup and on every listing, `Model (2)` when the name is taken) and a saved selection of it follows the move; the settings window re-reads the selection when the one it holds is no longer listed. The folder name is the display name; there is no metadata file. `user:` ids must name a single entry of that folder (`is_user_id`), so the webview can read nothing else through `read_mate_sprite` / `read_mate_vrm` / `read_mate_motion`.
  - **Mate tab** (`MateSettings.vue`): everything applies at once instead of on the save button. Character and framing go through `set_mate_appearance`, size through `set_mate_scale`, opacity through `set_mate_opacity`, the selected character's brightness through `set_mate_brightness`, and the on/off switch through `set_mate_enabled`, which re-saves the hooks from the config on disk with only that value flipped (the mate signal hooks depend on it); before the very first save the switch waits for the save button instead. The tab polls `list_mate_characters` every 1.5s, so a dropped-in or deleted file shows up as a card right away, and when the selected character's files change (`stamp`, which for a 3D folder also covers its motion files) it nudges the mate to reload. 3D cards render the model live with `MateModel.vue`. Character, framing, size, opacity and brightness are therefore not in `HookConfig`.
  - **Make one with a prompt** (`MateCreateDialog.vue`, `matePrompt.ts`): the dashed card at the end of the character grid builds a work order to paste into an image AI. It carries only what the app needs to read the images (transparent PNG, full body, one canvas and foot spot for every mood, the mood file names) plus the absolute save path from `mate_characters_dir`, with the description fenced off in its own labeled block so a sentence in it never reads as part of the task, so a CLI agent that can write files saves straight into the characters folder and the card appears on the next poll; a web chatbot is told to hand back a zip of that folder. Looks and art style are left entirely to the user's description, and each mood gets only its situation and emotion, no props or poses.
  - **Gallery** (`mate_gallery.rs`, `MateGalleryDialog.vue`): Sharing (the icon on a user card, shown on hover) packs a character into `Downloads\<name>.zip`, so the same zip extracts straight into the characters folder, then selects it in Explorer. A 2D character gives the image each mood draws (`<name>/<mood>.<ext>`). A 3D character gives only its model (`<name>/<model>.vrm`): motion files are often under terms that forbid passing them on. The model's own VRM meta must allow redistribution (`allowRedistribution` in VRM 1.0, a licence other than `Redistribution_Prohibited` in 0.x, `vrm_redistribution`), and a zip over GitHub's 25MB attachment limit is deleted again; both refusals come back as error codes (`ERR_*`) the settings window words itself. The repo's submission issue form opens from a button on the toast that follows (`open_mate_submit_form`), not together with Explorer: Windows lets only the process the user just clicked bring a window to the front, so opening both at once left Explorer behind the browser. A maintainer's approval there becomes a PR in that repo. The gallery button reads the repo's `index.json` from raw.githubusercontent.com and installs a character by downloading its images, or its model, plus a `manifest.json` (id, name, author, description, license; the card shows the license the submitter chose). The repo keeps a 3D model as the `<id>.vrm` asset of its `models` release rather than in git, and lists its size and SHA-256, which the download must match; the card image of a 3D character is drawn by the repo's own renderer (a copy of `mateScene.ts`) when it is imported. The id is the submission issue's number, assigned by the repo's workflow, and "already installed" means some folder's manifest carries it (`gallery_id` in the character listing), never a folder-name match: a user's own character may share the name, and an installed one may be renamed. A name already taken gets a number (`냥이 (2)`). A downloaded character shows no share icon and `export_into` refuses it, since it is someone else's. Everything from the network is held to the folder's own rules: slug ids, mood file names only, 8MB per image (64MB per model), bytes whose signature matches the extension. All files are fetched and checked before anything is written, `idle` or the model (`model.vrm`) is written last because its arrival is what lists the folder, and an existing folder is never written into. A debug build reads the gallery from `AGENT_TOAST_GALLERY_BASE` when set, so a local copy served over HTTP stands in for the repo, its `models/` folder standing in for the release.
- **Renderers**: `Mate.vue` owns state, drag/click and the hit mask; drawing is one of two components that both take `mood` and expose `maskSource()`.
  - `components/mate/MateSprite.vue`: a 2D character as a `SpriteSet` (mood → image URL, one image per mood). Built-in sets come from `src/assets/mate/<character>/<mood>.webp` (480×720 on the same 2:3 canvas with a shared foot baseline) via `import.meta.glob` in `mateSprites.ts`; user sets are read into blob URLs. An animated image is measured by the union of all its frames (`frameUnion`, WebCodecs `ImageDecoder`), so the hit mask and feet hold on every frame. A new built-in character needs its folder plus an entry in `MATE_CHARACTERS` (`setup.rs`) and `BUILTIN_MATE_CHARACTERS` (`types.ts`).
  - `components/mate/MateModel.vue` + `mateScene.ts`: a VRM user character drawn with three.js and `@pixiv/three-vrm`, lazily imported so three.js is fetched only when one is shown. Any load failure falls back to the toast. The built-in motions are procedural on VRM normalized bones (`matePoses.ts`) so they work for any model without animation files. The base is a resting pose (`idlePose`): a formula for weight shift between the legs, breathing and a wandering head. Every other mood and the walk are variations laid over it (`builtinPose`): each adds posture and rhythm scaled by a weight (`MateScene.builtin`) that the scene eases toward the current mood, so a mood change blends instead of cutting. What each mood shows follows the mood lines of the 2D prompt (`matePrompt.ts`): `working` bows the head and brings the forearms together with the fingers tapping, `done` hops twice then sways and hops again every few seconds, `ask` tilts the head with a slight shrug, switching sides slowly, `error` slumps and sometimes shakes the head, `pet` shrugs and sways the head. They are variations, not acting: per-mood keyframed clips existed and were removed (2026-12-08) because hand-keyed acting read as awkward on a real model. The legs are kept planted by counter-rotating them against the hips' sideways shift (`stance`); the shift itself, and the height change of a crouch or hop (`lift`), are applied to the hips' position by `applyHips`. Expressions use the VRM presets `happy / sad / surprised / blink`. A mood can instead play a real motion: `mateScene.ts` loads the character folder's `{idle,working,done,ask,error,pet}.vrma` (VRM Animation, via `@pixiv/three-vrm-animation` and `read_mate_motion`) into an `AnimationMixer`, cross-fades on mood change, and a mood without a file falls to its built-in motion, even when `idle.vrma` exists. A faded-out action has to be stopped, not left running at weight 0, or the mixer resets the bones to their pre-play state every frame and the procedural pose never advances. No motion files are bundled: the free pixiv VRoid pack forbids redistribution in extractable form, and Mixamo forbids distributing its animation files, converted or not. Rendering follows the monitor's refresh rate (`requestAnimationFrame`, no frame cap), and the mask is re-measured from the WebGL canvas every 400ms because the silhouette moves. No model is bundled.
- The window is built on the main thread under the `mate-build-window` breadcrumb, which the watchdog treats like the other webview builds.

### Main-Thread Stall and Recovery (`watchdog.rs`)

`wry` waits for WebView2 controller creation in `webview2_com::wait_with_pump`, an unbounded `GetMessage`/`DispatchMessage` loop with no timeout. When that callback never arrives the main thread stays inside it forever: Win32 messages keep being dispatched, so the process still answers `WM_NULL` and looks alive to Windows, but tao's user-event queue is never drained. Window creation, show, destroy, reposition and tray menu commands all pile up unexecuted. Observed live on 2026-09-09: 15 toasts logged as created over two hours with no window ever appearing.

- **Detection**: a worker thread posts `run_on_main_thread` ACKs every 5s. Nothing else can distinguish this state, because the main thread is pumping messages the whole time.
- **Guard**: toast windows are built inside `run_on_main_thread` so the build is bracketed by main-thread breadcrumbs. Recovery only fires `WM_QUIT` when the main breadcrumb is `notify-build-window` or `setup-build-window`. Posting it while the main thread is merely slow would reach tao's own loop and quit the app.
- **Unstick**: `PostThreadMessageW(main_tid, WM_QUIT)` makes the nested `GetMessage` return 0, so `wry` fails that one window with `TaskCanceled` and the event loop resumes. Verified live.
- **Escalation**: after `MAX_UNSTICKS` within `UNSTICK_RESET`, or when the stall is not in a webview build, the watchdog thread restarts the process itself (`current_exe` + `exit`), since Tauri's own `restart()` routes through the dead main thread. The replacement instance is marked via `AGENT_TOAST_RECOVERED_MS` and shows one toast explaining the gap.
- **Singleton wait**: the replacement starts while the old process is still exiting, so `main.rs` retries the mutex for `SINGLETON_WAIT` instead of giving up immediately. Without it a slow shutdown leaves nothing running.

## Frontend (src/)

Vue 3 + TypeScript + Composition API. UI components use shadcn-vue (`src/components/ui/`).

**Styling: Tailwind CSS v4 (utility-first) + shadcn-vue.** Compose with utility classes — avoid hand-written `<style>`/raw CSS. Use arbitrary-value utilities when needed (`bg-[radial-gradient(...)]`, `[stop-color:var(--chart-1)]`), `tw-animate-css` for entrance/motion (`animate-in fade-in slide-in-from-bottom-2`, `motion-reduce:animate-none`), and the existing design tokens (CSS vars in `src/global.css`: shadcn tokens, `--event-*` event colors shared with the toast, `--chart-*`, `--font-mono` = D2Coding). Every screen must work in both light and dark themes (toggle lives in `Setup.vue`).

| File                             | Purpose                                                                        |
| -------------------------------- | ------------------------------------------------------------------------------ |
| `Mate.vue`                       | Desktop mate window — drag to move, click to activate the mirrored toast, hit-mask reporting; draws through `components/mate/` (2D sprite or 3D VRM) |
| `App.vue`                        | Notification window shell — auto-dismiss progress bar, dynamic window height, light/dark theme; delegates card rendering to `ToastCard.vue` |
| `components/ToastCard.vue`       | The toast card itself — event-type color coding, inline markdown body (markdown-it, escaped), Claude/OpenAI logo, applies `ToastStyle` (font + design) |
| `Setup.vue`                      | Settings window with tab navigation (general / hooks / design / mate / remote / stats / about, from `TABS`). General, design and remote save on change (`save_app_settings`, debounced) and the mate tab applies each control through its own commands; only the hooks tab waits for the save button, since its values (agents, auto-start `--daemon` hook, dynamic message, event rows) are what the hook commands are built from. Before the first save (no hooks yet) every tab waits for the button |
| `components/GeneralSettings.vue` | Position, auto-dismiss, sound settings                                         |
| `components/MateSettings.vue`    | Mate tab — on/off, character cards (built-in + user folder, 3D previews), framing, size; all applied at once |
| `components/HookSettings.vue`    | Agent switches (Claude Code / Codex), agent-message toggle, and shared per-event enable/message rows |
| `components/RemoteSettings.vue`  | Remote HTTP receiver settings + `agent-toast-send` setup guide                 |
| `components/DesignSettings.vue`  | Toast appearance — sans/mono system-font picker (`ToastStyle`), bundled D2Coding, live preview |
| `components/AboutSettings.vue`   | About tab with version info, update check, how-to-use steps, links and changelog |
| `components/SlidingTabs.vue`     | Animated tab switcher used by `Setup.vue`                                      |
| `components/CodeBlock.vue`       | Syntax-highlighted code block used in the remote setup guide                   |
| `i18n.ts`                        | vue-i18n setup — locale strings live in `src/locales/{ko,en}.json`             |
| `types.ts`                       | Shared TypeScript interfaces (`HookConfig`, `NotificationData`, `ToastStyle`, etc.) |

## CLI Usage

```bash
agent-toast.exe --pid 1234 --event task_complete --message "Build done"
agent-toast.exe --daemon          # Run in background without notification
agent-toast.exe --setup           # Open settings window
agent-toast.exe --source codex --event task_complete --dynamic   # Codex hook (reads cwd from stdin, prints {} on stdout)
agent-toast.exe --codex '<json>'  # Legacy Codex `notify` payload (no longer registered, still accepted)
agent-toast.exe --pid 1234 --event task_complete --dynamic   # Derive body from hook stdin JSON (falls back to --message)
```

`--dynamic` picks the body in order: `tool_input.description` → `tool_input.questions[].question` (Claude `AskUserQuestion`, Codex `request_user_input`) → `last_assistant_message` → `--message`.

A turn whose `last_assistant_message` is exactly `NO_REPLY` sends no toast at all, with or without `--dynamic` (`dynamic::is_silent_reply`, checked by both CLIs before anything is sent). Orca ends the prompt of a bot's background turn (`~/.orca/bots/<bot>`, e.g. the "Look around" check every few hours) with "reply with only NO_REPLY to stay silent", and those sessions run the same global Stop hook as any other.

Events: `task_complete`, `user_input_required`, `error`

Orca's env vars are read from the CLI's environment (no argument or hook change) into one `orca: Option<OrcaSource>` field (`OrcaSource::from_vars` in `agent-toast-core`). `ORCA_TERMINAL_HANDLE` + `ORCA_TAB_ID` (every managed terminal) become `OrcaSource::Terminal`: the handle is what a toast click hands back to `terminal.focus`, the tab id is what skip and auto-close compare against Orca's recorded active tab. `ORCA_AGENT_SESSION_ID` (a chat tab, which has neither) becomes `OrcaSource::Chat`. `orca::is_on_screen` and `orca::bring_to_front` take the enum, so callers never branch on the kind. A new kind of Orca session is one more variant, not a new field on every struct literal. The CLI and the app are the same exe, so the pipe JSON shape needs no compatibility handling. Only the local Windows path sets it; `agent-toast-send` leaves it `None` because a remote host can reach neither the desktop's Orca runtime nor its state.

Both CLIs always read the hook's stdin JSON (1s timeout, so a caller that leaves the pipe open never hangs) and forward its `session_id` (sent by Claude Code and Codex on every hook). A new toast from the same session closes the one already on screen and takes the newest slot in the stack; a replaced toast records no close reason in stats. Requests without a session id (manual calls, legacy `--codex`, older senders) never replace anything.

`CLAUDE_PROJECT_DIR` env var is used as `title_hint` for window matching when `--title` is not provided. Its `.idea/.name` (the JetBrains project name, present when it differs from the folder name) is sent as `alt_title_hint`, a matching-only hint — the toast still displays `title_hint`.

## Configuration Files

### App Config (`crates/agent-toast-desktop/`)

- `tauri.conf.json`: Tauri app settings (window size, permissions, build config)
- `tauri.release.conf.json`: Release-only overrides (enables `createUpdaterArtifacts`)
- `capabilities/default.json`: Default Tauri permission settings

### User Settings

- `~/.claude/settings.json`: Claude Code hook settings (read/written by setup.rs, preserves non-agent-toast hooks). Its `agent_toast` block also holds `claude_enabled`/`codex_enabled` and an `events` snapshot of every row, which is how Codex-only rows and a disabled Claude's choices survive.
- `~/.codex/hooks.json`: Codex hooks, same `{ "hooks": { Event: [groups] } }` layout, merged with the same core helper. Codex runs a hook only after the user trusts it in `/hooks`, and any command change (message text included) needs trusting again. A running Codex session never re-reads hooks.json (openai/codex#17636), so a save takes effect only after a restart, where Codex prompts for review on its own.
- `~/.codex/config.toml`: only touched to remove the legacy `notify = [agent-toast, "--codex"]` entry, edited in place with `toml_edit`; someone else's `notify` is left alone.

### Hook rows (`EVENT_SPECS` in `setup.rs`)

One switch and message per row, registered for each enabled agent that supports it. `HookSettings.vue` mirrors the same mapping for its hook chips. Codex has no `Notification` event, so those rows are Claude-only; Claude's questions arrive as `PermissionRequest`, so the `question` row (`PreToolUse` matcher `^request_user_input$`) is Codex-only.

## App verification (verify-app)

- type: tauri
- dev: `pnpm tauri dev`
- debug port: launch env `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9222`, plus `WEBVIEW2_USER_DATA_FOLDER=<scratchpad>\webview2-dev` (an installed Agent Toast sharing the default WebView2 folder makes the dev webview fail with `0x8007139F`). CDP only opens once a window exists: send a toast with `target/debug/agent-toast.exe` (it talks to the `-dev` pipe), since a bare launch opens none

## Intro Video (`video/`)

Separate Remotion project (own `package.json`, not part of the pnpm/Cargo workspaces) that renders the README intro video (`.github/media/intro.webp`). See `video/CLAUDE.md` for render commands, fps-relative timing rules, and the mp4 → animated webp conversion guide.
