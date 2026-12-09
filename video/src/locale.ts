// Intro video strings. Scenes read STRINGS[locale] through their locale prop.

import type { ToastEvent } from "./components/FakeToast";

export type Locale = "ko" | "en";

/** One terminal line. color is structural, so both locales share it. */
export interface TermLine {
  text: string;
  prefix?: string;
  color?: string;
}

/** One toast in the montage fan. */
export interface MontageToast {
  event: ToastEvent;
  label: string;
  message: string;
  bar?: boolean;
  /** Compact density (the design tab's small size) */
  compact?: boolean;
  /** Window title, defaults to the hero toast's */
  title?: string;
}

export interface IntroStrings {
  /** Demo: caption while the agent works */
  capWork: string;
  /** Demo: caption when the toast arrives (\n = line break) */
  capNotify: string;
  /** Demo: caption after the click lands back in the terminal */
  capReturn: string;
  /** Demo: terminal lines, revealed in order (the last one is the finished line) */
  terminal: TermLine[];
  /** Hero toast */
  toastLabel: string;
  toastTitle: string;
  toastMessage: string;
  toastView: string;
  toastDismiss: string;
  /** Montage: one toast per event kind */
  montage: MontageToast[];
  /** Montage: headline lines (the last one gets the orange period) */
  montageHead: string[];
  /** Montage: small line under the headline */
  montageSub: string;
  /** Ending tagline */
  tagline: string;
}

const ko: IntroStrings = {
  capWork: "맡겨 두고",
  capNotify: "끝나는 순간,\n바로 알려요",
  capReturn: "클릭 한 번이면\n그 터미널로",
  terminal: [
    { prefix: "❯", text: "ChatPanel 컴포넌트 리팩터링해 줘" },
    { text: "● Explore(ChatPanel 구조 탐색)", color: "#a3a3a3" },
    { text: "● Update(src/components/ChatPanel.tsx)", color: "#a3a3a3" },
    { text: "  ⎿ useState 7개 → useChatInputState 훅으로 묶음", color: "#71717a" },
    { text: "● Bash(pnpm test)", color: "#a3a3a3" },
    { text: "  ⎿ 47 passed, 0 failed", color: "#4ade80" },
    { text: "✔ 리팩터링 완료. 기존 동작은 그대로 유지했어요.", color: "#f4f4f5" },
  ],
  toastLabel: "작업 완료",
  toastTitle: "api-server",
  toastMessage: "리팩터링 완료 · 테스트 47개 통과. ChatPanel을 훅 6개로 분리했어요.",
  toastView: "보기",
  toastDismiss: "닫기",
  montage: [
    { event: "warning", label: "입력 대기 중", message: "어떤 방식으로 진행할까요? A안 / B안" },
    { event: "error", label: "오류 발생", message: "pnpm build 실패 · 타입 오류 2건", bar: true },
    { event: "success", label: "작업 완료", message: "리팩터링 완료 · 테스트 47개 통과" },
    { event: "default", label: "세션 시작", message: "새 세션을 시작했어요", bar: true },
    { event: "success", label: "작업 완료", message: "PR 리뷰 코멘트 3건 반영", title: "web-app", compact: true },
  ],
  montageHead: ["한눈에", "딱"],
  montageSub: "무슨 일인지 토스트 한 장으로 끝",
  tagline: "이제 터미널 그만 쳐다보세요",
};

const en: IntroStrings = {
  capWork: "Hand it off.",
  capNotify: "Know the moment\nit's done.",
  capReturn: "One click,\nright back.",
  terminal: [
    { prefix: "❯", text: "Refactor the ChatPanel component" },
    { text: "● Explore(Scanning ChatPanel structure)", color: "#a3a3a3" },
    { text: "● Update(src/components/ChatPanel.tsx)", color: "#a3a3a3" },
    { text: "  ⎿ 7 useStates → useChatInputState hook", color: "#71717a" },
    { text: "● Bash(pnpm test)", color: "#a3a3a3" },
    { text: "  ⎿ 47 passed, 0 failed", color: "#4ade80" },
    { text: "✔ Refactor complete. Behavior is unchanged.", color: "#f4f4f5" },
  ],
  toastLabel: "Task Complete",
  toastTitle: "api-server",
  toastMessage: "Refactor done · 47 tests passing. Split ChatPanel into 6 hooks.",
  toastView: "View",
  toastDismiss: "Dismiss",
  montage: [
    { event: "warning", label: "Input Required", message: "How should I proceed? Option A / B" },
    { event: "error", label: "Error", message: "pnpm build failed · 2 type errors", bar: true },
    { event: "success", label: "Task Complete", message: "Refactor done · 47 tests passing" },
    { event: "default", label: "Session Started", message: "A new session has started", bar: true },
    { event: "success", label: "Task Complete", message: "Addressed 3 PR review comments", title: "web-app", compact: true },
  ],
  montageHead: ["At a", "glance"],
  montageSub: "One toast tells you what happened.",
  tagline: "No more babysitting the terminal.",
};

export const STRINGS: Record<Locale, IntroStrings> = { ko, en };
