import { createProjection } from "./projection";
import type { Button } from "./remote";

const home = { yaw: -26, pitch: 29, roll: 23, span: .66, lift: 0 };
type Pose = typeof home;
const cameras: Record<string, Pose> = {
  idle: home,
  map: { yaw: 0, pitch: 0, roll: 0, span: .3, lift: 0 },
  voice: { yaw: -4, pitch: 53, roll: -5, span: .42, lift: .1 },
  press: { yaw: -12, pitch: 4, roll: 13, span: .52, lift: 0 },
  left: { yaw: -18, pitch: -14, roll: -6, span: .4, lift: 0 },
  right: { yaw: 18, pitch: -14, roll: 6, span: .4, lift: 0 },
};
export type Scene = "idle" | "map" | "voice" | "press" | "left" | "right";
const wrap = (a: number) => a - 360 * Math.round(a / 360);
const clamp = (v: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, v));

const WAVE_BARS = 34;
const WAVE_STEP_MS = 28;
const WAVE_SPACING = 5.6;

export function setupView(remote: HTMLElement) {
  const stage = remote.parentElement!;
  const shadow = document.getElementById("shadow");
  const reduced = matchMedia("(prefers-reduced-motion: reduce)");
  const waves = document.getElementById("waves")!;
  const wave = document.getElementById("wave")!;

  let scene: Scene = "idle";
  let resting: Pose = { ...home };
  let targetKey: Button | undefined;
  let model: ReturnType<typeof createProjection> | undefined;

  // Critically-damped spring camera state.
  let pose: Pose = { ...home };
  let goal: Pose = { ...home };
  let vel: Pose = { yaw: 0, pitch: 0, roll: 0, span: 0, lift: 0 };
  let springKind: "snap" | "follow" = "snap";
  let sway = 0;
  let swayVel = 0;
  let lastCameraTick = 0;
  let cameraFrame = 0;

  // 60fps smooth streaming waveform state (runs only while speaking or fading out).
  const waveBars = new Array<number>(WAVE_BARS).fill(0);
  let waveActive = false;
  let waveTarget = 0;
  let waveSmooth = 0;
  let waveFade = 0;
  let waveAcc = 0;
  let waveFrame = 0;
  let lastWaveTick = 0;

  let connection = "";
  let deviceId: string | undefined;
  let switching = false;
  let settleDevice = 0;
  let hold: (key?: Button) => void = () => {};
  let holdTimer = 0;
  let holding = false;
  let drag: {
    id: number;
    x: number;
    y: number;
    start: Pose;
    lastX: number;
    lastY: number;
    lastTime: number;
    vyaw: number;
    vpitch: number;
  } | undefined;
  let dragged = false;

  function paint() {
    if (!model) return;
    const metrics = model.draw(pose.yaw, pose.pitch, pose.roll, pose.span, pose.lift, sway);
    if (scene === "voice") {
      waves.style.left = `calc(50% + var(--remote-height) * ${metrics.x})`;
      waves.style.top = `${Math.min(.89, metrics.y + .1) * 100}%`;
    }
    if (shadow) {
      shadow.style.setProperty("--sx", `${metrics.shadowX.toFixed(2)}px`);
      shadow.style.setProperty("--ssx", metrics.shadowScaleX.toFixed(3));
      shadow.style.setProperty("--ssy", metrics.shadowScaleY.toFixed(3));
      shadow.style.setProperty("--so", metrics.shadowOpacity.toFixed(3));
    }
  }

  function stepSpring(dt: number) {
    const k = springKind === "follow" ? 110 : 225;
    const c = springKind === "follow" ? 21 : 27;

    const dyaw = wrap(goal.yaw - pose.yaw);
    const dpitch = goal.pitch - pose.pitch;
    const droll = wrap(goal.roll - pose.roll);
    const dspan = goal.span - pose.span;
    const dlift = goal.lift - pose.lift;

    vel.yaw += (dyaw * k - vel.yaw * c) * dt;
    vel.pitch += (dpitch * k - vel.pitch * c) * dt;
    vel.roll += (droll * k - vel.roll * c) * dt;
    vel.span += (dspan * k - vel.span * c) * dt;
    vel.lift += (dlift * k - vel.lift * c) * dt;

    pose.yaw = wrap(pose.yaw + vel.yaw * dt);
    pose.pitch = clamp(pose.pitch + vel.pitch * dt, -68, 68);
    pose.roll = wrap(pose.roll + vel.roll * dt);
    pose.span = Math.max(.2, pose.span + vel.span * dt);
    pose.lift = Math.max(0, pose.lift + vel.lift * dt);

    // Subtle cable sway settles quickly back to vertical rest.
    swayVel += (-sway * 140 - swayVel * 18) * dt;
    sway = clamp(sway + swayVel * dt, -18, 18);

    const posErr = Math.abs(dyaw) + Math.abs(dpitch) + Math.abs(droll) + Math.abs(dspan) * 60 + Math.abs(dlift) * 60 + Math.abs(sway);
    const velErr = Math.abs(vel.yaw) + Math.abs(vel.pitch) + Math.abs(vel.roll) + Math.abs(vel.span) * 60 + Math.abs(vel.lift) * 60 + Math.abs(swayVel);
    return posErr < 0.04 && velErr < 0.08;
  }

  function tickCamera(now: number) {
    cameraFrame = 0;
    const dt = lastCameraTick ? Math.min(0.032, Math.max(0.004, (now - lastCameraTick) / 1000)) : 0.016;
    lastCameraTick = now;
    const settled = stepSpring(dt);
    if (settled) {
      pose = { ...goal };
      vel = { yaw: 0, pitch: 0, roll: 0, span: 0, lift: 0 };
      sway = 0;
      swayVel = 0;
      lastCameraTick = 0;
      paint();
      return;
    }
    paint();
    cameraFrame = requestAnimationFrame(tickCamera);
  }

  function move(to: Pose, follow = false) {
    goal = { ...to };
    springKind = follow ? "follow" : "snap";
    if (reduced.matches) {
      cancelAnimationFrame(cameraFrame);
      cameraFrame = 0;
      lastCameraTick = 0;
      pose = { ...goal };
      vel = { yaw: 0, pitch: 0, roll: 0, span: 0, lift: 0 };
      sway = 0;
      swayVel = 0;
      paint();
      return;
    }
    if (!cameraFrame) {
      lastCameraTick = 0;
      cameraFrame = requestAnimationFrame(tickCamera);
    }
  }

  function camera(): Pose {
    if (switching && scene !== "voice") return { ...home, yaw: -78, roll: 8 };
    if (scene === "idle" && (connection === "absent" || connection === "scanning")) return cameras.map;
    if (scene === "idle") return resting;
    const base = cameras[scene];
    if (!targetKey || !model) return base;
    const { x, y } = model.focus(targetKey);
    return { ...base, yaw: base.yaw - x * 13, pitch: base.pitch + y * 17 };
  }

  function drawWaveFrame(now: number) {
    waveFrame = 0;
    const dtMs = lastWaveTick ? Math.min(48, Math.max(6, now - lastWaveTick)) : 16;
    lastWaveTick = now;

    // Asymmetric envelope: crisp attack on speech onset, smooth release on pauses.
    const target = waveActive ? waveTarget : 0;
    const rate = target > waveSmooth ? 0.42 : 0.14;
    const alpha = 1 - Math.pow(1 - rate, dtMs / 16.67);
    waveSmooth += (target - waveSmooth) * alpha;

    const fadeStep = dtMs / (waveActive ? 110 : 220);
    waveFade = clamp(waveFade + (waveActive ? fadeStep : -fadeStep), 0, 1);

    stage.style.setProperty("--inlet-energy", ((waveSmooth / 100) * waveFade).toFixed(3));

    waveAcc += dtMs;
    while (waveAcc >= WAVE_STEP_MS) {
      waveAcc -= WAVE_STEP_MS;
      waveBars.pop();
      waveBars.unshift(waveSmooth);
    }

    if ((scene === "voice" || !waveActive) && waveFade > 0.005) {
      const frac = waveAcc / WAVE_STEP_MS;
      let path = "";
      // Grow the next bar smoothly at the center once the leading pair opens past one spacing.
      if (frac > 0.5) {
        const emerge = (frac - 0.5) * 2;
        const h0 = (1.1 + waveSmooth * 0.46) * emerge * waveFade;
        path += `M0 ${(-h0).toFixed(1)}v${(2 * h0).toFixed(1)}`;
      }
      for (let i = 0; i < WAVE_BARS; i++) {
        const current = waveBars[i];
        const prev = i > 0 ? waveBars[i - 1] : waveSmooth;
        const level = current + (prev - current) * (1 - frac);
        const pos = (i + frac) / WAVE_BARS;
        const envelope = Math.pow(Math.max(0, 1 - pos), 1.18);
        const h = (1.1 + level * 0.46 * envelope) * waveFade;
        const x = ((i + frac) * WAVE_SPACING).toFixed(1);
        path += `M${x} ${(-h).toFixed(1)}v${(2 * h).toFixed(1)}`;
      }
      wave.setAttribute("d", path);
    }

    if (waveActive || waveFade > 0.005) {
      waveFrame = requestAnimationFrame(drawWaveFrame);
    } else {
      waveBars.fill(0);
      waveSmooth = 0;
      waveAcc = 0;
      lastWaveTick = 0;
      wave.removeAttribute("d");
      waves.setAttribute("aria-valuenow", "0");
      stage.style.removeProperty("--inlet-energy");
    }
  }

  remote.title = "拖动旋转，双击复位";

  // Wait for real movement before capturing, so a tap still reaches the SVG key.
  remote.onpointerdown = event => {
    if (!event.isPrimary || event.button !== 0 || switching) return;
    const key = (event.target as Element).closest<SVGGElement>("[data-key]")?.dataset.key as Button | undefined;
    dragged = false;
    drag = {
      id: event.pointerId,
      x: event.clientX,
      y: event.clientY,
      start: { ...pose },
      lastX: event.clientX,
      lastY: event.clientY,
      lastTime: performance.now(),
      vyaw: 0,
      vpitch: 0,
    };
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
    if (scene !== "idle" || Math.abs(resting.yaw - home.yaw) > 0.5 || Math.abs(resting.pitch - home.pitch) > 0.5 ||
        reduced.matches || drag || switching ||
        (connection !== "ready" && connection !== "offline") || event.pointerType !== "mouse") return;
    if ((event.target as Element).closest("[data-key]")) {
      if (springKind === "follow") {
        // Freeze goal at current pose so pointer stays locked over the key.
        goal = { ...pose };
      }
      return;
    }
    const x = event.clientX / innerWidth - .5, y = event.clientY / innerHeight - .5;
    move({ ...home, yaw: home.yaw + x * 20, pitch: home.pitch - y * 15, roll: home.roll + x * 3.5 }, true);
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
    const now = performance.now();
    const dt = Math.max(0.008, (now - drag.lastTime) / 1000);
    const instYaw = ((event.clientX - drag.lastX) * .78) / dt;
    const instPitch = (-(event.clientY - drag.lastY) * .38) / dt;
    drag.vyaw = drag.vyaw * 0.6 + instYaw * 0.4;
    drag.vpitch = drag.vpitch * 0.6 + instPitch * 0.4;
    drag.lastX = event.clientX;
    drag.lastY = event.clientY;
    drag.lastTime = now;

    cancelAnimationFrame(cameraFrame);
    cameraFrame = 0;
    lastCameraTick = 0;
    vel = { yaw: 0, pitch: 0, roll: 0, span: 0, lift: 0 };
    pose = {
      ...cameras[scene],
      yaw: wrap(drag.start.yaw + dx * .78),
      pitch: clamp(drag.start.pitch - dy * .38, -58, 58),
    };
    sway = clamp(-drag.vyaw * 0.045, -14, 14);
    paint();
  }

  function release(event?: PointerEvent) {
    if (!drag || (event && drag.id !== event.pointerId)) return;
    const finished = drag;
    drag = undefined;
    clearTimeout(holdTimer);
    if (holding) {
      holding = false;
      dragged = true;
      hold();
      return;
    }
    remote.classList.remove("rotating");
    if (!dragged) return;
    // Allow a full turn, with gentle inertial settle in the front zone.
    const recent = performance.now() - finished.lastTime < 90;
    const vy = recent ? clamp(finished.vyaw, -260, 260) : 0;
    const vp = recent ? clamp(finished.vpitch, -160, 160) : 0;
    if (scene === "idle" && Math.abs(pose.yaw) <= 65) {
      resting = {
        ...pose,
        yaw: clamp(pose.yaw + vy * 0.055, -65, 65),
        pitch: clamp(pose.pitch + vp * 0.045, -54, 54),
      };
      vel.yaw = vy * 0.32;
      vel.pitch = vp * 0.28;
      move(resting);
    } else {
      vel.yaw = vy * 0.25;
      vel.pitch = vp * 0.22;
      move(camera());
    }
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
      resting = { ...home };
      move(camera());
    }
  };
  remote.onlostpointercapture = release;

  const listeners = new AbortController();
  const signal = listeners.signal;
  stage.parentElement!.addEventListener("pointermove", follow, { signal });
  stage.parentElement!.addEventListener("pointerleave", () => {
    if (!drag && scene === "idle" &&
        Math.abs(resting.yaw - home.yaw) < 0.5 && Math.abs(resting.pitch - home.pitch) < 0.5) {
      move(camera(), true);
    }
  }, { signal });
  window.addEventListener("pointermove", rotate, { signal });
  window.addEventListener("pointerup", release, { signal });
  window.addEventListener("pointercancel", release, { signal });
  window.addEventListener("blur", () => release(), { signal });
  document.addEventListener("click", suppressClick, { capture: true, signal });

  return {
    show(next: Scene, key?: Button) {
      if (next === scene && targetKey === key) return;
      // A physical voice press can arrive in the middle of a pointer drag.
      // Commit the resting angle before the microphone takes over the camera.
      if (next === "voice" && drag && !holding) release();
      scene = next;
      targetKey = key;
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
      if (id && id !== deviceId) resting = { ...home };
      deviceId = id;
      connection = state;
      stage.dataset.device = state;
      if (scene === "idle" && !switching) move(camera());
    },
    sample(level?: number) {
      if (level === undefined) {
        waveActive = false;
        waveTarget = 0;
        if (reduced.matches) {
          cancelAnimationFrame(waveFrame);
          waveFrame = 0;
          waveBars.fill(0);
          waveSmooth = 0;
          waveFade = 0;
          wave.removeAttribute("d");
          waves.setAttribute("aria-valuenow", "0");
          stage.style.removeProperty("--inlet-energy");
        }
        return;
      }
      const clamped = clamp(level, 0, 100);
      waves.setAttribute("aria-valuenow", String(Math.round(clamped)));
      if (reduced.matches) {
        waveActive = true;
        if (scene !== "voice") return;
        const h = 2 + Math.round(clamped * .32);
        wave.setAttribute("d", `M0 ${-h}V${h}M6 ${-h / 2}V${h / 2}`);
        stage.style.setProperty("--inlet-energy", (clamped / 100).toFixed(3));
        return;
      }
      waveActive = true;
      waveTarget = clamped;
      if (!waveFrame) {
        lastWaveTick = 0;
        waveFrame = requestAnimationFrame(drawWaveFrame);
      }
    },
    mount(next: SVGSVGElement, preview: (key?: Button) => void) {
      hold = preview;
      model = createProjection(next);
      paint();
    },
    dispose() {
      cancelAnimationFrame(cameraFrame);
      cancelAnimationFrame(waveFrame);
      clearTimeout(holdTimer);
      clearTimeout(settleDevice);
      listeners.abort();
    },
  };
}

export type RemoteView = ReturnType<typeof setupView>;
