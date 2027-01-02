import { onHelloEvent } from "./ipc";
import type { AtomicAction, RouteName } from "./types";

const SVGNS = "http://www.w3.org/2000/svg";
const svg = document.getElementById("overlay-svg") as unknown as SVGSVGElement;
const toasts = document.getElementById("toasts") as HTMLElement;
let lastPoint: [number, number] | null = null;

function el<K extends keyof SVGElementTagNameMap>(
  tag: K,
  attrs: Record<string, string | number>,
): SVGElementTagNameMap[K] {
  const node = document.createElementNS(SVGNS, tag);
  for (const [k, v] of Object.entries(attrs)) node.setAttribute(k, String(v));
  return node;
}

function px(point: [number, number]): [number, number] {
  return [point[0] * window.innerWidth, point[1] * window.innerHeight];
}

function fadeRemove(node: HTMLElement | SVGElement, ms: number): void {
  window.setTimeout(() => node.remove(), ms);
}

function drawGlideArrow(from: [number, number], to: [number, number]): void {
  const [x1, y1] = px(from);
  const [x2, y2] = px(to);
  const g = el("g", { class: "glide-arrow" });
  const line = el("line", {
    x1, y1, x2, y2, stroke: "#ffffff", "stroke-width": 2,
    "stroke-dasharray": "5 4", opacity: 0.8,
  });
  const head = el("circle", { cx: x2, cy: y2, r: 5, fill: "#ffffff" });
  g.append(line, head);
  svg.append(g);
  fadeRemove(g, 550);
}

function drawReticle(point: [number, number], kind: string, route: RouteName): void {
  const [x, y] = px(point);
  const color = route === "native" ? "#F59E0B" : "#22C55E";
  const g = el("g", { style: `transform-origin: ${x}px ${y}px; animation: reticleExpand 550ms ease-out forwards;` });
  const outer = el("circle", {
    cx: x, cy: y, r: 22, fill: "none", stroke: color, "stroke-width": 3, opacity: 0.95,
    ...(kind === "right_click"
      ? { "stroke-dasharray": "10 6" }
      : {}),
  });
  g.append(outer);
  if (kind === "double_click") {
    g.append(el("circle", { cx: x, cy: y, r: 12, fill: "none", stroke: color, "stroke-width": 2, opacity: 0.9 }));
  }
  g.append(el("circle", { cx: x, cy: y, r: 3, fill: color }));
  svg.append(g);
  fadeRemove(g, 550);
}

function drawDrag(from: [number, number], to: [number, number]): void {
  const [x1, y1] = px(from);
  const [x2, y2] = px(to);
  const angle = (Math.atan2(y2 - y1, x2 - x1) * 180) / Math.PI;
  const g = el("g", {});
  g.append(
    el("circle", { cx: x1, cy: y1, r: 5, fill: "#06B6D4" }),
    el("line", { x1, y1, x2, y2, stroke: "#06B6D4", "stroke-width": 2, "stroke-dasharray": "6 5" }),
    el("path", {
      d: `M ${x2} ${y2} l -12 -6 l 0 12 z`,
      fill: "#06B6D4", transform: `rotate(${angle} ${x2} ${y2})`,
    }),
  );
  svg.append(g);
  fadeRemove(g, 700);
}

function showToast(text: string, at?: [number, number] | null): void {
  const div = document.createElement("div");
  div.className = "toast";
  div.textContent = text;
  div.style.left = `${at ? px(at)[0] : window.innerWidth / 2}px`;
  div.style.top = `${at ? px(at)[1] : window.innerHeight / 2}px`;
  toasts.append(div);
  fadeRemove(div, 700);
}

function toastText(action: AtomicAction): string {
  switch (action.kind) {
    case "type": return `Type: "${action.text ?? ""}"`;
    case "hotkey": return (action.keys ?? []).join(" + ") || action.key || "Hotkey";
    case "key": return action.key ?? action.keys?.join(" + ") ?? "Key";
    case "scroll": return `Scroll ${action.direction === "up" ? "↑" : "↓"}`;
    default: return action.kind;
  }
}

function handleAction(action: AtomicAction, route: RouteName, fromX?: number | null, fromY?: number | null): void {
  const from: [number, number] | null =
    fromX != null && fromY != null ? [fromX, fromY] : lastPoint;
  const point = action.point ?? null;

  if (action.kind === "drag" && point && action.end_point) {
    drawDrag(point, action.end_point);
  } else if ((action.kind === "click" || action.kind === "double_click" || action.kind === "right_click") && point) {
    if (from && (from[0] !== point[0] || from[1] !== point[1])) drawGlideArrow(from, point);
    drawReticle(point, action.kind, route);
  } else if (["type", "hotkey", "key", "scroll"].includes(action.kind)) {
    showToast(toastText(action), point);
  }
  if (point) lastPoint = point;
}

onHelloEvent((ev) => {
  if (ev.type === "overlay_clear") {
    svg.replaceChildren();
    toasts.replaceChildren();
    lastPoint = null;
    return;
  }
  if (ev.type === "overlay_action") {
    handleAction(ev.action, ev.route, ev.from_x, ev.from_y);
  }
});