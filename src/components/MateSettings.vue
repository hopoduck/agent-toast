<script setup lang="ts">
import { Button } from "@/components/ui/button";
import { Slider } from "@/components/ui/slider";
import { Switch } from "@/components/ui/switch";
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import {
  Box,
  FolderOpen,
  LayoutGrid,
  Share2,
  SlidersHorizontal,
  Smile,
  WandSparkles,
} from "@lucide/vue";
import {
  computed,
  defineAsyncComponent,
  onMounted,
  onUnmounted,
  ref,
  shallowReactive,
  watch,
} from "vue";
import { useI18n } from "vue-i18n";
import { toast } from "vue-sonner";
import MateCreateDialog from "./mate/MateCreateDialog.vue";
import MateGalleryDialog from "./mate/MateGalleryDialog.vue";
import type { MateModelSource } from "./mate/MateModel.vue";
import { BUILTIN_SPRITES, loadUserSprite } from "./mate/mateSprites";
import {
  BUILTIN_MATE_CHARACTERS,
  MATE_BRIGHTNESS_MAX,
  MATE_BRIGHTNESS_MIN,
  MATE_OPACITY_MIN,
  MATE_SCALE_MAX,
  MATE_SCALE_MIN,
  type HookConfig,
  type MateAppearance,
  type MateFraming,
  type SaveResult,
  type UserMateCharacter,
} from "../types";

// three.js 는 3D 캐릭터가 있을 때만 내려받는다
const MateModel = defineAsyncComponent(() => import("./mate/MateModel.vue"));

const { t } = useI18n();

const config = defineModel<HookConfig>({ required: true });

const props = defineProps<{
  /** 훅을 한 번이라도 저장했는지. 아직이면 켜기 스위치는 저장 버튼으로 반영한다 */
  configSaved: boolean;
}>();

const emit = defineEmits<{
  /** 켜기 스위치가 훅을 다시 저장했다 (Codex 재승인 안내 등) */
  "hooks-saved": [result: SaveResult];
}>();

const BUILTIN_NAME_KEYS: Record<string, string> = {
  toast: "mate.character_toast",
};

interface Card {
  id: string;
  name: string;
  kind: "sprite" | "vrm";
  /** 2D 미리보기 그림. 아직 못 읽었으면 undefined */
  image?: string;
  /** 갤러리에 공유할 수 있다(사용자 2D 캐릭터만) */
  shareable: boolean;
}

const appearance = ref<MateAppearance>({ character: "toast", framing: "full" });
const characters = ref<UserMateCharacter[]>([]);
const listed = ref(false);
/** 캐릭터 만들기 프롬프트 창 */
const creating = ref(false);
/** 갤러리 창 */
const browsing = ref(false);

/** 사용자 2D 캐릭터의 idle 그림(blob URL). 파일이 바뀌면(stamp) 다시 읽는다 */
const images = shallowReactive(new Map<string, { stamp: string; url: string }>());
/** 사용자 3D 캐릭터 미리보기용 모델. 파일이 바뀌면 다시 읽는다 */
const models = shallowReactive(new Map<string, { stamp: string; source: MateModelSource }>());
/** 미리보기를 못 그린 3D 캐릭터 */
const brokenModels = shallowReactive(new Set<string>());

const cards = computed<Card[]>(() => [
  ...BUILTIN_MATE_CHARACTERS.map((id) => ({
    id,
    name: t(BUILTIN_NAME_KEYS[id]),
    kind: "sprite" as const,
    image: BUILTIN_SPRITES[id]?.idle,
    shareable: false,
  })),
  ...characters.value.map((c) => ({
    id: c.id,
    name: c.name,
    kind: c.kind,
    image: images.get(c.id)?.url,
    // 갤러리에서 받은 캐릭터는 남의 것이라 다시 올리지 않는다
    shareable: !c.gallery_id,
  })),
]);

/** 고른 캐릭터가 목록에 없으면(폴더에서 치움) 메이트처럼 토스트를 고른 것으로 보인다 */
const selectedId = computed(() => {
  const id = appearance.value.character;
  if (!listed.value || cards.value.some((c) => c.id === id)) return id;
  return "toast";
});

async function select(id: string) {
  if (id === selectedId.value) return;
  appearance.value.character = id;
  appearance.value = await invoke<MateAppearance>("set_mate_appearance", { character: id });
}

/** 갤러리에서 받은 캐릭터를 목록에 올리고 바로 고른다 */
async function onInstalled(id: string) {
  await refresh();
  await select(id);
}

/**
 * 캐릭터를 zip 으로 묶어 다운로드 폴더에 두고 탐색기로 보여 준다. 제출 양식은 토스트 버튼으로
 * 연다: Windows 는 방금 클릭된 프로그램만 창을 앞으로 띄우게 해서, 탐색기와 브라우저를 한꺼번에
 * 열면 하나가 뒤에 깔린다.
 */
async function share(id: string) {
  try {
    await invoke<string>("share_mate_character", { id });
    toast.success(t("mate.share_done"), {
      description: t("mate.share_done_desc"),
      duration: 30_000,
      action: {
        label: t("mate.share_open_form"),
        onClick: () => void invoke("open_mate_submit_form"),
      },
    });
  } catch (e) {
    // 그대로는 올릴 수 없는 3D 캐릭터는 Rust 가 이유를 코드로 준다(mate_gallery::ERR_*)
    const code = String(e);
    if (code === "too_large") toast.error(t("mate.share_too_large"));
    else if (code === "no_redistribution") toast.error(t("mate.share_no_redistribution"));
    else toast.error(t("mate.share_error", { msg: code }));
  }
}

async function setFraming(framing: MateFraming) {
  appearance.value.framing = framing;
  appearance.value = await invoke<MateAppearance>("set_mate_appearance", { framing });
}

/** 미리보기용 idle 모션. 캐릭터 폴더에 없으면 코드로 만든 동작을 쓴다 */
function loadIdleMotion(c: UserMateCharacter) {
  if (!c.motions.includes("idle")) return Promise.resolve(undefined);
  return invoke<ArrayBuffer>("read_mate_motion", { id: c.id, mood: "idle" }).catch(
    () => undefined,
  );
}

async function loadPreview(c: UserMateCharacter) {
  try {
    if (c.kind === "sprite") {
      const url = await loadUserSprite(c, "idle");
      const old = images.get(c.id);
      images.set(c.id, { stamp: c.stamp, url });
      if (old) URL.revokeObjectURL(old.url);
    } else {
      const [data, idle] = await Promise.all([
        invoke<ArrayBuffer>("read_mate_vrm", { id: c.id }),
        loadIdleMotion(c),
      ]);
      brokenModels.delete(c.id);
      models.set(c.id, { stamp: c.stamp, source: { data, motions: idle ? { idle } : {} } });
    }
  } catch (e) {
    console.warn(`[mate] preview of ${c.id} failed:`, e);
  }
}

let lastList = "";

/**
 * 캐릭터 폴더를 다시 훑는다. 탭이 열려 있는 동안 계속 돌아서, 파일을 넣거나 지우면
 * 카드가 바로 생기거나 사라진다. 고른 캐릭터의 파일이 바뀌면 메이트도 다시 읽게 한다.
 */
async function refresh() {
  const list = await invoke<UserMateCharacter[]>("list_mate_characters");
  const signature = JSON.stringify(list);
  if (signature === lastList) return;
  const first = !listed.value;
  lastList = signature;

  const before = new Map(characters.value.map((c) => [c.id, c.stamp]));
  characters.value = list;
  listed.value = true;

  const ids = new Set(list.map((c) => c.id));
  for (const [id, entry] of images) {
    if (!ids.has(id)) {
      URL.revokeObjectURL(entry.url);
      images.delete(id);
    }
  }
  for (const id of models.keys()) if (!ids.has(id)) models.delete(id);

  for (const c of list) {
    const loaded = c.kind === "sprite" ? images.get(c.id) : models.get(c.id);
    if (loaded?.stamp !== c.stamp) void loadPreview(c);
  }

  // 폴더 없이 놓인 모델은 목록을 읽을 때 폴더로 옮겨지고 저장된 선택값도 따라 바뀐다.
  // 고른 캐릭터가 목록에 없으면 선택값을 다시 읽어 옛 id 를 붙들지 않는다
  if (appearance.value.character.startsWith("user:") && !list.some((c) => c.id === appearance.value.character)) {
    appearance.value = await invoke<MateAppearance>("get_mate_appearance");
  }

  // 고른 캐릭터가 생기거나, 사라지거나, 파일이 바뀌면 메이트에게 다시 그리게 한다
  const id = appearance.value.character;
  if (!first && before.get(id) !== list.find((c) => c.id === id)?.stamp) {
    await invoke("set_mate_appearance", {});
  }
}

const POLL_MS = 1500;
let pollTimer: number | undefined;

/** 메이트 크기 배율. 바로 적용·저장된다 */
const scale = ref(1);

async function onScaleInput(value: number[] | undefined) {
  const percent = value?.[0];
  if (percent === undefined) return;
  scale.value = await invoke<number>("set_mate_scale", { scale: percent / 100 });
}

/** 투명도. 바로 적용·저장된다 */
const opacity = ref(1);

async function onOpacityInput(value: number[] | undefined) {
  const percent = value?.[0];
  if (percent === undefined) return;
  opacity.value = await invoke<number>("set_mate_opacity", { opacity: percent / 100 });
}

/** 고른 캐릭터의 밝기. 캐릭터마다 따로 저장된다 */
const brightness = ref(1);

async function loadBrightness(id: string) {
  const value = await invoke<number>("get_mate_brightness", { character: id });
  if (selectedId.value === id) brightness.value = value;
}

watch(selectedId, (id) => void loadBrightness(id));

async function onBrightnessInput(value: number[] | undefined) {
  const percent = value?.[0];
  if (percent === undefined) return;
  brightness.value = await invoke<number>("set_mate_brightness", {
    character: selectedId.value,
    brightness: percent / 100,
  });
}

const toggling = ref(false);

/**
 * 켜고 끄면 메이트 신호 훅도 같이 들어가거나 빠져서, 저장된 설정에서 이 값만 바꿔 훅을
 * 다시 저장한다. 훅을 한 번도 저장하지 않았으면 저장 버튼으로 다른 설정과 함께 반영한다.
 */
async function onToggleEnabled(enabled: boolean) {
  config.value.mate_enabled = enabled;
  if (!props.configSaved) return;
  toggling.value = true;
  try {
    emit("hooks-saved", await invoke<SaveResult>("set_mate_enabled", { enabled }));
  } catch (e) {
    config.value.mate_enabled = !enabled;
    toast.error(t("mate.toggle_error", { msg: String(e) }));
  } finally {
    toggling.value = false;
  }
}

const unlisteners: UnlistenFn[] = [];

onMounted(async () => {
  unlisteners.push(
    // 캐릭터 위에서 Ctrl+휠로 바꾼 크기도 슬라이더에 반영한다
    await listen<number>("mate-scale", (e) => {
      scale.value = e.payload;
    }),
    // 캐릭터의 오른쪽 클릭 메뉴로 껐다. 훅 탭 저장 버튼이 옛 값으로 다시 켜지 않게 따라간다
    await listen<boolean>("mate-enabled", (e) => {
      config.value.mate_enabled = e.payload;
    }),
  );
  scale.value = await invoke<number>("get_mate_scale");
  opacity.value = await invoke<number>("get_mate_opacity");
  appearance.value = await invoke<MateAppearance>("get_mate_appearance");
  await refresh();
  void loadBrightness(selectedId.value);
  pollTimer = window.setInterval(() => void refresh(), POLL_MS);
});

onUnmounted(() => {
  for (const unlisten of unlisteners) unlisten();
  window.clearInterval(pollTimer);
  for (const { url } of images.values()) URL.revokeObjectURL(url);
});
</script>

<template>
  <div class="flex flex-1 min-h-0 flex-col gap-4 overflow-y-auto">
    <p class="anim-item text-[13px] text-muted-foreground" style="animation-delay:0ms">
      {{ t("mate.desc") }}
    </p>

    <!-- On/off -->
    <div
      class="anim-item flex items-center justify-between gap-3 rounded-[12px] border border-border bg-card px-3.5 py-3"
      style="animation-delay:20ms"
    >
      <span class="text-[15px] font-semibold text-foreground">{{ t("mate.title") }}</span>
      <Switch
        :model-value="config.mate_enabled"
        :disabled="toggling"
        @update:model-value="onToggleEnabled"
      />
    </div>

    <!-- 꺼져 있으면 아래는 흐리게 두고 누를 수 없게 한다 -->
    <div
      class="flex flex-col gap-4 transition-opacity duration-150"
      :class="{ 'opacity-50 pointer-events-none': !config.mate_enabled }"
      :inert="!config.mate_enabled"
    >
      <!-- Section: Character -->
      <section class="anim-item flex flex-col gap-1.5" style="animation-delay:40ms">
        <div class="flex items-center gap-1.5 px-1">
          <Smile :size="12" class="text-muted-foreground/50" />
          <span class="text-xs font-semibold uppercase tracking-[0.08em] text-muted-foreground/50">
            {{ t("mate.section_character") }}
          </span>
          <Button
            variant="outline"
            size="sm"
            class="ml-auto h-7 text-xs"
            @click="browsing = true"
          >
            <LayoutGrid /> {{ t("mate.gallery") }}
          </Button>
          <Button
            variant="outline"
            size="sm"
            class="h-7 text-xs"
            @click="invoke('open_mate_characters_dir')"
          >
            <FolderOpen /> {{ t("mate.open_characters") }}
          </Button>
        </div>
        <div class="rounded-[12px] border border-border overflow-hidden divide-y divide-border">
          <div class="grid grid-cols-4 auto-rows-fr gap-2 bg-card p-3">
            <button
              v-for="card in cards"
              :key="card.id"
              type="button"
              class="group/card relative flex min-w-0 flex-col items-center gap-1 rounded-[10px] border-2 px-1.5 pt-1.5 pb-2 transition-colors duration-100"
              :class="
                card.id === selectedId
                  ? 'border-primary bg-primary/8'
                  : 'border-border hover:bg-muted/40'
              "
              :title="card.name"
              @click="select(card.id)"
            >
              <div class="flex h-[104px] w-full items-end justify-center">
                <template v-if="card.kind === 'vrm'">
                  <MateModel
                    v-if="models.get(card.id) && !brokenModels.has(card.id)"
                    :key="models.get(card.id)!.stamp"
                    class="size-full"
                    mood="idle"
                    :source="models.get(card.id)!.source"
                    :cursor="null"
                    :framing="card.id === selectedId ? appearance.framing : 'full'"
                    :poke="0"
                    @error="brokenModels.add(card.id)"
                  />
                  <Box v-else :size="32" class="mb-8 text-muted-foreground/40" />
                </template>
                <img
                  v-else-if="card.image"
                  :src="card.image"
                  alt=""
                  draggable="false"
                  class="size-full object-contain"
                />
              </div>
              <span class="max-w-full truncate text-xs text-foreground">{{ card.name }}</span>

              <!-- 갤러리에 공유: 카드 위에 올렸을 때만 보인다 -->
              <span
                v-if="card.shareable"
                role="button"
                :title="t('mate.share')"
                :aria-label="t('mate.share')"
                class="absolute top-1 right-1 flex size-6 cursor-pointer items-center justify-center rounded-[6px] border border-border bg-card/80 text-muted-foreground opacity-0 shadow-sm backdrop-blur-sm transition-opacity duration-100 group-hover/card:opacity-100 hover:text-foreground"
                @click.stop="share(card.id)"
              >
                <Share2 :size="12" />
              </span>

              <!-- 3D 보기 방식: 고른 카드 위에 떠 있어서 카드 높이를 바꾸지 않는다 -->
              <div
                v-if="card.kind === 'vrm' && card.id === selectedId"
                class="absolute bottom-[30px] left-1/2 flex -translate-x-1/2 gap-px rounded-[7px] border border-border bg-card/80 p-0.5 shadow-sm backdrop-blur-sm"
                @click.stop
              >
                <span
                  v-for="f in ['full', 'upper'] as const"
                  :key="f"
                  role="button"
                  class="cursor-pointer whitespace-nowrap rounded-[4px] px-1.5 py-0.5 text-[10px]"
                  :class="
                    appearance.framing === f
                      ? 'bg-background font-semibold text-foreground shadow-sm'
                      : 'text-muted-foreground hover:text-foreground'
                  "
                  @click="setFraming(f)"
                >
                  {{ t(`mate.framing_${f}`) }}
                </span>
              </div>
            </button>

            <!-- 이미지 AI 로 캐릭터를 만드는 프롬프트. 폴더 열기는 위 헤더 버튼에 있다 -->
            <button
              type="button"
              class="flex min-w-0 flex-col items-center justify-center gap-1 rounded-[10px] border-2 border-dashed border-border px-2 text-center text-[11px] leading-snug break-keep text-muted-foreground transition-colors duration-100 hover:bg-muted/40 hover:text-foreground"
              @click="creating = true"
            >
              <WandSparkles :size="18" class="opacity-60" />
              {{ t("mate.create_card") }}
            </button>
          </div>
        </div>
      </section>

      <!-- Section: Appearance -->
      <section class="anim-item flex flex-col gap-1.5" style="animation-delay:80ms">
        <div class="flex items-center gap-1.5 px-1">
          <SlidersHorizontal :size="12" class="text-muted-foreground/50" />
          <span class="text-xs font-semibold uppercase tracking-[0.08em] text-muted-foreground/50">
            {{ t("mate.section_appearance") }}
          </span>
        </div>
        <div class="rounded-[12px] border border-border overflow-hidden divide-y divide-border">
          <div class="flex items-center justify-between bg-card px-3.5 py-2.5 gap-3 hover:bg-muted/20 transition-colors duration-100">
            <div class="flex flex-col gap-0.5">
              <span class="text-sm font-medium text-foreground">{{ t("mate.scale") }}</span>
              <span class="text-[11px] text-muted-foreground leading-tight">{{ t("mate.scale_desc") }}</span>
            </div>
            <div class="flex items-center gap-2 shrink-0">
              <Slider
                class="w-[120px] cursor-pointer"
                :min="MATE_SCALE_MIN * 100"
                :max="MATE_SCALE_MAX * 100"
                :step="10"
                :model-value="[Math.round(scale * 100)]"
                :aria-label="t('mate.scale')"
                @update:model-value="onScaleInput"
              />
              <span class="w-10 text-right text-xs tabular-nums text-muted-foreground">
                {{ Math.round(scale * 100) }}%
              </span>
            </div>
          </div>
          <div class="flex items-center justify-between bg-card px-3.5 py-2.5 gap-3 hover:bg-muted/20 transition-colors duration-100">
            <div class="flex flex-col gap-0.5">
              <span class="text-sm font-medium text-foreground">{{ t("mate.opacity") }}</span>
              <span class="text-[11px] text-muted-foreground leading-tight">{{ t("mate.opacity_desc") }}</span>
            </div>
            <div class="flex items-center gap-2 shrink-0">
              <Slider
                class="w-[120px] cursor-pointer"
                :min="MATE_OPACITY_MIN * 100"
                :max="100"
                :step="5"
                :model-value="[Math.round(opacity * 100)]"
                :aria-label="t('mate.opacity')"
                @update:model-value="onOpacityInput"
              />
              <span class="w-10 text-right text-xs tabular-nums text-muted-foreground">
                {{ Math.round(opacity * 100) }}%
              </span>
            </div>
          </div>
          <div class="flex items-center justify-between bg-card px-3.5 py-2.5 gap-3 hover:bg-muted/20 transition-colors duration-100">
            <div class="flex flex-col gap-0.5">
              <span class="text-sm font-medium text-foreground">{{ t("mate.brightness") }}</span>
              <span class="text-[11px] text-muted-foreground leading-tight">{{ t("mate.brightness_desc") }}</span>
            </div>
            <div class="flex items-center gap-2 shrink-0">
              <Slider
                class="w-[120px] cursor-pointer"
                :min="MATE_BRIGHTNESS_MIN * 100"
                :max="MATE_BRIGHTNESS_MAX * 100"
                :step="5"
                :model-value="[Math.round(brightness * 100)]"
                :aria-label="t('mate.brightness')"
                @update:model-value="onBrightnessInput"
              />
              <span class="w-10 text-right text-xs tabular-nums text-muted-foreground">
                {{ Math.round(brightness * 100) }}%
              </span>
            </div>
          </div>
        </div>
      </section>
    </div>

    <MateCreateDialog
      v-model:open="creating"
      :existing-names="characters.map((c) => c.name)"
    />
    <MateGalleryDialog
      v-model:open="browsing"
      :installed-ids="characters.flatMap((c) => (c.gallery_id ? [c.gallery_id] : []))"
      @installed="onInstalled"
    />
  </div>
</template>
