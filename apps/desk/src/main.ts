import { getVersion } from "@tauri-apps/api/app";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import "./styles/app.css";
import { sections } from "./kit/panel";
import { applyHeaderStyle, applyTheme, resolveHeaderStyle, type HeaderStyle, type ThemeMode } from "./kit/settings";
import { setupWindow, windows } from "./window";
import { setupBindings, type Mapping, type MappingCommand } from "./bindings";
import { setupDriver } from "./driver";
import { RELEASES_URL, setupUpdates } from "./updates";

type Status = Mapping & {
  connection: string;
  deviceName: string | null;
  battery: number | null;
  devices?: [string, string][];
  activeDevice?: string;
  streaming: boolean;
  micAvailable: boolean;
  defaultInput?: boolean | null;
  level: number;
  gain: number;
};

type Command =
  | { type: "status" | "resetBindings" | "useAsInput" | "refreshDevices" }
  | { type: "setGain"; percent: number }
  | { type: "selectDevice"; id: string }
  | MappingCommand;

type WindowSizeSnapshot = {
  width: number;
  height: number;
  default_width: number;
  default_height: number;
  maximized: boolean;
  is_default: boolean;
};

type DeskSnapshot = {
  header: string;
  platform: string;
  current_version: string;
  window_size: WindowSizeSnapshot;
};

type StoredUiPrefs = {
  theme: ThemeMode;
  header: HeaderStyle;
};

const PREFS_KEY = "insen-desk-prefs";

function loadUiPrefs(): StoredUiPrefs {
  try {
    const raw = JSON.parse(localStorage.getItem(PREFS_KEY) || "{}") as Record<string, unknown>;
    const theme: ThemeMode = raw.theme === "light" || raw.theme === "dark" ? raw.theme : "system";
    const header = resolveHeaderStyle(typeof raw.header === "string" ? raw.header : undefined);
    return { theme, header };
  } catch {
    return { theme: "system", header: "standard" };
  }
}

function saveUiPrefs(prefs: StoredUiPrefs) {
  try {
    localStorage.setItem(PREFS_KEY, JSON.stringify(prefs));
  } catch {
    // Ignore storage write errors in restricted webview contexts.
  }
}

function syncNativeTheme(mode: ThemeMode) {
  void getCurrentWindow().setTheme(mode === "system" ? null : mode).catch(() => {});
}

const uiPrefs = loadUiPrefs();
applyTheme(uiPrefs.theme);
syncNativeTheme(uiPrefs.theme);
applyHeaderStyle(uiPrefs.header);

const stopWindow = setupWindow();
const el = (id: string) => document.getElementById(id)!;
const gain = el("gain") as HTMLInputElement;
const gainWrap = gain.parentElement as HTMLElement;
const updateBindings = setupBindings(command => void request(command));
const action = el("action") as HTMLButtonElement;
const useAsInput = el("useAsInput") as HTMLButtonElement;
const menu = el("actions");
const device = el("device") as HTMLButtonElement;
const defaults = el("defaults");
const panel = el("panel") as HTMLDialogElement;
const themeSelect = el("themeSelect") as HTMLSelectElement;
const headerSelect = el("headerSelect") as HTMLSelectElement;
const panelSize = el("panelSize");
const panelReset = el("panelReset") as HTMLButtonElement;
const panelToast = el("panelToast");
let confirmingReset = false;
const meter = el("meter");
const updateDriver = setupDriver(() => void request());
const connectionNames: Record<string, string> = {
  denied: "蓝牙未授权",
  powered_off: "蓝牙已关闭",
  unsupported: "设备不受支持",
};
const devices = el("devices");
let deviceList = "";

let editing = false;
let timer: number;
let revision = 0;
let status: Status | undefined;
let notice = "";
let clearNotice: number;
let toastTimer = 0;
let previousLevel = -1;
let previousView = "";

function showToast(message: string) {
  if (!panel.open) {
    report(message);
    return;
  }
  panelToast.textContent = message;
  panelToast.hidden = false;
  window.clearTimeout(toastTimer);
  toastTimer = window.setTimeout(() => {
    panelToast.hidden = true;
  }, 3200);
}

function openExternal(url: string) {
  void invoke("open_url", { url }).catch(err => showToast(String(err)));
}

const updatesCtrl = setupUpdates({
  offline: windows,
  currentVersion: "0.3.3",
  onToast: showToast,
  openExternal,
});

function applyWindowSize(ws: WindowSizeSnapshot) {
  panelSize.textContent = `${ws.width} × ${ws.height}`;
  panelReset.disabled = ws.is_default;
}

themeSelect.value = uiPrefs.theme;
headerSelect.value = uiPrefs.header;

themeSelect.onchange = () => {
  const mode: ThemeMode = themeSelect.value === "light" || themeSelect.value === "dark" ? themeSelect.value : "system";
  uiPrefs.theme = mode;
  saveUiPrefs(uiPrefs);
  applyTheme(mode);
  syncNativeTheme(mode);
};

headerSelect.onchange = () => {
  const style = resolveHeaderStyle(headerSelect.value);
  uiPrefs.header = style;
  saveUiPrefs(uiPrefs);
  applyHeaderStyle(style);
  void invoke<string>("set_header", { style })
    .then(actual => {
      const normalized = resolveHeaderStyle(actual);
      uiPrefs.header = normalized;
      saveUiPrefs(uiPrefs);
      applyHeaderStyle(normalized);
      headerSelect.value = normalized;
    })
    .catch(err => showToast(String(err)));
};

if (typeof matchMedia === "function") {
  const media = matchMedia("(prefers-color-scheme: dark)");
  media.addEventListener("change", () => {
    if (uiPrefs.theme === "system") applyTheme("system");
  });
}

const stopSections = sections(panel);
el("open").onclick = () => {
  if (!panel.open) panel.showModal();
  const scroller = panel.querySelector<HTMLElement>(".kit-scroll");
  if (scroller) scroller.scrollTop = 0;
};
el("finish").onclick = () => panel.close();
panel.addEventListener("close", () => {
  cancelReset();
  el("open").focus();
});
el("openReleasesBtn").onclick = () => openExternal(RELEASES_URL);
panelReset.onclick = () => {
  void invoke<WindowSizeSnapshot>("reset_window")
    .then(applyWindowSize)
    .catch(err => showToast(String(err)));
};

void getVersion()
  .then(version => {
    if (version) updatesCtrl.setCurrentVersion(version);
  })
  .catch(() => {});

void invoke<DeskSnapshot>("get_desk_state")
  .then(snap => {
    if (!snap) return;
    const style = resolveHeaderStyle(snap.header);
    uiPrefs.header = style;
    saveUiPrefs(uiPrefs);
    applyHeaderStyle(style);
    headerSelect.value = style;
    updatesCtrl.setCurrentVersion(snap.current_version);
    applyWindowSize(snap.window_size);
  })
  .catch(() => {});

const stopSizeListen = listen<WindowSizeSnapshot>("window-size-changed", ({ payload }) => {
  if (payload) applyWindowSize(payload);
});

function setGain(value: number) {
  gain.valueAsNumber = value;
  gainWrap.style.setProperty("--fill", (value / Number(gain.max)) * 100 + "%");
  el("gainValue").textContent = value + "%";
  gain.setAttribute("aria-valuetext", value + "%");
}

function showMeter(level: number) {
  level = Math.max(0, Math.min(level, 100));
  if (level === previousLevel) return;
  previousLevel = level;
  meter.setAttribute("aria-valuenow", String(level));
  meter.style.setProperty("--level", level + "%");
}

function cancelReset() {
  if (!confirmingReset) return;
  confirmingReset = false;
  defaults.textContent = "恢复默认按键";
}

function showMenu(open: boolean) {
  menu.hidden = !open;
  device.setAttribute("aria-expanded", String(open));
  if (open) {
    (
      menu.querySelector<HTMLButtonElement>('button:enabled[aria-checked="true"]') ??
      menu.querySelector<HTMLButtonElement>("button:enabled:not([hidden])")
    )?.focus();
  }
}

function render(s?: Status, incompatible = false) {
  status = s;
  const ready = s?.connection === "ready";
  const privacy = s?.connection === "denied";
  const powerOff = s?.connection === "powered_off";
  const state = el("state");
  const live = ready && s.micAvailable && s.streaming;
  showMeter(live ? s.level : 0);
  updateBindings(s);
  const view = JSON.stringify([s?.connection, s?.model, s?.deviceName, s?.activeDevice,
    s?.devices, s?.battery, s?.gain, s?.defaultInput, s?.micAvailable, live, incompatible, notice, editing]);
  if (view === previousView) return;
  previousView = view;
  state.textContent = notice || (windows ? "离线设置" : live ? "正在收音" : "");
  state.className = notice ? "warn" : live ? "live" : "";
  let name = windows ? "无法读取设置" : incompatible ? "应声版本不匹配" : "应声未运行";
  let detail = windows ? "" : incompatible ? "从菜单栏退出并重新打开应声" : "请从应用程序打开应声";
  if (s) {
    if (windows) {
      name = "小米蓝牙遥控器";
      detail = "";
    } else if (ready) {
      name = s.model === "RC003" ? "小米蓝牙遥控器 2 Pro"
        : s.model === "RC001" ? "小米蓝牙遥控器 2" : s.deviceName || "遥控器";
      detail = "";
    } else {
      name = connectionNames[s.connection] ?? "暂无可用遥控器";
      detail = "";
    }
  }
  const options = s?.devices ?? [];
  const list = JSON.stringify([options, s?.activeDevice, s?.streaming, name]);
  if (list !== deviceList) {
    deviceList = list;
    const focused = devices.contains(document.activeElement)
      ? (document.activeElement as HTMLButtonElement).value : undefined;
    devices.replaceChildren(...options.map(([id, title]) => {
      const duplicate = options.some(([other, label]) => other !== id && title === label);
      const current = id === s?.activeDevice;
      const row = document.createElement("button");
      row.type = "button";
      row.value = id;
      row.textContent = (current ? name : title) + (duplicate ? " · " + id.slice(-4) : "");
      row.setAttribute("role", "menuitemradio");
      row.setAttribute("aria-checked", String(current));
      row.setAttribute("aria-current", String(current));
      row.disabled = !ready || !!s?.streaming;
      row.onclick = () => {
        showMenu(false);
        device.focus();
        if (!current) void request({ type: "selectDevice", id });
      };
      return row;
    }));
    if (!menu.hidden && focused !== undefined) {
      const items = devices.querySelectorAll<HTMLButtonElement>("button:enabled");
      (Array.from(items).find(item => item.value === focused) ?? el("refreshDevices")).focus();
    }
  }
  device.disabled = windows || !s;
  if (device.disabled) showMenu(false);
  el("name").textContent = name;
  el("detail").textContent = detail;
  el("detail").hidden = !detail;
  el("battery").hidden = !ready || s?.battery == null;
  if (s?.battery != null) {
    el("percent").textContent = s.battery + "%";
    el("charge").setAttribute("width", String((15 * s.battery) / 100));
    el("charge").classList.toggle("low", s.battery <= 15);
  }
  useAsInput.hidden = windows || !ready || !s.micAvailable || s.streaming || s.defaultInput !== false;
  if (useAsInput.hidden && document.activeElement === useAsInput) el("refreshDevices").focus();
  action.hidden = windows || !(privacy || powerOff);
  action.textContent = privacy ? "隐私设置…" : "蓝牙设置…";
  action.onclick = () => openBluetooth(privacy);
  el("bluetooth").textContent = privacy ? "蓝牙隐私设置…" : "蓝牙设置…";
  gain.disabled = !s;
  updateDriver(s?.micAvailable, live);
  if (s && !editing) setGain(s.gain);
}

function report(error: unknown) {
  notice = String(error);
  render(status);
  window.clearTimeout(clearNotice);
  clearNotice = window.setTimeout(() => {
    notice = "";
    render(status);
  }, 2500);
}

async function request(command: Command = { type: "status" }) {
  window.clearTimeout(timer);
  const current = ++revision;
  try {
    const next = await invoke<Status>("request", { command });
    if (current === revision) {
      render(next);
      if (command.type === "resetBindings" && panel.open) showToast("已恢复默认按键");
    }
  } catch (error) {
    if (current !== revision) return;
    if (command.type === "status") render(undefined, error === "应声版本不匹配");
    else showToast(String(error));
  } finally {
    if (!windows && current === revision && !document.hidden) {
      timer = window.setTimeout(request, status?.streaming || status?.pressed?.length ? 60 :
        status?.connection === "ready" && document.hasFocus() ? 125 : status ? 420 : 1500);
    }
  }
}

function openBluetooth(privacy: boolean) {
  invoke("open_bluetooth", { privacy }).catch(report);
}

gain.oninput = () => {
  editing = true;
  setGain(gain.valueAsNumber);
};
gain.onchange = () => {
  editing = false;
  void request({ type: "setGain", percent: gain.valueAsNumber });
};
gain.onblur = () => { editing = false; };
device.onclick = () => showMenu(menu.hidden);
useAsInput.onclick = () => {
  showMenu(false);
  device.focus();
  void request({ type: "useAsInput" });
};
el("refreshDevices").onclick = () => {
  showMenu(false);
  device.focus();
  void request({ type: "refreshDevices" });
  const arrow = device.querySelector("svg");
  if (!matchMedia("(prefers-reduced-motion: reduce)").matches) {
    arrow?.animate([{ opacity: .2 }, { opacity: 1 }], 450);
  }
};
el("bluetooth").onclick = () => {
  showMenu(false);
  openBluetooth(status?.connection === "denied");
};
defaults.onclick = () => {
  if (!confirmingReset) {
    confirmingReset = true;
    defaults.textContent = "确认恢复全部按键";
    return;
  }
  cancelReset();
  void request({ type: "resetBindings" });
};
menu.addEventListener("keydown", event => {
  if (event.key === "Escape") {
    event.preventDefault();
    showMenu(false);
    device.focus();
    return;
  }
  if (event.key === "Tab") {
    showMenu(false);
    return;
  }
  const items = Array.from(menu.querySelectorAll<HTMLButtonElement>("button:enabled:not([hidden])"));
  if (!items.length) return;
  const idx = items.indexOf(document.activeElement as HTMLButtonElement);
  if (event.key === "ArrowDown" || event.key === "ArrowUp") {
    event.preventDefault();
    const delta = event.key === "ArrowDown" ? 1 : -1;
    items[(idx + delta + items.length) % items.length]?.focus();
  } else if (event.key === "Home") {
    event.preventDefault();
    items[0]?.focus();
  } else if (event.key === "End") {
    event.preventDefault();
    items[items.length - 1]?.focus();
  }
});
window.addEventListener("blur", () => { showMenu(false); cancelReset(); });
defaults.onblur = cancelReset;
document.addEventListener("focusin", event => {
  if (!(event.target as Element).closest(".picker")) showMenu(false);
});
document.addEventListener("click", (event) => {
  if (!menu.contains(event.target as Node) && !device.contains(event.target as Node)) showMenu(false);
  if (confirmingReset && !defaults.contains(event.target as Node)) cancelReset();
});
document.addEventListener("keydown", (event) => {
  if (event.key === "Escape" && !menu.hidden && !document.querySelector("dialog[open]")) {
    showMenu(false);
    device.focus();
  }
});
document.addEventListener("visibilitychange", () => {
  if (document.hidden) window.clearTimeout(timer);
  else void request();
});
window.addEventListener("pagehide", () => {
  stopWindow();
  stopSections();
  updatesCtrl.dispose();
  void stopSizeListen.then(unlisten => unlisten()).catch(() => {});
}, { once: true });

void request();
