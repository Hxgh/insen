import "./styles/remote.css";

export const labels = {
  power: "电源", voice: "语音", up: "上", left: "左", ok: "确定",
  right: "右", down: "下", back: "返回", volumeUp: "音量加",
  home: "主页", volumeDown: "音量减", menu: "菜单", tv: "电视",
};
export type Button = keyof typeof labels;

// Body bounds exclude the transparent photo margins. Key centers use the
// centerline as x=0 and the top edge as y=0 in the same coordinate system.
function draw(container: HTMLElement, pro: boolean) {
  const [w, h, top, side, ring, row] = pro
    ? [168, 692, 40, 44.5, 144, 249]
    : [179, 688, 45, 42.5, 151, 254];
  const topRadius = pro ? 19 : 21;
  const disc = (r: number) => `M0 -${r}a${r} ${r} 0 1 1 0 ${2*r}a${r} ${r} 0 1 1 0 -${2*r}Z`;
  const key = (name: Button, x: number, y: number, outline: string, symbol = "",
    style = "round", angle = 0) => `
    <g data-key="${name}" role="button" tabindex="0" aria-label="${labels[name]}键"
       transform="translate(${x} ${y}) rotate(${angle})" class="${style}">
      <title>${labels[name]}键</title>
      ${style === "top" ? '<circle r="29" fill="transparent"/>' : ""}
      <path class="cap" d="${outline}"/>
      <path class="legend" d="${symbol}"/>
      <path class="indicator" aria-hidden="true" d="${
        style === "direction" ? "M-32 -68 A75 75 0 0 1 32 -68" :
        style === "rocker" ? (name === "volumeUp" ? "M32 20V0A32 32 0 0 0 0-32" : "M32-20V0A32 32 0 0 1 0 32") :
        style === "top" ? disc(topRadius + 5) : style === "center" ? disc(30) : disc(32)
      }"/>
    </g>`;
  const direction = (name: Button, angle: number) =>
    key(name, 0, ring, "M-50-50A70.71 70.71 0 0 1 50-50L26-26A36.77 36.77 0 0 0-26-26Z",
        pro ? "" : "M0-54h.1", "direction", angle);
  const topKey = disc(topRadius);
  const mic = pro
    ? "M0 -8a5 5 0 1 1 0 10a5 5 0 1 1 0 -10M-8 -2a8 8 0 0 0 16 0M0 6v3"
    : "M-3.5 -5a3.5 3.5 0 0 1 7 0v4a3.5 3.5 0 0 1 -7 0ZM-7 -1a7 7 0 0 0 14 0M0 6v2.5";
  container.innerHTML = `
    <svg class="handset ${pro ? "pro" : ""}" viewBox="${-w/2} 0 ${w} ${h}"
         role="group" aria-label="遥控器按键">
      <rect class="body" x="${1-w/2}" y="1" width="${w-2}" height="${h-2}" rx="19" ry="${pro ? 8 : 5}"/>
      ${key("power", -side, top, topKey, "M0-8v7M-5-5a7 7 0 1 0 10 0", "top")}
      ${key("voice", side, top, topKey, mic, "top")}
      <circle class="pad" cy="${ring}" r="70.5"/>
      ${direction("up", 0)}${direction("left", -90)}${direction("right", 90)}${direction("down", 180)}
      ${key("ok", 0, ring, disc(35), "", "center")}
      ${key("back", -35, row, disc(28), "M3-7l-8 7 8 7")}
      ${key("volumeUp", 35, row, "M-28 32V0a28 28 0 0 1 56 0V32Z", "M-8 0H8M0-8V8", "rocker")}
      ${key("home", -35, row+64, disc(28), "M-6 7V-1L0-7l6 6v8Z")}
      ${key("volumeDown", 35, row+64, "M-28-32V0a28 28 0 0 0 56 0V-32Z", "M-8 0H8", "rocker")}
      ${key("menu", -35, row+128, disc(28), "M-8-6H8M-8 0H8M-8 6H8")}
      ${key("tv", 35, row+128, disc(28), "M-6-8H6q4 0 4 4v8q0 4-4 4H-6q-4 0-4-4v-8q0-4 4-4ZM-6-3h5m-2.5 0v6M1-3l2.5 6L6-3")}
      <g class="nfc" transform="translate(0 490)">
        <title>NFC</title>
        <rect x="-8" y="-8" width="16" height="16" rx="2"/>
        <path d="M-2 8Q-4 7-4 5V-5L1 0M2-8Q4-7 4-5V5L-1 0"/>
      </g>
      <g class="wordmark" aria-hidden="true" transform="translate(-42 ${h-60})">
        <title>xiaomi</title>
        <path d="M1 0l10 12M11 0 1 12M17 0v12M34 12H27a3 3 0 0 1 0-6h7M25 0h5q4 0 4 4v8
                 M45 0h2q5 0 5 5v2q0 5-5 5h-2q-5 0-5-5V5q0-5 5-5Z
                 M58 12V0h13q5 0 5 5v7M67 0v12M83 0v12"/>
      </g>
    </svg>`;
}

export function mountRemote(container: HTMLElement, onSelect: (key: Button) => void, highlight: (key?: Button) => void) {
  let pro: boolean | undefined;
  let keys: NodeListOf<SVGGElement>;
  return (model: string | null, selected: Button | undefined, pressed: boolean) => {
    if (pro !== (model === "RC003")) {
      pro = model === "RC003";
      draw(container, pro);
      keys = container.querySelectorAll<SVGGElement>("[data-key]");
      keys.forEach(key => {
        const select = () => onSelect(key.dataset.key as Button);
        key.addEventListener("click", select);
        key.onpointerenter = key.onfocus = () => highlight(key.dataset.key as Button);
        key.onpointerleave = key.onblur = () => highlight();
        key.addEventListener("keydown", event => {
          if (event.key !== "Enter" && event.key !== " ") return;
          event.preventDefault();
          if (!event.repeat) select();
        });
      });
    }
    keys.forEach(key => {
      const name = key.dataset.key as Button;
      key.setAttribute("aria-pressed", String(name === selected));
      key.classList.toggle("down", pressed && name === selected);
    });
  };
}
