// Preview only (?clip=1): the Look dock's scopes, drawn in the browser from the player's own frame
// with the player's live look on it. The app's are ffmpeg's (rw_studio::effects::scopes); these
// only stand in for them so the dock can be seen and tried without the app. Like ffmpeg's, they
// are traces only, on black, at the size asked for, laid out the same way: BT.709 video levels on
// a 256 grid, the vectorscope with Cb across and Cr up; the histogram is counts, as the app's.
import type { ScopeLevels, ScopePicture, Scopes, ScopeSize, ScopeTarget } from "../engine";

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

function add(img: ImageData, x: number, y: number, [r, g, b]: [number, number, number]) {
  if (x < 0 || y < 0 || x >= img.width || y >= img.height) return;
  const i = (Math.floor(y) * img.width + Math.floor(x)) * 4;
  img.data[i] = Math.min(255, img.data[i] + r);
  img.data[i + 1] = Math.min(255, img.data[i + 1] + g);
  img.data[i + 2] = Math.min(255, img.data[i + 2] + b);
}

/** The red, green and blue traces' colors, as the app's (scopes.rs TINT). */
const TINTS: [number, number, number][] = [
  [1, 0.35, 0.35],
  [0.35, 0.9, 0.43],
  [0.35, 0.55, 1],
];

/** BT.709 Y'CbCr at video levels (Y 16-235, Cb and Cr 16-240) from 0-255 RGB. */
function ycc(r: number, g: number, b: number): [number, number, number] {
  const [R, G, B] = [r / 255, g / 255, b / 255];
  const y = 0.2126 * R + 0.7152 * G + 0.0722 * B;
  return [16 + 219 * y, 128 + (224 * (B - y)) / 1.8556, 128 + (224 * (R - y)) / 1.5748];
}

/** Where the 75% bars land on the vectorscope (scopes.rs `targets`). */
export function targets(): ScopeTarget[] {
  const bars: [ScopeTarget["name"], number, number, number][] = [
    ["R", 191.25, 0, 0],
    ["Yl", 191.25, 191.25, 0],
    ["G", 0, 191.25, 0],
    ["Cy", 0, 191.25, 191.25],
    ["B", 0, 0, 191.25],
    ["Mg", 191.25, 0, 191.25],
  ];
  return bars.map(([name, r, g, b]) => {
    const [, cb, cr] = ycc(r, g, b);
    return { name, x: (cb + 0.5) / 256, y: (255 - cr + 0.5) / 256 };
  });
}

export function previewScopes(at: number, size?: ScopeSize): Scopes {
  const W = Math.max(96, Math.min(2048, Math.round(size?.width ?? 480)));
  const H = Math.max(64, Math.min(1024, Math.round(size?.height ?? 256)));
  const V = Math.max(64, Math.min(2048, Math.round(size?.vector ?? H)));
  const v = document.querySelector<HTMLVideoElement>(".stage video, video");
  // One sample column per picture column, as ffmpeg's; 96 rows are enough to stand in.
  const [w, h] = [W, 96];
  const c = document.createElement("canvas");
  [c.width, c.height] = [w, h];
  const ctx = c.getContext("2d", { willReadFrequently: true })!;
  if (v && v.readyState >= 2) {
    ctx.filter = v.style.filter || "none";
    ctx.drawImage(v, 0, 0, w, h);
  }
  const px = ctx.getImageData(0, 0, w, h).data;
  const row = (level: number) => ((255.5 - level) / 256) * H;
  const waveform = picture(W, H, (img) => {
    for (let y = 0; y < h; y++)
      for (let x = 0; x < w; x++) {
        const i = (y * w + x) * 4;
        add(img, x, row(ycc(px[i], px[i + 1], px[i + 2])[0]), [70, 70, 70]);
      }
  });
  const third = W / 3;
  const parade = picture(W, H, (img) => {
    for (let y = 0; y < h; y++)
      for (let x = 0; x < w; x++) {
        const i = (y * w + x) * 4;
        for (let k = 0; k < 3; k++) {
          const t = TINTS[k];
          add(img, k * third + (x / w) * third, row(px[i + k]), [t[0] * 70, t[1] * 70, t[2] * 70]);
        }
      }
  });
  const vectorscope = picture(V, V, (img) => {
    for (let i = 0; i < px.length; i += 4) {
      const [, cb, cr] = ycc(px[i], px[i + 1], px[i + 2]);
      add(img, ((cb + 0.5) / 256) * V, ((255 - cr + 0.5) / 256) * V, [px[i] * 0.5 + 40, px[i + 1] * 0.5 + 40, px[i + 2] * 0.5 + 40]);
    }
  });
  // The histogram is counts, as the app's (scopes.rs levels): the dock draws it.
  const histogram: ScopeLevels = { red: new Array(256).fill(0), green: new Array(256).fill(0), blue: new Array(256).fill(0), luma: new Array(256).fill(0) };
  for (let i = 0; i < px.length; i += 4) {
    histogram.red[px[i]]++;
    histogram.green[px[i + 1]]++;
    histogram.blue[px[i + 2]]++;
    histogram.luma![Math.min(255, Math.round(0.2126 * px[i] + 0.7152 * px[i + 1] + 0.0722 * px[i + 2]))]++;
  }
  return { at, waveform, parade, vectorscope, histogram, targets: targets() };
}
