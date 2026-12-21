import { windows } from "./window";

type KeyPermission = "accessibility" | "inputMonitoring";
export type PermissionState = {
  bluetoothPermission?: boolean | null;
  accessibility?: boolean | null;
  inputMonitoring?: boolean;
  connection: string;
};
export type PermissionCommand =
  | { type: "checkPermissions" }
  | { type: "authorizeMapping"; permission: KeyPermission };

export function setupPermissions(panel: HTMLDialogElement, send: (cmd: PermissionCommand, silent?: boolean) => Promise<void>,
  bluetooth: (privacy: boolean) => void) {
  const section = panel.querySelector<HTMLElement>("#sec-permissions")!;
  const tab = panel.querySelector<HTMLButtonElement>('[data-section="sec-permissions"]')!;
  if (windows) {
    // The offline editor has no resident device or shortcut permissions.
    section.remove();
    tab.remove();
    return { open() {}, render() {} };
  }
  const hint = section.querySelector<HTMLElement>("#permissionHint")!;
  const check = section.querySelector<HTMLButtonElement>("#checkPermissions")!;
  const rows = (["bluetoothPermission", "accessibility", "inputMonitoring"] as const).map(key => {
    const row = section.querySelector<HTMLElement>("#" + key)!;
    const value = row.querySelector("span")!;
    const button = row.querySelector("button")!;
    return { key, value, button, label: row.querySelector(":scope > div > div")!.textContent };
  });
  const attempted = new Set<KeyPermission>();
  let current: PermissionState | undefined;
  let delayedChecks: number[] = [];
  function scheduleRecheck() {
    delayedChecks.forEach(window.clearTimeout);
    delayedChecks = [250, 900, 1800].map(delay => window.setTimeout(() => {
      if (panel.open) void send({ type: "checkPermissions" }, true);
    }, delay));
  }
  function render(state?: PermissionState) {
    current = state;
    const unavailable = state?.accessibility == null;
    for (const { key, value, button, label } of rows) {
      const granted = state?.[key];
      if (key !== "bluetoothPermission" && granted) attempted.delete(key);
      const off = key === "bluetoothPermission" && state?.connection === "powered_off" && granted;
      value.textContent = unavailable ? "无法检查" : off ? "蓝牙已关闭" :
        granted == null ? "待确认" : granted ? "已授权"
          : key === "bluetoothPermission" ? "未授权" : "未生效";
      button.hidden = unavailable || (!!granted && !off);
      button.textContent = key === "bluetoothPermission" || attempted.has(key) ? "前往设置…" : "去授权…";
      button.setAttribute("aria-label", label + "，" + button.textContent);
    }
    const missing = state && !unavailable && rows.some(({ key }) =>
      key !== "bluetoothPermission" && state[key] === false);
    hint.textContent = !state ? "请从应用程序打开应声，再重新检查。" : unavailable
      ? "请从菜单栏退出并重新打开应声。" : attempted.size
        ? "请在系统设置中允许菜单栏常驻「应声」（非「应声设置」）；若列表里已有旧开关，请移除后重新添加当前应声，再退出并重开应声。"
        : missing
          ? "这里检查的是菜单栏常驻「应声」（非「应声设置」）。若系统设置中已开启仍未生效，请移除旧开关后重新添加当前应声，再退出并重开应声。"
          : "";
    hint.hidden = !hint.textContent;
  }
  for (const { key, button } of rows) {
    button.onclick = async () => {
      if (key === "bluetoothPermission") return bluetooth(!current?.bluetoothPermission);
      attempted.add(key);
      button.disabled = true;
      try {
        await send({ type: "authorizeMapping", permission: key });
        scheduleRecheck();
      }
      finally { button.disabled = false; render(current); }
    };
  }
  check.onclick = async () => {
    check.disabled = true;
    try { await send({ type: "checkPermissions" }); }
    finally { check.disabled = false; }
  };
  function recheck() {
    if (panel.open) {
      void send({ type: "checkPermissions" }, true);
      scheduleRecheck();
    }
  }
  window.addEventListener("focus", recheck);
  tab.addEventListener("click", recheck);
  function open() {
    const wasOpen = panel.open;
    if (!wasOpen) {
      panel.showModal();
      const pane = panel.querySelector<HTMLElement>(".kit-scroll");
      if (pane) {
        pane.scrollTop = pane.scrollTop + section.getBoundingClientRect().top - pane.getBoundingClientRect().top - 20;
        pane.dispatchEvent(new Event("scroll"));
      }
      recheck();
    } else {
      tab.click();
    }
    tab.focus({ preventScroll: true });
  }
  render();
  return { open, render };
}
