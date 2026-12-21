import { createProjection } from "./projection";
import type { Button } from "./remote";

const home = { yaw: -26, pitch: 29, roll: 23, span: .66 };
type Pose = typeof home & { lift?: number };
const cameras = {
  idle: home,
  map: { yaw: 0, pitch: 0, roll: 0, span: .3 },
  voice: { yaw: -4, pitch: 53, roll: -5, span: .42, lift: .1 },
  press: { yaw: -12, pitch: 4, roll: 13, span: .52 },
  left: { yaw: -18, pitch: -14, roll: -6, span: .4 },
  right: { yaw: 18, pitch: -14, roll: 6, span: .4 },
};
export type Scene = keyof typeof cameras;
const wrap = (a: number) => a - 360 * Math.round(a / 360);

export function setupView(remote: HTMLElement) {
  const stage = remote.parentElement!;
  const reduced = matchMedia("(prefers-reduced-motion: reduce)");
  const waves = document.getElementById("waves")!;
  const wave = document.getElementById("wave")!;
  const levels: number[] = [];
  let scene: Scene = "idle";
  let resting = home;
  let target: Button | undefined;
  let model: ReturnType<typeof createProjection>;
  let pose: Pose = home;
  let connection = "";
  let deviceId: string | undefined;
  let switching = false;
  let settleDevice = 0;
  let frame = 0;
  let following = false;
  let hold: (key?: Button) => void;
  let holdTimer = 0;
  let holding = false;
  let drag: { id: number; x: number; y: number; start: typeof home } | undefined;
  let dragged = false;

  function paint() {
    const mic = model.draw(pose.yaw, pose.pitch, pose.roll, pose.span, pose.lift);
    if (scene === "voice") {
      waves.style.left = `calc(50% + var(--remote-height) * ${mic.x})`;
      waves.style.top = `${Math.min(.89, mic.y + .1) * 100}%`;
    }
  }

  function move(to: Pose, follow = false) {
    cancelAnimationFrame(frame);
    following = follow;
    const start = pose;
    const time = performance.now();
    function tick(now: number) {
      const t = reduced.matches ? 1 : Math.min(1, follow ? Math.max(16, now - time) / 240 : Math.max(0, now - time) / 380);
      const k = 1 - (1 - t) ** 3;
      pose = t === 1 ? to : {
        yaw: start.yaw + wrap(to.yaw - start.yaw) * k,
        pitch: start.pitch + (to.pitch - start.pitch) * k,
        roll: start.roll + (to.roll - start.roll) * k,
        span: start.span + (to.span - start.span) * k,
        lift: (start.lift ?? 0) * (1 - k) + (to.lift ?? 0) * k,
      };
      paint();
      if (t < 1) frame = requestAnimationFrame(tick);
      else following = false;
    }
    if (reduced.matches) tick(time);
    else frame = requestAnimationFrame(tick);
  }

  function camera() {
    if (switching && scene !== "voice") return { ...home, yaw: -78, roll: 8 };
    if (scene === "idle" && (connection === "absent" || connection === "scanning")) return cameras.map;
    if (scene === "idle") return resting;
    const base = cameras[scene];
    if (!target) return base;
    const { x, y } = model.focus(target);
    return { ...base, yaw: base.yaw - x * 13, pitch: base.pitch + y * 17 };
  }

  remote.title = "拖动旋转，双击复位";

  // Wait for real movement before capturing, so a tap still reaches the SVG key.
  remote.onpointerdown = event => {
    if (!event.isPrimary || event.button !== 0 || switching) return;
    const key = (event.target as Element).closest<SVGGElement>("[data-key]")?.dataset.key as Button | undefined;
    dragged = false;
    drag = { id: event.pointerId, x: event.clientX, y: event.clientY, start: pose };
    if (key) holdTimer = window.setTimeout(() => {
      if (!drag) return;
      if (!remote.isConnected) return;
      try { remote.setPointerCapture(drag.id); }
      catch { release(); return; }
      holding = true;
      hold(key);
    }, 320);
  };
  // Stop following over a key: the click target must not move under the pointer.
  function follow(event: PointerEvent) {
    if (scene !== "idle" || resting !== home || reduced.matches || drag || switching ||
        (connection !== "ready" && connection !== "offline") || event.pointerType !== "mouse") return;
    if ((event.target as Element).closest("[data-key]")) {
      if (following) cancelAnimationFrame(frame);
      return;
    }
    const x = event.clientX / innerWidth - .5, y = event.clientY / innerHeight - .5;
    move({ ...home, yaw: home.yaw + x * 22, pitch: home.pitch - y * 16, roll: home.roll + x * 4 }, true);
  }
  function rotate(event: PointerEvent) {
    if (!drag || drag.id !== event.pointerId || holding) return;
    const dx = event.clientX - drag.x;
    const dy = event.clientY - drag.y;
    if (!dragged) {
      if (Math.hypot(dx, dy) < 5) return;
      clearTimeout(holdTimer);
      if (scene === "voice") return;
      remote.setPointerCapture(event.pointerId);
      remote.classList.add("rotating");
      dragged = true;
    }
    cancelAnimationFrame(frame);
    pose = {
      ...cameras[scene],
      yaw: wrap(drag.start.yaw + dx * .78),
      pitch: Math.min(58, Math.max(-58, drag.start.pitch - dy * .38)),
    };
    frame = requestAnimationFrame(paint);
  }
  function release(event?: PointerEvent) {
    if (!drag || (event && drag.id !== event.pointerId)) return;
    drag = undefined;
    clearTimeout(holdTimer);
    if (holding) {
      holding = false;
      dragged = true;
      hold();
      return;
    }
    remote.classList.remove("rotating");
    // Allow a full turn, but don't leave the keys facing away from the user.
    if (dragged && scene === "idle" && Math.abs(pose.yaw) <= 65) resting = pose;
    else if (dragged) move(camera());
  }
  function suppressClick(event: MouseEvent) {
    if (!dragged || !event.detail) return;
    dragged = false;
    if (remote.contains(event.target as Node)) {
      event.preventDefault();
      event.stopImmediatePropagation();
    }
  }
  remote.ondblclick = event => {
    if (!(event.target as Element).closest("[data-key]")) {
      resting = home;
      move(camera());
    }
  };
  remote.onlostpointercapture = release;
  const listeners = new AbortController();
  const signal = listeners.signal;
  stage.parentElement!.addEventListener("pointermove", follow, { signal });
  stage.parentElement!.addEventListener("pointerleave", () => {
    if (!drag && scene === "idle" && resting === home && pose !== home) move(camera());
  }, { signal });
  window.addEventListener("pointermove", rotate, { signal });
  window.addEventListener("pointerup", release, { signal });
  window.addEventListener("pointercancel", release, { signal });
  window.addEventListener("blur", () => release(), { signal });
  document.addEventListener("click", suppressClick, { capture: true, signal });
  return {
    show(next: Scene, key?: Button) {
      if (next === scene && target === key) return;
      // A physical voice press can arrive in the middle of a pointer drag.
      // Commit the resting angle before the microphone takes over the camera.
      if (next === "voice" && drag && !holding) release();
      scene = next;
      target = key;
      stage.dataset.scene = next;
      if (!(drag && dragged)) move(camera());
    },
    refresh() {
      if (scene !== "idle" || switching || reduced.matches) return;
      remote.animate([{ opacity: 1 }, { opacity: .62 }, { opacity: 1 }], { duration: 540, easing: "ease-in-out" });
    },
    switching() {
      switching = true;
      move(camera());
      clearTimeout(settleDevice);
      settleDevice = window.setTimeout(() => {
        switching = false;
        move(camera());
      }, 380);
    },
    device(state: "ready" | "offline" | "scanning" | "absent", id?: string) {
      if (state === connection && id === deviceId) return;
      if (id && id !== deviceId) resting = home;
      deviceId = id;
      connection = state;
      stage.dataset.device = state;
      if (scene === "idle" && !switching && pose !== camera()) move(camera());
    },
    sample(level?: number) {
      if (level === undefined) {
        if (levels.length) {
          levels.length = 0;
          wave.removeAttribute("d");
          waves.setAttribute("aria-valuenow", "0");
        }
        return;
      }
      // Mirror the last two seconds of actual input. No audio samples or idle loop.
      levels.unshift(Math.max(0, Math.min(100, level)));
      if (levels.length > 33) levels.pop();
      waves.setAttribute("aria-valuenow", String(levels[0]));
      if (scene !== "voice") return;
      if (reduced.matches) {
        const h = 2 + Math.round(levels[0] * .32);
        wave.setAttribute("d", `M0 ${-h}V${h}M6 ${-h / 2}V${h / 2}`);
        return;
      }
      let path = "";
      for (let i = 0; i < levels.length; i++) {
        const h = 1 + Math.round(levels[i] * .49 * (1 - i / 33));
        path += `M${4 + i * 6} ${-h}v${2 * h}`;
      }
      wave.setAttribute("d", path);
    },
    mount(next: SVGSVGElement, preview: (key?: Button) => void) {
      hold = preview;
      model = createProjection(next);
      paint();
    },
    dispose() {
      cancelAnimationFrame(frame);
      clearTimeout(holdTimer);
      clearTimeout(settleDevice);
      listeners.abort();
    },
  };
}

export type RemoteView = ReturnType<typeof setupView>;
