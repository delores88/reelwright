// Drawn artwork shared with the mockups (app/design/src/parts.mjs): placeholder
// poster frames for films and scenes, and the small waveforms. These are SVG
// text, put into the page with innerHTML on a holder element; nothing here is
// user input.
//
// TODO(engine): poster frames and scene thumbnails become real frames made by
// Rust (rw-motion / rw-media) and shown through the native player path
// (ARCHITECTURE D2). The webview never decodes video.

// Gradient ids come from what is drawn, never from a counter: the same drawing always gives the
// same text, so Solid's attribute effects (which compare the new value with the old) never
// re-draw an unchanged picture. Identical ids in one document hold identical gradients.

/** The house-look frame the mockups use for "Shelf Reset Basics", scene 04. */
export function frameArt(): string {
  const id = "rwframe";
  const tickets = [[1010, 120, -14, 1], [1130, 250, 9, 0.9], [1245, 90, 18, 0.75], [1330, 300, -8, 0.95], [1090, 400, 22, 0.6], [1420, 170, -20, 0.7], [1230, 440, 6, 0.85]];
  const units: string[] = [];
  for (let r = 0; r < 3; r++)
    for (let c = 0; c < 9; c++) {
      const miss = r === 1 && c === 6;
      units.push(
        miss
          ? `<rect x="${930 + c * 62}" y="${610 + r * 62}" width="46" height="46" rx="6" fill="none" stroke="#ffb02e" stroke-width="2.5" stroke-dasharray="7 6"/>`
          : `<rect x="${930 + c * 62}" y="${610 + r * 62}" width="46" height="46" rx="6" fill="url(#${id}u)" opacity="${(0.55 + ((r * 7 + c * 3) % 5) / 11).toFixed(2)}"/>`,
      );
    }
  const rows = [0, 1, 2]
    .map((r) => {
      const y = 410 + r * 118,
        ok = r < 2,
        col = ok ? "#3df0a2" : "#ffb02e";
      return `<rect x="186" y="${y}" width="76" height="76" rx="12" fill="${ok ? col : "none"}" ${ok ? `opacity=".95"` : `stroke="${col}" stroke-width="3" stroke-dasharray="9 7"`}/>
${ok ? `<rect x="186" y="${y}" width="76" height="76" rx="12" fill="${col}" opacity=".6" filter="url(#${id}g)"/><path d="m206 ${y + 40} 14 14 26-30" fill="none" stroke="#04102e" stroke-width="7" stroke-linecap="round" stroke-linejoin="round"/>` : ""}
<rect x="286" y="${y + 14}" width="${[250, 190, 220][r]}" height="16" rx="8" fill="${ok ? "#f3f6ff" : "#ffb02e"}" opacity="${ok ? 0.9 : 0.95}"/>
<rect x="286" y="${y + 46}" width="${[150, 210, 120][r]}" height="12" rx="6" fill="#6f80ad" opacity=".7"/>`;
    })
    .join("");
  return `<svg viewBox="0 0 1600 900" preserveAspectRatio="xMidYMid slice">
<defs>
<radialGradient id="${id}bg" cx="42%" cy="46%" r="75%"><stop offset="0" stop-color="#16307a"/><stop offset=".55" stop-color="#0a1330"/><stop offset="1" stop-color="#050a1b"/></radialGradient>
<linearGradient id="${id}u" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="#39ecff"/><stop offset="1" stop-color="#2a7dff"/></linearGradient>
<linearGradient id="${id}tr" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#39ecff" stop-opacity="0"/><stop offset="1" stop-color="#39ecff" stop-opacity=".5"/></linearGradient>
<pattern id="${id}st" width="14" height="14" patternUnits="userSpaceOnUse" patternTransform="rotate(40)"><rect width="7" height="14" fill="#22e2ff"/><rect x="7" width="7" height="14" fill="#10214f"/></pattern>
<filter id="${id}g" x="-50%" y="-50%" width="200%" height="200%"><feGaussianBlur stdDeviation="9"/></filter>
<filter id="${id}g2" x="-50%" y="-50%" width="200%" height="200%"><feGaussianBlur stdDeviation="22"/></filter>
</defs>
<rect width="1600" height="900" fill="url(#${id}bg)"/>
<g stroke="#2a4a9c" stroke-opacity=".35" stroke-width="1">${Array.from({ length: 12 }, (_, i) => `<path d="M${-200 + i * 180} 900 L${560 + i * 44} 560"/>`).join("")}<path d="M0 600h1600M0 660h1600M0 740h1600M0 840h1600" stroke-opacity=".22"/></g>
<text x="150" y="150" fill="#ffb02e" font-family="Segoe UI Variable Display,Segoe UI" font-weight="600" font-size="26" letter-spacing="7">TODAY</text>
<text x="150" y="222" fill="#f3f6ff" font-family="Segoe UI Variable Display,Segoe UI" font-weight="600" font-size="62">One order. Every loaf.</text>
<g><rect x="150" y="290" width="470" height="500" rx="18" fill="#39ecff" opacity=".28" filter="url(#${id}g2)"/>
<rect x="150" y="290" width="470" height="500" rx="18" fill="#0b173d" stroke="#39ecff" stroke-width="3"/>
<text x="186" y="346" fill="#a3b3dc" font-family="Segoe UI Variable Text,Segoe UI" font-weight="600" font-size="20" letter-spacing="4">MORNING ORDER</text>
<path d="M186 372h398" stroke="#1e3572" stroke-width="2"/>${rows}</g>
${tickets
  .map(
    ([x, y, rot, o]) => `<g transform="translate(${x} ${y}) rotate(${rot})" opacity="${o}">
<rect x="6" y="-150" width="92" height="150" fill="url(#${id}tr)" opacity=".5"/>
<rect width="104" height="66" rx="8" fill="#22e2ff" opacity=".5" filter="url(#${id}g)"/>
<rect width="104" height="66" rx="8" fill="url(#${id}st)" stroke="#39ecff" stroke-width="2"/></g>`,
  )
  .join("")}
<rect x="900" y="586" width="590" height="216" rx="14" fill="#2a7dff" opacity=".2" filter="url(#${id}g2)"/>
${units.join("")}
<path d="M910 804h580" stroke="#39ecff" stroke-width="3" stroke-linecap="round" opacity=".8"/>
</svg>`;
}

/** A small house-look poster frame. `i` picks the drawing, `chapter` its colour, `label` the title drawing's words. */
export function thumb(i: number, label = "", chapter?: number): string {
  const id = `rwt${i}-${chapter ?? "x"}-${seedOf(label)}`;
  const cols = ["#22e2ff", "#2a7dff", "#ffb02e", "#3df0a2", "#7a57ff", "#c25cff"];
  const c = cols[(chapter ?? i) % 6],
    c2 = cols[(i + 2) % 6];
  const m = i % 6;
  const esc = label.replace(/[<>&"]/g, (ch) => ({ "<": "&lt;", ">": "&gt;", "&": "&amp;", '"': "&quot;" })[ch] ?? ch);
  let art = "";
  if (i === 3)
    art = `<rect x="18" y="26" width="46" height="50" rx="4" fill="#0b173d" stroke="#39ecff" stroke-width="1.5"/><rect x="24" y="36" width="9" height="9" rx="2" fill="#3df0a2"/><rect x="24" y="49" width="9" height="9" rx="2" fill="#3df0a2"/><rect x="24" y="62" width="9" height="9" rx="2" fill="none" stroke="#ffb02e" stroke-dasharray="2 2"/><rect x="38" y="38" width="20" height="3" rx="1.5" fill="#f3f6ff"/><rect x="38" y="51" width="16" height="3" rx="1.5" fill="#f3f6ff"/><rect x="38" y="64" width="18" height="3" rx="1.5" fill="#ffb02e"/>
<g fill="#22e2ff" opacity=".85"><rect x="92" y="14" width="16" height="10" rx="2" transform="rotate(-14 100 19)"/><rect x="118" y="30" width="16" height="10" rx="2" transform="rotate(10 126 35)"/><rect x="104" y="46" width="16" height="10" rx="2" transform="rotate(20 112 51)"/><rect x="134" y="12" width="16" height="10" rx="2" transform="rotate(-18 142 17)"/></g>
${Array.from({ length: 8 }, (_, k) => `<rect x="${88 + k * 8}" y="68" width="6" height="6" rx="1" fill="#2a7dff" opacity="${k === 5 ? 0 : 0.9}"/>`).join("")}<path d="M86 78h66" stroke="#39ecff"/>`;
  else if (m === 0)
    art = `<text x="16" y="42" fill="#f3f6ff" font-family="Segoe UI" font-weight="600" font-size="13">${esc}</text><rect x="16" y="50" width="64" height="3" rx="1.5" fill="${c}"/><circle cx="128" cy="50" r="20" fill="none" stroke="${c}" stroke-width="3" opacity=".9"/><circle cx="128" cy="50" r="9" fill="${c2}" opacity=".8"/>`;
  else if (m === 1)
    art =
      Array.from({ length: 7 }, (_, k) => `<rect x="${24 + k * 17}" y="${70 - (14 + ((k * 37 + i * 11) % 38))}" width="10" height="${14 + ((k * 37 + i * 11) % 38)}" rx="2" fill="${k === 4 ? c2 : c}" opacity=".9"/>`).join("") +
      `<path d="M18 72h126" stroke="#6f80ad"/>`;
  else if (m === 2)
    art =
      `<path d="M16 66 C40 60 52 34 76 38 S112 58 144 22" fill="none" stroke="${c}" stroke-width="2.5" stroke-linecap="round"/>` +
      [[16, 66], [76, 38], [112, 46], [144, 22]].map(([x, y]) => `<circle cx="${x}" cy="${y}" r="4" fill="#050a1b" stroke="${c2}" stroke-width="2"/>`).join("");
  else if (m === 4)
    art = Array.from(
      { length: 24 },
      (_, k) => `<rect x="${22 + (k % 8) * 15}" y="${26 + Math.floor(k / 8) * 15}" width="10" height="10" rx="2" fill="${(k * 5 + i) % 7 === 0 ? c2 : c}" opacity="${(0.45 + ((k * 3 + i) % 5) / 9).toFixed(2)}"/>`,
    ).join("");
  else if (m === 5)
    art = [0, 1, 2, 3].map((k) => `<rect x="20" y="${24 + k * 13}" width="${[110, 84, 120, 60][(k + i) % 4]}" height="7" rx="3.5" fill="${k === 1 ? c2 : c}" opacity="${k === 1 ? 1 : 0.55}"/>`).join("");
  else
    art = `<circle cx="52" cy="50" r="22" fill="none" stroke="#1e3572" stroke-width="7"/><path d="M52 28a22 22 0 0 1 19 33" fill="none" stroke="${c}" stroke-width="7" stroke-linecap="round"/><rect x="92" y="34" width="50" height="6" rx="3" fill="#f3f6ff" opacity=".9"/><rect x="92" y="48" width="34" height="5" rx="2.5" fill="#6f80ad"/><rect x="92" y="60" width="42" height="5" rx="2.5" fill="${c2}" opacity=".8"/>`;
  return `<svg viewBox="0 0 160 90" preserveAspectRatio="xMidYMid slice"><defs><radialGradient id="${id}" cx="40%" cy="40%" r="80%"><stop offset="0" stop-color="#14296a"/><stop offset="1" stop-color="#050a1b"/></radialGradient></defs><rect width="160" height="90" fill="url(#${id})"/>${art}</svg>`;
}

/** A stable small number from a name, to pick a poster drawing for a film without one. */
export function seedOf(name: string): number {
  let h = 7;
  for (const ch of name) h = (h * 31 + ch.charCodeAt(0)) % 9973;
  return h;
}

/** Bars for a short clip's waveform, from a seed (a picture of a clip, not its audio). */
export function miniWave(seed: number, w = 74, color = "var(--muted)"): string {
  let s = "";
  let x = 1;
  let r = seed;
  while (x < w - 2) {
    r = (r * 1103515245 + 12345) & 0x7fffffff;
    const h = 3 + (r % 13);
    s += `<rect x="${x}" y="${9 - h / 2}" width="2" height="${h}" rx="1" fill="${color}"/>`;
    x += 3.4;
  }
  return `<svg class="w" viewBox="0 0 ${w} 18" preserveAspectRatio="none">${s}</svg>`;
}

/** The recorder's live waveform: one bar per level reading, newest on the right. */
export function levelBars(levels: number[], slots = 62, w = 380): string {
  const step = w / slots;
  let s = "";
  for (let k = 0; k < slots; k++) {
    const v = levels[levels.length - slots + k];
    const past = v !== undefined;
    const h = past ? Math.max(3, v * 34) : 2;
    s += `<rect x="${(k * step).toFixed(1)}" y="${(19 - h / 2).toFixed(1)}" width="${(step * 0.56).toFixed(1)}" height="${h.toFixed(1)}" rx="1.2" fill="${past ? "var(--accent-fill)" : "var(--step2)"}" opacity="${past ? (0.5 + (k / slots) * 0.5).toFixed(2) : 1}"/>`;
  }
  return `<svg viewBox="0 0 ${w} 38" preserveAspectRatio="none">${s}</svg>`;
}

/** A finished clip's waveform, from its level readings. */
export function clipBars(levels: number[]): string {
  const n = 64;
  let s = "";
  for (let k = 0; k < n; k++) {
    const v = levels.length ? levels[Math.floor((k / n) * levels.length)] : 0.1;
    const h = Math.max(3, v * 30);
    s += `<rect x="${k * 6.3 + 2}" y="${17 - h / 2}" width="3.2" height="${h}" rx="1.4" fill="var(--accent-fill)" opacity=".85"/>`;
  }
  return `<svg viewBox="0 0 404 34" preserveAspectRatio="none">${s}</svg>`;
}

/** A scene template in words: the film engine's ids (units_stack, bar_chart) are not shown as they are. */
const TEMPLATE_WORDS: Record<string, string> = { title: "Title", statement: "Statement", units_stack: "Units", bar_chart: "Bar chart" };
export function templateName(id: string): string {
  if (!id) return "";
  return TEMPLATE_WORDS[id] ?? (/^[a-z0-9]+(_[a-z0-9]+)+$/.test(id) ? id.replace(/_/g, " ").replace(/^./, (c) => c.toUpperCase()) : id);
}
