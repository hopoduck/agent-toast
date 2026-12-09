import React from "react";
import { AbsoluteFill, Img, interpolate, spring, staticFile, useCurrentFrame, useVideoConfig } from "remotion";
import { Reveal } from "../components/Reveal";
import { Stage } from "../components/Stage";
import { useFrameScaler, useReveal } from "../timing";
import { fraunces } from "../fonts";
import { STRINGS, type Locale } from "../locale";

// Sparkles burst from the mate's head: angle (deg), travel distance, size, color
const SPARKS = [
  [-150, 170, 10, "#FFB35C"],
  [-115, 210, 8, "#4ADE80"],
  [-80, 190, 12, "#FF8A3C"],
  [-45, 220, 7, "#FFD27A"],
  [-10, 180, 9, "#FFFFFF"],
  [-170, 140, 6, "#FFFFFF"],
  [-60, 140, 6, "#FFB35C"],
  [-130, 120, 7, "#FF8A3C"],
] as const;

// The wave is a 2-frame sprite: switch frames on our own clock (base frames per pose)
const WAVE_FRAMES = 54;

const clamp = { extrapolateLeft: "clamp", extrapolateRight: "clamp" } as const;

export const SceneEnding: React.FC<{ locale?: Locale }> = ({ locale = "ko" }) => {
  const frame = useCurrentFrame();
  const { fps } = useVideoConfig();
  const f = useFrameScaler();
  const s = STRINGS[locale];
  const rv = useReveal();

  const glow = interpolate(frame, [0, f(160)], [1, 1.5], clamp);

  // Mate pops up from below, then keeps a gentle wave-sway for the rest of the shot
  const pop = spring({ frame: frame - f(50), fps, config: { damping: 11, stiffness: 160, mass: 0.7 } });
  const sway = Math.sin(((frame - f(50)) / f(180)) * Math.PI * 2) * 3 * Math.min(1, pop);
  const burst = interpolate(frame, [f(70), f(180)], [0, 1], clamp);

  const line1 = rv(24, 50);
  const line2 = rv(40, 50);
  const tagline = rv(84, 46);
  const pose = Math.floor(Math.max(0, frame - f(50)) / f(WAVE_FRAMES)) % 2;

  return (
    <Stage glow={glow}>
      {/* Mate + halo + sparkles */}
      <div style={{ position: "absolute", left: 830, top: 120, width: 300, height: 450 }}>
        <div
          style={{
            position: "absolute",
            inset: -70,
            borderRadius: "50%",
            background: "radial-gradient(circle, rgba(255,138,60,0.42), transparent 64%)",
            filter: "blur(30px)",
            opacity: Math.min(1, pop),
          }}
        />
        {SPARKS.map(([deg, dist, size, color], i) => {
          const rad = (deg * Math.PI) / 180;
          const d = dist * burst;
          return (
            <div
              key={i}
              style={{
                position: "absolute",
                left: 150 + Math.cos(rad) * d,
                top: 150 + Math.sin(rad) * d,
                width: size,
                height: size,
                borderRadius: 2,
                background: color,
                boxShadow: `0 0 12px ${color}`,
                transform: `rotate(${i * 37 + burst * 180}deg) scale(${1 - burst * 0.4})`,
                opacity: burst > 0 ? 1 - burst : 0,
              }}
            />
          );
        })}
        {[0, 1].map((i) => (
          <Img
            key={i}
            src={staticFile(`mate-done-${i}.webp`)}
            style={{
              position: "absolute",
              inset: 0,
              width: 300,
              height: 450,
              objectFit: "contain",
              transformOrigin: "50% 92%",
              transform: `translateY(${(1 - pop) * 160}px) rotate(${sway}deg) scale(${0.6 + 0.4 * pop})`,
              opacity: pose === i ? Math.min(1, pop * 1.6) : 0,
              filter: "drop-shadow(0 26px 34px rgba(0,0,0,0.55))",
            }}
          />
        ))}
      </div>

      {/* Wordmark + tagline */}
      <AbsoluteFill style={{ justifyContent: "center", paddingLeft: 132 }}>
        <div style={{ display: "flex", flexDirection: "column", alignItems: "flex-start", gap: 30 }}>
          <div style={{ fontFamily: fraunces, fontWeight: 900, fontSize: 168, lineHeight: 0.92, letterSpacing: -5, color: "#F5F2EA" }}>
            <Reveal y={line1.y} opacity={line1.opacity}>
              Agent
            </Reveal>
            <Reveal y={line2.y} opacity={line2.opacity}>
              Toast<span style={{ color: "#FF8A3C" }}>.</span>
            </Reveal>
          </div>
          <Reveal
            y={tagline.y}
            opacity={tagline.opacity}
            style={{
              marginLeft: 6,
              fontSize: 25,
              fontWeight: 500,
              // ko reads well with wide syllable tracking; en lowercase does not
              letterSpacing: locale === "en" ? 2 : 8,
              color: "rgba(245,242,234,0.6)",
            }}
          >
            {s.tagline}
          </Reveal>
        </div>
      </AbsoluteFill>
    </Stage>
  );
};
