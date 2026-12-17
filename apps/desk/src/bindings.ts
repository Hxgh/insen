import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { windows } from "./window";
import { labels, mountRemote, type Button } from "./remote";

type Mode = "hold" | "tap";
type Binding = { keys: number[]; mode: Mode };
export type Mapping = {
  pressed?: Button[];
  lastPress?: [number, Button] | null;
  streaming?: boolean;
  blockedButtons?: Button[];
  model: string | null;
  mapping: string;
  bindings: Partial<Record<Button, Binding>>;
};
export type MappingCommand =
  | { type: "setBinding"; button: Button; binding: Binding | null }
  | { type: "retryMapping" | "authorizeMapping" };

const el = (id: string) => document.getElementById(id)!;
const btn = (id: string) => el(id) as HTMLButtonElement;
type Key = [code: string, id: number, name: string];
const modifiers: Key[] = [
  ["Fn", 63, "Fn"],
  ["ControlLeft", 59, windows ? "Ctrl" : "⌃"], ["AltLeft", 58, windows ? "Alt" : "⌥"],
  ["ShiftLeft", 56, windows ? "Shift" : "⇧"], ["MetaLeft", 55, windows ? "Win" : "⌘"],
  ["ControlRight", 62, windows ? "右 Ctrl" : "右⌃"], ["AltRight", 61, windows ? "右 Alt" : "右⌥"],
  ["ShiftRight", 60, windows ? "右 Shift" : "右⇧"], ["MetaRight", 54, windows ? "右 Win" : "右⌘"],
];

// KeyboardEvent.code names a physical key and works with a Chinese IME active.
const codes = new Map<string, number>();
const names = new Map<number, string>();
const numbered = (prefix: string, start: number, ids: number[]) =>
  ids.map((id, i): [string, number, string] =>
    [prefix + (i + start), id, (prefix === "Digit" ? "" : prefix) + (i + start)]);
const primaryKeys: Key[] = [
  ["ContextMenu", 110, "上下文菜单"],
  ["Space", 49, "空格"], ["Enter", 36, "回车"], ["Escape", 53, "Esc"], ["Tab", 48, "Tab"],
  ["Backspace", 51, "退格"], ["Delete", 117, "删除"], ["ArrowUp", 126, "↑"], ["ArrowDown", 125, "↓"],
  ["ArrowLeft", 123, "←"], ["ArrowRight", 124, "→"], ["Home", 115, "Home"], ["End", 119, "End"],
  ["PageUp", 116, "Page Up"], ["PageDown", 121, "Page Down"],
  ...numbered("Numpad", 0, [82,83,84,85,86,87,88,89,91,92]),
  ["NumpadDecimal", 65, "Num ."], ["NumpadMultiply", 67, "Num ×"], ["NumpadAdd", 69, "Num +"],
  ["NumLock", 71, "Clear"], ["NumpadDivide", 75, "Num ÷"], ["NumpadEnter", 76, "Num ↵"],
  ["NumpadSubtract", 78, "Num −"], ["NumpadEqual", 81, "Num ="], ["IntlBackslash", 10, "§"],
  ...numbered("F", 1, [122,120,99,118,96,97,98,100,101,109,103,111,105,107,113,106,64,79,80,90]),
  ...[0,11,8,2,14,3,5,4,34,38,40,37,46,45,31,35,12,15,1,17,32,9,13,7,16,6]
    .map((id, i): [string, number, string] => ["Key" + String.fromCharCode(65 + i), id, String.fromCharCode(65 + i)]),
  ...numbered("Digit", 0, [29,18,19,20,21,23,22,26,28,25]),

    ["Backquote",50,"`"], ["Minus",27,"-"], ["Equal",24,"="], ["BracketLeft",33,"["], ["BracketRight",30,"]"],
    ["Backslash",42,"\\"], ["Semicolon",41,";"], ["Quote",39,"'"], ["Comma",43,","], ["Period",47,"."], ["Slash",44,"/"],
 ];

for (const [code, id, name] of [...modifiers, ...primaryKeys]) {
  codes.set(code, id);
  names.set(id, name);
}

type Update = { state: "preview" | "done" | "cancel" | "invalid"; keys: number[] };
const notices: Record<string, [string, string]> = {
  input: ["需要输入监控权限", "前往设置…"],
  accessibility: ["发送快捷键需要辅助功能权限", "前往设置…"],
  conflict: ["按键映射冲突", "重试"],
  device: ["未识别遥控器按键", "重试"],
  pending: ["松开语音键后生效", ""],
};

export function setupBindings(send: (command: MappingCommand) => void) {
  let selected: Button = "voice";
  let state: Mapping | undefined;
  let recording = false;
  let withFn = false;
  let preview: number[] = [];
  let error = "";
  let lastView = "";
  const mode = el("mode") as HTMLSelectElement;
  const capture = btn("capture");
  const held = new Set<number>();
  const help = btn("voiceHelp");
  const tip = el("voiceTip");
  function showTip(open: boolean) {
    tip.hidden = !open;
    help.setAttribute("aria-expanded", String(open));
  }
  help.onclick = () => showTip(tip.hidden);
  document.addEventListener("click", event => {
    if (!help.contains(event.target as Node) && !tip.contains(event.target as Node)) showTip(false);
  });
  document.addEventListener("keydown", event => {
    if (event.key === "Escape" && !tip.hidden && !document.querySelector("dialog[open]")) {
      showTip(false);
      help.focus();
    }
  });
  const overview = el("overview");
  const native: Partial<Record<Button, string>> = {
    up: "↑", left: "←", ok: "回车", right: "→", down: "↓",
    volumeUp: "调高音量", volumeDown: "调低音量",
  };
  function describe(key: Button) {
    const binding = state?.bindings[key];
    if (!binding) return windows ? "未设置" : native[key] ?? (key === "voice" ? "仅收音" : "原生按键");
    const chord = binding.keys.map(code => names.get(code) ?? String(code)).join(" + ");
    if (!windows && chord === "Fn + F11") return "显示桌面 · " + chord;
    if (!windows && chord === "⌘ + Tab") return "切换应用 · " + chord;
    return (binding.mode === "tap" ? "点按 " : "按住 ") + chord;
  }
  function toggleOverview(open: boolean) {
    showTip(false);
    overview.hidden = !open;
    el("settings").hidden = open;
    hover = undefined;
    paint();
    if (open) el("backToSettings").focus();
    else el("showKeys").focus();
  }
  el("showKeys").onclick = () => toggleOverview(true);
  el("backToSettings").onclick = () => toggleOverview(false);
  document.addEventListener("keydown", event => {
    if (event.key === "Escape" && !overview.hidden && !document.querySelector("dialog[open]")) toggleOverview(false);
  });
  function selectKey(key: Button) {
    if (recording) stop();
    if (!overview.hidden) toggleOverview(false);
    selected = key;
    error = "";
    render();
    capture.focus({ preventScroll: true });
  }
  let hover: Button | undefined;
  let pulse: Button | undefined;
  let timer = 0;
  const remote = mountRemote(el("remote"), selectKey, highlight);
  function highlight(key?: Button) {
    hover = key;
    paint();
  }
  const rows = (Object.keys(labels) as Button[]).map(key => {
    const row = document.createElement("button");
    const value = document.createElement("span");
    row.append(labels[key] + "键", value);
    row.onclick = () => selectKey(key);
    el("keyList").append(row);
    row.onpointerenter = row.onfocus = () => highlight(key);
    row.onpointerleave = row.onblur = () => highlight();
    return { key, value, row };
  });

  function paint() {
    const physical = state?.pressed?.[0] ?? (state?.streaming ? "voice" : pulse);
    const active = physical ?? hover ?? (overview.hidden ? selected : undefined);
    remote(state?.model ?? null, active, !!physical);
    for (const { key, row } of rows) row.classList.toggle("active", key === active);
  }

  function render() {
    const binding = state?.bindings[selected];
    for (const { key, value } of rows) value.textContent = describe(key);
    btn("showKeys").disabled = !state;
    paint();
    el("keyName").textContent = labels[selected] + "键";
    help.hidden = windows || selected !== "voice" || recording || !state;
    if (help.hidden) showTip(false);
    if (!help.hidden) {
      const chord = binding?.keys.map(code => names.get(code) ?? String(code)).join(" + ");
      const option = binding?.mode === "tap" ? "启动语音输入" : "按住说话";
      el("voiceGuide").textContent = chord
        ? `将「${option}」设为 ${chord}。`
        : "再为语音键和「按住说话」设置相同的快捷键。";
    }
    mode.hidden = !binding || recording;
    if (binding) mode.value = binding.mode;
    capture.disabled = !state;
    capture.setAttribute("aria-label", labels[selected] + "键快捷键");
    const recorder = el("recorder");
    recorder.classList.toggle("recording", recording);
    if (recording) recorder.dataset.shortcutRecording = "true";
    else delete recorder.dataset.shortcutRecording;
    const keys = recording ? preview : binding?.keys ?? [];
    capture.textContent = keys.length ? "" : recording ? "请按下快捷键" :
      (!windows && native[selected]) || "录入快捷键";
    for (const code of keys) {
      const cap = document.createElement("kbd");
      cap.textContent = names.get(code) ?? String(code);
      capture.appendChild(cap);
    }
    el("fn").hidden = !recording || windows || preview.length > (withFn ? 1 : 0);
    el("fn").textContent = withFn ? "仅 Fn" : "+ Fn";
    el("fn").title = withFn ? "保存 Fn 单键" : "添加 Fn 修饰键";
    el("reset").hidden = recording || !binding;
    el("restoreVoice").hidden = windows || !state || recording || selected !== "voice" || !!binding;
    const needsPermission = ["accessibility", "input"].includes(state?.mapping ?? "");
    const note = binding && state && (!needsPermission || state.blockedButtons?.includes(selected))
      ? notices[state.mapping] : undefined;
    const hint = error || (recording ? "Esc 取消" : note?.[0]);
    const action = !error && !recording ? note?.[1] : "";
    el("mappingNotice").hidden = !hint;
    el("mappingNotice").classList.toggle("warn", !!action || !!error);
    el("hint").textContent = hint ?? "";
    el("resolve").hidden = !action;
    el("resolve").textContent = action ?? "";
  }

  function stop() {
    if (recording && !windows) void invoke("record_shortcut", { active: false, withFn: false });
    recording = false;
    held.clear();
    render();
  }

  function save(keys: number[]) {
    const trigger = state?.bindings[selected]?.mode ?? (selected === "voice" ? "hold" : "tap");
    stop();
    send({ type: "setBinding", button: selected, binding: { keys, mode: trigger } });
  }

  function received({ state: event, keys }: Update) {
    if (!recording) return;
    if (event === "preview") {
      preview = keys;
      render();
    } else if (event === "done") {
      save(keys);
    } else {
      if (event === "invalid") error = "请只按一组快捷键";
      stop();
    }
  }

  const listening = windows ? null : listen<Update>("shortcut", event => received(event.payload));

  function start(fn: boolean) {
    error = "";
    recording = true;
    withFn = fn;
    preview = fn ? [63] : [];
    held.clear();
    render();
    capture.focus();
    if (listening) {
      void listening.then(() => {
        if (recording) return invoke("record_shortcut", { active: true, withFn: fn });
      }).catch(() => {
        error = "无法录入快捷键";
        stop();
      });
    }
  }

  // WebView2 reports physical key positions even while an IME is active.
  if (windows) {
    capture.onkeydown = event => {
      if (!recording) return;
      event.preventDefault();
      if (event.code === "Escape") return stop();
      if (event.repeat) return;
      const key = codes.get(event.code);
      if (key === undefined || preview.length >= 6 ||
          (!isModifier(key) && preview.some(k => !isModifier(k)))) {
        received({ state: "invalid", keys: [] });
        return;
      }
      held.add(key);
      if (!preview.includes(key)) preview.push(key);
      render();
    };
    capture.onkeyup = event => {
      const key = codes.get(event.code);
      if (recording && key !== undefined && held.delete(key) && !held.size) save(preview);
    };
  }
  function isModifier(code: number) { return modifiers.some(([, id]) => id === code); }

  capture.onclick = () => recording ? stop() : start(false);
  el("fn").onclick = () => {
    if (recording) withFn ? save([63]) : start(true);
  };
  el("reset").onclick = () => send({ type: "setBinding", button: selected, binding: null });
  el("restoreVoice").onclick = () => send({
    type: "setBinding", button: "voice", binding: { keys: [63], mode: "hold" },
  });
  mode.onchange = () => {
    const binding = state?.bindings[selected];
    if (binding) send({ type: "setBinding", button: selected, binding: { ...binding, mode: mode.value as Mode } });
  };
  el("resolve").onclick = () => send({
    type: ["input", "accessibility"].includes(state?.mapping ?? "") ? "authorizeMapping" : "retryMapping",
  });
  document.addEventListener("pointerdown", event => {
    if (recording && !el("recorder").contains(event.target as Node)) stop();
  });
  window.addEventListener("blur", () => { showTip(false); if (recording) stop(); });
  window.addEventListener("focus", () => {
    if (["input", "accessibility", "device"].includes(state?.mapping ?? "")) send({ type: "retryMapping" });
  });

  render();
  return (next?: Mapping) => {
    const changed = state?.streaming !== next?.streaming || state?.pressed?.[0] !== next?.pressed?.[0]
      || state?.lastPress?.[0] !== next?.lastPress?.[0];
    if (state && next?.lastPress && next.lastPress[0] !== state.lastPress?.[0]) {
      pulse = next.lastPress[1];
      clearTimeout(timer);
      timer = window.setTimeout(() => { pulse = undefined; paint(); }, 175);
    }
    state = next;
    const view = JSON.stringify([next?.model, next?.mapping, next?.bindings, next?.blockedButtons]);
    if (view === lastView) {
      if (changed) paint();
      return;
    }
    lastView = view;
    if (recording && !next) stop();
    else render();
  };
}
