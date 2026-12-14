<script setup lang="ts">
import { onMounted, onUnmounted, ref, watch } from "vue";
import type { MateFraming, MateGesture, MateMood } from "../../types";
import { type MateLayout, type MateMotions, MateScene } from "./mateScene";

/** 한 번에 같이 바뀌는 묶음: 모델과 그 모델에 입힐 모션들 */
export interface MateModelSource {
  /** VRM 파일 내용 */
  data: ArrayBuffer;
  /** 모션 파일(.vrma) 내용: 상태별과 걷기. 없는 상태는 기본 포즈 */
  motions: MateMotions;
}

const props = defineProps<{
  mood: MateMood;
  source: MateModelSource;
  /** 커서 위치(창 가운데 기준, 창 높이 단위). 모르면 null */
  cursor: { x: number; y: number } | null;
  framing: MateFraming;
  /** 클릭할 때마다 1씩 오른다. 바뀌면 콕 찔린 반응을 한 번 보여준다 */
  poke: number;
  /** 밝기(1 = 기본). 조명 세기로 적용한다 */
  brightness?: number;
  /** 끄는 동안의 몸짓 */
  gesture?: MateGesture;
  /** 끌다 놓을 때마다 1씩 오른다. 바뀌면 착지 반응을 한 번 보여준다 */
  land?: number;
}>();

const emit = defineEmits<{
  /** 그려진 윤곽이 바뀌었을 수 있음 → 클릭 영역 재계산 */
  change: [];
  /** 모델을 못 읽음 → 2D 로 대체 */
  error: [reason: unknown];
  /** 창 모양과 고정 여백이 정해졌거나 바뀜(모델 로드, 보기 방식 변경) */
  layout: [layout: MateLayout];
}>();

/** 움직이는 동안 클릭 영역을 다시 재는 간격 */
const MASK_INTERVAL_MS = 400;

const canvasRef = ref<HTMLCanvasElement | null>(null);
const loaded = ref(false);
let scene: MateScene | null = null;
let resizeObserver: ResizeObserver | null = null;
let lastMaskAt = 0;

async function load(source: MateModelSource) {
  if (!scene) return;
  try {
    // 더 새 모델에 밀려난 로드면 그쪽이 끝나면서 알린다
    if (!(await scene.load(source.data, source.motions))) return;
    loaded.value = true;
    emit("layout", scene.layout);
  } catch (e) {
    emit("error", e);
  }
}

onMounted(async () => {
  const canvas = canvasRef.value;
  if (!canvas) return;
  try {
    scene = new MateScene(canvas, canvas.clientWidth, canvas.clientHeight);
  } catch (e) {
    // WebGL 을 못 쓰는 환경
    emit("error", e);
    return;
  }
  // 크기 조절로 창이 바뀌면 캔버스도 따라간다
  resizeObserver = new ResizeObserver(() =>
    scene?.resize(canvas.clientWidth, canvas.clientHeight),
  );
  resizeObserver.observe(canvas);
  scene.setMood(props.mood);
  scene.setFraming(props.framing);
  scene.setBrightness(props.brightness ?? 1);
  scene.onFrame = () => {
    if (!loaded.value) return;
    const now = performance.now();
    if (now - lastMaskAt < MASK_INTERVAL_MS) return;
    lastMaskAt = now;
    emit("change");
  };
  await load(props.source);
  scene.start();
});

watch(
  () => props.mood,
  (mood) => scene?.setMood(mood),
);
watch(
  () => props.source,
  (source) => void load(source),
);
watch(
  () => props.brightness,
  (brightness) => scene?.setBrightness(brightness ?? 1),
);
watch(
  () => props.poke,
  () => scene?.poke(),
);
watch(
  () => props.gesture,
  (gesture) => gesture && scene?.setGesture(gesture),
);
watch(
  () => props.land,
  () => scene?.land(),
);
watch(
  () => props.cursor,
  (cursor) => scene?.setGaze(cursor),
);
watch(
  () => props.framing,
  (framing) => {
    if (!scene) return;
    scene.setFraming(framing);
    if (loaded.value) emit("layout", scene.layout);
  },
);

onUnmounted(() => {
  resizeObserver?.disconnect();
  scene?.dispose();
  scene = null;
});

defineExpose({
  /** 클릭 영역 계산에 쓸 그림. 아직 못 그렸으면 null */
  maskSource: (): CanvasImageSource | null =>
    loaded.value ? canvasRef.value : null,
  /** 지금 상태의 모션 파일이 이번 회차를 마칠 때까지 남은 시간(ms). 없으면 0 */
  motionRemainingMs: (): number => (scene?.motionRemaining() ?? 0) * 1000,
});
</script>

<template>
  <canvas ref="canvasRef" class="size-full" />
</template>
