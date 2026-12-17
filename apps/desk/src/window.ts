import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";

export const windows = navigator.userAgent.includes("Windows");

export function setupWindow() {
  const root = document.documentElement;
  root.classList.add(windows ? "os-windows" : "os-macos");

  const syncFocus = () => root.classList.toggle("is-unfocused", !document.hasFocus());
  syncFocus();
  window.addEventListener("focus", syncFocus);
  window.addEventListener("blur", syncFocus);

  if (!windows) return;

  const app = getCurrentWindow();
  const byId = (id: string) => document.getElementById(id)!;
  const zoom = byId("maximize");
  byId("caption").hidden = false;
  byId("minimize").onclick = () => app.minimize();
  byId("close").onclick = () => app.close();
  zoom.onclick = () => app.toggleMaximize();

  function syncSnapRect() {
    const rect = zoom.getBoundingClientRect();
    void invoke("sync_snap_button", {
      visible: rect.width > 0 && rect.height > 0,
      x: Math.round(rect.left),
      y: Math.round(rect.top),
      width: Math.round(rect.width),
      height: Math.round(rect.height),
    }).catch(() => {});
  }

  async function reflectSize() {
    const large = await app.isMaximized();
    root.classList.toggle("win-max-state", large);
    zoom.setAttribute("aria-label", large ? "还原" : "最大化");
    zoom.querySelector("path")!.setAttribute("d", large
      ? "M2.5 2.5v-2h7v7h-2M.5 2.5h7v7h-7Z" : "M.5.5h9v9h-9Z");
    syncSnapRect();
  }
  requestAnimationFrame(() => void reflectSize());
  void app.onResized(reflectSize);
}
