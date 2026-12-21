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
  const shell = document.createElementNS(ns, "g");
  shell.classList.add("shell");
  shell.setAttribute("aria-hidden", "true");
  svg.prepend(shell);
  const rim = section(width, depth, radius, 10);
  const sides = rim.map(({ x, z }, i) => {
    const next = rim[(i + 1) % rim.length];
    const length = Math.hypot(next.x - x, next.z - z);
    const path = document.createElementNS(ns, "path");
    shell.append(path);
    return { path, nx: (z - next.z) / length, nz: (next.x - x) / length };
  });
  const end = document.createElementNS(ns, "path");
  end.setAttribute("class", "endplate");
  shell.append(end);
  const port = document.createElementNS(ns, "g");
  const micX = pro ? -40 : 0;
  if (pro) {
    port.innerHTML = `
      <rect x="-21" y="-6.5" width="42" height="13" rx="6.5" fill="#131313" stroke="#797979" stroke-width=".9"/>
      <rect x="-14" y="-1.3" width="28" height="2.6" rx="1.3" fill="#545454"/>`;
  }
  const mic = document.createElementNS(ns, "circle");
  mic.setAttribute("cx", String(micX));
  mic.setAttribute("r", "2.6");
  mic.classList.add("inlet");
  port.append(mic);
  shell.append(port);

  const lead = document.createElementNS(ns, "g");
  const grip = section(51, 23, 9, 4);
  const plug = document.createElementNS(ns, "path");
  const cap = document.createElementNS(ns, "path");
  const sleeve = document.createElementNS(ns, "path");
  const cord = document.createElementNS(ns, "path");
  if (pro) {
    lead.classList.add("cable");
    plug.classList.add("plug-body");
    plug.setAttribute("fill", "#dededd");
    cap.setAttribute("fill", "#bdbdbc");
    sleeve.setAttribute("stroke", "#cececd");
    cord.setAttribute("stroke", "#b5b5b4");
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

  function draw(yaw: number, pitch: number, roll: number, span: number, offset = 0) {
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
    const surfaceColor = (light: number) => {
      const luma = Math.round(128 + light * 84);
      return pro ? `rgb(${luma + 2} ${luma + 1} ${luma})`
        : `color-mix(in srgb, var(--remote-body) ${Math.round(luma / 2.12)}%, #000)`;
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
      const light = -.42 * (nx * m.m11 + nz * m.m31) - .48 * (nx * m.m12 + nz * m.m32)
        + .77 * (nx * m.m13 + nz * m.m33);
      const color = surfaceColor(light);
      path.setAttribute("d", `M${top[i]}L${top[j]} ${base[j]} ${base[i]}Z`);
      path.setAttribute("fill", color);
      path.setAttribute("stroke", color);
    }
    const bottom = m.m23 * camera > half;
    if (bottom || m.m23 * camera < -half) {
      end.setAttribute("d", "M" + (bottom ? base : top).join("L") + "Z");
    } else end.removeAttribute("d");
    port.setAttribute("transform", bottom ? plane(0, half, 0, 1, true) : "scale(0)");
    if (pro) {
      // Both ends of the grip are perpendicular to the socket axis. Drawing
      // only the visible walls keeps the plug flush even at grazing angles.
      const start = grip.map(({ x, z }) => project(x, half, z));
      const tip = grip.map(({ x, z }) => project(x, half + 54, z));
      let walls = "";
      for (let i = 0; i < grip.length; i++) {
        const j = (i + 1) % grip.length;
        const [x, y] = start[i], [a, b] = start[j], [c, d] = tip[i];
        if ((a - x) * (d - y) > (b - y) * (c - x)) {
          walls += `M${start[i]}L${start[j]} ${tip[j]} ${tip[i]}Z`;
        }
      }
      plug.setAttribute("d", walls);
      cap.setAttribute("d", m.m23 * camera > half + 54 ? "M" + tip.join("L") + "Z" : "");
      // Leave along the axis, then hang vertically in screen space.
      const neck = project(0, half + 54, 0);
      const [x, y] = project(0, half + 74, 0);
      const dx = x - neck[0], dy = y - neck[1];
      const scale = camera / (camera - m.m23 * (half + 74));
      sleeve.setAttribute("d", `M${neck}L${x} ${y}`);
      sleeve.setAttribute("stroke-width", String(18 * scale));
      cord.setAttribute("d", `M${x} ${y}Q${x + dx * 4} ${y + dy * 4} ${x + dx * 4} ${y + 170}v800`);
      cord.setAttribute("stroke-width", String(12 * scale));
      if (bottom && lead !== port.nextSibling) port.after(lead);
      if (!bottom && lead !== shell.firstChild) shell.prepend(lead);
      if (bottom && lead.firstChild !== plug) lead.append(plug, cap, cord, sleeve);
      if (!bottom && lead.firstChild !== cord) lead.append(cord, sleeve, plug, cap);
    }
    const [mx] = project(micX, half, 0);
    const inlet = { x: (mx - (right + left) / 2) / size, y: .5 - offset + (down - up) / (2 * size) };

    const front = m.m33 * camera > depth / 2;
    svg.classList.toggle("reverse", !front);
    if (pro) {
      const back = m.m33 * camera < -depth / 2;
      // At grazing angles the case occludes all but the tips of the feet.
      if (back && feet !== shell.lastChild) shell.append(feet);
      if (!back && feet !== sides[0].path.previousSibling) sides[0].path.before(feet);
      for (const { x, y, dot } of supports) {
        const [cx, cy] = project(x, y, -depth / 2 + 1.5);
        dot.setAttribute("cx", String(cx));
        dot.setAttribute("cy", String(cy));
      }
    }
    if (!front) return inlet;
    for (const { node, x, y, scale } of parts) {
      node.setAttribute("transform", plane(x, y, depth / 2, scale));
    }
    // Project the key travel into face coordinates; cap and legend move as one.
    const lift = 4 / Math.max(.24, m.m33);
    svg.style.setProperty("--lift-x", -lift * m.m13 + "px");
    svg.style.setProperty("--lift-y", -lift * m.m23 + "px");
    return inlet;
  }

  function focus(key: string) {
    const part = parts.find(p => p.node.dataset.key === key)!;
    const angle = Number(part.node.dataset.angle) * Math.PI / 180;
    const r = part.node.classList.contains("direction") ? 55 : 0;
    return { x: (part.x + r * Math.sin(angle)) / 55, y: (part.y - r * Math.cos(angle)) / half };
  }
  return { draw, focus };
}
