import { invoke } from "@tauri-apps/api/core";
import type { MateMood, UserMateCharacter } from "../../types";

/**
 * 상태 그림 말고 반응용 그림도 있다. `poke` 는 클릭했을 때 잠깐 보여주고, `walk` 는 옆으로
 * 끄는 동안 보여준다(오른쪽을 보는 그림, 왼쪽으로 끌면 뒤집는다)
 */
export type SpriteKey = MateMood | "poke" | "walk";

/** 상태 → 그림 URL. 상태 하나에 그림 하나이고, 움직이는 webp/gif 는 그대로 재생된다 */
export type SpriteSet = Partial<Record<SpriteKey, string>>;

/**
 * 그림 둘레에 비워 두는 여백(창 너비·높이 대비). 클릭 효과는 그림을 가로 1.08배,
 * 세로 1.07배(발 기준)까지 키우는데, 그림이 창을 꽉 채우면 그만큼 창 밖으로 잘린다.
 * 위는 1.07배로 늘어난 머리가, 좌우는 1.08배로 퍼진 몸이 들어갈 만큼 둔다.
 * 발밑은 0이라 발은 그대로 창 바닥에 붙는다.
 */
export const SPRITE_PAD = { top: 0.08, side: 0.04 };

const SPRITE_KEYS: SpriteKey[] = [
  "idle",
  "working",
  "done",
  "ask",
  "error",
  "pet",
  "poke",
  "walk",
];

/**
 * 내장 캐릭터 → 상태 → 그림. `assets/mate/<캐릭터>/<상태>.webp` 를 모은다.
 * 모든 그림은 같은 2:3 캔버스에 발 위치를 맞춰 둔다.
 */
export const BUILTIN_SPRITES: Record<string, SpriteSet> = {};
const builtinFiles = import.meta.glob<string>("../../assets/mate/*/*.webp", {
  eager: true,
  import: "default",
});
for (const [path, url] of Object.entries(builtinFiles)) {
  const match = /\/([^/]+)\/([a-z]+)\.webp$/.exec(path);
  if (!match) continue;
  (BUILTIN_SPRITES[match[1]] ??= {})[match[2] as SpriteKey] = url;
}

const MIME: Record<string, string> = {
  webp: "image/webp",
  png: "image/png",
  gif: "image/gif",
};

function mimeOf(file: string) {
  return MIME[file.split(".").pop()?.toLowerCase() ?? ""] ?? "";
}

/** 사용자 캐릭터 그림 하나를 읽어 blob URL 로. 다 쓰면 `releaseSprites` 로 놓아준다 */
export async function loadUserSprite(
  character: UserMateCharacter,
  key: SpriteKey,
): Promise<string> {
  const file = character.sprites[key];
  if (!file) throw new Error(`${character.id} has no ${key} image`);
  const bytes = await invoke<ArrayBuffer>("read_mate_sprite", { id: character.id, state: key });
  return URL.createObjectURL(new Blob([bytes], { type: mimeOf(file) }));
}

/** 사용자 2D 캐릭터의 그림을 전부 읽는다. 못 읽은 상태는 빠지고 idle 로 대신한다 */
export async function loadUserSprites(character: UserMateCharacter): Promise<SpriteSet> {
  const set: SpriteSet = {};
  await Promise.all(
    SPRITE_KEYS.filter((key) => character.sprites[key]).map(async (key) => {
      try {
        set[key] = await loadUserSprite(character, key);
      } catch (e) {
        console.warn(`[mate] failed to read ${character.id} ${key}:`, e);
      }
    }),
  );
  return set;
}

/** `loadUserSprites` 로 만든 blob URL 을 놓아준다. 내장 그림 URL 은 건드리지 않는다 */
export function releaseSprites(set: SpriteSet) {
  for (const url of Object.values(set)) {
    if (!url?.startsWith("blob:")) continue;
    URL.revokeObjectURL(url);
    unionCache.delete(url);
  }
}

/** 그림의 가로/세로 비율. 못 읽으면 null */
export async function imageAspect(url: string): Promise<number | null> {
  const img = new Image();
  img.src = url;
  try {
    await img.decode();
  } catch {
    return null;
  }
  return img.naturalHeight ? img.naturalWidth / img.naturalHeight : null;
}

// WebCodecs ImageDecoder: TypeScript 5.6 의 DOM 타입에 아직 없어서 쓰는 만큼만 적는다
interface DecodedImage {
  image: VideoFrame;
}
interface ImageDecoderLike {
  readonly completed: Promise<void>;
  readonly tracks: { readonly ready: Promise<void>; readonly selectedTrack: { frameCount: number } | null };
  decode(options: { frameIndex: number }): Promise<DecodedImage>;
  close(): void;
}
interface ImageDecoderClass {
  new (init: { data: ArrayBuffer; type: string }): ImageDecoderLike;
  isTypeSupported(type: string): Promise<boolean>;
}

const unionCache = new Map<string, Promise<HTMLCanvasElement | null>>();

/**
 * 움직이는 그림이면 모든 프레임을 겹쳐 그린 캔버스를, 정지 그림이면 null 을 준다.
 * 클릭 영역과 발 위치를 이 윤곽으로 재야 재생 중 어느 프레임에서도 맞는다.
 */
export function frameUnion(url: string): Promise<HTMLCanvasElement | null> {
  let cached = unionCache.get(url);
  if (!cached) {
    cached = drawFrameUnion(url).catch((e) => {
      console.warn("[mate] could not decode animation frames:", e);
      return null;
    });
    unionCache.set(url, cached);
  }
  return cached;
}

async function drawFrameUnion(url: string): Promise<HTMLCanvasElement | null> {
  const Decoder = (globalThis as { ImageDecoder?: ImageDecoderClass }).ImageDecoder;
  if (!Decoder) return null;
  const blob = await (await fetch(url)).blob();
  const type = blob.type || mimeOf(url);
  if (!type || !(await Decoder.isTypeSupported(type))) return null;

  const decoder = new Decoder({ data: await blob.arrayBuffer(), type });
  try {
    // 트랙 정보는 ready 뒤에 채워지고, 프레임 수는 다 읽은(completed) 뒤에야 확정된다
    await decoder.tracks.ready;
    await decoder.completed;
    const count = decoder.tracks.selectedTrack?.frameCount ?? 1;
    if (count <= 1) return null;
    let canvas: HTMLCanvasElement | null = null;
    let ctx: CanvasRenderingContext2D | null = null;
    for (let i = 0; i < count; i++) {
      // 디코더가 주는 프레임은 이전 프레임과 합성까지 끝난 한 장이다
      const { image } = await decoder.decode({ frameIndex: i });
      if (!canvas) {
        canvas = document.createElement("canvas");
        canvas.width = image.displayWidth;
        canvas.height = image.displayHeight;
        ctx = canvas.getContext("2d");
      }
      ctx?.drawImage(image, 0, 0);
      image.close();
    }
    return canvas;
  } finally {
    decoder.close();
  }
}
