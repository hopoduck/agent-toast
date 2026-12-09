import React from "react";
import { Check, ChevronRight, Circle, Pencil, X } from "lucide-react";
import { staticFile } from "remotion";

export type ToastEvent = "success" | "warning" | "error" | "default";

type Props = {
  /** Event kind, which drives every accent color (ToastCard.vue eventType). */
  event?: ToastEvent;
  /** Left accent bar (design setting "bar"; off by default like the app). */
  bar?: boolean;
  /** 헤더의 작은 녹색 라벨. App.vue의 eventLabel. 예: "작업 완료" */
  eventLabel: string;
  /** 본문 큰 글씨 (App.vue 의 window_title). 예: "Claude Code" */
  windowTitle: string;
  /** 본문 작은 글씨 (App.vue 의 message). 예: "작업이 완료되었습니다" */
  message?: string;
  /** dismiss 진행률 0~1 (1=가득, 0=빈). App.vue의 shrink 애니메이션 대응 (우→좌 scaleX) */
  progress?: number;
  /** "보기" 버튼 호버 상태 */
  hovered?: boolean;
  /** "보기" 버튼 라벨 (로케일별) */
  viewLabel?: string;
  /** "닫기" 버튼 라벨 (로케일별) */
  closeLabel?: string;
  /** Compact density (design setting): one row, ToastCard.vue's compact template. */
  compact?: boolean;
};

// ToastCard.vue eventStyles, one entry per event kind. Class names stay literal so
// Tailwind can see them. hover pseudo can't animate, so the view button bg is split.
const EVENT_STYLES: Record<
  ToastEvent,
  {
    accent: string;
    icon: string;
    label: string;
    viewBtnBg: string;
    viewBtnBgHover: string;
    dismissBar: string;
    accentVar: string;
    Icon: typeof Check;
  }
> = {
  success: {
    accent: "bg-gradient-to-b from-event-success to-event-success-deep",
    icon: "bg-event-success/20 text-event-success",
    label: "text-event-success",
    viewBtnBg: "bg-event-success",
    viewBtnBgHover: "bg-event-success-deep",
    dismissBar: "bg-event-success/30",
    accentVar: "var(--event-success)",
    Icon: Check,
  },
  warning: {
    accent: "bg-gradient-to-b from-event-warning to-event-warning-deep",
    icon: "bg-event-warning/20 text-event-warning",
    label: "text-event-warning",
    viewBtnBg: "bg-event-warning",
    viewBtnBgHover: "bg-event-warning-deep",
    dismissBar: "bg-event-warning/30",
    accentVar: "var(--event-warning)",
    Icon: Pencil,
  },
  error: {
    accent: "bg-gradient-to-b from-event-error to-event-error-deep",
    icon: "bg-event-error/20 text-event-error",
    label: "text-event-error",
    viewBtnBg: "bg-event-error",
    viewBtnBgHover: "bg-event-error-deep",
    dismissBar: "bg-event-error/30",
    accentVar: "var(--event-error)",
    Icon: X,
  },
  default: {
    accent: "bg-gradient-to-b from-event-default-from to-event-default-to",
    icon: "bg-event-default/20 text-event-default",
    label: "text-event-default",
    viewBtnBg: "bg-event-default",
    viewBtnBgHover: "bg-event-default-to",
    dismissBar: "bg-overlay-border/25",
    accentVar: "var(--event-default)",
    Icon: Circle,
  },
};

const VIEW_BTN_BASE = "text-zinc-950 border-transparent";

export const FakeToast: React.FC<Props> = ({
  event = "success",
  bar = false,
  eventLabel,
  windowTitle,
  message,
  progress = 1,
  hovered = false,
  viewLabel = "보기",
  closeLabel = "닫기",
  compact = false,
}) => {
  const styles = EVENT_STYLES[event];
  const EventIcon = styles.Icon;
  const viewBg = hovered ? styles.viewBtnBgHover : styles.viewBtnBg;
  return (
    // App.vue: relative h-screen flex rounded-xl overflow-hidden select-none
    //          bg-gradient-to-b from-toast-surface-from to-toast-surface-to shadow-[var(--toast-shadow)]
    // (transition/opacity 제거 — Remotion 이 외부에서 slide-in 제어)
    <div
      className={
        "relative w-[380px] flex rounded-xl overflow-hidden select-none " +
        (compact ? "" : "h-[140px] ") +
        "bg-gradient-to-b from-toast-surface-from to-toast-surface-to " +
        "shadow-[var(--toast-shadow)] font-sans"
      }
      style={{ ["--toast-accent" as string]: styles.accentVar }}
    >
      {/* Event-color corner glow + edge ring — App.vue 의 z-0 레이어 그대로 */}
      <div
        className="pointer-events-none absolute inset-0 rounded-xl z-0"
        style={{
          background:
            "radial-gradient(150px 80px at 0% 0%, color-mix(in oklch, var(--toast-accent) var(--toast-glow), transparent), transparent 72%)",
          boxShadow:
            "inset 0 0 0 1px color-mix(in oklch, var(--toast-accent) var(--toast-ring), transparent), inset 0 1px 0 0 var(--toast-highlight)",
        }}
      />

      {bar && <div className={"relative z-10 w-1 shrink-0 " + styles.accent} />}

      {/* Content — App.vue: relative z-10 flex-1 flex flex-col justify-between p-3 min-w-0 text-shadow-[var(--toast-text-shadow)] */}
      <div
        className={
          "relative z-10 flex-1 min-w-0 text-shadow-[var(--toast-text-shadow)] " +
          (compact ? "flex items-center gap-2.5 p-2.5" : "flex flex-col justify-between p-3")
        }
      >
        {/* Dismiss progress — App.vue 의 absolute bottom-0 h-[3px] bg-overlay-subtle */}
        <div className="absolute bottom-0 left-0 right-0 h-[3px] bg-overlay-subtle">
          <div
            className={"h-full w-full origin-right " + styles.dismissBar}
            style={{ transform: `scaleX(${progress})` }}
          />
        </div>

        {compact ? (
          // Compact — ToastCard.vue: icon · label/title/message · view + close, one row
          <>
            <span
              className={
                "size-5 rounded-md flex items-center justify-center shrink-0 self-start text-shadow-none " +
                styles.icon
              }
            >
              <EventIcon size={12} />
            </span>
            <div className="flex-1 min-w-0 flex flex-col gap-0.5">
              <div className="flex items-center gap-1.5 min-w-0 text-shadow-none">
                <img className="size-3.5 object-contain opacity-85" src={staticFile("claude.svg")} alt="" />
                <span className={"text-[11px] font-semibold tracking-wide truncate " + styles.label}>
                  {eventLabel}
                </span>
              </div>
              <div className="text-[13px] font-bold text-toast-fg truncate leading-tight">{windowTitle}</div>
              {message && (
                <div className="text-[11px] font-medium text-toast-fg-dim truncate leading-tight">{message}</div>
              )}
            </div>
            <div className="flex items-center gap-1 shrink-0">
              <button
                type="button"
                className={
                  "flex items-center gap-1 px-2.5 py-1.5 text-[12px] font-semibold rounded-md border " +
                  VIEW_BTN_BASE + " " + viewBg
                }
              >
                <ChevronRight size={13} />
                {viewLabel}
              </button>
              <button
                type="button"
                className="size-6 flex items-center justify-center rounded-md text-toast-fg-dim"
              >
                <X size={14} />
              </button>
            </div>
          </>
        ) : (
        <>
        {/* Header — App.vue: flex items-center justify-between text-shadow-none */}
        <div className="flex items-center justify-between text-shadow-none">
          <div className="flex items-center gap-1.5">
            {/* Event icon — size-5 rounded-md + styles.icon */}
            <span
              className={
                "size-5 rounded-md flex items-center justify-center " +
                styles.icon
              }
            >
              <EventIcon size={12} />
            </span>
            {/* Source logo (real claude.svg) — size-3.5 object-contain opacity-85 */}
            <img
              className="size-3.5 object-contain opacity-85"
              src={staticFile("claude.svg")}
              alt=""
            />
            {/* Event label — text-[13px] font-semibold tracking-wide + accent text-shadow glow + styles.label */}
            <span
              className={
                "text-[13px] font-semibold tracking-wide text-shadow-[0_0_8px_color-mix(in_oklch,var(--toast-accent)_55%,transparent)] " +
                styles.label
              }
            >
              {eventLabel}
            </span>
          </div>
          {/* Close X — App.vue: size-6 rounded-md text-toast-fg-dim */}
          <button
            type="button"
            className="size-6 flex items-center justify-center rounded-md text-toast-fg-dim"
          >
            <X size={14} />
          </button>
        </div>

        {/* Body — App.vue: flex flex-col gap-0.5 min-w-0 */}
        <div className="flex flex-col gap-0.5 min-w-0">
          {/* window_title — App.vue: text-[14px] font-bold text-toast-fg truncate leading-snug */}
          <div className="text-[14px] font-bold text-toast-fg truncate leading-snug">
            {windowTitle}
          </div>
          {/* message (optional) — App.vue: text-xs font-medium text-toast-fg-dim line-clamp-2 leading-snug */}
          {message && (
            <div className="text-xs font-medium text-toast-fg-dim line-clamp-2 leading-snug">
              {message}
            </div>
          )}
        </div>

        {/* Actions — App.vue: flex gap-1.5 */}
        <div className="flex gap-1.5">
          {/* View button — App.vue: flex-1 ... py-1.5 text-[13px] font-semibold rounded-md border + styles.viewBtn (솔리드) */}
          <button
            type="button"
            className={
              "flex-1 flex items-center justify-center gap-1 py-1.5 text-[13px] font-semibold rounded-md border " +
              VIEW_BTN_BASE + " " + viewBg
            }
          >
            <ChevronRight size={14} />
            {viewLabel}
          </button>
          {/* Close button — App.vue: flex-1 py-1.5 text-[13px] font-medium rounded-md
              bg-[toast-fg 7%] text-toast-fg border border-toast-border */}
          <button
            type="button"
            className="flex-1 py-1.5 text-[13px] font-medium rounded-md bg-[color-mix(in_oklch,var(--toast-fg)_7%,transparent)] text-toast-fg border border-toast-border"
          >
            {closeLabel}
          </button>
        </div>
        </>
        )}
      </div>
    </div>
  );
};
