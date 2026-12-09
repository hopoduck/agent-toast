import "./tailwind.css";
import { Composition, registerRoot, AbsoluteFill } from "remotion";
import { IntroVideo } from "./IntroVideo";
import { FakeCursor } from "./components/FakeCursor";
import { FakeTerminal } from "./components/FakeTerminal";
import { FakeToast } from "./components/FakeToast";
import { SceneDemo } from "./scenes/SceneDemo";
import { SceneMontage } from "./scenes/SceneMontage";
import { SceneEnding } from "./scenes/SceneEnding";
import { OgImage } from "./OgImage";
import { SCENE_FRAMES, introTotalFrames } from "./timing";

// 프로덕션 120fps / 디버그 30fps. 씬 타이밍은 모두 fps-relative 라 두 fps 에서 동일 시간으로 재생된다.
const PROD_FPS = 90;
const DEBUG_FPS = 30;

export const RemotionRoot: React.FC = () => {
  return (
    <>
      <Composition
        id="IntroVideo"
        component={IntroVideo}
        durationInFrames={introTotalFrames(PROD_FPS)}
        fps={PROD_FPS}
        width={1280}
        height={720}
        defaultProps={{ locale: "ko" as const }}
      />
      {/* 영문판 — 같은 컴포넌트에 locale="en". `../.github/media/intro.en.webp` 소스. */}
      <Composition
        id="IntroVideoEn"
        component={IntroVideo}
        durationInFrames={introTotalFrames(PROD_FPS)}
        fps={PROD_FPS}
        width={1280}
        height={720}
        defaultProps={{ locale: "en" as const }}
      />
      {/* 디버그 프리뷰: 30fps(프레임 수 1/4) — `pnpm render:debug` 가 --scale=0.5 와 함께 렌더.
          레이아웃은 px 고정이라 width/height 는 1280x720 그대로 두고 해상도는 CLI scale 로 낮춘다. */}
      <Composition
        id="IntroVideoDebug"
        component={IntroVideo}
        durationInFrames={introTotalFrames(DEBUG_FPS)}
        fps={DEBUG_FPS}
        width={1280}
        height={720}
        defaultProps={{ locale: "ko" as const }}
      />
      <Composition
        id="SceneDemo"
        component={SceneDemo}
        durationInFrames={SCENE_FRAMES.demo}
        fps={120}
        width={1280}
        height={720}
      />
      <Composition
        id="SceneMontage"
        component={SceneMontage}
        durationInFrames={SCENE_FRAMES.montage}
        fps={120}
        width={1280}
        height={720}
      />
      <Composition
        id="SceneEnding"
        component={SceneEnding}
        durationInFrames={SCENE_FRAMES.ending}
        fps={120}
        width={1280}
        height={720}
      />
      {/* OG/소셜 프리뷰 정적 이미지 — 같은 컴포넌트, 두 규격.
          `pnpm exec remotion still src/Root.tsx OgImage   ../.github/media/og.png`
          `pnpm exec remotion still src/Root.tsx OgImageGh ../.github/media/og-github.png` */}
      <Composition
        id="OgImage"
        component={OgImage}
        durationInFrames={1}
        fps={1}
        width={1200}
        height={630}
      />
      <Composition
        id="OgImageGh"
        component={OgImage}
        durationInFrames={1}
        fps={1}
        width={1280}
        height={640}
      />
      <Composition
        id="DebugCursor"
        component={() => (
          <AbsoluteFill style={{ background: "#444" }}>
            <FakeCursor x={400} y={300} />
          </AbsoluteFill>
        )}
        durationInFrames={120}
        fps={120}
        width={800}
        height={600}
      />
      <Composition
        id="DebugTerminal"
        component={() => (
          <AbsoluteFill style={{ background: "#0f0f10", alignItems: "center", justifyContent: "center" }}>
            <FakeTerminal
              title="claude"
              lines={[
                { prefix: "❯", text: "리팩토링 작업 시작해줘" },
                { text: "분석 중...", color: "#a3a3a3" },
              ]}
              cursorVisible
            />
          </AbsoluteFill>
        )}
        durationInFrames={120}
        fps={120}
        width={1280}
        height={720}
      />
      <Composition
        id="DebugToast"
        component={() => (
          <AbsoluteFill style={{ background: "#1a1a1a", alignItems: "center", justifyContent: "center" }}>
            <FakeToast eventLabel="작업 완료" windowTitle="Claude Code" message="작업이 완료되었습니다" progress={0.7} />
          </AbsoluteFill>
        )}
        durationInFrames={120}
        fps={120}
        width={1280}
        height={720}
      />
    </>
  );
};

registerRoot(RemotionRoot);
