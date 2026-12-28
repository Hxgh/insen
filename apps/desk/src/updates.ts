import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import {
  bindDialogBackdropClose,
  formatBytes,
  formatShortDate,
  formatVersionTransition,
  getUpdatePercent,
  isActionableUpdateState,
  renderReleaseNotes,
  startUpdateLifecycle,
} from "./kit/panel";

export const RELEASES_URL = "https://github.com/Hxgh/insen/releases";
const RING_CIRC = 64.403;

export type ErrorStage = "check" | "download" | "install";

export type UpdateState =
  | { status: "idle" }
  | { status: "checking" }
  | { status: "up_to_date"; current: string; checked_at: number }
  | {
      status: "available";
      version: string;
      current: string;
      notes: string;
      pub_date?: string | null;
      asset_name: string;
      total?: number | null;
      sha256: string;
      release_url: string;
    }
  | {
      status: "downloading";
      version: string;
      downloaded: number;
      total?: number | null;
      speed_bps: number;
    }
  | {
      status: "paused";
      version: string;
      downloaded: number;
      total?: number | null;
      asset_name: string;
    }
  | {
      status: "ready";
      version: string;
      size: number;
      notes: string;
      pub_date?: string | null;
      asset_name: string;
      release_url: string;
    }
  | { status: "installing"; version: string }
  | { status: "restart_required"; version: string }
  | {
      status: "error";
      stage: ErrorStage;
      message: string;
      version?: string | null;
      downloaded?: number | null;
      total?: number | null;
      asset_name?: string | null;
    };

export interface SetupUpdatesOptions {
  offline: boolean;
  currentVersion: string;
  onToast: (message: string) => void;
  openExternal: (url: string) => void;
}

export interface UpdatesController {
  setCurrentVersion: (version: string) => void;
  dispose: () => void;
}

export function setupUpdates(options: SetupUpdatesOptions): UpdatesController {
  const el = <T extends Element = HTMLElement>(id: string) => document.getElementById(id) as unknown as T;
  const trigger = el<HTMLButtonElement>("updateTrigger");
  const ringSvg = el<SVGSVGElement>("updateRingSvg");
  const ringFill = el<SVGCircleElement>("updateRingFill");
  const dot = el<HTMLSpanElement>("updateDot");
  const panelSub = el<HTMLParagraphElement>("panelUpdateSub");
  const panelCheckBtn = el<HTMLButtonElement>("panelCheckUpdate");
  const modal = el<HTMLDialogElement>("updateModal");
  const titleEl = el<HTMLElement>("updateModalTitle");
  const badgeEl = el<HTMLElement>("updateModalBadge");
  const metaEl = el<HTMLElement>("updateModalMeta");
  const bodyEl = el<HTMLElement>("updateModalBody");
  const actionsEl = el<HTMLElement>("updateModalActions");
  const linkBtn = el<HTMLButtonElement>("updateReleaseLink");
  const closeX = el<HTMLButtonElement>("updateCloseX");

  let currentVersion = options.currentVersion;
  let state: UpdateState = { status: "idle" };

  if (options.offline) {
    trigger.hidden = true;
    panelCheckBtn.hidden = true;
    panelSub.textContent = `v${currentVersion} · 离线设置`;
    return {
      setCurrentVersion(version: string) {
        currentVersion = version;
        panelSub.textContent = `v${currentVersion} · 离线设置`;
      },
      dispose() {},
    };
  }

  function releaseUrlFor(u: UpdateState): string {
    if ("release_url" in u && u.release_url) return u.release_url;
    return RELEASES_URL;
  }

  function openModal() {
    if (!modal.open) modal.showModal();
    renderModal();
  }

  async function triggerCheck(showModal = true) {
    if (showModal && !modal.open) modal.showModal();
    if (
      state.status === "checking" ||
      state.status === "downloading" ||
      state.status === "paused" ||
      state.status === "ready" ||
      state.status === "installing" ||
      state.status === "restart_required"
    ) {
      if (modal.open) renderModal();
      return;
    }
    state = { status: "checking" };
    renderState();
    try {
      state = await invoke<UpdateState>("check_update", { silent: false });
      renderState();
    } catch (error) {
      state = { status: "error", stage: "check", message: String(error) };
      renderState();
    }
  }

  function renderModal() {
    const u = state;
    closeX.hidden = closeX.disabled = u.status === "installing";
    const next = "version" in u ? u.version : null;
    badgeEl.hidden = !next;
    if (next) badgeEl.textContent = formatVersionTransition(u.status === "available" ? u.current : currentVersion, next);
    linkBtn.onclick = () => options.openExternal(releaseUrlFor(u));

    if (u.status === "downloading" && bodyEl.dataset.mode === "downloading") {
      const pct = getUpdatePercent(u);
      const left = bodyEl.querySelector<HTMLElement>("[data-upd-bytes]");
      const right = bodyEl.querySelector<HTMLElement>("[data-upd-speed]");
      const fill = bodyEl.querySelector<HTMLElement>("[data-upd-fill]");
      if (left && right && fill) {
        left.textContent = u.total
          ? `${formatBytes(u.downloaded)} / ${formatBytes(u.total)}`
          : formatBytes(u.downloaded);
        right.textContent = u.speed_bps
          ? `${formatBytes(u.speed_bps)}/s`
          : pct !== null
            ? `${pct}%`
            : "";
        fill.classList.toggle("indeterminate", pct === null);
        fill.style.width = pct !== null ? `${pct}%` : "";
        return;
      }
    }

    bodyEl.dataset.mode = u.status;
    metaEl.textContent = "";
    bodyEl.replaceChildren();
    actionsEl.replaceChildren();

    const makeBtn = (label: string, cls: string, onClick: () => void) => {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = `kit-btn ${cls}`.trim();
      btn.textContent = label;
      btn.onclick = onClick;
      return btn;
    };

    if (u.status === "checking" || u.status === "idle") {
      titleEl.textContent = "软件更新";
      metaEl.textContent = `v${currentVersion}`;
      const box = document.createElement("div");
      box.className = "kit-progress-box";
      const row = document.createElement("div");
      row.className = "kit-progress-meta";
      row.textContent = "正在检查更新…";
      const track = document.createElement("div");
      track.className = "kit-progress-track";
      const fill = document.createElement("div");
      fill.className = "kit-progress-fill indeterminate";
      track.append(fill);
      box.append(row, track);
      bodyEl.append(box);
      actionsEl.append(makeBtn("关闭", "", () => modal.close()));
      return;
    }

    if (u.status === "up_to_date") {
      titleEl.textContent = "已是最新版本";
      badgeEl.textContent = `v${u.current}`;
      badgeEl.hidden = false;
      const notice = document.createElement("div");
      notice.className = "kit-notice";
      notice.textContent = `当前已是最新版本：v${u.current}`;
      bodyEl.append(notice);
      actionsEl.append(
        makeBtn("重新检查", "", () => void triggerCheck(false)),
        makeBtn("完成", "primary", () => modal.close()),
      );
      return;
    }

    if (u.status === "available") {
      titleEl.textContent = "发现新版本";
      metaEl.textContent = [formatShortDate(u.pub_date), formatBytes(u.total)].filter(Boolean).join(" · ");
      const notes = document.createElement("div");
      notes.className = "kit-notes";
      renderReleaseNotes(notes, u.notes, "本次发布未附带更新说明。");
      bodyEl.append(notes);
      actionsEl.append(
        makeBtn("稍后再说", "", () => modal.close()),
        makeBtn("立即更新", "primary", () => {
          void invoke<UpdateState>("download_update").catch(err => options.onToast(String(err)));
        }),
      );
      return;
    }

    if (u.status === "downloading" || u.status === "paused") {
      const isPaused = u.status === "paused";
      titleEl.textContent = isPaused ? "下载已暂停" : "正在下载更新";
      const pct = getUpdatePercent(u);
      const box = document.createElement("div");
      box.className = "kit-progress-box";
      const meta = document.createElement("div");
      meta.className = "kit-progress-meta";
      const left = document.createElement("span");
      left.dataset.updBytes = "1";
      left.textContent = u.total
        ? `${formatBytes(u.downloaded)} / ${formatBytes(u.total)}`
        : formatBytes(u.downloaded);
      const right = document.createElement("span");
      right.dataset.updSpeed = "1";
      right.textContent =
        !isPaused && u.status === "downloading" && u.speed_bps
          ? `${formatBytes(u.speed_bps)}/s`
          : pct !== null
            ? `${pct}%`
            : "";
      meta.append(left, right);
      const track = document.createElement("div");
      track.className = "kit-progress-track";
      const fill = document.createElement("div");
      fill.dataset.updFill = "1";
      fill.className = !isPaused && pct === null ? "kit-progress-fill indeterminate" : "kit-progress-fill";
      fill.style.width = pct !== null ? `${pct}%` : isPaused ? "0%" : "";
      track.append(fill);
      box.append(meta, track);
      bodyEl.append(box);
      actionsEl.append(
        makeBtn("取消", "ghost", () => void invoke<UpdateState>("cancel_update").catch(err => options.onToast(String(err)))),
        isPaused
          ? makeBtn("继续下载", "primary", () => void invoke<UpdateState>("download_update").catch(err => options.onToast(String(err))))
          : makeBtn("暂停", "", () => void invoke<UpdateState>("pause_update").catch(err => options.onToast(String(err)))),
      );
      return;
    }

    if (u.status === "ready") {
      titleEl.textContent = "更新已就绪";
      metaEl.textContent = [formatShortDate(u.pub_date), formatBytes(u.size)].filter(Boolean).join(" · ");
      const warn = document.createElement("div");
      warn.className = "kit-notice";
      warn.dataset.tone = "warn";
      warn.textContent = "打开安装包后，请先确认遥控器已停止收音，再从菜单栏退出应声，最后将新版拖入「应用程序」替换。";
      const notes = document.createElement("div");
      notes.className = "kit-notes";
      renderReleaseNotes(notes, u.notes, "本次发布未附带更新说明。");
      bodyEl.append(warn, notes);
      actionsEl.append(
        makeBtn("稍后再说", "", () => modal.close()),
        makeBtn("打开安装包", "primary", () => {
          void invoke<UpdateState>("open_update").catch(err => options.onToast(String(err)));
        }),
      );
      return;
    }

    if (u.status === "restart_required") {
      titleEl.textContent = "需要重启应声";
      const notice = document.createElement("div");
      notice.className = "kit-notice";
      notice.textContent = "请先停止收音，从菜单栏退出应声，再重新打开以使用新版本。";
      bodyEl.append(notice);
      actionsEl.append(makeBtn("关闭", "primary", () => modal.close()));
      return;
    }

    if (u.status === "installing") {
      titleEl.textContent = "正在打开安装包…";
      const box = document.createElement("div");
      box.className = "kit-progress-box";
      const track = document.createElement("div");
      track.className = "kit-progress-track";
      const fill = document.createElement("div");
      fill.className = "kit-progress-fill indeterminate";
      track.append(fill);
      box.append(track);
      bodyEl.append(box);
      return;
    }

    titleEl.textContent = "更新遇到问题";
    const errBox = document.createElement("div");
    errBox.className = "kit-notice";
    errBox.dataset.tone = "error";
    const prefix = u.stage === "download" ? "下载失败：" : u.stage === "install" ? "安装失败：" : "检查更新失败：";
    errBox.textContent = `${prefix}${u.message || ""}`;
    bodyEl.append(errBox);
    actionsEl.append(
      makeBtn("关闭", "", () => modal.close()),
      makeBtn("重试", "primary", () => {
        if (u.stage === "download") void invoke("download_update").catch(err => options.onToast(String(err)));
        else if (u.stage === "install") void invoke("open_update").catch(err => options.onToast(String(err)));
        else void triggerCheck(false);
      }),
    );
  }

  function renderState() {
    const u = state;
    const actionable = isActionableUpdateState(u);
    trigger.hidden = !actionable;
    trigger.classList.remove("is-ready", "is-error", "is-paused", "is-indeterminate", "is-installing");
    ringFill.style.strokeDashoffset = "";
    ringSvg.toggleAttribute("hidden", true);
    dot.hidden = true;

    let headline = "软件更新";
    let subDetail = "尚未检查更新";

    if (u.status === "checking") {
      headline = "正在检查更新…";
      subDetail = headline;
    } else if (u.status === "up_to_date") {
      headline = "已是最新版本";
      subDetail = headline;
    } else if (u.status === "available") {
      headline = `发现新版本 v${u.version}`;
      const size = formatBytes(u.total);
      subDetail = size ? `${headline} · ${size}` : headline;
      dot.hidden = false;
    } else if (u.status === "downloading") {
      const pct = getUpdatePercent(u);
      ringSvg.toggleAttribute("hidden", false);
      if (pct !== null) {
        ringFill.style.strokeDashoffset = String(RING_CIRC * (1 - pct / 100));
        headline = `正在下载更新 ${pct}%`;
        subDetail = `正在下载 ${pct}%`;
      } else {
        trigger.classList.add("is-indeterminate");
        headline = "正在下载更新";
        subDetail = `正在下载 ${formatBytes(u.downloaded) || "…"}`;
      }
    } else if (u.status === "paused") {
      const pct = getUpdatePercent(u);
      trigger.classList.add("is-paused");
      if (pct !== null) {
        ringSvg.toggleAttribute("hidden", false);
        ringFill.style.strokeDashoffset = String(RING_CIRC * (1 - pct / 100));
      } else {
        dot.hidden = false;
      }
      headline = "下载已暂停";
      subDetail = pct !== null ? `下载已暂停 ${pct}%` : "下载已暂停";
    } else if (u.status === "ready") {
      trigger.classList.add("is-ready");
      ringSvg.toggleAttribute("hidden", false);
      ringFill.style.strokeDashoffset = "0";
      headline = `v${u.version} 更新已就绪`;
      const size = formatBytes(u.size);
      subDetail = size ? `v${u.version} 已就绪 · ${size}` : `v${u.version} 已就绪`;
    } else if (u.status === "installing") {
      trigger.classList.add("is-installing");
      ringSvg.toggleAttribute("hidden", false);
      headline = "正在打开安装包…";
      subDetail = headline;
    } else if (u.status === "restart_required") {
      trigger.classList.add("is-ready");
      ringSvg.toggleAttribute("hidden", false);
      ringFill.style.strokeDashoffset = "0";
      headline = "需要重启应声";
      subDetail = headline;
    } else if (u.status === "error") {
      trigger.classList.add("is-error");
      dot.hidden = false;
      headline = "更新遇到问题";
      subDetail = u.message || headline;
    }

    const tip = trigger.hidden ? "软件更新" : headline;
    trigger.setAttribute("aria-label", tip);
    trigger.setAttribute("title", tip);
    panelSub.textContent = `v${currentVersion} · ${subDetail}`;
    panelCheckBtn.textContent = actionable ? "更新详情" : "检查更新";
    panelCheckBtn.disabled = u.status === "checking" || u.status === "installing";
    panelCheckBtn.onclick = actionable ? openModal : () => void triggerCheck(true);

    if (modal.open) renderModal();
  }

  trigger.onclick = () => {
    if (state.status === "idle") void triggerCheck(true);
    else openModal();
  };
  const canClose = () => state.status !== "installing";
  const unbindClose = bindDialogBackdropClose(modal, canClose);
  closeX.onclick = () => { if (canClose()) modal.close(); };

  const stopLifecycle = startUpdateLifecycle<UpdateState>({
    getState: () => invoke<UpdateState>("get_update_state"),
    check: silent => invoke<UpdateState>("check_update", { silent }),
    subscribe: cb =>
      listen<UpdateState>("kit-update-state", ({ payload }) => {
        if (payload) cb(payload);
      }),
    onState: next => {
      state = next;
      renderState();
    },
  });

  renderState();

  return {
    setCurrentVersion(version: string) {
      currentVersion = version;
      renderState();
    },
    dispose() {
      unbindClose();
      stopLifecycle();
    },
  };
}
