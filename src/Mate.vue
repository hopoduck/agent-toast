<script setup lang="ts">
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import {
  computed,
  defineAsyncComponent,
  nextTick,
  onMounted,
  onUnmounted,
  ref,
  shallowRef,
  watch,
} from "vue";
import type { MateModelSource } from "./components/mate/MateModel.vue";
import MateSprite from "./components/mate/MateSprite.vue";
import type { MateLayout, MateMotions } from "./components/mate/mateScene";
import {
  BUILTIN_SPRITES,
  imageAspect,
  loadUserSprites,
  releaseSprites,
  SPRITE_PAD,
  type SpriteSet,
} from "./components/mate/mateSprites";
import {
  GESTURE_REST,
  MATE_SCALE_MAX,
  MATE_SCALE_MIN,
  type MateAppearance,
  type MateFraming,
  type MateGesture,
  type MateMood,
  type MateState,
  type UserMateCharacter,
} from "./types";

// three.js 는 3D 모델을 쓸 때만 내려받는다
const MateModel = defineAsyncComponent(
  () => import("./components/mate/MateModel.vue"),
);

interface MateRenderer {
  maskSource: () => CanvasImageSource | null;
  /** 지금 상태의 모션이 한 회차를 마칠 때까지 남은 시간(ms). 3D 만 알려 준다 */
  motionRemainingMs?: () => number;
}

const state = ref<MateState>({ mood: "idle", id: null, source_hwnd: 0, toasts: [] });
/** 고른 캐릭터가 3D 면 그 VRM 모델과 모션. null 이면 2D 그림 */
const model = shallowRef<MateModelSource | null>(null);
/** 지금 그리는 캐릭터 id. 고른 캐릭터를 못 쓰면 토스트 */
const character = ref("toast");
/** 2D 일 때 그릴 그림들 */
const sprites = shallowRef<SpriteSet>(BUILTIN_SPRITES.toast);
/** 3D 모델을 전신으로 볼지 상반신만 볼지 */
const framing = ref<MateFraming>("full");
const rendererRef = ref<MateRenderer | null>(null);

const unlisteners: UnlistenFn[] = [];

/** 3D 캐릭터 폴더에서 읽는 모션 파일: 상태마다 하나와 옆으로 끌 때의 걷기 */
const MOTION_NAMES: (MateMood | "walk")[] = ["idle", "working", "done", "ask", "error", "pet", "walk"];

/**
 * 새 알림에 반응: 평소 표정은 캐릭터에 가장 가까운(가장 오래된) 알림을 따르지만, 알림이
 * 새로 오면 REACTION_MS 동안 그 알림의 표정을 짓는다. 그 사이 또 오면 새 알림으로 다시
 * 센다. 반응 중인 알림이 닫히면 바로 끝낸다.
 */
const REACTION_MS = 3000;
const reaction = ref<{ id: string; mood: MateMood } | null>(null);
let reactionTimer: number | undefined;

/** 창이 열릴 때의 상태를 읽기 전에는 반응하지 않는다. 그때 떠 있던 알림은 새로 온 것이 아니다 */
let statePrimed = false;

function onStateChange(next: MateState, previous: MateState) {
  if (!statePrimed) return;
  const before = new Set(previous.toasts.map((t) => t.id));
  const arrived = next.toasts.filter((t) => !before.has(t.id)).pop();
  if (arrived) {
    // 쓰다듬는 중이어도 새 알림이 먼저다. pet 모션은 길 수 있어 끝까지 두면 알림이 가려진다
    stopPetting();
    reaction.value = arrived;
    window.clearTimeout(reactionTimer);
    reactionTimer = window.setTimeout(() => (reaction.value = null), REACTION_MS);
  } else if (reaction.value && !next.toasts.some((t) => t.id === reaction.value?.id)) {
    reaction.value = null;
    window.clearTimeout(reactionTimer);
  }
}

/** 커서 위치(창 가운데 기준, 창 높이 단위). 3D 캐릭터의 시선이 따라간다 */
const cursor = ref<{ x: number; y: number } | null>(null);
// 2D 캐릭터는 쓰지 않으므로 3D 일 때만 Rust 에 커서 위치를 보내 달라고 한다
watch(model, (m) => {
  if (!m) cursor.value = null;
  void invoke("set_mate_tracks_cursor", { enabled: m !== null });
});

/** 2D 그림 비율을 못 읽었을 때 쓰는 가로/세로(내장 캐릭터 비율) */
const SPRITE_ASPECT = 2 / 3;
/**
 * 3D 모델의 고정 여백(머리 위, 발밑). 있으면 움직이는 윤곽에서 재지 않고 이 값을
 * Rust 가 쓴다. 2D 는 그림이 거의 안 움직여서 윤곽에서 잰 값으로 충분하다.
 */
let fixedInsets = false;

/** 3D 모델: 양팔을 다 벌려도 안 잘리는 폭으로 창을 넓히고, 여백을 고정한다 */
function onLayout(layout: MateLayout) {
  fixedInsets = true;
  drawInsets.top = layout.topInset;
  drawInsets.bottom = layout.bottomInset;
  void invoke("set_mate_layout", {
    aspect: layout.aspect,
    topInset: layout.topInset,
    bottomInset: layout.bottomInset,
  });
}

/** 2D: 창을 idle 그림 비율로 맞추고, 여백은 그림 윤곽에서 잰다 */
function useSpriteLayout(aspect: number) {
  fixedInsets = false;
  void invoke("set_mate_layout", { aspect, topInset: null, bottomInset: null });
}

/**
 * 쓰다듬기: 버튼을 누르지 않은 채 머리 쪽(그림 위쪽 1/3)을 좌우로 여러 번 문지르면
 * 잠깐 `pet` 상태가 된다. 떠 있는 알림의 상태보다 우선하지만 새 알림이 오면 물러난다.
 * 커서가 지나가다 흔들린 정도로는 걸리지 않게, 한 획이 PET_MIN_STROKE 이상인 왕복만
 * 센다. 손을 멈추고 PET_HOLD_MS 가 지나면 풀리는데, 3D 캐릭터가 pet 모션 파일을
 * 재생 중이면 그 회차가 끝날 때까지 더 기다린다.
 */
const PET_REVERSALS = 5;
const PET_WINDOW_MS = 1500;
const PET_HOLD_MS = 3000;
/** 아래 두 거리의 기준이 되는 창 높이(px): 크기 1.0 일 때의 높이(mate.rs `HEIGHT`) */
const PET_BASE_HEIGHT = 300;
/** 한 획으로 치는 최소 거리(기준 높이에서의 px). 창 크기에 비례해 줄고 는다 */
const PET_MIN_STROKE = 20;
/** 이만큼 되돌아와야 방향을 바꾼 것으로 본다(기준 높이에서의 px). 손떨림 무시 */
const PET_TURN = 4;
/** 창이 작아져도 방향 전환 판정은 이 밑으로 내려가지 않는다(px) */
const PET_TURN_FLOOR = 2;
/** 머리로 치는 범위: 그림 높이의 위쪽 이 비율 */
const PET_HEAD_SHARE = 1 / 3;
const petting = ref(false);
const shownMood = computed<MateMood>(() => {
  if (petting.value) return "pet";
  return reaction.value?.mood ?? state.value.mood;
});
/** 지금 획의 시작점, 가장 멀리 간 점, 방향(-1/1, 0 은 아직 모름) */
let strokeStart = 0;
let strokeFar = 0;
let strokeDir = 0;
let petReversals: number[] = [];
let petTimer: number | undefined;

/** 그림의 위아래 빈 띠(창 높이 대비). 머리 범위를 정하는 데 쓴다 */
const drawInsets = { top: 0, bottom: 0 };

function overHead(clientY: number) {
  const h = window.innerHeight;
  const top = h * drawInsets.top;
  const drawn = h * (1 - drawInsets.top - drawInsets.bottom);
  return clientY >= top && clientY <= top + drawn * PET_HEAD_SHARE;
}

function resetStroke(x: number) {
  strokeStart = x;
  strokeFar = x;
  strokeDir = 0;
}

function stopPetting() {
  window.clearTimeout(petTimer);
  petting.value = false;
  petReversals = [];
}

/** 손을 멈춘 지 PET_HOLD_MS 가 지났다. 재생 중인 pet 모션이 있으면 그 회차까지만 더 둔다 */
function finishPetting() {
  const remaining = rendererRef.value?.motionRemainingMs?.() ?? 0;
  if (remaining > 0) petTimer = window.setTimeout(stopPetting, remaining);
  else stopPetting();
}

function trackPetting(e: PointerEvent) {
  const x = e.clientX;
  if (!overHead(e.clientY)) {
    resetStroke(x);
    petReversals = [];
    return;
  }
  // 캐릭터를 작게 쓰면 머리도 좁아진다. 거리 기준이 그대로면 머리 폭을 다 써야 한 획이 된다
  const scale = window.innerHeight / PET_BASE_HEIGHT;
  const turn = Math.max(PET_TURN_FLOOR, PET_TURN * scale);
  if (strokeDir === 0) {
    if (Math.abs(x - strokeStart) >= turn) {
      strokeDir = Math.sign(x - strokeStart);
      strokeFar = x;
    }
    return;
  }
  if ((x - strokeFar) * strokeDir > 0) {
    strokeFar = x;
    return;
  }
  if ((strokeFar - x) * strokeDir < turn) return;

  // 되돌아왔다. 방금 끝난 획이 충분히 길었으면 한 번으로 센다
  const long = Math.abs(strokeFar - strokeStart) >= PET_MIN_STROKE * scale;
  strokeStart = strokeFar;
  strokeFar = x;
  strokeDir = -strokeDir;
  if (!long) return;

  const now = performance.now();
  petReversals = petReversals.filter((t) => now - t < PET_WINDOW_MS);
  petReversals.push(now);
  if (petReversals.length < PET_REVERSALS) return;
  petting.value = true;
  window.clearTimeout(petTimer);
  petTimer = window.setTimeout(finishPetting, PET_HOLD_MS);
}

/** 지금 그리는 캐릭터와 그 파일 상태. 같으면 다시 읽지 않는다(보기 방식만 바뀐 경우) */
let loadedKey = "";
/** 고르는 사이 다른 선택이 오면 늦게 끝난 쪽을 버린다 */
let loadSeq = 0;

/** 캐릭터 폴더에 든 모션 파일. 파일이 없거나 못 읽은 상태는 idle 모션으로 대신한다 */
async function loadMotions(user: UserMateCharacter): Promise<MateMotions> {
  const motions: MateMotions = {};
  await Promise.all(
    MOTION_NAMES.filter((mood) => user.motions.includes(mood)).map(async (mood) => {
      try {
        motions[mood] = await invoke<ArrayBuffer>("read_mate_motion", { id: user.id, mood });
      } catch (e) {
        console.warn(`[mate] motion for "${mood}" could not be read:`, e);
      }
    }),
  );
  return motions;
}

async function showSprites(id: string, set: SpriteSet) {
  const previous = sprites.value;
  character.value = id;
  sprites.value = set;
  model.value = null;
  if (previous !== set) releaseSprites(previous);
  const aspect = (set.idle ? await imageAspect(set.idle) : null) ?? SPRITE_ASPECT;
  // 여백을 뺀 안쪽이 그림 비율이 되게 창을 잡는다. 창 높이는 크기 설정으로 정해지니
  // 그림은 위 여백만큼 작아진다
  useSpriteLayout((aspect * (1 - SPRITE_PAD.top)) / (1 - 2 * SPRITE_PAD.side));
}

function showBuiltin(id: string) {
  loadedKey = id;
  void showSprites(id, BUILTIN_SPRITES[id] ?? BUILTIN_SPRITES.toast);
}

async function loadCharacter() {
  const seq = ++loadSeq;
  const appearance = await invoke<MateAppearance>("get_mate_appearance");
  framing.value = appearance.framing;
  const id = appearance.character;
  if (BUILTIN_SPRITES[id]) {
    if (loadedKey !== id) showBuiltin(id);
    return;
  }

  // 사용자 캐릭터. 폴더에서 치워졌으면 토스트로 대신한다
  const characters = await invoke<UserMateCharacter[]>("list_mate_characters");
  const user = characters.find((c) => c.id === id);
  if (seq !== loadSeq) return;
  if (!user) {
    if (loadedKey !== "toast") showBuiltin("toast");
    return;
  }
  const key = `${user.id}|${user.stamp}`;
  if (key === loadedKey) return;

  // loadedKey 는 다 읽어서 그릴 때 적는다. 읽기 전에 적으면, 읽는 사이 같은 캐릭터로
  // 다시 불렸을 때 앞선 쪽은 밀려나고 뒤쪽은 이미 그린 줄 알고 그만둬서 아무도 그리지 않는다
  try {
    if (user.kind === "vrm") {
      const [data, motions] = await Promise.all([
        invoke<ArrayBuffer>("read_mate_vrm", { id }),
        loadMotions(user),
      ]);
      if (seq !== loadSeq) return;
      loadedKey = key;
      character.value = id;
      model.value = { data, motions };
      // 3D 를 그리는 동안 2D 그림은 쓰지 않는다. 사용자 그림이었으면 놓아준다
      releaseSprites(sprites.value);
      sprites.value = BUILTIN_SPRITES.toast;
    } else {
      const set = await loadUserSprites(user);
      if (seq !== loadSeq) {
        releaseSprites(set);
        return;
      }
      if (!set.idle) throw new Error(`${id}: idle image could not be read`);
      loadedKey = key;
      await showSprites(id, set);
    }
  } catch (e) {
    // 밀려난 쪽의 실패가 새로 고른 캐릭터를 토스트로 덮지 않게 한다
    if (seq !== loadSeq) return;
    console.warn(`[mate] ${id} failed, falling back to the toast:`, e);
    showBuiltin("toast");
  }
}

function onModelError(reason: unknown) {
  console.warn("[mate] 3D model failed, falling back to 2D:", reason);
  showBuiltin("toast");
}

/** 창에서 클릭을 받을 영역을 Rust 에 알린다. 그 밖은 뒤 창으로 클릭이 통과한다 */
const CELL = 4;
/** 격자 칸 수 상한(Rust MAX_MASK_CELLS 보다 작게). 창이 크면 칸을 키운다 */
const MAX_CELLS = 60_000;
const ALPHA_THRESHOLD = 40;
let lastMaskKey = "";

async function reportHitMask() {
  await nextTick();
  const source = rendererRef.value?.maskSource();
  if (!source) return;

  const area = window.innerWidth * window.innerHeight;
  const cell = Math.max(CELL, Math.ceil(Math.sqrt(area / MAX_CELLS)));
  const cols = Math.ceil(window.innerWidth / cell);
  const rows = Math.ceil(window.innerHeight / cell);
  const canvas = document.createElement("canvas");
  canvas.width = cols;
  canvas.height = rows;
  const ctx = canvas.getContext("2d", { willReadFrequently: true });
  if (!ctx) return;

  // 움직임 효과(transform)와 무관하게 창 기준으로, 화면과 같은 맞춤(contain)으로 그린다
  drawContained(ctx, source, cols, rows);
  const alpha = ctx.getImageData(0, 0, cols, rows).data;
  const opaque = (c: number, r: number) =>
    c >= 0 &&
    r >= 0 &&
    c < cols &&
    r < rows &&
    alpha[(r * cols + c) * 4 + 3] > ALPHA_THRESHOLD;

  // 한 칸씩 넓혀서 움직이는 동안에도 윤곽 가장자리가 클릭되게 한다
  let cells = "";
  for (let r = 0; r < rows; r++) {
    for (let c = 0; c < cols; c++) {
      const hit =
        opaque(c, r) ||
        opaque(c - 1, r) ||
        opaque(c + 1, r) ||
        opaque(c, r - 1) ||
        opaque(c, r + 1);
      cells += hit ? "1" : "0";
    }
  }
  // 고정 여백이 있으면 Rust 가 이 값을 쓰지 않으니, 창 전체를 픽셀 단위로 훑지 않는다
  const { topInset, bottomInset } = fixedInsets
    ? { topInset: 0, bottomInset: 0 }
    : measureInsets(source);
  if (!fixedInsets) {
    drawInsets.top = topInset;
    drawInsets.bottom = bottomInset;
  }
  const key = `${cells}|${topInset}|${bottomInset}`;
  if (key === lastMaskKey) return;
  lastMaskKey = key;
  await invoke("set_mate_hit_mask", { cols, rows, cells, topInset, bottomInset });
}

/**
 * `object-contain` 처럼 비율을 지켜 가운데에 그린다. 창은 idle 그림 비율이지만 다른 상태
 * 그림의 비율이 다를 수 있다. 3D 캔버스는 창과 비율이 같아 창을 꽉 채운다.
 * 2D 는 화면(MateSprite)과 같은 여백 안쪽에 그린다.
 */
function drawContained(
  ctx: CanvasRenderingContext2D,
  source: CanvasImageSource,
  fullWidth: number,
  fullHeight: number,
) {
  const pad = model.value ? { top: 0, side: 0 } : SPRITE_PAD;
  const left = fullWidth * pad.side;
  const top = fullHeight * pad.top;
  const width = fullWidth * (1 - 2 * pad.side);
  const height = fullHeight * (1 - pad.top);
  const [sw, sh] =
    source instanceof HTMLImageElement
      ? [source.naturalWidth, source.naturalHeight]
      : source instanceof HTMLCanvasElement
        ? [source.width, source.height]
        : [0, 0];
  if (!sw || !sh) {
    ctx.drawImage(source, left, top, width, height);
    return;
  }
  const k = Math.min(width / sw, height / sh);
  ctx.drawImage(
    source,
    left + (width - sw * k) / 2,
    top + (height - sh * k) / 2,
    sw * k,
    sh * k,
  );
}

/**
 * 그림 위(머리 위)와 아래(발밑)의 빈 띠가 창 높이에서 차지하는 비율을 픽셀 단위로 잰다.
 * Rust 가 이 값으로 토스트를 머리 위에 붙이고 발을 바닥이나 창 가장자리에 맞춘다.
 * 위의 격자는 4px 단위인 데다 한 칸 넓혀 두어서, 그걸로 재면 발이 몇 픽셀 뜬다.
 */
function measureInsets(source: CanvasImageSource) {
  const width = window.innerWidth;
  const height = window.innerHeight;
  const canvas = document.createElement("canvas");
  canvas.width = width;
  canvas.height = height;
  const ctx = canvas.getContext("2d", { willReadFrequently: true });
  if (!ctx) return { topInset: 0, bottomInset: 0 };
  drawContained(ctx, source, width, height);
  const alpha = ctx.getImageData(0, 0, width, height).data;
  const rowHasDrawing = (y: number) => {
    for (let x = 0; x < width; x++) {
      if (alpha[(y * width + x) * 4 + 3] > ALPHA_THRESHOLD) return true;
    }
    return false;
  };

  let top = 0;
  while (top < height && !rowHasDrawing(top)) top++;
  // 아무것도 안 그려졌으면 여백이 없는 것으로 본다
  if (top === height) return { topInset: 0, bottomInset: 0 };
  let bottom = 0;
  while (!rowHasDrawing(height - 1 - bottom)) bottom++;
  return { topInset: top / height, bottomInset: bottom / height };
}

/**
 * 캐릭터 위에서 Ctrl+휠로 크기를 바꾼다. 터치패드는 작은 휠 이벤트를 잔뜩 보내므로
 * 일반 마우스 한 칸(100)쯤 쌓일 때마다 한 단계씩 바꾼다.
 */
const SCALE_STEP = 0.1;
const WHEEL_NOTCH = 100;
const scale = ref(1);
let wheelAccum = 0;

async function onWheel(e: WheelEvent) {
  if (!e.ctrlKey) return;
  // WebView 가 페이지를 확대하지 않게 막는다
  e.preventDefault();
  wheelAccum += e.deltaY;
  if (Math.abs(wheelAccum) < WHEEL_NOTCH) return;
  // 휠을 위로(음수) 굴리면 커진다
  const steps = -Math.trunc(wheelAccum / WHEEL_NOTCH);
  wheelAccum %= WHEEL_NOTCH;
  // 응답을 기다리는 사이 다음 휠이 와도 이어서 계산되게 먼저 반영한다
  const next = Math.min(
    MATE_SCALE_MAX,
    Math.max(MATE_SCALE_MIN, scale.value + steps * SCALE_STEP),
  );
  scale.value = next;
  scale.value = await invoke<number>("set_mate_scale", { scale: next });
}

/**
 * 투명도와 밝기. 투명도는 커서가 캐릭터 위에 있는 동안만 풀린다. 클릭 통과 중에는 웹뷰가
 * 마우스를 못 보므로 Rust 폴러가 `mate-hover` 로 알려 준다. 밝기는 캐릭터마다 따로 기억한다.
 * 2D 는 그림에 CSS 밝기를 걸고, 3D 는 조명 세기를 바꾼다(MateScene.setBrightness).
 */
const opacity = ref(1);
const hovering = ref(false);
const brightness = ref(1);
const lookStyle = computed(() => ({
  opacity: hovering.value ? 1 : opacity.value,
  filter: model.value || brightness.value === 1 ? undefined : `brightness(${brightness.value})`,
}));

watch(character, async (id) => {
  const value = await invoke<number>("get_mate_brightness", { character: id });
  // 읽는 사이 다른 캐릭터로 바뀌었으면 그쪽 값이 따로 온다
  if (character.value === id) brightness.value = value;
});

/** 오른쪽 클릭: 설정·메이트 끄기·종료 메뉴. 창이 작아 페이지 메뉴는 잘려서 OS 메뉴를 띄운다 */
function onContextMenu() {
  void invoke("show_mate_menu");
}

/** 누른 채 조금 움직이면 창 이동, 그대로 떼면 클릭 */
const DRAG_THRESHOLD = 4;
let press: { x: number; y: number } | null = null;

function onPointerDown(e: PointerEvent) {
  if (e.button !== 0) return;
  press = { x: e.screenX, y: e.screenY };
}

function onPointerMove(e: PointerEvent) {
  if (!press) {
    trackPetting(e);
    return;
  }
  if (Math.hypot(e.screenX - press.x, e.screenY - press.y) > DRAG_THRESHOLD) {
    press = null;
    void getCurrentWebviewWindow().startDragging();
  }
}

/**
 * 끄는 동안의 몸짓. 창 끌기는 OS 의 창 이동이라 그동안 웹뷰에 마우스 이벤트가 오지 않는다.
 * 그래서 Rust 폴러가 창이 움직인 속도를 `mate-drag` 로 보내고(창 높이/초), 버튼을 놓으면
 * null 을 보낸다.
 * - 3D 캐릭터와 걷는 그림(walk.webp)이 있는 2D 캐릭터는 옆으로 끄는 동안 그쪽으로 걷는다.
 *   위아래로 끌거나 천천히 끌면 걷지 않는다.
 * - 걷지 않는 동안은 끌려가는 쪽 반대로 발이 처지게 기운다. 멈춰 잡고 있으면 바로 선다.
 * - 놓으면 쿵 착지한다.
 */
/** 이 빠르기(창 높이/초)를 넘으면 걷기 시작하고, 걷는 중에는 STOP 아래로 떨어져야 멈춘다 */
const WALK_START = 0.6;
const WALK_STOP = 0.25;
/** 폴러 한 틱이 비어 속도가 0 으로 튀어도 걸음이 끊기지 않게 이만큼 기다렸다 멈춘다 */
const WALK_STOP_MS = 250;
/** 이 빠르기에서 가장 많이 기운다 */
const TILT_FULL_SPEED = 3;
const gesture = ref<MateGesture>(GESTURE_REST);
/** 착지 횟수. 오를 때마다 쿵 하고 내려앉는 반응을 한 번 보인다 */
const lands = ref(0);
let walkStopTimer: number | undefined;

/** 지금 캐릭터가 걸을 수 있다. 3D 는 걷기 모션이 없어도 내장 걷기로 걷고, 2D 는 걷는 그림이 있어야 한다 */
const canWalk = computed(() => (model.value ? true : Boolean(sprites.value.walk)));

function onDrag(v: { vx: number; vy: number } | null) {
  if (!v) {
    window.clearTimeout(walkStopTimer);
    walkStopTimer = undefined;
    gesture.value = GESTURE_REST;
    lands.value++;
    return;
  }
  const speed = Math.abs(v.vx);
  const dir = Math.sign(v.vx) as -1 | 0 | 1;
  const current = gesture.value.walk;
  const starts = canWalk.value && speed >= WALK_START && speed >= Math.abs(v.vy);
  const keeps = current !== 0 && dir === current && speed >= WALK_STOP;
  if (starts || keeps) {
    window.clearTimeout(walkStopTimer);
    walkStopTimer = undefined;
    gesture.value = { tilt: 0, walk: starts ? dir : current, speed };
    return;
  }
  const tilt = Math.max(-1, Math.min(1, v.vx / TILT_FULL_SPEED));
  if (current === 0) {
    gesture.value = { tilt, walk: 0, speed: 0 };
    return;
  }
  // 걷던 중 느려졌다. 잠깐 기다려 보고 그래도 느리면 멈춰 선다
  walkStopTimer ??= window.setTimeout(() => {
    walkStopTimer = undefined;
    gesture.value = { tilt: 0, walk: 0, speed: 0 };
  }, WALK_STOP_MS);
}

/** 클릭 횟수. 오를 때마다 캐릭터가 콕 찔린 반응을 한 번 보인다 */
const pokes = ref(0);

async function onPointerUp() {
  if (!press) return;
  press = null;
  // 드래그로 끝난 누름은 위에서 press 가 비워져 여기까지 오지 않는다
  pokes.value++;
  const { id, source_hwnd } = state.value;
  if (!id) return;
  await invoke("activate_source", { hwnd: source_hwnd, id });
}

onMounted(async () => {
  unlisteners.push(
    await listen<MateState>("mate-state", (e) => {
      const previous = state.value;
      state.value = e.payload;
      onStateChange(e.payload, previous);
    }),
    // 메이트 탭에서 캐릭터나 보기 방식을 바꿨다
    await listen("mate-config", () => void loadCharacter()),
    await listen<{ x: number; y: number }>("mate-cursor", (e) => {
      cursor.value = e.payload;
    }),
    // 설정 화면에서 크기를 바꿨다
    await listen<number>("mate-scale", (e) => {
      scale.value = e.payload;
    }),
    await listen<number>("mate-opacity", (e) => {
      opacity.value = e.payload;
    }),
    await listen<boolean>("mate-hover", (e) => {
      hovering.value = e.payload;
    }),
    await listen<{ character: string; brightness: number }>("mate-brightness", (e) => {
      if (e.payload.character === character.value) brightness.value = e.payload.brightness;
    }),
    await listen<{ vx: number; vy: number } | null>("mate-drag", (e) => onDrag(e.payload)),
  );
  // 창 크기가 바뀌면 클릭 영역 격자도 다시 잰다
  window.addEventListener("resize", onResize);
  // 리스너가 붙기 전에 지나간 이벤트가 있을 수 있어 현재 상태를 직접 읽는다
  state.value = await invoke<MateState>("get_mate_state");
  statePrimed = true;
  scale.value = await invoke<number>("get_mate_scale");
  opacity.value = await invoke<number>("get_mate_opacity");
  brightness.value = await invoke<number>("get_mate_brightness", { character: character.value });
  await loadCharacter();
});

function onResize() {
  void reportHitMask();
}

onUnmounted(() => {
  window.removeEventListener("resize", onResize);
  for (const unlisten of unlisteners) unlisten();
  window.clearTimeout(petTimer);
  window.clearTimeout(reactionTimer);
  window.clearTimeout(walkStopTimer);
});
</script>

<template>
  <!-- 창 전체가 캐릭터다. 알림 내용은 이 창 위에 쌓이는 토스트가 보여준다 -->
  <div
    class="fixed inset-0 select-none overflow-hidden transition-opacity duration-300 motion-reduce:transition-none"
    :class="{ 'cursor-pointer': state.id }"
    :style="lookStyle"
    @contextmenu.prevent="onContextMenu"
    @pointerdown="onPointerDown"
    @pointermove="onPointerMove"
    @pointerup="onPointerUp"
    @pointerleave="resetStroke($event.clientX)"
    @wheel="onWheel"
  >
    <MateModel
      v-if="model"
      ref="rendererRef"
      :mood="shownMood"
      :source="model"
      :cursor="cursor"
      :framing="framing"
      :poke="pokes"
      :brightness="brightness"
      :gesture="gesture"
      :land="lands"
      @change="reportHitMask"
      @error="onModelError"
      @layout="onLayout"
    />
    <MateSprite
      v-else
      ref="rendererRef"
      :mood="shownMood"
      :character="character"
      :sprites="sprites"
      :poke="pokes"
      :gesture="gesture"
      :land="lands"
      @change="reportHitMask"
    />
  </div>
</template>
