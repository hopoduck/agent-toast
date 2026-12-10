<script setup lang="ts">
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Textarea } from "@/components/ui/textarea";
import { invoke } from "@tauri-apps/api/core";
import { Check, Copy, FolderOpen, TriangleAlert } from "@lucide/vue";
import { computed, onMounted, ref } from "vue";
import { useI18n } from "vue-i18n";
import { buildMatePrompt, folderName } from "./matePrompt";

const { t } = useI18n();

const open = defineModel<boolean>("open", { required: true });

const props = defineProps<{
  /** 이미 있는 사용자 캐릭터 이름. 같은 이름이면 파일을 덮어쓴다고 알린다 */
  existingNames: string[];
}>();

const name = ref("");
const description = ref("");
const charactersDir = ref("");

const folder = computed(() => folderName(name.value));
const ready = computed(() => folder.value !== "" && description.value.trim() !== "");
const prompt = computed(() =>
  ready.value ? buildMatePrompt(description.value, charactersDir.value, folder.value) : "",
);
/** Windows 폴더 이름은 대소문자를 가리지 않는다 */
const overwrites = computed(() => {
  const f = folder.value.toLowerCase();
  return f !== "" && props.existingNames.some((n) => n.toLowerCase() === f);
});

const copied = ref(false);
let copiedTimer: ReturnType<typeof setTimeout> | undefined;

async function copy() {
  if (!prompt.value) return;
  try {
    await navigator.clipboard.writeText(prompt.value);
    copied.value = true;
    clearTimeout(copiedTimer);
    copiedTimer = setTimeout(() => (copied.value = false), 1500);
  } catch (e) {
    console.warn("[mate] prompt copy failed:", e);
  }
}

onMounted(async () => {
  charactersDir.value = await invoke<string>("mate_characters_dir");
});
</script>

<template>
  <Dialog v-model:open="open">
    <DialogContent class="max-h-[calc(100%-2rem)] grid-rows-[auto_minmax(0,1fr)] gap-3 p-5">
      <DialogHeader>
        <DialogTitle class="text-base">{{ t("mate.create_title") }}</DialogTitle>
        <DialogDescription class="text-xs leading-relaxed break-keep">
          {{ t("mate.create_desc") }}
        </DialogDescription>
      </DialogHeader>

      <!-- 스크롤 영역은 가로도 잘라서, 입력칸 포커스 링(3px)이 들어갈 여백을 안쪽에 둔다 -->
      <div class="-m-1 flex min-h-0 flex-col gap-3 overflow-y-auto p-1">
        <label class="flex flex-col gap-1.5">
          <span class="text-xs font-medium text-foreground">{{ t("mate.create_name") }}</span>
          <Input v-model="name" :placeholder="t('mate.create_name_placeholder')" class="h-8" />
          <span v-if="overwrites" class="flex items-center gap-1 text-[11px] text-amber-600 dark:text-amber-400">
            <TriangleAlert :size="12" class="shrink-0" />
            {{ t("mate.create_overwrite") }}
          </span>
        </label>

        <label class="flex flex-col gap-1.5">
          <span class="text-xs font-medium text-foreground">{{ t("mate.create_description") }}</span>
          <Textarea
            v-model="description"
            :placeholder="t('mate.create_description_placeholder')"
            class="max-h-28 min-h-16 resize-none text-sm"
          />
        </label>

        <div class="flex flex-col gap-1.5">
          <div class="flex items-center">
            <span class="text-xs font-medium text-foreground">{{ t("mate.create_prompt") }}</span>
            <Button size="sm" class="ml-auto h-7 text-xs" :disabled="!ready" @click="copy">
              <Check v-if="copied" />
              <Copy v-else />
              {{ copied ? t("mate.create_copied") : t("mate.create_copy") }}
            </Button>
          </div>
          <pre
            v-if="ready"
            class="max-h-44 overflow-auto whitespace-pre-wrap break-words rounded-lg border border-border bg-muted/40 px-3 py-2 font-mono text-[11px] leading-[1.6] text-foreground/90"
          >{{ prompt }}</pre>
          <p
            v-else
            class="rounded-lg border border-dashed border-border px-3 py-4 text-center text-[11px] text-muted-foreground"
          >
            {{ t("mate.create_prompt_empty") }}
          </p>
        </div>

        <ul class="flex flex-col gap-1 text-[11px] leading-relaxed break-keep text-muted-foreground">
          <li>{{ t("mate.create_hint_tool") }}</li>
          <li>{{ t("mate.create_hint_save") }}</li>
        </ul>

        <Button
          variant="outline"
          size="sm"
          class="h-8 self-start text-xs"
          @click="invoke('open_mate_characters_dir')"
        >
          <FolderOpen /> {{ t("mate.open_characters") }}
        </Button>
      </div>
    </DialogContent>
  </Dialog>
</template>
