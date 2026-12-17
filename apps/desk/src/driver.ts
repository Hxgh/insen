import { invoke } from "@tauri-apps/api/core";
import { windows } from "./window";

const prompts = {
  missing: ["需要虚拟麦克风", "安装…"],
  outdated: ["虚拟麦克风需要更新", "更新…"],
  damaged: ["虚拟麦克风校验失败", "重新安装…"],
  conflict: ["无法确认驱动归属", "重新检查"],
  restart: ["驱动已安装，请重启 Mac", "重新检查"],
  ready: ["", ""],
} as const;
type Driver = keyof typeof prompts;

export function setupDriver(refresh: () => void) {
  const meter = document.getElementById("meter")!.parentElement!;
  const row = document.getElementById("driver")!;
  const message = document.getElementById("driverMessage")!;
  const action = document.getElementById("driverAction") as HTMLButtonElement;
  meter.hidden = windows;
  let state: Driver | undefined;
  let busy = false;
  let live = false;
  let available: boolean | undefined;
  let error = "";

  function render() {
    const visible = !!state && state !== "ready" && !live;
    row.hidden = !visible;
    meter.hidden = windows || visible;
    if (!visible || !state) return;
    const [text, label] = prompts[state];
    action.disabled = busy;
    message.textContent = error || text;
    action.textContent = busy ? "处理中…" : error ? "重试" : label;
  }

  async function check(install = false) {
    if (busy || windows) return;
    busy = true;
    error = "";
    render();
    try {
      state = await invoke<Driver>(install ? "install_driver" : "check_driver");
      if (install && (state === "missing" || state === "outdated" || state === "damaged")) {
        error = "安装未完成";
      }
    } catch (e) {
      state ??= "conflict";
      error = String(e);
    } finally {
      busy = false;
      render();
    }
    if (install) refresh();
  }

  action.onclick = () => void check(state === "missing" || state === "outdated" || state === "damaged");
  window.addEventListener("focus", () => {
    if (state && state !== "ready" && !error) void check();
  });
  return (next: boolean | undefined, streaming: boolean) => {
    if (windows) return;
    live = streaming;
    if (next !== undefined && next !== available) {
      available = next;
      void check();
    }
    render();
  };
}
