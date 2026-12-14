export interface NotificationData {
  id: string;
  window_title: string;
  event_display: string;
  message: string | null;
  source_hwnd: number;
  process_tree: number[];
  auto_dismiss_seconds: number;
  source: string;
  hostname: string | null;
  show_hostname: boolean;
}

export interface HookConfig {
  stop_enabled: boolean;
  stop_message: string;
  notification_permission_enabled: boolean;
  notification_permission_message: string;
  notification_elicitation_enabled: boolean;
  notification_elicitation_message: string;
  notification_idle_enabled: boolean;
  notification_idle_message: string;
  session_start_enabled: boolean;
  session_start_message: string;
  session_end_enabled: boolean;
  session_end_message: string;
  subagent_stop_enabled: boolean;
  subagent_stop_message: string;
  pre_compact_enabled: boolean;
  pre_compact_message: string;
  setup_enabled: boolean;
  setup_message: string;
  user_prompt_submit_enabled: boolean;
  user_prompt_submit_message: string;
  pre_tool_use_enabled: boolean;
  pre_tool_use_message: string;
  post_tool_use_enabled: boolean;
  post_tool_use_message: string;
  post_tool_use_failure_enabled: boolean;
  post_tool_use_failure_message: string;
  permission_request_enabled: boolean;
  permission_request_message: string;
  subagent_start_enabled: boolean;
  subagent_start_message: string;
  question_enabled: boolean;
  question_message: string;
  post_compact_enabled: boolean;
  post_compact_message: string;
  interrupt_enabled: boolean;
  interrupt_message: string;
  title_display_mode: string;
  auto_close_on_focus: boolean;
  auto_dismiss_seconds: number;
  notification_position: string;
  notification_sound: boolean;
  notification_sound_file: string | null;
  notification_monitor: string;
  locale: string;
  auto_start: boolean;
  claude_enabled: boolean;
  codex_enabled: boolean;
  http_enabled: boolean;
  http_port: number;
  show_hostname: boolean;
  dynamic_message_enabled: boolean;
  toast_bar: string;
  toast_border: string;
  toast_effects: string[];
  toast_body: string;
  toast_density: string;
  toast_font_sans: string;
  toast_font_mono: string;
  mate_enabled: boolean;
}

/**
 * `working` 은 알림은 없지만 에이전트가 일하는 중, `pet` 은 쓰다듬는 동안
 * 프런트가 잠깐 덮어쓰는 상태다(Rust 는 보내지 않는다).
 */
export type MateMood = "idle" | "working" | "done" | "ask" | "error" | "pet";

/**
 * 끄는 동안의 몸짓. Rust 가 보내는 끄는 속도로 Mate.vue 가 정하고 두 그림(2D, 3D)이 따른다.
 * 그림은 값이 바뀔 때 부드럽게 따라가므로 여기 값은 목표다.
 */
export interface MateGesture {
  /** 끌려가며 기우는 정도, -1..1. + 는 오른쪽으로 끌려 발이 왼쪽으로 처진다 */
  tilt: number;
  /** 걷는 방향(1 오른쪽, -1 왼쪽). 0 이면 걷지 않는다 */
  walk: -1 | 0 | 1;
  /** 끄는 빠르기(창 높이/초). 3D 는 걸음 빠르기를 여기에 맞춘다 */
  speed: number;
}

export const GESTURE_REST: MateGesture = { tilt: 0, walk: 0, speed: 0 };

/** 내장 2D 메이트 캐릭터. `src/assets/mate/<이름>/` 폴더와 Rust `MATE_CHARACTERS` 와 맞춘다 */
export const BUILTIN_MATE_CHARACTERS = ["toast"] as const;

/** 3D 모델을 어디까지 보여줄지: 전신 또는 골반 위 상반신 */
export type MateFraming = "full" | "upper";

/** 메이트 크기 배율 범위. Rust `MATE_SCALE_MIN`/`MATE_SCALE_MAX` 와 같다 */
export const MATE_SCALE_MIN = 0.5;
export const MATE_SCALE_MAX = 2;

/** 메이트 투명도 하한과 캐릭터 밝기 범위. Rust `MATE_OPACITY_MIN`, `MATE_BRIGHTNESS_*` 와 같다 */
export const MATE_OPACITY_MIN = 0.2;
export const MATE_BRIGHTNESS_MIN = 0.6;
export const MATE_BRIGHTNESS_MAX = 1.5;

/** 메이트의 겉모습 설정. Rust `get_mate_appearance` 가 돌려준다 */
export interface MateAppearance {
  /** 내장 캐릭터 이름 또는 사용자 캐릭터 `user:<이름>` */
  character: string;
  framing: MateFraming;
}

/**
 * 캐릭터 폴더(`%LOCALAPPDATA%\agent-toast\characters`)에서 찾은 사용자 캐릭터.
 * Rust `mate_characters::UserCharacter` 와 같다.
 */
export interface UserMateCharacter {
  id: string;
  name: string;
  /** sprite = 그림 폴더(2D), vrm = 모델 파일(3D) */
  kind: "sprite" | "vrm";
  /** 2D 만: 상태 → 쓰는 그림 파일 이름 */
  sprites: Record<string, string>;
  /** 3D 만: 캐릭터 폴더에 모션 파일(`<상태>.vrma`)이 있는 상태 */
  motions: string[];
  /** 쓰는 파일이 바뀌면 달라진다. 미리보기를 다시 읽을 때를 안다 */
  stamp: string;
  /** 갤러리에서 받은 캐릭터의 갤러리 id(폴더의 manifest.json). 직접 만든 건 null */
  gallery_id: string | null;
}

/** 갤러리 저장소가 올려 둔 캐릭터. Rust `mate_gallery::GalleryCharacter` 와 같다 */
export interface GalleryMateCharacter {
  /** 제출한 이슈 번호. 받은 캐릭터인지는 폴더 이름이 아니라 이 값으로 판정한다 */
  id: string;
  name: string;
  author: string;
  description: string;
  /** 제출자가 고른 라이선스 id (`CC0-1.0`, `CC-BY-4.0`, `CC-BY-NC-4.0`, `gallery-only`) */
  license: string;
  /** sprite = 그림(2D), vrm = 모델(3D) */
  kind: "sprite" | "vrm";
  /** 카드 미리보기 URL: 2D 는 idle 그림, 3D 는 갤러리가 그려 둔 그림 */
  preview: string;
  /** 2D 만: 받을 무드 그림 파일 이름 */
  files: string[];
}

/**
 * 메이트 캐릭터가 보여줄 상태. 떠 있는 알림 중 캐릭터에 가장 가까운(가장 오래된) 것을
 * 따라간다. 알림 스택은 캐릭터에서 멀어지는 쪽으로 쌓인다.
 */
export interface MateState {
  mood: MateMood;
  /** 따라가는 알림 id. 캐릭터 클릭 시 이 알림의 원본 창으로 이동 */
  id: string | null;
  source_hwnd: number;
  /** 떠 있는 알림 전부, 가까운(오래된) 것부터. 새로 온 알림을 알아채는 데 쓴다 */
  toasts: { id: string; mood: MateMood }[];
}

export interface AgentPresence {
  claude: boolean;
  codex: boolean;
}

/** 에이전트별 설정 파일이 디스크에 있는지. 첫 저장 전에는 없다 */
export interface SettingsFiles {
  claude: boolean;
  codex: boolean;
}

export interface SaveResult {
  /** Codex 훅을 새로 등록하거나 바꿨을 때만 값이 있음 (Codex /hooks 승인 필요) */
  codex_hooks_path: string | null;
}

export interface MonitorInfo {
  name: string;
  work_area: [number, number, number, number];
  is_primary: boolean;
}

export interface CounterSet {
  shown: number;
  activated: number;
  closed_manual: number;
  closed_timeout: number;
  closed_focus: number;
  skipped_focused: number;
  skipped_ratelimit: number;
}

export interface Stats {
  version: number;
  since: string;
  /** event -> source -> counters */
  counts: Record<string, Record<string, CounterSet>>;
  /** "local" | "remote" -> counters */
  origin: Record<string, CounterSet>;
  synced: SyncedInfo | null;
}

export interface SyncedInfo {
  device_id: string;
  last_sync: string | null;
}

export interface GlobalStats {
  devices_total: number;
  devices_active_30d: number;
  totals: CounterSet;
  /** event -> source -> counters, same shape as local */
  counts: Record<string, Record<string, CounterSet>>;
  origin: Record<string, CounterSet>;
  generated_at: string;
}

export interface ToastStyle {
  /** "left" | "none" */
  bar: string;
  /** "subtle" | "accent" */
  border: string;
  /** "ring" | "breathe" | "pulse" | "shimmer" — 중첩 가능 */
  effects: string[];
  /** "glow" | "tint" | "flat" */
  body: string;
  /** "comfortable" | "compact" */
  density: string;
  /** 본문 폰트 패밀리명. "" = 기본(번들) */
  font_sans: string;
  /** 코드 폰트 패밀리명. "" = 기본(번들) */
  font_mono: string;
}
