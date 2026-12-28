import pkg from "../package.json";
import { getVersion } from "@tauri-apps/api/app";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import "./styles/app.css";
import { bindDialogBackdropClose, sections } from "./kit/panel";
import { applyHeaderStyle, applyTheme, resolveHeaderStyle, watchSystemTheme, type HeaderStyle, type ThemeMode } from "./kit/settings";
import { setupWindow, windows } from "./window";
import { setupBindings, type Mapping, type MappingCommand } from "./bindings";
import { setupView } from "./view";
import { setupPermissions, type PermissionCommand, type PermissionState } from "./permissions";
import { setupDriver } from "./driver";
import { RELEASES_URL, setupUpdates } from "./updates";

type Status = Mapping & PermissionState & {
  connection: string;
  deviceName: string | null;
  battery: number | null;
  power?: { wired: boolean | null; charging: boolean | null } | null;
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
  | MappingCommand | PermissionCommand;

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
const remoteView = setupView(el("remote"));
const action = el("action") as HTMLButtonElement;
const useAsInput = el("useAsInput") as HTMLButtonElement;
const menu = el("actions");
const device = el("device") as HTMLButtonElement;
const defaults = el("defaults");
const panel = el("panel") as HTMLDialogElement;
const permissions = setupPermissions(panel, request, openBluetooth);
const updateBindings = setupBindings(command => void request(command), remoteView, permissions.open);
const themeSelect = el("themeSelect") as HTMLSelectElement;
const headerSelect = el("headerSelect") as HTMLSelectElement;
const panelSize = el("panelSize");
const panelReset = el("panelReset") as HTMLButtonElement;
const panelToast = el("panelToast");
let confirmingReset = false;
const updateDriver = setupDriver(() => void request());
const connectionNames: Record<string, string> = {
  denied: "蓝牙未授权",
  powered_off: "蓝牙已关闭",
  unsupported: "设备不受支持",
  connecting: "正在识别遥控器",
  discovering: "正在识别遥控器",
  reconnecting: "正在识别遥控器",
};
const devices = el("devices");
let deviceList = "";

let editing = false;
let timer: number;
let revision = 0;
let status: Status | undefined;
let failure = "";
let starting = false;
let notice = "";
let clearNotice: number;
let toastTimer = 0;
let previousView = "";
let streamActive = false;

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
  currentVersion: pkg.version,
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

const stopSystemTheme = watchSystemTheme(() => {
  if (uiPrefs.theme === "system") applyTheme("system");
});

const stopSections = sections(panel);
const stopPanelBackdrop = bindDialogBackdropClose(panel);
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

const stopStatusListen = windows ? null : listen<Status>("core-status", ({ payload }) => {
  if (!payload) return;
  streamActive = true;
  window.clearTimeout(timer);
  render(payload);
});

const stopStreamStateListen = windows ? null : listen<{ active: boolean; error?: string | null }>(
  "core-stream-state",
  ({ payload }) => {
    if (!payload) return;
    streamActive = payload.active;
    if (payload.active) {
      window.clearTimeout(timer);
      return;
    }
    if (payload.error && payload.error !== "应声暂未支持状态推送") {
      failure = payload.error === "应声未运行" || payload.error === "应声版本不匹配"
        ? payload.error : "应声暂未响应";
      render();
    }
    if (!document.hidden) {
      window.clearTimeout(timer);
      timer = window.setTimeout(request, 250);
    }
  },
);

function setGain(value: number) {
  gain.valueAsNumber = value;
  gainWrap.style.setProperty("--fill", (value / Number(gain.max)) * 100 + "%");
  el("gainValue").textContent = value + "%";
  gain.setAttribute("aria-valuetext", value + "%");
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

function render(s?: Status) {
  status = s;
  if (s) failure = "";
  const stopped = failure === "应声未运行";
  const ready = s?.connection === "ready";
  const privacy = s?.connection === "denied";
  const powerOff = s?.connection === "powered_off";
  const state = el("state");
  const live = ready && s.micAvailable && s.streaming;
  updateBindings(s);
  remoteView.sample(live ? s.level : undefined);
  const view = JSON.stringify([s?.connection, s?.model, s?.deviceName, s?.activeDevice,
    s?.bluetoothPermission, s?.accessibility, s?.inputMonitoring,
    s?.devices, s?.battery, s?.power, s?.gain, s?.defaultInput, s?.micAvailable, live, failure, starting, notice, editing]);
  if (view === previousView) return;
  previousView = view;
  permissions.render(s);
  const scanning = !windows && ["connecting", "discovering", "reconnecting"].includes(s?.connection ?? "");
  device.classList.toggle("scanning", scanning);
  remoteView.device(windows ? "offline" : ready ? "ready" : scanning ? "scanning" : "absent", s?.activeDevice);
  state.textContent = notice || (windows ? "离线设置" : live ? "正在收音" : "");
  state.className = notice ? "warn" : live ? "live" : "";
  let name = windows ? "无法读取设置" : starting ? "正在启动应声" : failure || "正在连接应声";
  const detail = failure === "应声版本不匹配" ? "从菜单栏退出并重新打开应声" : "";
  if (s) {
    if (windows) {
      name = "小米蓝牙遥控器";
    } else if (ready) {
      name = s.model === "RC003" ? "小米蓝牙遥控器 2 Pro"
        : s.model === "RC001" ? "小米蓝牙遥控器 2" : s.deviceName || "遥控器";
    } else {
      name = connectionNames[s.connection] ?? "未识别到遥控器";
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
        if (!current) {
          remoteView.switching();
          void request({ type: "selectDevice", id });
        }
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
  const battery = el("battery");
  const power = ready && s.model === "RC003" ? s.power : null;
  const level = ready ? s.battery : null;
  // RC003 can report active charging without setting the wired power bit.
  const supply = power?.charging ? "charging" : power?.wired ? "wired" : null;
  const label = supply === "charging" ? "正在充电" : supply === "wired" ? "已接入电源" : "";
  el("stage").toggleAttribute("data-wired", supply !== null);
  battery.hidden = level == null && !supply;
  if (supply) battery.dataset.power = supply;
  else delete battery.dataset.power;
  const percent = level == null ? "" : level + "%";
  battery.title = [label, percent].filter(Boolean).join(" · ");
  battery.setAttribute("aria-label", battery.title);
  el("percent").textContent = percent;
  el("charge").setAttribute("width", String((15 * (level ?? 0)) / 100));
  el("charge").classList.toggle("low", level != null && level <= 15 && !power?.charging);
  useAsInput.hidden = windows || !ready || !s.micAvailable || s.streaming || s.defaultInput !== false;
  if (useAsInput.hidden && document.activeElement === useAsInput) el("refreshDevices").focus();
  action.hidden = windows || starting || !(stopped || privacy || powerOff);
  action.textContent = stopped ? "启动应声" : privacy ? "隐私设置…" : "蓝牙设置…";
  action.onclick = stopped ? startCore : () => openBluetooth(privacy);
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

async function request(command: Command = { type: "status" }, silent = false) {
  // Older cores can only answer status; an unknown command closes their socket.
  if (command.type === "checkPermissions" && status && status.accessibility == null) command = { type: "status" };
  window.clearTimeout(timer);
  const current = ++revision;
  try {
    const next = await invoke<Status>("request", { command });
    if (current === revision) {
      render(next);
      if (command.type === "checkPermissions" && !silent && panel.open && next.accessibility != null) {
        showToast("已重新检查权限");
      }
      if (command.type === "resetBindings" && panel.open) showToast("已恢复默认按键");
    }
  } catch (error) {
    if (current !== revision) return;
    if (command.type === "status" || command.type === "checkPermissions") {
      failure = error === "应声未运行" || error === "应声版本不匹配" ? error : "应声暂未响应";
      render();
    }
    if (command.type !== "status" && !silent) showToast(String(error));
  } finally {
    if (!windows && !streamActive && current === revision && !document.hidden) {
      timer = window.setTimeout(request, status?.streaming || status?.pressed?.length ? 60 :
        status?.connection === "ready" && document.hasFocus() ? 125 : status ? 420 : 1500);
    }
  }
}

async function startCore() {
  if (starting) return;
  starting = true;
  render(status);
  try {
    await invoke("start_core");
  } catch (error) {
    showToast(String(error));
  } finally {
    starting = false;
    void request();
  }
}

function openBluetooth(privacy: boolean) {
  invoke("open_bluetooth", { privacy }).catch(error => showToast(String(error)));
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
  if (!matchMedia("(prefers-reduced-motion: reduce)").matches) {
    device.querySelector("svg")?.animate([{ transform: "rotate(0)" }, { transform: "rotate(360deg)" }],
      { duration: 640, easing: "ease-in-out" });
    remoteView.refresh();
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
  else if (!streamActive) void request();
});
window.addEventListener("pagehide", () => {
  remoteView.dispose();
  stopWindow();
  stopSections();
  stopPanelBackdrop();
  stopSystemTheme();
  updatesCtrl.dispose();
  void stopSizeListen.then(unlisten => unlisten()).catch(() => {});
  void stopStatusListen?.then(unlisten => unlisten()).catch(() => {});
  void stopStreamStateListen?.then(unlisten => unlisten()).catch(() => {});
}, { once: true });

if (windows) {
  void request();
} else {
  void Promise.all([stopStatusListen, stopStreamStateListen])
    .then(() => invoke("start_status_stream"))
    .catch(() => void request());
}
