import "./styles/remote.css";

export const labels = {
  power: "电源", voice: "语音", back: "返回", home: "主页", menu: "菜单", tv: "电视",
  up: "向上", down: "向下", left: "向左", right: "向右", ok: "确定",
  volumeUp: "音量加", volumeDown: "音量减",
};
export type Button = keyof typeof labels;

// RC003: 35 × 138 mm, five units per mm. Positions are measured from
// the centerline and top edge of the front view, not the perspective shots.
function draw(container: HTMLElement, pro: boolean) {
  const [w, h, top, side, ring, row, column, pitch] = pro
    ? [175, 690, 46, 45, 156, 264, 36.5, 66]
    : [179, 688, 45, 42.5, 151, 254, 35, 64];
  const topRadius = pro ? 19 : 21;
  const disc = (r: number) => `M0 -${r}a${r} ${r} 0 1 1 0 ${2*r}a${r} ${r} 0 1 1 0 -${2*r}Z`;
  const key = (name: Button, x: number, y: number, outline: string, symbol = "",
    style = "round", angle = 0) => `
    <g data-key="${name}" data-angle="${angle}"
       role="button" tabindex="0" aria-controls="editor" aria-label="${labels[name]}键"
       transform="translate(${x} ${y})" class="${style}">
      <title>${labels[name]}键</title>
      ${style === "top" ? '<circle r="29" fill="transparent"/>' : ""}
      ${style === "round" || style === "top" ? `<path class="seat" d="${outline}"/>` : ""}
      <g class="plunger">
        <g transform="rotate(${angle})">
          <path class="cap" d="${outline}"/>
          ${pro && style === "rocker" ? '<circle class="end" r="26.5"/>' : ""}
          <path class="legend" d="${symbol}"/>
          <path class="feedback" aria-hidden="true" d="${outline}"/>
          <path class="locator" aria-hidden="true" d="${outline}"/>
        </g>
      </g>
    </g>`;
  const direction = (name: Button, angle: number) =>
    key(name, 0, ring, pro ? "M-51-51A72.12 72.12 0 0 1 51-51L27-27A38.18 38.18 0 0 0-27-27Z"
        : "M-50-50A70.71 70.71 0 0 1 50-50L26-26A36.77 36.77 0 0 0-26-26Z",
        pro ? "M0-65v2" : "M0-54h.1", "direction", angle);
  const topKey = disc(topRadius);
  const mic = pro
    ? "M-3.8-3.5a3.8 3.8 0 1 1 7.6 0v4a3.8 3.8 0 1 1-7.6 0ZM-7 0v.5a7 7 0 0 0 14 0V0"
    : "M-3.5 -5a3.5 3.5 0 0 1 7 0v4a3.5 3.5 0 0 1 -7 0ZM-7 -1a7 7 0 0 0 14 0M0 6v2.5";
  container.innerHTML = `
    <svg class="handset ${pro ? "pro" : ""}" viewBox="${-w/2} 0 ${w} ${h}"
         role="group" aria-label="遥控器按键">
      ${key("power", -side, top, topKey, "M0-8v7M-5-5a7 7 0 1 0 10 0", "top")}
      ${key("voice", side, top, topKey, mic, "top")}
      <circle class="pad" transform="translate(0 ${ring})" r="${pro ? 72 : 70.5}"/>
      ${direction("up", 0)}${direction("left", -90)}${direction("right", 90)}${direction("down", 180)}
      ${key("ok", 0, ring, disc(pro ? 38 : 35), "", "center")}
      ${key("back", -column, row, disc(28), "M3-6.5l-7 6.5 7 6.5")}
      ${pro ? `<rect class="bridge" transform="translate(${column} ${row})" x="-28" y="-28" width="56" height="${pitch+56}" rx="28"/>` : ""}
      ${key("volumeUp", column, row, `M-28 ${pitch/2}V0a28 28 0 0 1 56 0V${pitch/2}Z`, "M-6 0H6M0-6V6", "rocker")}
      ${key("home", -column, row+pitch, disc(28), "M-5.5 6V-2L0-6.5 5.5-2V6Z")}
      ${key("volumeDown", column, row+pitch, `M-28 -${pitch/2}V0a28 28 0 0 0 56 0V-${pitch/2}Z`, "M-6 0H6", "rocker")}
      ${key("menu", -column, row+pitch*2, disc(28), "M-6-5H6M-6 0H6M-6 5H6")}
      ${key("tv", column, row+pitch*2, disc(28), "M-5-8H5q3.5 0 3.5 3.5v9Q8.5 8 5 8H-5q-3.5 0-3.5-3.5v-9Q-8.5-8-5-8ZM-5-2.5h4m-2 0v5M.5-2.5l2.3 5 2.3-5")}
      <g class="nfc" transform="${pro ? 'translate(0 518) scale(.86)' : 'translate(0 490)'}">
        <title>NFC</title>
        <rect x="-8" y="-8" width="16" height="16" rx="2"/>
        <path d="M-2 8Q-4 7-4 5V-5L1 0M2-8Q4-7 4-5V5L-1 0"/>
      </g>
      <g class="wordmark" aria-hidden="true" transform="${pro ? 'translate(-29 632) scale(.69)' : 'translate(-42 628)'}">
        <title>xiaomi</title>
        <path d="M1 0l10 12M11 0 1 12M17 0v12M34 12H27a3 3 0 0 1 0-6h7M25 0h5q4 0 4 4v8
                 M45 0h2q5 0 5 5v2q0 5-5 5h-2q-5 0-5-5V5q0-5 5-5Z
                 M58 12V0h13q5 0 5 5v7M67 0v12M83 0v12"/>
      </g>
    </svg>`;
}

// The pad has no printed arrow or OK label; use its four directions and center.
export function keyIcon(key: Button) {
  const face = document.querySelector<SVGGElement>(`#remote [data-key="${key}"]`)!;
  const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  svg.classList.add("symbol");
  svg.setAttribute("viewBox", "-11 -11 22 22");
  svg.setAttribute("aria-hidden", "true");
  const mark = face.querySelector("path.legend")!.cloneNode() as SVGPathElement;
  if (face.classList.contains("direction") || key === "ok") {
    const pad = document.createElementNS(svg.namespaceURI, "circle");
    pad.setAttribute("r", "8");
    pad.setAttribute("opacity", ".32");
    pad.setAttribute("stroke-width", "1.25");
    svg.append(pad);
  }
  if (face.classList.contains("direction")) {
    mark.setAttribute("d", "M-5.65-5.65A8 8 0 0 1 5.65-5.65");
    mark.setAttribute("stroke-width", "2.8");
    mark.setAttribute("transform", `rotate(${face.dataset.angle})`);
  } else if (key === "ok") mark.setAttribute("d", "M0-3a3 3 0 1 1 0 6 3 3 0 1 1 0-6Z");
  svg.append(mark);
  return svg;
}

export function mountRemote(container: HTMLElement, onSelect: (key: Button, keyboard: boolean) => void,
  highlight: (key: Button, event: Event) => void, onDraw: (svg: SVGSVGElement) => void) {
  let pro: boolean | undefined;
  let keys: NodeListOf<SVGGElement>;
  return (model: string | null, selected: Button | undefined, preview: Button | undefined, down: (key: Button) => boolean) => {
    if (pro !== (model === "RC003")) {
      pro = model === "RC003";
      draw(container, pro);
      onDraw(container.querySelector("svg")!);
      keys = container.querySelectorAll<SVGGElement>("[data-key]");
      keys.forEach(key => {
        const name = key.dataset.key as Button;
        key.addEventListener("click", event => onSelect(name, event.detail === 0));
        key.onpointerenter = key.onpointerleave = key.onfocus = key.onblur = event => highlight(name, event);
        key.addEventListener("keydown", event => {
          if (event.key !== "Enter" && event.key !== " ") return;
          event.preventDefault();
          if (!event.repeat) onSelect(name, true);
        });
      });
    }
    keys.forEach(key => {
      const name = key.dataset.key as Button;
      const current = String(name === selected);
      if (key.getAttribute("aria-expanded") !== current) key.setAttribute("aria-expanded", current);
      key.classList.toggle("preview", name === preview);
      key.classList.toggle("down", down(name));
    });
  };
}
