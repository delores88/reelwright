// Draws a title or text layer (0.5.3): the same picture is shown live over the player and burnt in
// by ffmpeg (as a full-frame transparent PNG), so what you see is what renders. Everything is sized
// from the frame's height, so a 720p preview and a 4K render look the same.
import type { UiLayer } from "../state/finish";

const FONT = '"Segoe UI Variable Display", "Segoe UI", system-ui, sans-serif';

/** Where a box of bw x bh sits for a 9-grid position, inside safe margins. */
export function anchor(pos: UiLayer["pos"], W: number, H: number, bw: number, bh: number) {
  const mx = W * 0.05;
  const my = H * 0.07;
  const col = pos[1] === "l" ? 0 : pos[1] === "r" ? 2 : 1;
  const row = pos[0] === "t" ? 0 : pos[0] === "b" ? 2 : 1;
  const x = col === 0 ? mx : col === 2 ? W - mx - bw : (W - bw) / 2;
  const y = row === 0 ? my : row === 2 ? H - my - bh : (H - bh) / 2;
  return { x, y };
}

function roundRect(c: CanvasRenderingContext2D, x: number, y: number, w: number, h: number, r: number) {
  c.beginPath();
  c.moveTo(x + r, y);
  c.arcTo(x + w, y, x + w, y + h, r);
  c.arcTo(x + w, y + h, x, y + h, r);
  c.arcTo(x, y + h, x, y, r);
  c.arcTo(x, y, x + w, y, r);
  c.closePath();
}

/** Draw a text layer onto a W x H transparent canvas. */
export function drawLayer(c: CanvasRenderingContext2D, l: UiLayer, W: number, H: number) {
  c.clearRect(0, 0, W, H);
  const s = l.size;
  c.textBaseline = "alphabetic";
  if (l.kind === "lower") {
    const nameSize = H * 0.045 * s;
    const subSize = H * 0.028 * s;
    const pad = H * 0.02 * s;
    const bar = H * 0.007 * s;
    c.font = `600 ${nameSize}px ${FONT}`;
    const nw = c.measureText(l.text).width;
    c.font = `400 ${subSize}px ${FONT}`;
    const sw = l.sub ? c.measureText(l.sub).width : 0;
    const bw = Math.max(nw, sw) + pad * 2.2 + bar;
    const bh = pad * 2 + nameSize * 1.12 + (l.sub ? subSize * 1.45 : 0);
    const { x, y } = anchor(l.pos, W, H, bw, bh);
    roundRect(c, x, y, bw, bh, H * 0.01 * s);
    c.fillStyle = "rgba(8, 15, 38, 0.84)";
    c.fill();
    const g = c.createLinearGradient(0, y, 0, y + bh);
    g.addColorStop(0, "#39ecff");
    g.addColorStop(1, "#2b8bff");
    c.fillStyle = g;
    c.fillRect(x, y, bar, bh);
    c.fillStyle = "#f3f6ff";
    c.font = `600 ${nameSize}px ${FONT}`;
    c.fillText(l.text, x + bar + pad * 1.1, y + pad + nameSize * 0.92);
    if (l.sub) {
      c.fillStyle = "#a9b8e0";
      c.font = `400 ${subSize}px ${FONT}`;
      c.fillText(l.sub, x + bar + pad * 1.1, y + pad + nameSize * 1.12 + subSize * 1.15);
    }
    return;
  }
  const big = l.kind === "title";
  const size = H * (big ? 0.085 : 0.05) * s;
  const subSize = H * 0.034 * s;
  const lines = l.text.split("\n").filter((x, _i, a) => x || a.length === 1);
  c.font = `${big ? 700 : 600} ${size}px ${FONT}`;
  const widths = lines.map((t) => c.measureText(t).width);
  c.font = `400 ${subSize}px ${FONT}`;
  const subW = big && l.sub ? c.measureText(l.sub).width : 0;
  const bw = Math.max(...widths, subW);
  const lh = size * 1.12;
  const bh = lh * lines.length + (big && l.sub ? subSize * 1.6 : 0);
  const { x, y } = anchor(l.pos, W, H, bw, bh);
  const align = l.pos[1] === "l" ? "left" : l.pos[1] === "r" ? "right" : "center";
  const tx = align === "left" ? x : align === "right" ? x + bw : x + bw / 2;
  c.textAlign = align;
  c.shadowColor = "rgba(0, 0, 0, 0.5)";
  c.shadowBlur = H * 0.02;
  c.shadowOffsetY = H * 0.004;
  c.fillStyle = "#ffffff";
  c.font = `${big ? 700 : 600} ${size}px ${FONT}`;
  lines.forEach((t, i) => c.fillText(t, tx, y + lh * i + size * 0.9));
  if (big && l.sub) {
    c.fillStyle = "#dfe7ff";
    c.font = `400 ${subSize}px ${FONT}`;
    c.fillText(l.sub, tx, y + lh * lines.length + subSize * 1.2);
  }
  c.textAlign = "left";
  c.shadowColor = "transparent";
}

/** A text layer as a full-frame PNG data URL. */
export function layerPng(l: UiLayer, W: number, H: number): string {
  const canvas = document.createElement("canvas");
  canvas.width = Math.round(W);
  canvas.height = Math.round(H);
  const c = canvas.getContext("2d");
  if (!c) return "";
  drawLayer(c, l, canvas.width, canvas.height);
  return canvas.toDataURL("image/png");
}

/** How far into its in and out animation a layer is at time t: opacity, and rise as a share of the frame height. */
export function animAt(l: UiLayer, t: number): { a: number; rise: number } {
  if (t < l.start || t > l.end) return { a: 0, rise: 0 };
  if (l.anim === "none") return { a: 1, rise: 0 };
  const d = Math.min(0.4, Math.max(0.01, (l.end - l.start) / 2));
  const fin = Math.min(1, Math.max(0, (t - l.start) / d));
  const fout = Math.min(1, Math.max(0, (l.end - t) / d));
  return { a: Math.min(fin, fout), rise: l.anim === "slide" ? 0.04 * (1 - fin) + 0.04 * (1 - fout) : 0 };
}
