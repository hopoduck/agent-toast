import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import "pretendard/dist/web/variable/pretendardvariable-dynamic-subset.css";
import "d2coding/d2coding-ligature-full.css";
import { createApp } from "vue";
import App from "./App.vue";
import "./global.css";
import i18n from "./i18n";
import Mate from "./Mate.vue";
import Setup from "./Setup.vue";

// WebView2 기본 우클릭 메뉴(뒤로, 새로 고침, 인쇄…)는 앱에 어울리지 않는다.
// 글자를 입력하는 칸만은 붙여넣기 메뉴가 필요해 남겨 둔다
document.addEventListener("contextmenu", (e) => {
  const target = e.target as HTMLElement | null;
  if (target?.closest("input, textarea, [contenteditable='true']")) return;
  e.preventDefault();
});

const label = getCurrentWebviewWindow().label;
const component = label === "setup" ? Setup : label === "mate" ? Mate : App;
createApp(component).use(i18n).mount("#app");
