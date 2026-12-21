import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { windows } from "./window";
import { keyIcon, labels, mountRemote, type Button } from "./remote";
import type { RemoteView } from "./view";

type Mode = "hold" | "tap";
type Binding = { keys: number[]; mode: Mode };
export type Mapping = {
  pressed?: Button[];
  connection?: string;
  inputMonitoring?: boolean;
  lastPress?: [number, Button] | null;
  streaming?: boolean;
  blockedButtons?: Button[];
  model: string | null;
  mapping: string;
  bindings: Partial<Record<Button, Binding>>;
};
export type MappingCommand =
  | { type: "setBinding"; button: Button; binding: Binding | null }
  | { type: "retryMapping" };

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
  input: ["需要输入监控权限", "查看权限…"],
  accessibility: ["需要辅助功能权限", "查看权限…"],
  conflict: ["按键映射冲突", "重试"],
  device: ["未识别遥控器按键", "重试"],
  pending: ["松开语音键后生效", ""],
};

export function setupBindings(send: (command: MappingCommand) => void, view: RemoteView, openPermissions: () => void) {
  let selected: Button = "voice";
  let state: Mapping | undefined;
  let recording = false;
  let withFn = false;
  let preview: number[] = [];
  let error = "";
  let lastView = "";
  const mode = el("mode");
  const modes = Array.from(mode.querySelectorAll<HTMLInputElement>("input"));
  const capture = btn("capture");
  const chordDisplay = el("chord");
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
  const stage = el("stage");
  const editor = el("editor");
  const overview = btn("overview");
  const peek = el("peek");
  let mapped = false;
  const blocked = btn("blocked");
  const layout: Record<"left" | "right", Button[]> = {
    left: ["power", "up", "left", "down", "back", "home", "menu"],
    right: ["voice", "ok", "right", "volumeUp", "volumeDown", "tv"],
  };
  const face = (key: Button) => stage.querySelector<SVGGElement>(`[data-key="${key}"]`)!;
  const presets: Mapping["bindings"] = windows ? {} : {
    power: { mode: "hold", keys: [53] }, voice: { mode: "hold", keys: [63] },
    back: { mode: "hold", keys: [51] }, menu: { mode: "hold", keys: [110] },
    home: { mode: "tap", keys: [63, 103] }, tv: { mode: "tap", keys: [55, 48] },
  };
  const native: Partial<Record<Button, string>> = {
    up: "↑", left: "←", ok: "↩", right: "→", down: "↓",
    volumeUp: "调高音量", volumeDown: "调低音量", home: "Home", voice: "仅收音",
  };
  function original(key: Button) {
    return windows ? "未设置" : native[key] ?? "原生按键";
  }
  function chordText(binding: Binding) {
    return binding.keys.map(code => names.get(code) ?? String(code)).join(" + ");
  }
  function describe(key: Button) {
    const binding = state?.bindings[key];
    if (!binding) return original(key);
    const chord = chordText(binding);
    if (!windows && chord === "Fn + F11") return "显示桌面 · " + chord;
    if (!windows && chord === "⌘ + Tab") return "切换应用 · " + chord;
    return chord;
  }
  function actionIcon(key: Button, binding?: Binding) {
    const value = document.createElement("span");
    value.className = "action-value";
    const speakers = key === "volumeUp" || key === "volumeDown";
    if (!windows && !binding && speakers) {
      const waves = key === "volumeUp" ? "M15 6a6 6 0 0 1 0 8" : "";
      value.innerHTML = `<svg aria-hidden="true" viewBox="0 0 20 20"><path
        d="M2 7h3l5-4v14l-5-4H2ZM12.5 8a3 3 0 0 1 0 4${waves}"/></svg>`;
      return value;
    }
    const actions: Record<number, string> = { 36: "↩", 48: "⇥", 51: "⌫", 53: "⎋", 110: "☰" };
    const keys = binding?.keys.map(code => (!windows && actions[code]) || names.get(code) || String(code))
      ?? [!windows && native[key] ? original(key) : "–"];
    for (const key of keys) {
      const cap = document.createElement("kbd");
      cap.textContent = key;
      value.append(cap);
    }
    return value;
  }
  let origin: HTMLElement | SVGElement | undefined;
  function closeEditor(focus: boolean) {
    if (editor.hidden) return;
    if (recording) stop();
    showTip(false);
    editor.hidden = true;
    pointed = focused = undefined;
    paint();
    if (focus) origin?.focus({ preventScroll: true });
    origin = undefined;
  }
  function selectKey(key: Button, keyboard: boolean, row?: HTMLButtonElement) {
    if (!state) return;
    if (!editor.hidden && selected === key) return closeEditor(keyboard);
    if (recording) stop();
    showTip(false);
    selected = key;
    origin = row ?? face(key);
    error = "";
    pointed = focused = undefined;
    editor.hidden = false;
    editor.scrollTop = 0;
    renderEditor();
    paint();
    if (keyboard) capture.focus({ preventScroll: true });
  }
  btn("closeEditor").onclick = () => closeEditor(true);
  overview.onclick = () => {
    mapped = !mapped || !editor.hidden;
    overview.setAttribute("aria-pressed", String(mapped));
    closeEditor(false);
    pointed = focused = undefined;
    paint();
  };
  document.addEventListener("click", event => {
    if (!(event.target as Element).closest("#editor, .key-map button, [data-key], #overview, #panel")) closeEditor(false);
  }, true);
  document.addEventListener("keydown", event => {
    if (event.key !== "Escape" || event.defaultPrevented || recording || document.querySelector("dialog[open]")) return;
    if (!tip.hidden) {
      showTip(false);
      help.focus();
    } else if (!editor.hidden) closeEditor(true);
    else if (mapped && el("actions").hidden) {
      overview.click();
      overview.focus();
    }
  });
  let pointed: Button | undefined;
  let focused: Button | undefined;
  let pulse: Button | undefined;
  let recent: Button | undefined;
  let timer = 0;
  let settle = 0;
  let heldKey: Button | undefined;
  const remote = mountRemote(el("remote"), selectKey, highlight, svg => view.mount(svg, key => {
    heldKey = key;
    paint();
  }));
  function highlight(key: Button, event: Event) {
    if (event.type === "pointerenter") pointed = key;
    if (event.type === "pointerleave" && pointed === key) pointed = undefined;
    if (event.type === "focus" && (event.target as Element).matches(":focus-visible")) {
      pointed = undefined;
      focused = key;
    }
    if (event.type === "blur" && focused === key) focused = undefined;
    paint();
  }
  const rows = (["left", "right"] as const).flatMap(side => layout[side].map(key => {
    const row = document.createElement("button");
    const slot = document.createElement("div");
    const lock = blocked.querySelector("svg")!.cloneNode(true) as SVGElement;
    lock.classList.add("lock");
    row.type = "button";
    row.setAttribute("aria-controls", "editor");
    slot.append(row);
    row.onclick = event => selectKey(key, event.detail === 0, row);
    el(side + "Keys").append(slot);
    row.onpointerenter = row.onpointerleave = row.onfocus = row.onblur = event => highlight(key, event);
    return { key, lock, row };
  }));
  function showAction(key: Button | undefined, pressed: boolean) {
    peek.hidden = !key;
    if (!key) return;
    const side = layout.left.includes(key) ? "left" : "right";
    const locked = state?.blockedButtons?.includes(key);
    const title = describe(key) + (locked ? " · 待授权" : "");
    if (peek.dataset.action !== key || peek.title !== title) {
      peek.dataset.action = key;
      peek.title = title;
      const action = actionIcon(key, state?.bindings[key]);
      if (locked) action.append(rows.find(item => item.key === key)!.lock.cloneNode(true));
      peek.replaceChildren(keyIcon(key), action);
    }
    peek.className = side;
    if (pressed) {
      peek.style.top = "50%";
    } else {
      const box = face(key).querySelector(".cap")!.getBoundingClientRect();
      const bounds = stage.getBoundingClientRect();
      peek.style.top = (box.top + box.height / 2 - bounds.y) / bounds.height * 100 + "%";
    }
  }
  function paint() {
    const physical = state?.pressed ?? [];
    const editing = editor.hidden ? undefined : selected;
    const previewKey = pointed ?? focused;
    const down = (key: Button) => physical.includes(key) || (key === "voice" && !!state?.streaming)
      || key === pulse || key === heldKey;
    remote(state?.model ?? null, editing, previewKey === editing ? undefined : previewKey, down);
    const pressed = physical.at(-1) ?? heldKey ?? recent;
    const scene = editing ? (layout.left.includes(editing) ? "left" : "right")
      : mapped ? "map" : down("voice") ? "voice" : pressed ? "press" : "idle";
    view.show(scene, editing ?? (scene === "press" ? pressed : undefined));
    showAction(scene === "press" ? pressed : scene === "idle" ? previewKey : undefined, !!pressed);
    stage.classList.toggle("inspecting", !!(physical.length || heldKey || pulse || previewKey || state?.streaming));
    for (const { key, row } of rows) {
      row.classList.toggle("active", key === previewKey);
      row.classList.toggle("down", down(key));
      const expanded = String(key === editing);
      if (row.getAttribute("aria-expanded") !== expanded) row.setAttribute("aria-expanded", expanded);
    }
  }

  function renderList() {
    btn("defaults").disabled = !state;
    const missing = state?.connection === "ready" ? state.blockedButtons ?? [] : [];
    blocked.hidden = windows || !missing.length;
    blocked.querySelector("span")!.textContent = missing.length > 2
      ? `${missing.length} 个按键待授权` : missing.map(key => labels[key]).join("、") + "键待授权";
    for (const { key, lock, row } of rows) {
      const binding = state?.bindings[key];
      row.disabled = !state;
      const trigger = binding ? (binding.mode === "tap" ? "点按" : "按住") : "";
      const locked = missing.includes(key);
      const action = actionIcon(key, binding);
      if (locked) action.append(lock);
      row.replaceChildren(keyIcon(key), action);
      row.title = [labels[key] + "键", trigger, describe(key), locked && "待授权"].filter(Boolean).join(" · ");
      row.setAttribute("aria-label", row.title);
    }
  }
  blocked.onclick = openPermissions;

  function render() {
    paint();
    if (!editor.hidden) renderEditor();
  }
  function renderEditor() {
    editor.setAttribute("aria-label", labels[selected] + "键");
    el("keyIcon").replaceChildren(keyIcon(selected));
    const binding = state?.bindings[selected];
    help.hidden = windows || selected !== "voice" || recording || !state;
    if (help.hidden) showTip(false);
    if (!help.hidden) {
      const chord = binding && chordText(binding);
      const option = binding?.mode === "tap" ? "启动语音输入" : "按住说话";
      el("voiceGuide").textContent = chord
        ? `将「${option}」设为 ${chord}。`
        : "再为语音键和「按住说话」设置相同的快捷键。";
    }
    mode.hidden = !binding || recording;
    for (const radio of modes) {
      radio.checked = radio.value === binding?.mode;
      radio.disabled = recording;
    }
    el("nativeAction").hidden = !!binding && !recording;
    el("nativeAction").textContent = recording ? "Esc 取消" : original(selected);
    capture.disabled = !state;
    const recorder = el("recorder");
    recorder.classList.toggle("recording", recording);
    if (recording) recorder.dataset.shortcutRecording = "true";
    else delete recorder.dataset.shortcutRecording;
    const keys = recording ? preview : binding?.keys ?? [];
    capture.title = recording ? "取消录入" : binding ? "修改快捷键" : "录入快捷键";
    capture.setAttribute("aria-label", labels[selected] + "键，" + capture.title +
      (keys.length ? "，" + keys.map(code => names.get(code) ?? code).join(" + ") : ""));
    chordDisplay.textContent = keys.length ? "" : recording ? "请按下快捷键" : "录入快捷键";
    for (const code of keys) {
      const cap = document.createElement("kbd");
      cap.textContent = names.get(code) ?? String(code);
      chordDisplay.appendChild(cap);
    }
    el("fn").hidden = !recording || windows || preview.length > (withFn ? 1 : 0);
    el("fn").textContent = withFn ? "仅 Fn" : "+ Fn";
    el("fn").title = withFn ? "保存 Fn 单键" : "添加 Fn 修饰键";
    el("reset").hidden = recording || !binding;
    const preset = presets[selected];
    el("restoreKey").hidden = recording || !preset || (binding?.mode === preset.mode && chordText(binding) === chordText(preset));
    el("restoreKey").textContent = preset ? "恢复 " + chordText(preset) : "";
    const needsPermission = ["accessibility", "input"].includes(state?.mapping ?? "");
    const note = binding && state && (state.mapping !== "pending" || state.streaming)
      && (!needsPermission || state.blockedButtons?.includes(selected))
      ? notices[state.mapping] : undefined;
    const hint = error || (!recording ? note?.[0] : "");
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
  el("restoreKey").onclick = () => {
    const binding = presets[selected];
    if (binding) send({ type: "setBinding", button: selected, binding });
  };
  mode.onchange = event => {
    const binding = state?.bindings[selected];
    const next = (event.target as HTMLInputElement).value as Mode;
    // Display the confirmed mode even if the write fails.
    for (const radio of modes) radio.checked = radio.value === binding?.mode;
    if (binding) send({ type: "setBinding", button: selected, binding: { ...binding, mode: next } });
  };
  el("resolve").onclick = () => {
    if (["input", "accessibility"].includes(state?.mapping ?? "")) openPermissions();
    else send({ type: "retryMapping" });
  };
  document.addEventListener("pointerdown", event => {
    if (recording && !el("recorder").contains(event.target as Node)) stop();
  });
  window.addEventListener("blur", () => { showTip(false); if (recording) stop(); });
  window.addEventListener("focus", () => {
    if (state?.mapping === "device") send({ type: "retryMapping" });
  });

  render();
  renderList();
  return (next?: Mapping) => {
    const changed = state?.streaming !== next?.streaming || state?.pressed?.join() !== next?.pressed?.join()
      || state?.lastPress?.[0] !== next?.lastPress?.[0];
    if (!next?.lastPress) {
      pulse = recent = undefined;
      clearTimeout(timer);
      clearTimeout(settle);
    } else if (state && next.lastPress[0] !== state.lastPress?.[0]) {
      pulse = next.lastPress[1];
      recent = pulse === "voice" ? undefined : pulse;
      clearTimeout(timer);
      clearTimeout(settle);
      timer = window.setTimeout(() => { pulse = undefined; paint(); }, 175);
      if (recent) settle = window.setTimeout(() => { recent = undefined; paint(); }, 680);
    }
    state = next;
    const view = JSON.stringify([next?.model, next?.connection, next?.inputMonitoring, next?.mapping, next?.bindings, next?.blockedButtons,
      next?.mapping === "pending" && next.streaming]);
    if (view === lastView) {
      if (changed) paint();
      return;
    }
    lastView = view;
    if (!next) closeEditor(false);
    render();
    renderList();
  };
}
