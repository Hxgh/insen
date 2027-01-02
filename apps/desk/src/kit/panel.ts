const MODIFIER_CODES = new Set([
  "MetaLeft", "MetaRight", "ControlLeft", "ControlRight",
  "AltLeft", "AltRight", "ShiftLeft", "ShiftRight",
  "CapsLock", "NumLock", "ScrollLock", "Fn",
]);

const CODE_TOKENS: Record<string, string> = {
  Space: "Space", Minus: "-", Equal: "=", BracketLeft: "[", BracketRight: "]",
  Backslash: "\\", Semicolon: ";", Quote: "'", Backquote: "`", Comma: ",", Period: ".", Slash: "/",
  Enter: "Enter", Tab: "Tab", Backspace: "Backspace", Delete: "Delete", Insert: "Insert",
  Home: "Home", End: "End", PageUp: "PageUp", PageDown: "PageDown",
  ArrowUp: "ArrowUp", ArrowDown: "ArrowDown", ArrowLeft: "ArrowLeft", ArrowRight: "ArrowRight",
  NumpadAdd: "NumpadAdd", NumpadSubtract: "NumpadSubtract", NumpadMultiply: "NumpadMultiply",
  NumpadDivide: "NumpadDivide", NumpadDecimal: "NumpadDecimal", NumpadEnter: "NumpadEnter",
  NumpadEqual: "NumpadEqual", PrintScreen: "PrintScreen",
};

export function isMacPlatform(): boolean {
  if (typeof navigator === "undefined") return true;
  const p = (navigator as Navigator & { userAgentData?: { platform?: string } }).userAgentData?.platform
    ?? navigator.platform ?? navigator.userAgent;
  return /mac/i.test(p);
}

export function isWindowsPlatform(): boolean {
  if (typeof navigator === "undefined") return false;
  const p = (navigator as Navigator & { userAgentData?: { platform?: string } }).userAgentData?.platform
    ?? navigator.platform ?? navigator.userAgent;
  return /win/i.test(p);
}

// The scroll container owns all sections, independent of the native toolbar.
export function sections(panel: HTMLElement) {
  const pane = panel.querySelector<HTMLElement>(".kit-scroll");
  if (!pane) return () => {};
  const links = Array.from(panel.querySelectorAll<HTMLButtonElement>("[data-section]"));
  const entries = links.flatMap((link, index) => {
    const id = link.dataset.section;
    const block = id && pane.querySelector<HTMLElement>("#" + CSS.escape(id));
    return block ? [{ link, block, index }] : [];
  });
  if (!entries.length) return () => {};
  const update = () => {
    const top = pane.getBoundingClientRect().top + 28;
    let active = entries[0];
    if (pane.scrollTop > 0 && pane.scrollHeight - pane.clientHeight - pane.scrollTop < 2) {
      active = entries[entries.length - 1];
    } else if (pane.clientHeight && pane.scrollTop > 0) {
      for (const entry of entries) if (entry.block.getBoundingClientRect().top <= top) active = entry;
    }
    if (!active) return;
    active.link.parentElement?.style.setProperty("--active", String(active.index));
    links.forEach(link => link.setAttribute("aria-current", String(link === active.link)));
    if (matchMedia("(max-width: 767px)").matches) {
      active.link.scrollIntoView({ block: "nearest", inline: "center" });
    }
  };
  const events = new AbortController();
  const options = { signal: events.signal };
  entries.forEach(({ link, block }) => link.addEventListener("click", () => {
    pane.scrollTo({
      top: pane.scrollTop + block.getBoundingClientRect().top - pane.getBoundingClientRect().top - 20,
      behavior: matchMedia("(prefers-reduced-motion: reduce)").matches ? "instant" : "smooth",
    });
  }, options));
  pane.addEventListener("scroll", update, options);
  const observer = new ResizeObserver(update);
  observer.observe(pane);
  entries.forEach(({ block }) => observer.observe(block));
  update();
  return () => { events.abort(); observer.disconnect(); };
}

export function choiceMenu(trigger: HTMLButtonElement, menu: HTMLElement) {
  const items = Array.from(menu.querySelectorAll("button"));
  const position = () => {
    const box = trigger.getBoundingClientRect();
    menu.style.right = Math.max(8, innerWidth - box.right) + "px";
    menu.style.top = box.bottom + 6 + "px";
  };
  trigger.setAttribute("aria-haspopup", "menu");
  menu.setAttribute("role", "menu");
  items.forEach(b => b.setAttribute("role", "menuitemradio"));
  const events = new AbortController();
  const signal = events.signal;
  const close = () => {
    menu.hidden = true;
    trigger.setAttribute("aria-expanded", "false");
    window.removeEventListener("resize", position);
  };
  trigger.addEventListener("click", () => {
    if (!menu.hidden) return close();
    position();
    menu.hidden = false;
    trigger.setAttribute("aria-expanded", "true");
    window.addEventListener("resize", position, { signal });
    (items.find(b => b.getAttribute("aria-checked") === "true") ?? items[0])?.focus({ preventScroll: true });
  }, { signal });
  menu.addEventListener("click", close, { signal });
  document.addEventListener("pointerdown", event => {
    if (!menu.hidden && !menu.contains(event.target as Node) && !trigger.contains(event.target as Node)) close();
  }, { signal });
  window.addEventListener("blur", close, { signal });
  menu.addEventListener("keydown", event => {
    if (event.key === "Escape" || event.key === "Tab") { close(); trigger.focus(); return; }
    const i = items.indexOf(document.activeElement as HTMLButtonElement);
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      items[(i + (event.key === "ArrowDown" ? 1 : -1) + items.length) % items.length]?.focus();
    } else if (event.key === "Home") {
      event.preventDefault();
      items[0]?.focus();
    } else if (event.key === "End") {
      event.preventDefault();
      items[items.length - 1]?.focus();
    }
  }, { signal });
  return () => { close(); events.abort(); };
}

export interface RecordedShortcut {
  shortcut: string | null;
  cancelled?: boolean;
  preview?: string;
  errorCode?: "escape" | "invalid";
}

export function keyboardEventToShortcut(
  event: Pick<KeyboardEvent, "code" | "key" | "metaKey" | "ctrlKey" | "altKey" | "shiftKey">,
  isMac = isMacPlatform(),
): RecordedShortcut {
  if (MODIFIER_CODES.has(event.code)) {
    const parts = isMac
      ? [event.ctrlKey && "⌃", event.altKey && "⌥", event.shiftKey && "⇧", event.metaKey && "⌘", "…"]
      : [event.ctrlKey && "Ctrl", event.altKey && "Alt", event.shiftKey && "Shift", event.metaKey && "Win", "…"];
    return { shortcut: null, preview: parts.filter(Boolean).join(" ") };
  }
  if (event.code === "Escape" && !event.ctrlKey && !event.altKey && !event.shiftKey && !event.metaKey) {
    return { shortcut: null, cancelled: true };
  }
  if (event.code === "Escape") {
    return { shortcut: null, errorCode: "escape" };
  }
  let token: string | null = null;
  if (/^Key[A-Z]$/.test(event.code)) token = event.code.slice(3);
  else if (/^Digit[0-9]$/.test(event.code)) token = event.code.slice(5);
  else if (/^Numpad[0-9]$/.test(event.code)) token = event.code;
  else if (/^F([1-9]|1[0-9]|2[0-4])$/.test(event.code)) token = event.code;
  else token = CODE_TOKENS[event.code] ?? null;
  if (!token) return { shortcut: null, errorCode: "invalid" };
  const mods = [
    event.ctrlKey && "Ctrl",
    event.altKey && "Alt",
    event.shiftKey && "Shift",
    event.metaKey && "Super",
    token,
  ].filter(Boolean);
  return { shortcut: mods.join("+") };
}

export function formatShortcutParts(shortcut: string | null | undefined, isMac = isMacPlatform()): string[] {
  const raw = shortcut?.trim();
  if (!raw) return [];
  return raw.split("+").map(s => s.trim()).filter(Boolean).map(token => {
    const u = token.toUpperCase();
    if (u === "COMMANDORCONTROL" || u === "CMDORCTRL") {
      return isMac ? "⌘" : "Ctrl";
    }
    if (u === "SUPER" || u === "COMMAND" || u === "CMD" || u === "META") return isMac ? "⌘" : "Win";
    if (u === "CTRL" || u === "CONTROL") return isMac ? "⌃" : "Ctrl";
    if (u === "ALT" || u === "OPTION") return isMac ? "⌥" : "Alt";
    if (u === "SHIFT") return isMac ? "⇧" : "Shift";
    if (u === "SPACE") return isMac ? "␣" : "Space";
    if (u === "ARROWLEFT" || u === "LEFT") return "←";
    if (u === "ARROWRIGHT" || u === "RIGHT") return "→";
    if (u === "ARROWUP" || u === "UP") return "↑";
    if (u === "ARROWDOWN" || u === "DOWN") return "↓";
    if (u === "ENTER" || u === "RETURN") return isMac ? "↩" : "Enter";
    if (u === "BACKSPACE") return isMac ? "⌫" : "Backspace";
    if (u === "DELETE") return isMac ? "⌦" : "Del";
    if (u === "TAB") return isMac ? "⇥" : "Tab";
    if (u === "PAGEUP") return isMac ? "⇞" : "PgUp";
    if (u === "PAGEDOWN") return isMac ? "⇟" : "PgDn";
    if (u === "HOME") return isMac ? "↖" : "Home";
    if (u === "END") return isMac ? "↘" : "End";
    if (u === "INSERT") return "Ins";
    if (u === "PRINTSCREEN") return "PrtSc";
    if (u === "NUMLOCK") return "NumLock";
    if (u === "MINUS") return "-";
    if (u === "EQUAL") return "=";
    if (u === "COMMA") return ",";
    if (u === "PERIOD") return ".";
    if (u === "SLASH") return "/";
    if (u === "BACKSLASH") return "\\";
    if (u === "BRACKETLEFT") return "[";
    if (u === "BRACKETRIGHT") return "]";
    if (u === "SEMICOLON") return ";";
    if (u === "QUOTE") return "'";
    if (u === "BACKQUOTE") return "`";
    if (u === "NUMPADADD") return "Num+";
    if (u === "NUMPADSUBTRACT") return "Num-";
    if (u === "NUMPADMULTIPLY") return "Num*";
    if (u === "NUMPADDIVIDE") return "Num/";
    if (u === "NUMPADDECIMAL") return "Num.";
    if (u === "NUMPADENTER") return "NumEnter";
    if (u === "NUMPADEQUAL") return "Num=";
    if (/^KEY[A-Z]$/.test(u)) return u.slice(3);
    if (/^DIGIT[0-9]$/.test(u)) return u.slice(5);
    if (/^NUMPAD[0-9]$/.test(u)) return "Num" + u.slice(6);
    return token.length === 1 ? token.toUpperCase() : token;
  });
}

export function formatShortcutReadable(shortcut: string | null | undefined, isMac = isMacPlatform()): string {
  const parts = formatShortcutParts(shortcut, isMac);
  return isMac ? parts.join(" ") : parts.join(" + ");
}

export interface WindowChromeBridge {
  minimize(): Promise<void> | void;
  toggleMaximize(): Promise<void> | void;
  isMaximized(): Promise<boolean>;
  isFullscreen?(): Promise<boolean>;
  close(): Promise<void> | void;
  onResized?(cb: () => void): Promise<(() => void) | void> | void;
  onFocusChanged?(cb: (focused: boolean) => void): Promise<(() => void) | void> | void;
  syncSnapButton?(rect: { visible: boolean; x: number; y: number; width: number; height: number }): Promise<void> | void;
  onSnapState?(cb: (state: { hover: boolean; active: boolean }) => void): Promise<(() => void) | void> | void;
}

export function setupWindowChrome(
  bar: HTMLElement,
  bridge?: WindowChromeBridge,
  winControls?: HTMLElement | null,
) {
  const isWin = isWindowsPlatform();
  const root = document.documentElement;
  root.classList.toggle("os-windows", isWin);
  root.classList.toggle("os-macos", !isWin);
  bar.toggleAttribute("data-win", isWin);
  bar.toggleAttribute("data-mac", !isWin);
  if (winControls) winControls.hidden = !isWin;

  const ac = new AbortController();
  let disposed = false;
  const unsubs: Array<() => void> = [];
  const track = (p: Promise<(() => void) | void> | void) => {
    void Promise.resolve(p).then(fn => {
      if (typeof fn !== "function") return;
      if (disposed) fn();
      else unsubs.push(fn);
    });
  };

  if (bridge) {
    root.classList.toggle("is-unfocused", !document.hasFocus());
    track(bridge.onFocusChanged?.(focused => { root.classList.toggle("is-unfocused", !focused); }));
    const checkFs = bridge.isFullscreen?.bind(bridge);
    const refreshFs = async () => {
      if (!checkFs) return;
      const fs = await checkFs().catch(() => false);
      root.classList.toggle("is-fullscreen", fs);
    };
    if (!isWin) {
      track(bridge.onResized?.(() => { void refreshFs(); }));
      void refreshFs();
      return () => { disposed = true; ac.abort(); unsubs.forEach(fn => fn()); };
    }
  } else {
    return () => { disposed = true; ac.abort(); };
  }

  if (!winControls) {
    return () => { disposed = true; ac.abort(); unsubs.forEach(fn => fn()); };
  }

  const minBtn = winControls.querySelector<HTMLButtonElement>("[data-win-min]");
  const maxBtn = winControls.querySelector<HTMLButtonElement>("[data-win-max]");
  const closeBtn = winControls.querySelector<HTMLButtonElement>("[data-win-close]");
  minBtn?.addEventListener("click", () => void bridge.minimize(), { signal: ac.signal });
  maxBtn?.addEventListener("click", () => void bridge.toggleMaximize(), { signal: ac.signal });
  closeBtn?.addEventListener("click", () => void bridge.close(), { signal: ac.signal });

  const maxIcon = maxBtn?.querySelector("path");
  const refreshMax = async () => {
    if (!maxBtn || !maxIcon) return;
    const zoomed = await bridge.isMaximized().catch(() => false);
    maxIcon.setAttribute("d", zoomed ? "M3 3V1.5h5.5V7H7M1.5 3H7v5.5H1.5z" : "M1.5 1.5h7v7h-7z");
  };
  let lastSnap = "";
  let raf = 0;
  const syncSnap = () => {
    raf = 0;
    if (!maxBtn || !bridge.syncSnapButton) return;
    const r = maxBtn.getBoundingClientRect();
    const dpr = window.devicePixelRatio || 1;
    let visible = !document.hidden && r.width > 0 && r.height > 0
      && !document.querySelector('dialog[open], [role="dialog"][aria-modal="true"], [role="dialog"][data-state="open"]');
    if (visible) {
      const hit = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
      visible = !!hit && (hit === maxBtn || maxBtn.contains(hit));
    }
    const x = Math.round(r.left * dpr);
    const y = Math.round(r.top * dpr);
    const width = Math.max(0, Math.round(r.right * dpr) - x);
    const height = Math.max(0, Math.round(r.bottom * dpr) - y);
    const key = `${visible}:${x}:${y}:${width}:${height}`;
    if (key === lastSnap) return;
    lastSnap = key;
    void bridge.syncSnapButton({ visible, x, y, width, height });
  };
  const schedule = () => { if (!raf) raf = requestAnimationFrame(syncSnap); };
  track(bridge.onFocusChanged?.(() => schedule()));
  track(bridge.onSnapState?.(state => {
    maxBtn?.classList.toggle("is-hover", !!state.hover);
    maxBtn?.classList.toggle("is-active", !!state.active);
  }));
  track(bridge.onResized?.(() => {
    void refreshMax();
    if (bridge.isFullscreen) void bridge.isFullscreen().then(fs => root.classList.toggle("is-fullscreen", fs)).catch(() => {});
    schedule();
  }));
  const ro = typeof ResizeObserver !== "undefined" ? new ResizeObserver(schedule) : null;
  ro?.observe(bar);
  if (maxBtn) ro?.observe(maxBtn);
  const dialogSel = 'dialog, [role="dialog"]';
  const hasDialogNode = (node: Node) => node.nodeType === 1 && (
    (node as Element).matches(dialogSel) || !!(node as Element).querySelector(dialogSel)
  );
  const mo = typeof MutationObserver !== "undefined"
    ? new MutationObserver(records => {
      for (const rec of records) {
        if (rec.type === "attributes") {
          const el = rec.target as Element;
          if (el === root || el.matches?.(dialogSel)) { schedule(); return; }
        } else {
          for (const node of Array.from(rec.addedNodes)) if (hasDialogNode(node)) { schedule(); return; }
          for (const node of Array.from(rec.removedNodes)) if (hasDialogNode(node)) { schedule(); return; }
        }
      }
    })
    : null;
  if (document.body) {
    mo?.observe(document.body, {
      childList: true,
      subtree: true,
      attributes: true,
      attributeFilter: ["open", "data-state", "aria-modal"],
    });
  }
  mo?.observe(root, { attributes: true, attributeFilter: ["data-header"] });
  window.addEventListener("resize", schedule, { signal: ac.signal });
  document.addEventListener("visibilitychange", schedule, { signal: ac.signal });
  void refreshMax();
  schedule();

  return () => {
    disposed = true;
    if (raf) cancelAnimationFrame(raf);
    ac.abort();
    ro?.disconnect();
    mo?.disconnect();
    unsubs.forEach(fn => fn());
  };
}

export interface HardenDesktopOptions {
  allow?: (event: KeyboardEvent) => boolean;
}

export function hardenDesktop(options: HardenDesktopOptions = {}): () => void {
  if (typeof document === "undefined" || typeof window === "undefined") return () => {};
  const ac = new AbortController();
  document.addEventListener("contextmenu", e => {
    const target = e.target as HTMLElement | null;
    if (target?.closest("input, textarea, select, [contenteditable=''], [contenteditable='true'], [data-allow-contextmenu]")) return;
    const sel = window.getSelection()?.toString();
    if (sel) return;
    e.preventDefault();
  }, { signal: ac.signal });
  window.addEventListener("keydown", e => {
    if (e.defaultPrevented || e.isComposing) return;
    if (document.querySelector(".is-recording, [data-shortcut-recording='true']")) return;
    if (options.allow?.(e)) return;
    const mod = e.metaKey || e.ctrlKey;
    const key = e.key.toLowerCase();
    if (
      e.key === "F5"
      || e.key === "F3"
      || (e.altKey && (e.key === "ArrowLeft" || e.key === "ArrowRight"))
      || (e.metaKey && (e.key === "[" || e.key === "]"))
      || (mod && (key === "r" || key === "p" || key === "f" || key === "g" || key === "s" || key === "u" || key === "=" || key === "+" || key === "-" || key === "_" || key === "0"))
    ) {
      e.preventDefault();
    }
  }, { signal: ac.signal });
  return () => ac.abort();
}

export interface UpdateStateLike {
  status?: string | null;
  stage?: string | null;
  downloaded?: number | null;
  total?: number | null;
  downloadedBytes?: number | null;
  totalBytes?: number | null;
  speed_bps?: number | null;
}

export const UPDATE_RING_CIRCUMFERENCE = 64.403;

export function isActionableUpdateState(u: UpdateStateLike | null | undefined): boolean {
  const status = u?.status;
  return status === "available"
    || status === "downloading"
    || status === "paused"
    || status === "ready"
    || status === "installing"
    || status === "restart_required"
    || (status === "error" && u?.stage !== "check");
}

export function shouldAutoCloseUpdateModal(u: UpdateStateLike | null | undefined): boolean {
  const status = u?.status;
  return !status || status === "idle" || status === "up_to_date";
}

export function getUpdatePercent(u: UpdateStateLike | null | undefined): number | null {
  const status = u?.status;
  if (status === "ready" || status === "installing" || status === "restart_required") return 100;
  if (status !== "downloading" && status !== "paused") return null;
  const total = u?.total ?? u?.totalBytes;
  const done = u?.downloaded ?? u?.downloadedBytes ?? 0;
  if (typeof total !== "number" || !Number.isFinite(total) || total <= 0) return null;
  return Math.min(100, Math.max(0, Math.round((Math.max(0, done) / total) * 100)));
}

export type UpdateTriggerTone =
  | "idle"
  | "available"
  | "downloading"
  | "paused"
  | "ready"
  | "installing"
  | "restart_required"
  | "error";

export interface UpdateTriggerState {
  visible: boolean;
  tone: UpdateTriggerTone;
  percent: number | null;
  showRing: boolean;
  ringDasharray: string;
  ringOffset: number;
  spinning: boolean;
  showDot: boolean;
}

export function describeUpdateTrigger(u: UpdateStateLike | null | undefined): UpdateTriggerState {
  const visible = isActionableUpdateState(u);
  const percent = getUpdatePercent(u);
  const full = String(UPDATE_RING_CIRCUMFERENCE);
  if (!visible || !u?.status) {
    return {
      visible: false,
      tone: "idle",
      percent: null,
      showRing: false,
      ringDasharray: full,
      ringOffset: UPDATE_RING_CIRCUMFERENCE,
      spinning: false,
      showDot: false,
    };
  }
  const status = u.status;
  if (status === "available") {
    return {
      visible: true,
      tone: "available",
      percent: null,
      showRing: false,
      ringDasharray: full,
      ringOffset: UPDATE_RING_CIRCUMFERENCE,
      spinning: false,
      showDot: true,
    };
  }
  if (status === "downloading") {
    const spinning = percent === null;
    return {
      visible: true,
      tone: "downloading",
      percent,
      showRing: true,
      ringDasharray: spinning ? "20 44.403" : full,
      ringOffset: spinning ? 0 : UPDATE_RING_CIRCUMFERENCE * (1 - percent / 100),
      spinning,
      showDot: false,
    };
  }
  if (status === "paused") {
    const showRing = percent !== null;
    return {
      visible: true,
      tone: "paused",
      percent,
      showRing,
      ringDasharray: full,
      ringOffset: showRing ? UPDATE_RING_CIRCUMFERENCE * (1 - percent / 100) : UPDATE_RING_CIRCUMFERENCE,
      spinning: false,
      showDot: !showRing,
    };
  }
  if (status === "ready" || status === "restart_required") {
    return {
      visible: true,
      tone: status,
      percent: 100,
      showRing: true,
      ringDasharray: full,
      ringOffset: 0,
      spinning: false,
      showDot: false,
    };
  }
  if (status === "installing") {
    return {
      visible: true,
      tone: "installing",
      percent: 100,
      showRing: true,
      ringDasharray: "20 44.403",
      ringOffset: 0,
      spinning: true,
      showDot: false,
    };
  }
  return {
    visible: true,
    tone: "error",
    percent: null,
    showRing: false,
    ringDasharray: full,
    ringOffset: UPDATE_RING_CIRCUMFERENCE,
    spinning: false,
    showDot: true,
  };
}

export function getUpdateTriggerClasses(trig: UpdateTriggerState): string[] {
  if (!trig.visible) return [];
  const classes: string[] = [];
  if (trig.tone === "available") classes.push("is-available");
  else if (trig.tone === "downloading") classes.push("is-downloading");
  else if (trig.tone === "paused") classes.push("is-paused");
  else if (trig.tone === "ready" || trig.tone === "restart_required") classes.push("is-ready");
  else if (trig.tone === "installing") classes.push("is-installing");
  else if (trig.tone === "error") classes.push("is-error");
  if (trig.tone === "downloading" && trig.spinning) classes.push("is-indeterminate");
  if (trig.showRing) classes.push("has-ring");
  return classes;
}

export interface UpdateTriggerElements {
  button: HTMLElement;
  ring?: Element | null;
  ringFill?: Element | null;
  dot?: HTMLElement | null;
}

export function applyUpdateTrigger(
  elements: UpdateTriggerElements,
  u: UpdateStateLike | null | undefined,
): UpdateTriggerState {
  const trig = describeUpdateTrigger(u);
  const { button, ring, ringFill, dot } = elements;
  button.hidden = !trig.visible;
  button.classList.toggle("is-available", trig.tone === "available");
  button.classList.toggle("is-downloading", trig.tone === "downloading");
  button.classList.toggle("is-indeterminate", trig.tone === "downloading" && trig.spinning);
  button.classList.toggle("is-paused", trig.tone === "paused");
  button.classList.toggle("is-ready", trig.tone === "ready" || trig.tone === "restart_required");
  button.classList.toggle("is-installing", trig.tone === "installing");
  button.classList.toggle("is-error", trig.tone === "error");
  button.classList.toggle("has-ring", trig.showRing);
  if (ring) {
    // SVGElement lacks HTMLElement.hidden; always toggle the content attribute.
    ring.toggleAttribute("hidden", !trig.showRing);
  }
  if (ringFill) {
    ringFill.setAttribute("stroke-dasharray", trig.ringDasharray);
    ringFill.setAttribute("stroke-dashoffset", String(trig.ringOffset));
    const styled = ringFill as Element & { style?: { strokeDashoffset?: string } };
    if (styled.style) styled.style.strokeDashoffset = "";
  }
  if (dot) {
    dot.hidden = !trig.showDot;
  }
  return trig;
}

export interface UpdateProgressDisplay {
  percent: number | null;
  transferred: string;
  speed: string;
  detail: string;
}

export function formatUpdateProgress(u: UpdateStateLike | null | undefined): UpdateProgressDisplay {
  const percent = getUpdatePercent(u);
  const done = u?.downloaded ?? u?.downloadedBytes ?? 0;
  const total = u?.total ?? u?.totalBytes;
  const doneText = formatBytes(done) || "0 B";
  const totalText = formatBytes(total);
  const transferred = totalText ? `${doneText} / ${totalText}` : doneText;
  const speed = u?.status === "downloading" && typeof u.speed_bps === "number" && u.speed_bps > 0
    ? `${formatBytes(u.speed_bps)}/s`
    : "";
  const detail = [percent !== null ? `${percent}%` : "", transferred, speed].filter(Boolean).join(" · ");
  return { percent, transferred, speed, detail };
}

export interface UpdateTrustLineOptions {
  license?: string;
  minisign?: "required" | "optional" | "verified" | "none";
  sha256?: boolean;
  locale?: string;
}

export function formatUpdateTrustLine(options: UpdateTrustLineOptions = {}): string {
  const isZh = String(options.locale ?? "en").toLowerCase().startsWith("zh");
  const parts: string[] = [];
  const license = (options.license ?? "MIT").trim();
  if (license) parts.push(isZh ? `${license} 开源` : `${license} open source`);
  if (options.sha256 !== false) parts.push("SHA-256");
  const sig = options.minisign;
  if (sig === "required" || sig === "verified") {
    parts.push(isZh ? "Minisign 验签" : "Minisign verified");
  } else if (sig === "optional") {
    parts.push(isZh ? "可选 Minisign" : "Optional Minisign");
  }
  return parts.join(" · ");
}

export interface AutoInstallTracker {
  arm: () => void;
  disarm: () => void;
  isArmed: () => boolean;
  shouldTriggerInstall: (u: UpdateStateLike | null | undefined) => boolean;
}

export function createAutoInstallTracker(): AutoInstallTracker {
  let armed = false;
  let triggered = false;
  return {
    arm() {
      armed = true;
      triggered = false;
    },
    disarm() {
      armed = false;
      triggered = false;
    },
    isArmed() {
      return armed;
    },
    shouldTriggerInstall(u) {
      if (!armed) return false;
      const status = u?.status;
      if (
        status === "paused"
        || status === "error"
        || status === "idle"
        || status === "up_to_date"
        || status === "installing"
        || status === "restart_required"
      ) {
        armed = false;
        triggered = false;
        return false;
      }
      if (status === "ready" && !triggered) {
        triggered = true;
        armed = false;
        return true;
      }
      return false;
    },
  };
}

export function shouldRecheckUpdate(
  lastCheckedAtMs: number,
  nowMs = Date.now(),
  intervalMs = 6 * 60 * 60 * 1000,
): boolean {
  return !Number.isFinite(lastCheckedAtMs) || lastCheckedAtMs <= 0 || nowMs - lastCheckedAtMs >= intervalMs;
}

export interface UpdateLifecycleOptions<T extends UpdateStateLike = UpdateStateLike> {
  getState: () => Promise<T | null | undefined>;
  check: (silent: boolean) => Promise<T | null | undefined>;
  subscribe: (cb: (state: T) => void) => Promise<(() => void) | void> | (() => void) | void;
  onState: (state: T) => void;
  startupDelayMs?: number;
  periodicIntervalMs?: number;
  resumeIdleDelayMs?: number;
  resumeIntervalMs?: number;
}

export function startUpdateLifecycle<T extends UpdateStateLike>(
  options: UpdateLifecycleOptions<T>,
): () => void {
  if (typeof window === "undefined" || typeof document === "undefined") return () => {};
  const startupDelayMs = options.startupDelayMs ?? 2_000;
  const periodicIntervalMs = options.periodicIntervalMs ?? 6 * 60 * 60 * 1_000;
  const resumeIdleDelayMs = options.resumeIdleDelayMs ?? 10_000;
  const resumeIntervalMs = options.resumeIntervalMs ?? 30 * 60 * 1_000;
  const ac = new AbortController();
  let disposed = false;
  let seq = 0;
  let current: T | null = null;
  let lastCheckAtMs = 0;
  let inFlightCheck = false;
  const bootedAtMs = Date.now();
  const unsubs: Array<() => void> = [];

  const apply = (next: T | null | undefined) => {
    if (disposed || !next) return;
    seq += 1;
    current = next;
    options.onState(next);
  };

  const syncSnapshot = () => {
    const seenSeq = seq;
    void options.getState()
      .then(snap => {
        if (disposed || !snap || seq !== seenSeq) return;
        if (snap.status !== "idle" || (current && current.status !== "idle")) {
          apply(snap);
        }
      })
      .catch(() => {});
  };

  const runSilentCheck = () => {
    if (disposed || inFlightCheck) return;
    const status = current?.status;
    if (
      status === "checking"
      || status === "downloading"
      || status === "paused"
      || status === "ready"
      || status === "installing"
      || status === "restart_required"
    ) return;
    const seenSeq = seq;
    inFlightCheck = true;
    lastCheckAtMs = Date.now();
    void Promise.resolve(options.check(true))
      .then(next => {
        if (!disposed && next && seq === seenSeq) apply(next);
      })
      .catch(() => {})
      .finally(() => { inFlightCheck = false; });
  };

  void Promise.resolve(options.subscribe(apply)).then(fn => {
    if (typeof fn !== "function") return;
    if (disposed) fn();
    else unsubs.push(fn);
  });

  syncSnapshot();
  const startupTimer = window.setTimeout(runSilentCheck, startupDelayMs);
  const periodicTimer = window.setInterval(runSilentCheck, periodicIntervalMs);

  document.addEventListener("visibilitychange", () => {
    if (disposed || document.visibilityState !== "visible") return;
    syncSnapshot();
    const now = Date.now();
    const status = current?.status ?? "idle";
    if (status === "idle") {
      if (now - bootedAtMs >= resumeIdleDelayMs && shouldRecheckUpdate(lastCheckAtMs, now, resumeIdleDelayMs)) {
        runSilentCheck();
      }
      return;
    }
    const checkErr = status === "error" && current?.stage === "check";
    if ((status === "up_to_date" || checkErr) && shouldRecheckUpdate(lastCheckAtMs, now, resumeIntervalMs)) {
      runSilentCheck();
    }
  }, { signal: ac.signal });

  return () => {
    disposed = true;
    window.clearTimeout(startupTimer);
    window.clearInterval(periodicTimer);
    ac.abort();
    unsubs.forEach(fn => fn());
  };
}

export function formatBytes(bytes: number | null | undefined): string {
  if (bytes === undefined || bytes === null || !Number.isFinite(bytes) || bytes <= 0) return "";
  if (bytes < 1024) return `${Math.round(bytes)} B`;
  if (bytes < 1024 * 1024) return `${Math.max(1, Math.round(bytes / 1024))} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

export function formatShortDate(iso: string | null | undefined): string {
  if (!iso) return "";
  const d = new Date(iso);
  return Number.isNaN(d.getTime()) ? "" : d.toISOString().slice(0, 10);
}

export function formatVersionTransition(
  current: string | null | undefined,
  next: string | null | undefined,
): string {
  const clean = (v: string | null | undefined) => (v ?? "").trim().replace(/^[vV]/, "");
  const cur = clean(current);
  const nxt = clean(next);
  if (cur && nxt && cur !== nxt) return `v${cur} → v${nxt}`;
  if (nxt) return `v${nxt}`;
  if (cur) return `v${cur}`;
  return "";
}

export function bindDialogBackdropClose(
  dialog: HTMLDialogElement,
  canClose: () => boolean = () => true,
): () => void {
  const ac = new AbortController();
  dialog.addEventListener("cancel", event => {
    if (!canClose()) event.preventDefault();
  }, { signal: ac.signal });
  dialog.addEventListener("click", event => {
    if (event.target === dialog && canClose()) dialog.close();
  }, { signal: ac.signal });
  return () => ac.abort();
}

export function renderReleaseNotes(container: HTMLElement, raw: string | null | undefined, emptyText: string) {
  container.replaceChildren();
  const clean = (raw ?? "").trim();
  if (!clean) {
    const p = document.createElement("p");
    p.textContent = emptyText;
    container.append(p);
    return;
  }
  const appendInline = (parent: HTMLElement, text: string) => {
    for (const part of text.split(/(`[^`]+`|\*\*[^*]+\*\*)/g)) {
      if (part.startsWith("`") && part.endsWith("`") && part.length >= 2) {
        const code = document.createElement("code");
        code.textContent = part.slice(1, -1);
        parent.append(code);
      } else if (part.startsWith("**") && part.endsWith("**") && part.length >= 4) {
        const strong = document.createElement("strong");
        strong.textContent = part.slice(2, -2);
        parent.append(strong);
      } else if (part) {
        parent.append(document.createTextNode(part));
      }
    }
  };
  let list: HTMLUListElement | HTMLOListElement | null = null;
  let listKind: "ul" | "ol" | null = null;
  let codeLines: string[] | null = null;
  const flushList = () => { if (list) { container.append(list); list = null; listKind = null; } };
  const flushCode = () => {
    if (codeLines === null) return;
    const pre = document.createElement("pre");
    const code = document.createElement("code");
    code.textContent = codeLines.join("\n");
    pre.append(code);
    container.append(pre);
    codeLines = null;
  };
  const flush = () => { flushList(); flushCode(); };
  for (const line of clean.split("\n")) {
    const t = line.trim();
    if (t.startsWith("```")) {
      if (codeLines === null) { flushList(); codeLines = []; }
      else flushCode();
      continue;
    }
    if (codeLines !== null) {
      codeLines.push(line);
      continue;
    }
    if (!t) { flushList(); continue; }
    const h = t.match(/^#{1,4}\s+(.+)$/);
    if (h?.[1]) {
      flushList();
      const el = document.createElement("h3");
      el.textContent = h[1];
      container.append(el);
      continue;
    }
    const ul = t.match(/^[-*]\s+(.+)$/);
    if (ul?.[1]) {
      if (!list || listKind !== "ul") { flushList(); list = document.createElement("ul"); listKind = "ul"; }
      const li = document.createElement("li");
      appendInline(li, ul[1]);
      list.append(li);
      continue;
    }
    const ol = t.match(/^\d+[.)]\s+(.+)$/);
    if (ol?.[1]) {
      if (!list || listKind !== "ol") { flushList(); list = document.createElement("ol"); listKind = "ol"; }
      const li = document.createElement("li");
      appendInline(li, ol[1]);
      list.append(li);
      continue;
    }
    flushList();
    const p = document.createElement("p");
    appendInline(p, t);
    container.append(p);
  }
  flush();
}
