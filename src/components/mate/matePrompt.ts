import type { SpriteKey } from "./mateSprites";

/**
 * 2D 캐릭터를 만드는 작업 지시서. 이미지를 만들 수 있는 AI(웹 챗봇이나 CLI 에이전트)에
 * 그대로 붙여 넣는다. 파일을 쓸 수 있는 에이전트는 캐릭터 폴더에 바로 저장하고, 웹은
 * 같은 이름의 파일을 내려받게 한다.
 *
 * 그림체나 생김새는 적지 않는다. 사용자가 정할 몫이고, 여기엔 앱이 그림을 읽는 데
 * 필요한 조건(투명 배경, 전신, 같은 캔버스, 고정된 발 위치)만 둔다.
 * 영어로 쓰는 건 어느 모델에서나 지시를 가장 정확히 따르기 때문이다.
 */

/**
 * 무드마다 언제 나오는지와 기본 감정만. 소품과 포즈는 정하지 않는다. `walk` 는 넣지 않는다:
 * 걷는 옆모습 한 장은 끄는 동안 미끄러져 보여서, 움직이는 그림을 직접 만드는 사람 몫이다
 */
const MOODS = {
  idle: "relaxed, at rest",
  working: "at work, focused",
  done: "happy to have finished the work",
  ask: "asking something or waiting for an answer",
  error: "troubled because something went wrong",
  pet: "pleased at being petted",
  poke: "startled by a sudden poke",
} satisfies Record<Exclude<SpriteKey, "walk">, string>;

/** Windows 폴더 이름에 못 쓰는 문자와 제어 문자 */
const INVALID_CHARS = /[\\/:*?"<>|\u0000-\u001f]/g;

/**
 * 입력한 캐릭터 이름을 폴더 이름으로 쓸 수 있게 다듬는다. Windows 는 끝의 점과 공백을
 * 지워 버리므로 미리 떼어, 프롬프트의 경로와 실제로 생기는 폴더가 같게 한다.
 */
export function folderName(name: string): string {
  const cleaned = name.replace(INVALID_CHARS, "").trim().replace(/[. ]+$/, "");
  return cleaned === "." || cleaned === ".." ? "" : cleaned;
}

export function buildMatePrompt(description: string, charactersDir: string, folder: string) {
  const dir = `${charactersDir}\\${folder}\\`;
  const count = Object.keys(MOODS).length;
  const list = Object.entries(MOODS)
    .map(([mood, text], i) => `${i + 1}. ${mood}.png: ${text}`)
    .join("\n");

  // 설명은 이름표를 붙인 블록으로 따로 둔다. 문장이나 줄바꿈이 섞여도 작업 지시가 아니라
  // 캐릭터 설명으로 읽히고, 아래 공통 조건과 역할이 섞이지 않는다
  return `Create ${count} desktop mascot images of the character described below and save them to the folder below.
Do not stop to ask for confirmation; carry on until all ${count} are done.

Character description (follow it for the looks and the art style):
"""
${description.trim()}
"""

Save to: ${dir}
- Create the folder if it does not exist
- File format: PNG with a transparent background (alpha channel)
- Use exactly the file names listed below

Make image 1 first, then make images 2-${count} based on image 1.
${list}

For every image:
- One character, full body from head to toe, nothing cropped
- Character centered, with a little margin above the head and below the feet
- Fully transparent background. No ground shadow, no background decoration, no text
- All ${count} images: the same character, the same art style, the same canvas size
- The same character size and position too, with the feet at exactly the same spot
- Only the pose and expression change from image to image

After saving, check that all ${count} files exist and that their backgrounds are really transparent.
If you cannot save to a folder in this environment, bundle the "${folder}" folder into a zip to download.
If that is not possible either, give each image with the file name above.
`;
}
