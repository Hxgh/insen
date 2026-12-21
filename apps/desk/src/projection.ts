// Five units per mm. Extrude a rounded cross-section along the remote's Y axis.
// Housing and charger share a camera. SVG controls remain the hit targets.
const ns = "http://www.w3.org/2000/svg";
const camera = 2100;

function section(width: number, depth: number, radius: number, steps: number) {
  const rim = [];
  for (let corner = 0; corner < 4; corner++) {
    const cx = (corner < 2 ? 1 : -1) * (width / 2 - radius);
    const cz = (corner === 0 || corner === 3 ? 1 : -1) * (depth / 2 - radius);
    for (let i = 0; i <= steps; i++) {
      const angle = (1 - corner - i / steps) * Math.PI / 2;
      rim.push({ x: cx + radius * Math.cos(angle), z: cz + radius * Math.sin(angle) });
    }
  }
  return rim;
}

export type FrameMetrics = {
  x: number;
  y: number;
  shadowX: number;
  shadowScaleX: number;
  shadowScaleY: number;
  shadowOpacity: number;
};

let gradientSeq = 0;

export function createProjection(svg: SVGSVGElement) {
  const { width, height } = svg.viewBox.baseVal;
  const pro = svg.classList.contains("pro");
  // RC003: the official side view shows about 8.6 mm of shell, with a
  // shallow rise at each end of the back (8.9 mm overall).
  const depth = pro ? 43 : 67;
  const radius = pro ? 18 : 25;
  const half = height / 2;
  const parts = Array.from(svg.querySelectorAll<SVGGraphicsElement>(":scope > :is(g,.pad,.bridge)"), node => {
    const { a, e, f } = node.transform.baseVal.consolidate()!.matrix;
    return { node, x: e, y: f - half, scale: a };
  });

  // Dynamic specular sheen gradient sliding across the front/back panel as the handset turns.
  const sheenId = `insen-sheen-${++gradientSeq}`;
  const defs = document.createElementNS(ns, "defs");
  const sheenGrad = document.createElementNS(ns, "linearGradient");
  sheenGrad.setAttribute("id", sheenId);
  sheenGrad.setAttribute("x1", "0%");
  sheenGrad.setAttribute("y1", "0%");
  sheenGrad.setAttribute("x2", "100%");
  sheenGrad.setAttribute("y2", "100%");
  const stopData = pro
    ? [
        ["0%", "#ffffff", "0"],
        ["26%", "#ffffff", "0.02"],
        ["48%", "#ffffff", "0.21"],
        ["66%", "#ffffff", "0.03"],
        ["84%", "#000000", "0.04"],
        ["100%", "#000000", "0"],
      ]
    : [
        ["0%", "#ffffff", "0"],
        ["28%", "#ffffff", "0.02"],
        ["50%", "#ffffff", "0.10"],
        ["70%", "#ffffff", "0.01"],
        ["86%", "#000000", "0.05"],
        ["100%", "#000000", "0"],
      ];
  for (const [offset, color, opacity] of stopData) {
    const stop = document.createElementNS(ns, "stop");
    stop.setAttribute("offset", offset);
    stop.setAttribute("stop-color", color);
    stop.setAttribute("stop-opacity", opacity);
    sheenGrad.append(stop);
  }
  defs.append(sheenGrad);

  // RC003 top cap is a glossy dark mirror-like acrylic insert inside the silver shell rim.
  const topMirrorId = `insen-top-mirror-${++gradientSeq}`;
  const topMirrorGrad = document.createElementNS(ns, "linearGradient");
  topMirrorGrad.setAttribute("id", topMirrorId);
  topMirrorGrad.setAttribute("gradientUnits", "userSpaceOnUse");
  if (pro) {
    // Crisp horizon-like step transitioning into a softer falloff reads as flat smoked glass.
    for (const [offset, color] of [
      ["0%", "#07080a"],
      ["34%", "#0c0e12"],
      ["45%", "#14171d"],
      ["48%", "#5e646e"],
      ["52%", "#9ea4ae"],
      ["59%", "#6f7580"],
      ["72%", "#252930"],
      ["85%", "#0b0d11"],
      ["100%", "#1e2127"],
    ]) {
      const stop = document.createElementNS(ns, "stop");
      stop.setAttribute("offset", offset);
      stop.setAttribute("stop-color", color);
      topMirrorGrad.append(stop);
    }
    defs.append(topMirrorGrad);
  }
  svg.prepend(defs);

  const shell = document.createElementNS(ns, "g");
  shell.classList.add("shell");
  shell.setAttribute("aria-hidden", "true");
  defs.after(shell);

  const rim = section(width, depth, radius, 16);
  const topInsetRim = pro ? section(width - 8, depth - 8, radius - 4, 16) : [];
  const sides = rim.map(({ x, z }, i) => {
    const next = rim[(i + 1) % rim.length];
    const length = Math.hypot(next.x - x, next.z - z);
    const path = document.createElementNS(ns, "path");
    shell.append(path);
    return { path, nx: (z - next.z) / length, nz: (next.x - x) / length };
  });

  const sheen = document.createElementNS(ns, "path");
  sheen.classList.add("sheen");
  sheen.setAttribute("fill", `url(#${sheenId})`);
  shell.append(sheen);

  const end = document.createElementNS(ns, "path");
  end.setAttribute("class", "endplate");
  shell.append(end);

  const topMirror = document.createElementNS(ns, "path");
  if (pro) {
    topMirror.setAttribute("class", "top-mirror");
    topMirror.setAttribute("fill", `url(#${topMirrorId})`);
    shell.append(topMirror);
  }

  const port = document.createElementNS(ns, "g");
  const micX = pro ? -40 : 0;
  if (pro) {
    port.innerHTML = `
      <rect x="-21.5" y="-6.8" width="43" height="13.6" rx="6.8" fill="#121212" stroke="#8f8f8e" stroke-width="1"/>
      <rect x="-14" y="-1.4" width="28" height="2.8" rx="1.4" fill="#5e5e5d"/>`;
  }
  const halo = document.createElementNS(ns, "circle");
  halo.setAttribute("cx", String(micX));
  halo.setAttribute("r", "7.5");
  halo.classList.add("inlet-halo");
  port.append(halo);

  const mic = document.createElementNS(ns, "circle");
  mic.setAttribute("cx", String(micX));
  mic.setAttribute("r", "2.6");
  mic.classList.add("inlet");
  port.append(mic);
  shell.append(port);

  const lead = document.createElementNS(ns, "g");
  const grip = section(51, 23, 9, 4);
  const plugWalls = pro
    ? grip.map(({ x, z }, i) => {
        const next = grip[(i + 1) % grip.length];
        const length = Math.hypot(next.x - x, next.z - z);
        const path = document.createElementNS(ns, "path");
        path.setAttribute("stroke-width", "0.75");
        return { path, nx: (z - next.z) / length, nz: (next.x - x) / length };
      })
    : [];
  const plug = document.createElementNS(ns, "g");
  const cap = document.createElementNS(ns, "path");
  const sleeve = document.createElementNS(ns, "path");
  const cord = document.createElementNS(ns, "path");
  if (pro) {
    lead.classList.add("cable");
    plug.classList.add("plug-body");
    for (const { path } of plugWalls) plug.append(path);
    cap.setAttribute("fill", "#c6c6c5");
    cap.setAttribute("stroke", "#a2a2a0");
    cap.setAttribute("stroke-width", ".7");
    sleeve.setAttribute("stroke", "#d0d0cf");
    cord.setAttribute("stroke", "#b8b8b7");
    lead.append(plug, cap, cord, sleeve);
    shell.append(lead);
  }

  // End offsets follow Xiaomi's side view; lateral insets are approximate.
  const feet = document.createElementNS(ns, "g");
  const supports = pro ? [[-58, 30], [58, 30], [-58, height - 24], [58, height - 24]].map(([x, y]) => {
    const dot = document.createElementNS(ns, "circle");
    dot.setAttribute("r", "2.7");
    feet.append(dot);
    return { x, y: y - half, dot };
  }) : [];
  if (pro) {
    feet.classList.add("feet");
    shell.prepend(feet);
  }

  const faceInset = radius * 0.96;

  function draw(yaw: number, pitch: number, roll: number, span: number, offset = 0, sway = 0): FrameMetrics {
    const m = new DOMMatrix().rotate(0, 0, roll).rotate(pitch, 0, 0).rotate(0, yaw, 0);
    function project(x: number, y: number, z: number) {
      const k = camera / (camera - m.m13 * x - m.m23 * y - m.m33 * z);
      return [(m.m11 * x + m.m21 * y + m.m31 * z) * k,
        (m.m12 * x + m.m22 * y + m.m32 * z) * k + half];
    }
    // Perspective basis at each key's center. The whole D-pad shares one plane.
    function plane(x: number, y: number, z: number, size: number, bottom = false) {
      const [u, v] = project(x, y, z);
      const [a, b] = project(x + size, y, z);
      const [c, d] = bottom ? project(x, y, z - size) : project(x, y + size, z);
      return `matrix(${a-u} ${b-v} ${c-u} ${d-v} ${u} ${v})`;
    }
    const top = rim.map(({ x, z }) => project(x, -half, z));
    const base = rim.map(({ x, z }) => project(x, half, z));
    // Keep the projected silhouette centered, including the nearer endplate.
    const points = top.concat(base);
    const xs = points.map(p => p[0]), ys = points.map(p => p[1]);
    const left = Math.min(...xs), right = Math.max(...xs);
    const up = Math.min(...ys), down = Math.max(...ys);
    // Reserve room for the waveform in the same frame as the camera move.
    const size = Math.max(height * .91, (down - up + 6) / (1 - 2 * offset), (right - left + 4) / span);
    svg.setAttribute("viewBox", `${(left+right-width)/2} ${(up+down-size)/2 + size * offset} ${width} ${size}`);

    // Blinn-Phong diffuse + specular rim shading for milled aluminum (RC003) & matte shell (RC001).
    const shadeSurface = (nx: number, ny: number, nz: number) => {
      const diff = -0.42 * nx - 0.48 * ny + 0.77 * nz;
      const halfDot = Math.max(0, -0.23 * nx - 0.26 * ny + 0.94 * nz);
      const spec = pro ? Math.pow(halfDot, 10) * 0.19 : Math.pow(halfDot, 7) * 0.10;
      const bounce = Math.max(0, 0.35 * ny - 0.18 * nx) * 0.14;
      const total = Math.max(-0.85, Math.min(1.12, diff + spec + bounce));
      const luma = Math.round(Math.max(60, Math.min(240, 130 + total * 80)));
      return pro ? `rgb(${luma + 2} ${luma + 1} ${luma})`
        : `color-mix(in srgb, var(--remote-body) ${Math.round(luma / 2.1)}%, #000)`;
    };

    for (const [i, { path, nx, nz }] of sides.entries()) {
      const j = (i + 1) % rim.length;
      const [x, y] = top[i];
      const [a, b] = top[j];
      const [c, d] = base[i];
      if ((a - x) * (d - y) <= (b - y) * (c - x)) {
        path.removeAttribute("d");
        continue;
      }
      const wnx = nx * m.m11 + nz * m.m31;
      const wny = nx * m.m12 + nz * m.m32;
      const wnz = nx * m.m13 + nz * m.m33;
      const color = shadeSurface(wnx, wny, wnz);
      path.setAttribute("d", `M${top[i]}L${top[j]} ${base[j]} ${base[i]}Z`);
      path.setAttribute("fill", color);
      path.setAttribute("stroke", color);
    }

    const front = m.m33 * camera > depth / 2;
    const back = m.m33 * camera < -depth / 2;
    if (front || back) {
      const zPlane = front ? depth / 2 : -depth / 2;
      const fw = width / 2 - faceInset;
      const fh = half - 2;
      const p0 = project(-fw, -fh, zPlane);
      const p1 = project(fw, -fh, zPlane);
      const p2 = project(fw, fh, zPlane);
      const p3 = project(-fw, fh, zPlane);
      sheen.setAttribute("d", `M${p0}L${p1} ${p2} ${p3}Z`);
      // Slide highlight smoothly across the face with yaw & pitch.
      const shiftX = Math.max(-35, Math.min(35, m.m31 * 48));
      const shiftY = Math.max(-35, Math.min(35, m.m32 * 48));
      sheenGrad.setAttribute("x1", `${5 + shiftX}%`);
      sheenGrad.setAttribute("y1", `${-5 + shiftY}%`);
      sheenGrad.setAttribute("x2", `${95 + shiftX}%`);
      sheenGrad.setAttribute("y2", `${105 + shiftY}%`);
    } else {
      sheen.removeAttribute("d");
    }

    const bottom = m.m23 * camera > half;
    const topEnd = m.m23 * camera < -half;
    if (bottom || topEnd) {
      const sign = bottom ? 1 : -1;
      const endLight = (-0.42 * m.m21 - 0.48 * m.m22 + 0.77 * m.m23) * sign;
      if (pro && topEnd) {
        const luma = Math.round(Math.max(158, Math.min(222, 188 + endLight * 36)));
        end.setAttribute("fill", `rgb(${luma + 1} ${luma} ${luma - 1})`);
        const edge = Math.min(242, luma + 18);
        end.setAttribute("stroke", `rgb(${edge} ${edge} ${edge})`);
        const insetTop = topInsetRim.map(({ x, z }) => project(x, -half, z));
        topMirror.setAttribute("d", "M" + insetTop.join("L") + "Z");
        const shift = m.m13 * 46 + m.m21 * 26;
        const depthShift = (m.m23 + 0.45) * 18;
        const g0 = project(-width * 0.45 + shift, -half, -depth * 0.65 + depthShift);
        const g1 = project(width * 0.45 + shift, -half, depth * 0.65 + depthShift);
        topMirrorGrad.setAttribute("x1", String(g0[0]));
        topMirrorGrad.setAttribute("y1", String(g0[1]));
        topMirrorGrad.setAttribute("x2", String(g1[0]));
        topMirrorGrad.setAttribute("y2", String(g1[1]));
      } else if (pro) {
        const luma = Math.round(Math.max(88, Math.min(208, 144 + endLight * 54)));
        end.setAttribute("fill", `rgb(${luma + 1} ${luma} ${luma - 1})`);
        const edge = Math.min(235, luma + 28);
        end.setAttribute("stroke", `rgb(${edge} ${edge} ${edge})`);
        topMirror.removeAttribute("d");
      } else {
        const luma = Math.round(Math.max(44, Math.min(110, 68 + endLight * 34)));
        end.setAttribute("fill", `rgb(${luma} ${luma} ${luma})`);
        end.setAttribute("stroke", `rgb(${luma + 34} ${luma + 34} ${luma + 34})`);
      }
      end.setAttribute("d", "M" + (bottom ? base : top).join("L") + "Z");
    } else {
      end.removeAttribute("d");
      if (pro) topMirror.removeAttribute("d");
    }

    port.setAttribute("transform", bottom ? plane(0, half, 0, 1, true) : "scale(0)");
    if (pro) {
      // Both ends of the grip are perpendicular to the socket axis. Drawing
      // each visible wall with smooth directional shading keeps the plug solid
      // and flush at every angle without interior seam lines.
      const start = grip.map(({ x, z }) => project(x, half, z));
      const tip = grip.map(({ x, z }) => project(x, half + 54, z));
      for (let i = 0; i < plugWalls.length; i++) {
        const j = (i + 1) % grip.length;
        const { path, nx, nz } = plugWalls[i];
        const [x, y] = start[i], [a, b] = start[j], [c, d] = tip[i];
        if ((a - x) * (d - y) <= (b - y) * (c - x)) {
          path.removeAttribute("d");
          continue;
        }
        const wnx = nx * m.m11 + nz * m.m31;
        const wny = nx * m.m12 + nz * m.m32;
        const wnz = nx * m.m13 + nz * m.m33;
        const l = -0.42 * wnx - 0.48 * wny + 0.77 * wnz;
        const shade = Math.round(Math.max(182, Math.min(244, 214 + l * 32)));
        const col = `rgb(${shade} ${shade} ${shade - 1})`;
        path.setAttribute("d", `M${start[i]}L${start[j]} ${tip[j]} ${tip[i]}Z`);
        path.setAttribute("fill", col);
        path.setAttribute("stroke", col);
      }

      const capShade = Math.round(Math.max(176, Math.min(222, 198 + m.m23 * 22)));
      cap.setAttribute("fill", `rgb(${capShade} ${capShade} ${capShade - 1})`);
      cap.setAttribute("d", m.m23 * camera > half + 54 ? "M" + tip.join("L") + "Z" : "");

      // Leave along the axis, then hang vertically in screen space with subtle inertial sway.
      const neck = project(0, half + 54, 0);
      const [x, y] = project(0, half + 74, 0);
      const dx = x - neck[0], dy = y - neck[1];
      const scale = camera / (camera - m.m23 * (half + 74));
      const bendX = x + dx * 4 + sway;
      sleeve.setAttribute("d", `M${neck}L${x} ${y}`);
      sleeve.setAttribute("stroke-width", String(18 * scale));
      cord.setAttribute("d", `M${x} ${y}Q${bendX} ${y + dy * 4} ${bendX + sway * 0.45} ${y + 170}v800`);
      cord.setAttribute("stroke-width", String(12 * scale));
      if (bottom && lead !== port.nextSibling) port.after(lead);
      if (!bottom && lead !== shell.firstChild) shell.prepend(lead);
      if (bottom && lead.firstChild !== plug) lead.append(plug, cap, cord, sleeve);
      if (!bottom && lead.firstChild !== cord) lead.append(cord, sleeve, plug, cap);
    }

    const [mx] = project(micX, half, 0);
    const bodySpanX = Math.max(0.28, Math.min(1.15, (right - left) / (width * 1.15)));
    const tiltFactor = 1 - Math.min(0.45, Math.abs(pitch) / 110);
    const metrics: FrameMetrics = {
      x: (mx - (right + left) / 2) / size,
      y: .5 - offset + (down - up) / (2 * size),
      shadowX: Math.max(-18, Math.min(18, m.m13 * 16)),
      shadowScaleX: bodySpanX * (0.94 + Math.abs(roll) / 140),
      shadowScaleY: Math.max(0.55, tiltFactor),
      shadowOpacity: Math.max(0.22, 1 - offset * 5.2 - Math.abs(pitch) / 160),
    };

    svg.classList.toggle("reverse", !front);
    if (pro) {
      // At grazing angles the case occludes all but the tips of the feet.
      if (back && feet !== shell.lastChild) shell.append(feet);
      if (!back && feet !== sides[0].path.previousSibling) sides[0].path.before(feet);
      for (const { x, y, dot } of supports) {
        const [cx, cy] = project(x, y, -depth / 2 + 1.5);
        dot.setAttribute("cx", String(cx));
        dot.setAttribute("cy", String(cy));
      }
    }
    if (!front) return metrics;
    for (const { node, x, y, scale } of parts) {
      node.setAttribute("transform", plane(x, y, depth / 2, scale));
    }
    // Project the key travel into face coordinates; cap and legend move as one.
    const lift = 4 / Math.max(.24, m.m33);
    svg.style.setProperty("--lift-x", -lift * m.m13 + "px");
    svg.style.setProperty("--lift-y", -lift * m.m23 + "px");
    return metrics;
  }

  function focus(key: string) {
    const part = parts.find(p => p.node.dataset.key === key)!;
    const angle = Number(part.node.dataset.angle) * Math.PI / 180;
    const r = part.node.classList.contains("direction") ? 55 : 0;
    return { x: (part.x + r * Math.sin(angle)) / 55, y: (part.y - r * Math.cos(angle)) / half };
  }
  return { draw, focus };
}
