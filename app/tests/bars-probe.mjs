// Drags every resize bar in a running Reelwright window and prints what moved, over the DevTools port
// (0.9.0, the bars between panels). For each bar on screen (each [role="separator"]): the sizes of the
// panels, then a drag of +N px and what changed, the bar dragged back, a drag of -N px and what changed,
// and the bar dragged back again. A bar that works moves N px (or stops at a clamp, which it says), and
// only the panels it resizes change.
//
// Usage: with the app's webview open on a DevTools port (the installed app: 9333),
//   node tests/bars-probe.mjs [--port 9333] [--px 80] [--target <part of the page's address>] [--restore]
// Nothing else is needed: plain Node 22 (its WebSocket), no packages.
// The drags change the window's layout the way a person's drags would, and each bar is dragged back to
// where it was. In 0.9.0 a drag also keeps the heights on screen as the user's own, so the Edit band and
// the row stop following the window: --restore puts the saved layout back as it was before the probe and
// reloads the window (what is on screen in it is read again from the film's files).

const args = process.argv.slice(2);
const opt = (name, def) => {
  const i = args.indexOf(`--${name}`);
  return i >= 0 ? args[i + 1] : def;
};
const PORT = Number(opt("port", "9333"));
const PX = Number(opt("px", "80"));
const TARGET = opt("target", "");
const RESTORE = args.includes("--restore");

const list = await fetch(`http://127.0.0.1:${PORT}/json/list`).then((r) => r.json(), (e) => {
  throw new Error(`nothing answers on DevTools port ${PORT}: ${e.message}`);
});
const pages = list.filter((t) => t.type === "page" && !t.url.startsWith("devtools://") && t.url.includes(TARGET));
if (!pages.length) throw new Error(`no page on port ${PORT}${TARGET ? ` with "${TARGET}" in its address` : ""}: ${list.map((t) => `${t.type} ${t.url}`).join("; ")}`);
const target = pages[0];
console.log(`Page: ${target.title} (${target.url})${pages.length > 1 ? `, the first of ${pages.length}` : ""}`);

const ws = new WebSocket(target.webSocketDebuggerUrl);
await new Promise((ok, no) => {
  ws.onopen = ok;
  ws.onerror = () => no(new Error("the DevTools connection failed"));
});
let seq = 0;
const waiting = new Map();
ws.onmessage = (m) => {
  const msg = JSON.parse(m.data);
  if (msg.id && waiting.has(msg.id)) {
    const { ok, no } = waiting.get(msg.id);
    waiting.delete(msg.id);
    if (msg.error) no(new Error(msg.error.message));
    else ok(msg.result);
  }
};
const send = (method, params = {}) =>
  new Promise((ok, no) => {
    const id = ++seq;
    waiting.set(id, { ok, no });
    ws.send(JSON.stringify({ id, method, params }));
  });
/** Runs a function in the page and returns its value. */
async function run(fn, ...a) {
  const r = await send("Runtime.evaluate", { expression: `(${fn})(...${JSON.stringify(a)})`, returnByValue: true, awaitPromise: true });
  if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description ?? r.exceptionDetails.text);
  return r.result.value;
}
const wait = (ms) => new Promise((r) => setTimeout(r, ms));
const mouse = (type, x, y) => send("Input.dispatchMouseEvent", { type, x, y, button: "left", buttons: type === "mouseReleased" ? 0 : 1, clickCount: type === "mouseMoved" ? 0 : 1 });

/** Names the panels by where they sit, measures them, and lists the bars with the panels on each side. */
function survey() {
  const panels = [];
  const seen = new Set();
  const add = (name, el, axis) => {
    if (!el || seen.has(el)) return;
    seen.add(el);
    panels.push({ name, el, axis });
  };
  const mid = document.querySelector(".body > .col.grow");
  add("middle", mid, "w");
  add("director", document.querySelector(".body > .director"), "w");
  const dock = (el) => (el && el.classList.contains("dock") && !el.classList.contains("director") ? el : null);
  add("projects", dock(mid?.previousElementSibling?.previousElementSibling), "w");
  add("details", dock(mid?.nextElementSibling?.nextElementSibling), "w");
  add("navigator", document.querySelector(".body > .nav, .body > nav"), "w");
  add("picture", mid?.firstElementChild, "h");
  add("player bar", document.querySelector(".body > .col.grow > .pbar"), "h");
  add("Edit band", document.querySelector(".editwrap"), "h");
  add("dock row", document.querySelector(".dockrow"), "h");
  for (const d of document.querySelectorAll(".dockrow > .dock[data-dock]")) add(d.dataset.dock, d, "w");
  const bars = [...document.querySelectorAll('[role="separator"]')].filter((el) => el.getBoundingClientRect().width > 0);
  const nameOf = (el) => panels.find((p) => p.el === el)?.name ?? (el ? `${el.tagName.toLowerCase()}.${[...el.classList].join(".")}` : "nothing");
  const sizes = {};
  for (const p of panels) {
    const r = p.el.getBoundingClientRect();
    sizes[p.name] = Math.round((p.axis === "w" ? r.width : r.height) * 10) / 10;
  }
  return {
    sizes,
    bars: bars.map((el, i) => {
      const r = el.getBoundingClientRect();
      const across = r.height > r.width;
      // The first bar in a group (the Edit band's, under the player bar) has its panel before the group.
      const before = el.previousElementSibling ?? el.parentElement?.previousElementSibling;
      return { i, name: el.dataset.bar ?? "", across, between: `${nameOf(before)} | ${nameOf(el.nextElementSibling)}`, live: /resize/.test(getComputedStyle(el).cursor) };
    }),
  };
}
/** Scrolls bar i into view and returns its centre and position. */
function place(i) {
  const el = [...document.querySelectorAll('[role="separator"]')].filter((e) => e.getBoundingClientRect().width > 0)[i];
  if (!el) return null;
  el.scrollIntoView({ block: "nearest", inline: "nearest" });
  const r = el.getBoundingClientRect();
  return { x: r.x + r.width / 2, y: r.y + r.height / 2, left: r.x, top: r.y };
}
function clampOf(i) {
  const el = [...document.querySelectorAll('[role="separator"]')].filter((e) => e.getBoundingClientRect().width > 0)[i];
  return el?.getAttribute("data-clamp") ?? null;
}

async function drag(bar, d) {
  const p = await run(place, bar.i);
  if (!p) return null;
  const dx = bar.across ? d : 0;
  const dy = bar.across ? 0 : d;
  await mouse("mouseMoved", p.x, p.y);
  await mouse("mousePressed", p.x, p.y);
  for (let k = 1; k <= 10; k++) await mouse("mouseMoved", p.x + (dx * k) / 10, p.y + (dy * k) / 10);
  const held = await run(clampOf, bar.i);
  await mouse("mouseReleased", p.x + dx, p.y + dy);
  await wait(120);
  const q = await run(place, bar.i);
  return { moved: Math.round((bar.across ? q.left - p.left : q.top - p.top) * 10) / 10, held };
}
const diff = (a, b) =>
  Object.keys(b)
    .filter((k) => k in a && Math.abs(b[k] - a[k]) > 0.5)
    .map((k) => `${k} ${a[k]} -> ${b[k]} (${b[k] - a[k] > 0 ? "+" : ""}${Math.round((b[k] - a[k]) * 10) / 10})`);

const saved = RESTORE ? await run(() => localStorage.getItem("reelwright.window.v1")) : null;
const start = await run(survey);
console.log(`\n${start.bars.length} bar(s) on screen. Sizes (px): ${Object.entries(start.sizes).map(([k, v]) => `${k} ${v}`).join(", ")}`);
let bad = 0;
for (const bar of start.bars) {
  console.log(`\nBar ${bar.i + 1}${bar.name ? ` "${bar.name}"` : ""}: ${bar.across ? "left-right" : "up-down"}, between ${bar.between}${bar.live ? "" : " (no resize cursor)"}`);
  for (const d of [PX, -PX]) {
    const before = (await run(survey)).sizes;
    const r = await drag(bar, d);
    if (!r) {
      console.log("  (the bar is gone)");
      break;
    }
    const after = (await run(survey)).sizes;
    const changed = diff(before, after);
    const exact = Math.abs(r.moved - d) <= 1;
    if (!exact && !r.held) bad++;
    console.log(`  ${d > 0 ? "+" : ""}${d} px: the bar moved ${r.moved > 0 ? "+" : ""}${r.moved}${exact ? " (1:1)" : r.held ? ` (stopped at a clamp: ${r.held})` : " (NOT 1:1)"}`);
    console.log(`    ${changed.length ? changed.join("; ") : "no panel changed size"}`);
    if (r.moved) await drag(bar, -r.moved);
  }
}
const end = (await run(survey)).sizes;
const left = diff(start.sizes, end);
// A drag back doesn't always put every panel back: when a bar's panel grew by taking room from two panels
// (the picture, then the Edit band), shrinking it gives the room to the first one only.
console.log(`\n${bad ? `${bad} drag(s) not 1:1 and not at a clamp.` : "Every drag moved its bar 1:1 or stopped at a clamp."}${left.length ? ` After dragging back: ${left.join("; ")}` : " Every panel is back to its size."}`);
if (RESTORE && saved != null) {
  await run((s) => localStorage.setItem("reelwright.window.v1", s), saved);
  await send("Page.reload", {});
  console.log("The saved layout is back as it was, and the window reloaded.");
}
ws.close();
