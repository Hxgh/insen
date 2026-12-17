import { getVersion } from "@tauri-apps/api/app";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

type Update = { version: string; notes: string; size: number | null; ready: boolean };

export function setupUpdates() {
  const button = (id: string) => document.getElementById(id) as HTMLButtonElement;
  const trigger = button("version");
  const dialog = document.getElementById("updates") as HTMLDialogElement;
  const title = document.getElementById("updateTitle")!;
  const notes = document.getElementById("notes")!;
  const progress = document.getElementById("progress") as HTMLProgressElement;
  const action = button("updateAction");
  const cancel = button("cancelUpdate");
  let checking = false;
  let current = "";
  let available: Update | null = null;
  let paused = false;

  function show(heading: string, message: string, label: string, run: () => void) {
    title.textContent = heading;
    notes.textContent = message;
    notes.hidden = !message;
    action.textContent = label;
    action.disabled = !label;
    action.onclick = run;
  }

  function offer() {
    if (!available) return;
    if (available.ready) {
      trigger.textContent = "更新就绪";
      show("下载完成", "打开安装包后，从菜单栏退出应声，再将新版拖入应用程序。", "打开安装包", install);
      return;
    }
    trigger.textContent = "有新版本";
    const sizeText = available.size && available.size > 0
      ? " · " + (available.size / 1048576).toFixed(1) + " MB" : "";
    show("应声 " + available.version, available.notes, "下载更新" + sizeText, download);
  }

  async function install() {
    try {
      await invoke("open_update");
    } catch (error) {
      show("无法打开更新", String(error), "重新下载", download);
    }
  }

  async function download() {
    progress.value = 0;
    paused = false;
    progress.hidden = cancel.hidden = false;
    show("正在下载", "", "暂停", async () => {
      await invoke("control_update", { action: paused ? "resume" : "pause" });
      paused = !paused;
      title.textContent = paused ? "下载已暂停" : "正在下载";
      action.textContent = paused ? "继续" : "暂停";
    });
    try {
      await invoke("download_update");
      trigger.textContent = "更新就绪";
      show("下载完成", "打开安装包后，从菜单栏退出应声，再将新版拖入应用程序。", "打开安装包", install);
    } catch (error) {
      if (String(error) === "已取消") offer();
      else show("下载未完成", String(error), "重试", download);
    } finally {
      progress.hidden = cancel.hidden = true;
    }
  }

  async function check() {
    if (checking || available) return;
    checking = true;
    show("正在检查更新", current, "", check);
    try {
      available = await invoke<Update | null>("check_update");
      if (available) offer();
      else show("已是最新版本", current, "重新检查", check);
    } catch (error) {
      show("检查更新", String(error), "重试", check);
    } finally {
      checking = false;
    }
  }

  cancel.onclick = () => void invoke("control_update", { action: "cancel" });
  button("later").onclick = () => dialog.close();
  trigger.onclick = () => {
    dialog.showModal();
    if (!available) void check();
  };
  void listen<number>("update-progress", ({ payload }) => { progress.value = payload; });
  void getVersion().then(version => {
    current = "v" + version;
    trigger.textContent = current;
    trigger.hidden = false;
    const key = "update-check-" + version;
    if (Date.now() - Number(localStorage.getItem(key)) > 86400000) {
      localStorage.setItem(key, String(Date.now()));
      window.setTimeout(() => { if (!dialog.open) void check(); }, 2500);
    }
  });
}
