import React from "react";
import { AbsoluteFill, Easing, interpolate, spring, useCurrentFrame, useVideoConfig } from "remotion";
import { FakeTerminal, type TerminalLine } from "../components/FakeTerminal";
import { FakeToast } from "../components/FakeToast";
import { FakeCursor } from "../components/FakeCursor";
import { Reveal } from "../components/Reveal";
import { Stage } from "../components/Stage";
import { useFrameScaler, useReveal } from "../timing";
import { STRINGS, type Locale } from "../locale";

// World layout (1280x720 desktop). The camera moves over this; nothing below moves on its own.
// Compact terminal: the lines fill it instead of floating in an empty window
const TERM = { x: 300, y: 230, w: 720, h: 300 };
const TOAST = { x: 872, y: 552, w: 380, h: 140 };
// View button center inside the toast (p-3 padding, bottom row of the card)
const VIEW_BTN = { x: TOAST.x + 98, y: TOAST.y + 114 };

// Camera shots: focus point in world coords + zoom
// Terminal shot sits right of center so the captions on the left never cover it
const SHOT_TERMINAL = { cx: 458, cy: 380, zoom: 1.2 };
const SHOT_TOAST = { cx: 976, cy: 612, zoom: 2.1 };

const clamp = { extrapolateLeft: "clamp", extrapolateRight: "clamp" } as const;

export const SceneDemo: React.FC<{ locale?: Locale }> = ({ locale = "ko" }) => {
  const frame = useCurrentFrame();
  const { fps } = useVideoConfig();
  const f = useFrameScaler();
  const s = STRINGS[locale];
  const rv = useReveal();

  // --- Terminal: user prompt types out, then the agent's lines land one by one
  const [prompt, ...rest] = s.terminal;
  const typed = Math.floor(interpolate(frame, [f(10), f(80)], [0, prompt.text.length], clamp));
  const lineTimes = [100, 130, 158, 190, 218, 250];
  const shown = lineTimes.filter((t) => frame >= f(t)).length;
  const lines: TerminalLine[] = [{ ...prompt, text: prompt.text.slice(0, typed) }, ...rest.slice(0, shown)];

  // --- Camera: terminal → toast (290–420) → back to terminal (650–770)
  const toToast = interpolate(frame, [f(290), f(420)], [0, 1], { ...clamp, easing: Easing.inOut(Easing.cubic) });
  const back = interpolate(frame, [f(650), f(770)], [0, 1], { ...clamp, easing: Easing.inOut(Easing.cubic) });
  const t = toToast * (1 - back);
  // Slow push-in while the agent works, so the opening shot is never static
  const push = interpolate(frame, [0, f(290)], [0, 0.05], clamp);
  const zoom = SHOT_TERMINAL.zoom + push + (SHOT_TOAST.zoom - SHOT_TERMINAL.zoom - push) * t;
  const cx = SHOT_TERMINAL.cx + (SHOT_TOAST.cx - SHOT_TERMINAL.cx) * t;
  const cy = SHOT_TERMINAL.cy + (SHOT_TOAST.cy - SHOT_TERMINAL.cy) * t;
  // Motion blur peaks mid-move, kept light since both moves are slow
  const moveBlur =
    interpolate(frame, [f(290), f(355), f(420)], [0, 0.8, 0], clamp) +
    interpolate(frame, [f(650), f(710), f(770)], [0, 1.3, 0], clamp);

  // --- Depth of field: terminal falls out of focus while the toast is the subject
  const termBlur = 4 * t;
  const termDim = 1 - 0.45 * t;

  // --- Toast: slides in at 270, closes on the click at 645
  const toastIn = spring({ frame: frame - f(270), fps, config: { damping: 16, stiffness: 150, mass: 0.7 } });
  const toastOut = interpolate(frame, [f(645), f(685)], [0, 1], { ...clamp, easing: Easing.in(Easing.cubic) });
  const press = interpolate(frame, [f(620), f(630), f(645)], [1, 0.965, 1], clamp);
  const progress = interpolate(frame, [f(270), f(645)], [1, 0.62], clamp);

  // --- Cursor: enters from below-right, settles on the view button, clicks
  const cur = interpolate(frame, [f(470), f(570)], [0, 1], { ...clamp, easing: Easing.out(Easing.cubic) });
  const curX = VIEW_BTN.x + 150 * (1 - cur);
  const curY = VIEW_BTN.y + 120 * (1 - cur);
  const curOpacity = interpolate(frame, [f(465), f(490), f(655), f(680)], [0, 1, 1, 0], clamp);
  const hovered = frame >= f(568) && frame < f(645);

  // --- The finished line glows once we land back in the terminal
  const doneGlow = interpolate(frame, [f(730), f(770), f(880)], [0, 1, 0.55], clamp);

  // --- Captions (each hides as the next one arrives)
  const capWork = rv(24, 56);
  const capWorkOut = interpolate(frame, [f(270), f(300)], [1, 0], clamp);
  const capNotify = rv(400, 56);
  const capNotifyOut = interpolate(frame, [f(640), f(665)], [1, 0], clamp);
  const capReturn = rv(700, 56);

  const camera = `translate(640px, 360px) scale(${zoom}) translate(${-cx}px, ${-cy}px)`;
  const captionStyle: React.CSSProperties = {
    fontSize: locale === "en" ? 50 : 58,
    fontWeight: 800,
    lineHeight: 1.12,
    letterSpacing: locale === "en" ? -1.5 : -1,
    color: "#F5F2EA",
    // "pre": the absolutely positioned wrapper shrinks to min-content, so only \n may break
    whiteSpace: "pre",
  };

  return (
    <Stage glow={1}>
      <AbsoluteFill style={{ filter: moveBlur > 0.05 ? `blur(${moveBlur}px)` : undefined }}>
        <div style={{ position: "absolute", left: 0, top: 0, width: 1280, height: 720, transformOrigin: "0 0", transform: camera }}>
          {/* Terminal */}
          <div
            style={{
              position: "absolute",
              left: TERM.x,
              top: TERM.y,
              opacity: termDim,
              filter: termBlur > 0.05 ? `blur(${termBlur}px)` : undefined,
            }}
          >
            <FakeTerminal
              title="claude"
              lines={lines}
              cursorVisible={frame < f(100)}
              style={{ width: TERM.w, height: TERM.h }}
            />
            {/* Glow behind the finished line (last line of the bottom-anchored body) */}
            <div
              style={{
                position: "absolute",
                left: 10,
                right: 10,
                bottom: 14,
                height: 26,
                borderRadius: 6,
                background: "rgba(74,222,128,0.10)",
                boxShadow: "0 0 24px rgba(74,222,128,0.35), inset 0 0 0 1px rgba(74,222,128,0.35)",
                opacity: doneGlow,
              }}
            />
          </div>

          {/* Toast in the desktop corner */}
          <div
            style={{
              position: "absolute",
              left: TOAST.x,
              top: TOAST.y,
              opacity: Math.min(1, toastIn * 1.4) * (1 - toastOut),
              transform: `translateX(${(1 - toastIn) * 60 + toastOut * 30}px) scale(${press * (1 - 0.08 * toastOut)})`,
              transformOrigin: "center",
            }}
          >
            <FakeToast
              eventLabel={s.toastLabel}
              windowTitle={s.toastTitle}
              message={s.toastMessage}
              viewLabel={s.toastView}
              closeLabel={s.toastDismiss}
              progress={progress}
              hovered={hovered}
            />
          </div>

          {/* Cursor (world coords, so it scales with the camera like a real pointer would on screen) */}
          <div style={{ opacity: curOpacity }}>
            <FakeCursor x={curX} y={curY} scale={0.75} />
          </div>
        </div>
      </AbsoluteFill>

      {/* Captions sit outside the camera so they stay put */}
      <div style={{ position: "absolute", left: 76, top: 92 }}>
        <div style={{ position: "absolute", opacity: capWorkOut }}>
          <Reveal y={capWork.y} opacity={capWork.opacity} style={captionStyle}>
            {s.capWork}
          </Reveal>
        </div>
        <div style={{ position: "absolute", opacity: capNotifyOut }}>
          <Reveal y={capNotify.y} opacity={capNotify.opacity} style={captionStyle}>
            {s.capNotify}
          </Reveal>
        </div>
        <div style={{ position: "absolute" }}>
          <Reveal y={capReturn.y} opacity={capReturn.opacity} style={captionStyle}>
            {s.capReturn}
          </Reveal>
        </div>
      </div>
    </Stage>
  );
};
