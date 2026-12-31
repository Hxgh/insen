import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import {
  bindDialogBackdropClose,
  describeUpdateTrigger,
  formatBytes,
  formatShortDate,
  formatUpdateProgress,
  formatUpdateTrustLine,
  formatVersionTransition,
  isActionableUpdateState,
  renderReleaseNotes,
  shouldAutoCloseUpdateModal,
  startUpdateLifecycle,
} from "./kit/panel";

export const RELEASES_URL = "https://github.com/Hxgh/insen/releases";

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
  const panel = el<HTMLDialogElement>("panel");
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
    if (panel?.open) panel.close();
    if (!modal.open) modal.showModal();
    renderModal();
  }

  async function triggerCheck(openOnActionable = true) {
    if (
      state.status === "checking" ||
      state.status === "downloading" ||
      state.status === "paused" ||
      state.status === "ready" ||
      state.status === "installing" ||
      state.status === "restart_required"
    ) {
      if (openOnActionable && isActionableUpdateState(state)) openModal();
      return;
    }
    state = { status: "checking" };
    renderState();
    try {
      state = await invoke<UpdateState>("check_update", { silent: false });
      renderState();
      if (openOnActionable && isActionableUpdateState(state)) {
        openModal();
      }
    } catch (error) {
      state = { status: "error", stage: "check", message: String(error) };
      renderState();
    }
  }

  function renderModal() {
    const u = state;
    if (shouldAutoCloseUpdateModal(u)) {
      if (modal.open) modal.close();
      return;
    }
    closeX.hidden = closeX.disabled = u.status === "installing";
    const next = "version" in u ? u.version : null;
    badgeEl.hidden = !next;
    if (next) badgeEl.textContent = formatVersionTransition(u.status === "available" ? u.current : currentVersion, next);
    linkBtn.onclick = () => options.openExternal(releaseUrlFor(u));

    if (u.status === "downloading" && bodyEl.dataset.mode === "downloading") {
      const prog = formatUpdateProgress(u);
      const left = bodyEl.querySelector<HTMLElement>("[data-upd-bytes]");
      const right = bodyEl.querySelector<HTMLElement>("[data-upd-speed]");
      const fill = bodyEl.querySelector<HTMLElement>("[data-upd-fill]");
      if (left && right && fill) {
        left.textContent = [prog.percent !== null ? `${prog.percent}%` : "", prog.transferred].filter(Boolean).join(" · ");
        right.textContent = prog.speed;
        fill.classList.toggle("indeterminate", prog.percent === null);
        fill.style.width = prog.percent !== null ? `${prog.percent}%` : "";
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

    if (u.status === "checking") {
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

    if (u.status === "available") {
      titleEl.textContent = "发现新版本";
      metaEl.textContent = [formatShortDate(u.pub_date), formatBytes(u.total), formatUpdateTrustLine({ license: "MIT", minisign: "required", locale: "zh-CN" })].filter(Boolean).join(" · ");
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
      const prog = formatUpdateProgress(u);
      const box = document.createElement("div");
      box.className = "kit-progress-box";
      const meta = document.createElement("div");
      meta.className = "kit-progress-meta";
      const left = document.createElement("span");
      left.dataset.updBytes = "1";
      left.textContent = [prog.percent !== null ? `${prog.percent}%` : "", prog.transferred].filter(Boolean).join(" · ");
      const right = document.createElement("span");
      right.dataset.updSpeed = "1";
      right.textContent = prog.speed;
      meta.append(left, right);
      const track = document.createElement("div");
      track.className = "kit-progress-track";
      const fill = document.createElement("div");
      fill.dataset.updFill = "1";
      fill.className = !isPaused && prog.percent === null ? "kit-progress-fill indeterminate" : "kit-progress-fill";
      fill.style.width = prog.percent !== null ? `${prog.percent}%` : isPaused ? "0%" : "";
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
      metaEl.textContent = [formatShortDate(u.pub_date), formatBytes(u.size), formatUpdateTrustLine({ license: "MIT", minisign: "required", locale: "zh-CN" })].filter(Boolean).join(" · ");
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

    if (u.status !== "error") return;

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
        else void triggerCheck(true);
      }),
    );
  }

  function renderState() {
    const u = state;
    const trig = describeUpdateTrigger(u);
    trigger.hidden = !trig.visible;
    trigger.classList.toggle("is-ready", trig.tone === "ready" || trig.tone === "restart_required");
    trigger.classList.toggle("is-error", trig.tone === "error");
    trigger.classList.toggle("is-paused", trig.tone === "paused");
    trigger.classList.toggle("is-indeterminate", trig.tone === "downloading" && trig.spinning);
    trigger.classList.toggle("is-installing", trig.tone === "installing");
    ringSvg.toggleAttribute("hidden", !trig.showRing);
    ringFill.setAttribute("stroke-dasharray", trig.ringDasharray);
    ringFill.style.strokeDashoffset = trig.spinning ? "" : String(trig.ringOffset);
    dot.hidden = !trig.showDot;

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
    } else if (u.status === "downloading") {
      const prog = formatUpdateProgress(u);
      headline = prog.percent !== null ? `正在下载更新 ${prog.percent}%` : "正在下载更新";
      subDetail = prog.detail;
    } else if (u.status === "paused") {
      const prog = formatUpdateProgress(u);
      headline = "下载已暂停";
      subDetail = prog.detail ? `下载已暂停 · ${prog.detail}` : headline;
    } else if (u.status === "ready") {
      headline = `v${u.version} 更新已就绪`;
      const size = formatBytes(u.size);
      subDetail = size ? `v${u.version} 已就绪 · ${size}` : `v${u.version} 已就绪`;
    } else if (u.status === "installing") {
      headline = "正在打开安装包…";
      subDetail = headline;
    } else if (u.status === "restart_required") {
      headline = "需要重启应声";
      subDetail = headline;
    } else if (u.status === "error") {
      headline = "更新遇到问题";
      subDetail = u.message || headline;
    }

    const tip = trigger.hidden ? "软件更新" : headline;
    trigger.setAttribute("aria-label", tip);
    trigger.setAttribute("title", tip);
    panelSub.textContent = `v${currentVersion} · ${subDetail}`;
    if (u.status === "error") panelSub.dataset.tone = "error";
    else delete panelSub.dataset.tone;
    panelCheckBtn.textContent = u.status === "checking"
      ? "正在检查…"
      : trig.visible
        ? "更新详情"
        : u.status === "error"
          ? "重试"
          : "检查更新";
    panelCheckBtn.disabled = u.status === "checking" || u.status === "installing";
    panelCheckBtn.onclick = trig.visible ? openModal : () => void triggerCheck(true);

    if (modal.open) {
      if (shouldAutoCloseUpdateModal(u)) modal.close();
      else renderModal();
    }
  }

  trigger.onclick = () => {
    if (isActionableUpdateState(state)) openModal();
    else void triggerCheck(true);
  };
  const canClose = () => state.status !== "installing";
  const unbindClose = bindDialogBackdropClose(modal, canClose);
  closeX.onclick = () => { if (canClose()) modal.close(); };

  const stopLifecycle = startUpdateLifecycle<UpdateState>({
    getState: () => invoke<UpdateState>("update_state"),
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
