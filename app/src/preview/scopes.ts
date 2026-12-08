// Preview only (?clip=1): the Look dock's scopes, drawn in the browser from the player's own frame
// with the player's live look on it. The app's are ffmpeg's (rw_studio::effects::scopes); these
// only stand in for them so the dock can be seen and tried without the app.
import type { ScopePicture, Scopes } from "../engine";

function picture(w: number, h: number, draw: (img: ImageData) => void): ScopePicture {
  const c = document.createElement("canvas");
  [c.width, c.height] = [w, h];
  const ctx = c.getContext("2d")!;
  const img = ctx.createImageData(w, h);
  for (let i = 3; i < img.data.length; i += 4) img.data[i] = 255;
  draw(img);
  ctx.putImageData(img, 0, 0);
  return { png: c.toDataURL("image/png"), width: w, height: h };
}

function add(img: ImageData, x: number, y: number, v: number) {
  if (x < 0 || y < 0 || x >= img.width || y >= img.height) return;
  const i = (Math.floor(y) * img.width + Math.floor(x)) * 4;
  for (let k = 0; k < 3; k++) img.data[i + k] = Math.min(255, img.data[i + k] + v);
}

export function previewScopes(at: number): Scopes {
  const v = document.querySelector<HTMLVideoElement>(".stage video, video");
  const [w, h] = [240, 135];
  const c = document.createElement("canvas");
  [c.width, c.height] = [w, h];
  const ctx = c.getContext("2d", { willReadFrequently: true })!;
  if (v && v.readyState >= 2) {
    ctx.filter = v.style.filter || "none";
    ctx.drawImage(v, 0, 0, w, h);
  }
  const px = ctx.getImageData(0, 0, w, h).data;
  const luma = (i: number) => 0.2126 * px[i] + 0.7152 * px[i + 1] + 0.0722 * px[i + 2];
  const waveform = picture(480, 256, (img) => {
    for (let y = 0; y < h; y++) for (let x = 0; x < w; x++) add(img, x * 2, 255 - luma((y * w + x) * 4), 40);
  });
  const vectorscope = picture(256, 256, (img) => {
    for (let i = 0; i < px.length; i += 4) {
      const [r, g, b] = [px[i], px[i + 1], px[i + 2]];
      const cb = -0.1146 * r - 0.3854 * g + 0.5 * b;
      const cr = 0.5 * r - 0.4542 * g - 0.0458 * b;
      add(img, 128 + cb, 128 - cr, 60);
    }
  });
  const histogram = picture(256, 172, (img) => {
    const bins = new Array(256).fill(0);
    for (let i = 0; i < px.length; i += 4) bins[Math.round(luma(i))]++;
    const top = Math.max(1, ...bins);
    bins.forEach((n, x) => {
      for (let y = 0; y < (n / top) * 160; y++) add(img, x, 171 - y, 200);
    });
  });
  return { at, waveform, vectorscope, histogram };
}
