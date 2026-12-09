import React from "react";
import { AbsoluteFill, interpolate, spring, useCurrentFrame, useVideoConfig } from "remotion";
import { FakeToast } from "../components/FakeToast";
import { Reveal } from "../components/Reveal";
import { Stage } from "../components/Stage";
import { useFrameScaler, useReveal } from "../timing";
import { fraunces, hahmlet } from "../fonts";
import { STRINGS, type Locale } from "../locale";

// Fan slots, one per montage toast (same order as STRINGS.montage).
// `at` is the landing frame, on an uneven beat so it never feels metronomic.
// The sharp hero (success) lands last.
const SLOTS = [
  { x: 470, y: 60, rot: -14, scale: 0.82, blur: 2.5, at: 30 },
  { x: 770, y: 120, rot: -4, scale: 0.9, blur: 1.5, at: 62 },
  { x: 640, y: 340, rot: 6, scale: 1.3, blur: 0, at: 170 },
  { x: 990, y: 480, rot: 12, scale: 0.86, blur: 2, at: 106 },
  // Compact (small) toast, the design tab's other size
  { x: 560, y: 580, rot: -3, scale: 1.05, blur: 0, at: 122 },
];

const clamp = { extrapolateLeft: "clamp", extrapolateRight: "clamp" } as const;

export const SceneMontage: React.FC<{ locale?: Locale }> = ({ locale = "ko" }) => {
  const frame = useCurrentFrame();
  const { fps } = useVideoConfig();
  const f = useFrameScaler();
  const s = STRINGS[locale];
  const rv = useReveal();

  // Slow orbit of the whole fan keeps the shot alive after everything has landed
  const orbit = interpolate(frame, [0, f(600)], [-24, -12], clamp);
  const drift = interpolate(frame, [0, f(600)], [30, -20], clamp);
  // Light sweep travels across the frame
  const sweep = interpolate(frame, [0, f(600)], [-30, 30], clamp);

  const lineReveals = [rv(50, 56), rv(66, 56)];
  const sub = rv(205, 50);

  return (
    <Stage glow={1.2}>
      <AbsoluteFill
        style={{
          background:
            "linear-gradient(120deg, transparent 30%, rgba(255,138,60,0.16) 45%, rgba(120,90,255,0.12) 58%, transparent 72%)",
          transform: `translateX(${sweep}%)`,
        }}
      />

      <AbsoluteFill style={{ transform: `translateX(${drift}px)` }}>
        {s.montage.map((toast, i) => {
          const slot = SLOTS[i];
          const land = spring({ frame: frame - f(slot.at), fps, config: { damping: 15, stiffness: 150, mass: 0.75 } });
          return (
            <div
              key={i}
              style={{
                position: "absolute",
                left: slot.x,
                top: slot.y,
                opacity: Math.min(1, land * 1.5) * (slot.blur ? 0.82 : 1),
                transform:
                  `perspective(1200px) translateY(${(1 - land) * 140}px) rotateX(${(1 - land) * 35}deg) ` +
                  `rotateY(${orbit}deg) rotateZ(${slot.rot}deg) scale(${slot.scale})`,
                filter: `${slot.blur ? `blur(${slot.blur}px) ` : ""}drop-shadow(0 30px 40px rgba(0,0,0,0.55))`,
              }}
            >
              <FakeToast
                event={toast.event}
                bar={toast.bar}
                compact={toast.compact}
                eventLabel={toast.label}
                windowTitle={toast.title ?? s.toastTitle}
                message={toast.message}
                viewLabel={s.toastView}
                closeLabel={s.toastDismiss}
                progress={interpolate(frame, [f(slot.at), f(600)], [1, 0.45], clamp)}
              />
            </div>
          );
        })}
      </AbsoluteFill>

      <div style={{ position: "absolute", left: 72, top: 170, display: "flex", flexDirection: "column", gap: 18 }}>
        <div
          style={{
            fontFamily: locale === "ko" ? hahmlet : fraunces,
            fontWeight: 900,
            fontSize: 80,
            lineHeight: locale === "ko" ? 1.1 : 0.95,
            letterSpacing: -2,
            color: "#F5F2EA",
          }}
        >
          {s.montageHead.map((line, i) => (
            <Reveal key={i} y={lineReveals[i].y} opacity={lineReveals[i].opacity}>
              {line}
              {i === s.montageHead.length - 1 && <span style={{ color: "#FF8A3C" }}>.</span>}
            </Reveal>
          ))}
        </div>
        <Reveal
          y={sub.y}
          opacity={sub.opacity}
          style={{ fontSize: 19, fontWeight: 500, color: "rgba(245,242,234,0.58)", maxWidth: 500, lineHeight: 1.45 }}
        >
          {s.montageSub}
        </Reveal>
      </div>
    </Stage>
  );
};
