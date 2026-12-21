import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { hardenDesktop, isWindowsPlatform, setupWindowChrome } from "./kit/panel";

export const windows = isWindowsPlatform();

export function setupWindow(): () => void {
  const app = getCurrentWindow();
  const topbar = document.getElementById("topbar")!;
  const winControls = document.querySelector<HTMLElement>("[data-win-controls]");

  const stopChrome = setupWindowChrome(
    topbar,
    {
      minimize: () => app.minimize(),
      toggleMaximize: () => app.toggleMaximize(),
      isMaximized: () => app.isMaximized(),
      isFullscreen: () => app.isFullscreen(),
      close: () => app.close(),
      onResized: cb => app.onResized(cb),
      onFocusChanged: cb => app.onFocusChanged(({ payload }) => cb(payload)),
      syncSnapButton: windows ? rect => invoke("sync_snap_button", { rect }) : undefined,
      onSnapState: windows
        ? cb => listen<{ hover: boolean; active: boolean }>("win-max-state", ({ payload }) => cb(payload))
        : undefined,
    },
    winControls,
  );

  const stopHarden = hardenDesktop({
    allow: event => !!(event.target as HTMLElement | null)?.closest("[data-shortcut-recording='true']"),
  });

  return () => {
    stopChrome();
    stopHarden();
  };
}
