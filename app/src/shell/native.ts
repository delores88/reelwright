// Desktop behaviours the webview does not have by itself, so the window acts like a Windows app
// rather than a page: the app draws its own tooltips (Fluent-style, after a short rest) instead of
// the browser's title tooltips; the webview never zooms (Ctrl+wheel, Ctrl+plus/minus/0, pinch);
// and images and links cannot be dragged out as files. Installed once from main.tsx.
//
// Tooltips: any element's `title` becomes `data-tip` as it reaches the page (a MutationObserver),
// so the browser has nothing to show; an icon-only control keeps an accessible name through
// aria-label. The tooltip opens 500 ms after the pointer rests on the element, sits below it (above
// near the window's bottom edge), and closes on leave, press, key, wheel, or a scroll that moves the element.
// After a press it opens again once the pointer moves on the element and rests (0.9.2).

const DELAY_MS = 500;

function adopt(el: Element) {
  const t = el.getAttribute("title");
  if (t === null) return;
  el.removeAttribute("title");
  if (!t) return;
  el.setAttribute("data-tip", t);
  if (!el.hasAttribute("aria-label") && !el.hasAttribute("aria-labelledby")) {
    if ((el.textContent ?? "").trim()) el.setAttribute("aria-description", t);
    else el.setAttribute("aria-label", t);
  }
}

function adoptTree(root: ParentNode) {
  if (root instanceof Element && root.hasAttribute("title")) adopt(root);
  root.querySelectorAll?.("[title]").forEach(adopt);
}

function installTooltips() {
  adoptTree(document);
  new MutationObserver((records) => {
    for (const r of records) {
      if (r.type === "attributes") adopt(r.target as Element);
      else r.addedNodes.forEach((n) => n instanceof Element && adoptTree(n));
    }
  }).observe(document.documentElement, { subtree: true, childList: true, attributes: true, attributeFilter: ["title"] });

  const tip = document.createElement("div");
  tip.className = "tip";
  tip.setAttribute("role", "tooltip");
  tip.hidden = true;
  document.body.appendChild(tip);

  let owner: Element | null = null;
  let timer = 0;
  // While it is open, the tooltip follows its element's words (a job's frame count, a notice that changed).
  let following: MutationObserver | null = null;
  const hide = () => {
    window.clearTimeout(timer);
    following?.disconnect();
    following = null;
    owner = null;
    tip.hidden = true;
  };
  const show = (el: Element) => {
    const text = el.getAttribute("data-tip");
    if (!text || !el.isConnected) return;
    tip.textContent = text;
    tip.hidden = false;
    place(el);
    following?.disconnect();
    following = new MutationObserver(() => {
      if (owner !== el) return;
      const now = el.getAttribute("data-tip");
      if (!now) return hide();
      if (now === tip.textContent) return;
      tip.textContent = now;
      place(el);
    });
    following.observe(el, { attributes: true, attributeFilter: ["data-tip"] });
  };
  /** Below the element (above it near the window's bottom edge), inside the window. */
  const place = (el: Element) => {
    const r = el.getBoundingClientRect();
    const w = tip.offsetWidth;
    const h = tip.offsetHeight;
    let x = r.left + r.width / 2 - w / 2;
    x = Math.max(6, Math.min(x, window.innerWidth - w - 6));
    let y = r.bottom + 6;
    if (y + h > window.innerHeight - 6) y = r.top - h - 6;
    tip.style.left = `${Math.round(x)}px`;
    tip.style.top = `${Math.round(Math.max(6, y))}px`;
  };
  document.addEventListener(
    "pointerover",
    (e) => {
      const el = (e.target as Element | null)?.closest?.("[data-tip]") ?? null;
      if (el === owner) return;
      hide();
      if (!el) return;
      owner = el;
      timer = window.setTimeout(() => owner === el && show(el), DELAY_MS);
    },
    true,
  );
  // A press closes the tooltip, and the pointer is still on the button, so no pointerover comes
  // again: a move on it afterwards, then a rest, shows the tooltip again (0.9.2: Undo, clicked and
  // then rested on, said nothing until the pointer left and came back). Not while a button is held
  // (a drag), and not on a button whose menu is open under it.
  document.addEventListener(
    "pointermove",
    (e) => {
      if (owner || e.buttons) return;
      const el = (e.target as Element | null)?.closest?.("[data-tip]") ?? null;
      if (!el || el.getAttribute("aria-expanded") === "true") return;
      const menu = document.querySelector(".pop");
      if (menu && !menu.contains(el)) return;
      owner = el;
      timer = window.setTimeout(() => owner === el && show(el), DELAY_MS);
    },
    true,
  );
  document.addEventListener(
    "pointerout",
    (e) => {
      if (!owner) return;
      const to = e.relatedTarget as Node | null;
      if (to && owner.contains(to)) return;
      hide();
    },
    true,
  );
  for (const ev of ["pointerdown", "keydown", "wheel", "blur"]) window.addEventListener(ev, hide, true);
  // A scroll closes the tooltip only when it moves its element: the page's own, or a list or pane the element is in.
  // The chat scrolling itself to a new line (after Stop, say) leaves a tooltip elsewhere where it is (0.8.1).
  window.addEventListener(
    "scroll",
    (e) => {
      const moved = e.target;
      if (owner && (moved === document || moved === window || (moved instanceof Node && moved.contains(owner)))) hide();
    },
    true,
  );
}

function preventZoom() {
  // Ctrl+wheel and a touchpad pinch (which arrives as Ctrl+wheel) never zoom the webview.
  window.addEventListener("wheel", (e) => e.ctrlKey && e.preventDefault(), { passive: false, capture: true });
  // Ctrl+plus, Ctrl+minus and Ctrl+0 are not the app's shortcuts; the webview must not take them either.
  window.addEventListener(
    "keydown",
    (e) => {
      if ((e.ctrlKey || e.metaKey) && !e.altKey && ["+", "=", "-", "_", "0"].includes(e.key)) e.preventDefault();
    },
    true,
  );
  // Touch pinch (Safari-style gesture events, where they exist).
  for (const ev of ["gesturestart", "gesturechange"]) document.addEventListener(ev, (e) => e.preventDefault(), { passive: false });
}

function preventDragOut() {
  // An image or link dragged out of the window would carry a file or URL like a web page's; the
  // app's own drags (posters, cards, docks) are elements marked draggable.
  document.addEventListener(
    "dragstart",
    (e) => {
      const t = e.target as Element | null;
      if (!t || !(t instanceof Element)) return;
      if (t.closest('[draggable="true"]')) return;
      if (t.tagName === "IMG" || t.tagName === "A") e.preventDefault();
    },
    true,
  );
}

export function installNativeFeel() {
  installTooltips();
  preventZoom();
  preventDragOut();
}
