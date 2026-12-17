import { invoke } from "@tauri-apps/api/core";
import "./styles/app.css";
import { setupWindow, windows } from "./window";
import { setupBindings, type Mapping, type MappingCommand } from "./bindings";
import { setupDriver } from "./driver";
import { setupUpdates } from "./updates";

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

setupWindow();
if (!windows) setupUpdates();
const el = (id: string) => document.getElementById(id)!;
const gain = el("gain") as HTMLInputElement;
const updateBindings = setupBindings(command => void request(command));
const action = el("action") as HTMLButtonElement;
const menu = el("actions");
const device = el("device") as HTMLButtonElement;
const defaults = el("defaults");
let confirmingReset = false;
const meter = el("meter");
const updateDriver = setupDriver(() => void request());
const bars = Array.from({ length: 36 }, () => meter.appendChild(document.createElement("i")));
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
let previousLevel = -1;
let previousView = "";

function setGain(value: number) {
  gain.valueAsNumber = value;
  gain.style.setProperty("--fill", (value / Number(gain.max)) * 100 + "%");
  el("gainValue").textContent = value + "%";
  gain.setAttribute("aria-valuetext", value + "%");
}

function showMeter(level: number) {
  if (level === previousLevel) return;
  previousLevel = level;
  meter.setAttribute("aria-valuenow", String(level));
  const active = Math.round((level * bars.length) / 100);
  bars.forEach((bar, i) => bar.classList.toggle("on", i < active));
}

function cancelReset() {
  confirmingReset = false;
  defaults.textContent = "恢复默认按键";
}

function showMenu(open: boolean) {
  menu.hidden = !open;
  device.setAttribute("aria-expanded", String(open));
  if (open) menu.querySelector<HTMLButtonElement>("button:enabled")?.focus();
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
  let detail = windows ? "" : incompatible ? "请从菜单栏退出应声后重新打开" : "请从应用程序打开应声";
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
    devices.replaceChildren(...options.map(([id, title]) => {
      const duplicate = options.some(([other, label]) => other !== id && title === label);
      const current = id === s?.activeDevice;
      const row = document.createElement("button");
      row.textContent = (current ? name : title) + (duplicate ? " · " + id.slice(-4) : "");
      row.setAttribute("aria-current", String(current));
      row.disabled = !ready || !!s?.streaming;
      row.onclick = () => {
        if (!current) void request({ type: "selectDevice", id });
      };
      return row;
    }));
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
  const selectInput = ready && s.micAvailable && !s.streaming && s.defaultInput === false;
  action.hidden = windows || !s || !(selectInput || privacy || powerOff);
  action.textContent = selectInput ? "设为系统输入" : privacy ? "隐私设置…" : "蓝牙设置…";
  action.onclick = selectInput ? () => request({ type: "useAsInput" }) : () => openBluetooth(privacy);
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
    if (current === revision) render(next);
  } catch (error) {
    if (current !== revision) return;
    if (command.type === "status") render(undefined, error === "应声版本不匹配");
    else report(error);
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
el("refreshDevices").onclick = () => {
  device.focus();
  void request({ type: "refreshDevices" });
  const arrow = device.querySelector("svg");
  if (!matchMedia("(prefers-reduced-motion: reduce)").matches) {
    arrow?.animate([{ opacity: .2 }, { opacity: 1 }], 450);
  }
};
el("bluetooth").onclick = () => openBluetooth(status?.connection === "denied");
defaults.onclick = event => {
  if (!confirmingReset && Object.keys(status?.bindings ?? {}).length) {
    event.stopPropagation();
    confirmingReset = true;
    defaults.textContent = "确认恢复全部按键";
    return;
  }
  cancelReset();
  void request({ type: "resetBindings" });
};
window.addEventListener("blur", () => { showMenu(false); cancelReset(); });
defaults.onblur = cancelReset;
document.addEventListener("focusin", event => {
  if (!(event.target as Element).closest(".picker")) showMenu(false);
});
document.addEventListener("click", (event) => {
  if (!device.contains(event.target as Node)) showMenu(false);
  if (event.target !== defaults) cancelReset();
});
document.addEventListener("keydown", (event) => {
  if (event.key === "Escape" && !menu.hidden) {
    showMenu(false);
    device.focus();
  }
});
document.addEventListener("visibilitychange", () => {
  if (document.hidden) window.clearTimeout(timer);
  else void request();
});
void request();
