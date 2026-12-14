<script setup lang="ts">
import { computed, onUnmounted, ref, shallowRef, watch } from "vue";
import { GESTURE_REST, type MateGesture, type MateMood } from "../../types";
import { frameUnion, SPRITE_PAD, type SpriteSet } from "./mateSprites";

/**
 * 효과가 잘리지 않게 그림을 여백 안쪽에 둔다 (SPRITE_PAD 참고). 창 전체가 뷰포트라
 * vh/vw 로 준다. 퍼센트 padding 은 위쪽도 너비 기준이라 쓰지 않는다
 */
const padStyle = {
  paddingTop: `${SPRITE_PAD.top * 100}vh`,
  paddingInline: `${SPRITE_PAD.side * 100}vw`,
};

const props = defineProps<{
  mood: MateMood;
  /** 캐릭터 id. 바뀌면 전환 효과를 다시 준다 */
  character: string;
  /** 상태 → 그림. idle 은 반드시 있다 */
  sprites: SpriteSet;
  /** 클릭할 때마다 1씩 오른다. 바뀌면 콕 찔린 반응을 한 번 보여준다 */
  poke: number;
  /** 끄는 동안의 몸짓 */
  gesture?: MateGesture;
  /** 끌다 놓을 때마다 1씩 오른다. 바뀌면 착지 반응을 한 번 보여준다 */
  land?: number;
}>();

const emit = defineEmits<{
  /** 그려진 윤곽이 바뀜 → 클릭 영역 재계산 */
  change: [];
}>();

const imgRef = ref<HTMLImageElement | null>(null);
/**
 * 콕 찔린 반응을 보여주는 중. 눌림 효과(--animate-mate-poke, 0.45초)보다 길게 두어
 * 놀란 얼굴이 눈에 들어올 시간을 준다. 원격 화면처럼 프레임이 성긴 곳에서도 보이게.
 */
const POKE_MS = 700;
const poking = ref(false);
const gesture = computed(() => props.gesture ?? GESTURE_REST);
/** 걷는 그림을 보여주는 중. 그림이 없는 캐릭터는 Mate.vue 가 걷게 하지 않는다 */
const walking = computed(() => gesture.value.walk !== 0 && Boolean(props.sprites.walk));
const sprite = computed(() => {
  // 찔린 동안은 놀란 얼굴. 그 그림이 없는 캐릭터는 눌림 효과만 보인다
  if (poking.value && props.sprites.poke) return props.sprites.poke;
  if (walking.value) return props.sprites.walk;
  return props.sprites[props.mood] ?? props.sprites.idle;
});

/**
 * 끌려가며 기우는 최대 각도. 창 여백(SPRITE_PAD)이 좁아서, 더 기울면 발끝이 창 밖으로
 * 잘린다. 잡는 곳은 대개 머리나 몸통 위쪽이라 그 근처(TILT_ORIGIN)를 축으로 돈다.
 */
const MAX_TILT_DEG = 8;
const tiltStyle = computed(() => ({
  transform: `rotate(${gesture.value.tilt * MAX_TILT_DEG}deg)`,
}));

/** 착지 반응(--animate-mate-land, 0.55초) */
const LAND_MS = 550;
const landing = ref(false);
let landTimer: number | undefined;

/** 움직이는 그림의 모든 프레임을 겹친 윤곽. 정지 그림이면 null 이고 img 를 그대로 잰다 */
const unionMask = shallowRef<HTMLCanvasElement | null>(null);

async function onLoad() {
  const url = sprite.value;
  unionMask.value = null;
  emit("change");
  if (!url) return;
  const union = await frameUnion(url);
  // 기다리는 사이 다른 그림으로 바뀌었으면 버린다
  if (!union || sprite.value !== url) return;
  unionMask.value = union;
  emit("change");
}

let pokeTimer: number | undefined;

watch(
  () => props.poke,
  () => {
    // 반응 중에 또 누르면 처음부터 다시: 한 프레임 껐다가 켠다
    poking.value = false;
    window.clearTimeout(pokeTimer);
    requestAnimationFrame(() => {
      poking.value = true;
      pokeTimer = window.setTimeout(() => (poking.value = false), POKE_MS);
    });
  },
);

watch(
  () => props.land,
  () => {
    landing.value = false;
    window.clearTimeout(landTimer);
    requestAnimationFrame(() => {
      landing.value = true;
      landTimer = window.setTimeout(() => (landing.value = false), LAND_MS);
    });
  },
);

onUnmounted(() => {
  window.clearTimeout(pokeTimer);
  window.clearTimeout(landTimer);
});

defineExpose({
  /** 클릭 영역 계산에 쓸 그림. 아직 못 읽었으면 null */
  maskSource: (): CanvasImageSource | null => {
    if (unionMask.value) return unionMask.value;
    const img = imgRef.value;
    return img?.complete && img.naturalWidth ? img : null;
  },
});
</script>

<template>
  <!-- 상태가 바뀔 때 살짝 커지며 전환, 안쪽 그림은 발을 붙인 채 숨쉰다 -->
  <div
    :key="`${character}-${mood}`"
    class="size-full animate-in zoom-in-95 fade-in duration-300 motion-reduce:animate-none"
    :style="padStyle"
  >
    <!-- 끌려가며 기울기. 값이 바뀔 때마다 부드럽게 따라간다 -->
    <div
      class="size-full origin-[50%_30%] transition-transform duration-200 ease-out motion-reduce:transition-none"
      :style="tiltStyle"
    >
      <!-- 클릭·착지 반응은 숨쉬기와 겹쳐 보이도록 한 겹 바깥에서 준다 -->
      <div
        class="size-full origin-bottom motion-reduce:animate-none"
        :class="{ 'animate-mate-poke': poking, 'animate-mate-land': landing && !poking }"
      >
        <img
          ref="imgRef"
          :src="sprite"
          alt=""
          draggable="false"
          class="size-full origin-bottom object-contain motion-reduce:animate-none"
          :class="[
            mood === 'pet' && !walking ? 'animate-mate-pet' : 'animate-mate-breathe',
            { '-scale-x-100': walking && gesture.walk < 0 },
          ]"
          @load="onLoad"
        />
      </div>
    </div>
  </div>
</template>
