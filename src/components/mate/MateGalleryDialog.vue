<script setup lang="ts">
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { invoke } from "@tauri-apps/api/core";
import { Check, Download, LoaderCircle, RotateCw } from "@lucide/vue";
import { ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import { toast } from "vue-sonner";
import type { GalleryMateCharacter } from "../../types";

const { t } = useI18n();

const open = defineModel<boolean>("open", { required: true });

const props = defineProps<{
  /** 이미 받은 캐릭터의 갤러리 id. 폴더 이름을 바꿔도 남는다 */
  installedIds: string[];
}>();

const emit = defineEmits<{
  /** 캐릭터를 받았다. 값은 새 캐릭터의 `user:` id */
  installed: [id: string];
}>();

const list = ref<GalleryMateCharacter[]>([]);
const loading = ref(false);
const failed = ref(false);
const installing = ref<string | null>(null);

/** 갤러리 저장소의 제출 양식이 고르게 하는 라이선스. 모르는 값은 id 그대로 보인다 */
const LICENSE_KEYS: Record<string, string> = {
  "CC0-1.0": "cc0",
  "CC-BY-4.0": "cc_by",
  "CC-BY-NC-4.0": "cc_by_nc",
  "gallery-only": "gallery_only",
};

function licenseName(id: string) {
  const key = LICENSE_KEYS[id];
  return key ? t(`mate.license_${key}`) : id;
}

function licenseHint(id: string) {
  const key = LICENSE_KEYS[id];
  return key ? t(`mate.license_${key}_desc`) : id;
}

function owned(c: GalleryMateCharacter) {
  return props.installedIds.includes(c.id);
}

async function load() {
  loading.value = true;
  failed.value = false;
  try {
    list.value = await invoke<GalleryMateCharacter[]>("list_mate_gallery");
  } catch (e) {
    console.warn("[mate] gallery load failed:", e);
    failed.value = true;
  } finally {
    loading.value = false;
  }
}

async function install(c: GalleryMateCharacter) {
  installing.value = c.id;
  try {
    const id = await invoke<string>("install_mate_gallery", { id: c.id });
    toast.success(t("mate.gallery_installed", { name: c.name }));
    emit("installed", id);
  } catch (e) {
    toast.error(t("mate.gallery_install_error", { msg: String(e) }));
  } finally {
    installing.value = null;
  }
}

// 열 때마다 새로 읽는다. 갤러리에 새 캐릭터가 올라와도 앱을 다시 켤 필요가 없다
watch(open, (isOpen) => {
  if (isOpen) void load();
});
</script>

<template>
  <Dialog v-model:open="open">
    <DialogContent class="max-h-[calc(100%-2rem)] grid-rows-[auto_minmax(0,1fr)] gap-3 p-5">
      <DialogHeader>
        <DialogTitle class="text-base">{{ t("mate.gallery_title") }}</DialogTitle>
        <DialogDescription class="text-xs leading-relaxed break-keep">
          {{ t("mate.gallery_desc") }}
        </DialogDescription>
      </DialogHeader>

      <div class="-m-1 min-h-0 overflow-y-auto p-1">
        <div
          v-if="loading"
          class="flex items-center justify-center gap-2 py-12 text-xs text-muted-foreground"
        >
          <LoaderCircle :size="14" class="animate-spin" />
          {{ t("mate.gallery_loading") }}
        </div>

        <div v-else-if="failed" class="flex flex-col items-center gap-3 py-10 text-center">
          <p class="text-xs text-muted-foreground break-keep">{{ t("mate.gallery_error") }}</p>
          <Button variant="outline" size="sm" class="h-7 text-xs" @click="load">
            <RotateCw /> {{ t("mate.gallery_retry") }}
          </Button>
        </div>

        <p
          v-else-if="list.length === 0"
          class="py-12 text-center text-xs text-muted-foreground break-keep"
        >
          {{ t("mate.gallery_empty") }}
        </p>

        <div v-else class="grid grid-cols-3 gap-2">
          <div
            v-for="c in list"
            :key="c.id"
            class="flex min-w-0 flex-col items-center gap-1 rounded-[10px] border border-border bg-card px-1.5 pt-1.5 pb-2"
          >
            <div class="flex h-[104px] w-full items-end justify-center">
              <img
                :src="c.preview"
                alt=""
                draggable="false"
                loading="lazy"
                class="size-full object-contain"
              />
            </div>
            <span class="max-w-full truncate text-xs font-medium text-foreground" :title="c.name">
              {{ c.name }}
            </span>
            <span
              v-if="c.author"
              class="max-w-full truncate text-[10px] text-muted-foreground"
              :title="c.author"
            >
              {{ t("mate.gallery_by", { author: c.author }) }}
            </span>
            <div class="flex max-w-full items-center gap-1">
              <span
                v-if="c.kind === 'vrm'"
                class="shrink-0 rounded-[4px] bg-primary/12 px-1 text-[9px] leading-[14px] font-semibold text-primary"
                :title="t('mate.gallery_3d_desc')"
              >
                3D
              </span>
              <span
                v-if="c.license"
                class="truncate rounded-[4px] border border-border px-1 text-[9px] leading-[14px] text-muted-foreground"
                :title="licenseHint(c.license)"
              >
                {{ licenseName(c.license) }}
              </span>
            </div>
            <p
              v-if="c.description"
              class="line-clamp-2 text-center text-[10px] leading-snug text-muted-foreground break-keep"
              :title="c.description"
            >
              {{ c.description }}
            </p>
            <Button
              v-if="owned(c)"
              variant="outline"
              size="sm"
              class="mt-auto h-6 w-full text-[11px]"
              disabled
            >
              <Check /> {{ t("mate.gallery_owned") }}
            </Button>
            <Button
              v-else
              size="sm"
              class="mt-auto h-6 w-full text-[11px]"
              :disabled="installing !== null"
              @click="install(c)"
            >
              <LoaderCircle v-if="installing === c.id" class="animate-spin" />
              <Download v-else />
              {{ t("mate.gallery_install") }}
            </Button>
          </div>
        </div>
      </div>
    </DialogContent>
  </Dialog>
</template>
