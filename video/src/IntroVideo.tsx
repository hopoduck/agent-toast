import { useVideoConfig } from "remotion";
import { TransitionSeries, linearTiming } from "@remotion/transitions";
import { fade } from "@remotion/transitions/fade";
import { SceneDemo } from "./scenes/SceneDemo";
import { SceneMontage } from "./scenes/SceneMontage";
import { SceneEnding } from "./scenes/SceneEnding";
import { SCENE_FRAMES, TRANSITION_FRAMES, scaleFrames } from "./timing";
import type { Locale } from "./locale";

export const IntroVideo: React.FC<{ locale?: Locale }> = ({ locale = "ko" }) => {
  const { fps } = useVideoConfig();
  const dur = (framesAtBase: number) => scaleFrames(framesAtBase, fps);
  const tdur = dur(TRANSITION_FRAMES);
  // Scenes share the same dark stage, so a plain crossfade dissolves cleanly between them.
  const crossfade = (
    <TransitionSeries.Transition presentation={fade()} timing={linearTiming({ durationInFrames: tdur })} />
  );

  return (
    <TransitionSeries>
      <TransitionSeries.Sequence durationInFrames={dur(SCENE_FRAMES.demo)}>
        <SceneDemo locale={locale} />
      </TransitionSeries.Sequence>
      {crossfade}
      <TransitionSeries.Sequence durationInFrames={dur(SCENE_FRAMES.montage)}>
        <SceneMontage locale={locale} />
      </TransitionSeries.Sequence>
      {crossfade}
      <TransitionSeries.Sequence durationInFrames={dur(SCENE_FRAMES.ending)}>
        <SceneEnding locale={locale} />
      </TransitionSeries.Sequence>
    </TransitionSeries>
  );
};
