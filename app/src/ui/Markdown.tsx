// Replies from Claude Code and Codex, drawn the way their own apps draw them (0.4.4): headings, lists,
// task lists, tables, quotes, links, code blocks with syntax colors and a Copy button, math with KaTeX,
// and file paths as chips that open the file in Reelwright's preview. Raw HTML in a reply is never
// rendered (markdown-it html: false), links never navigate the app (a click copies the address), and
// KaTeX runs without `trust`.
import MarkdownIt from "markdown-it";
import taskLists from "markdown-it-task-lists";
import katex from "katex";
import "katex/dist/katex.min.css";
import hljs from "highlight.js/lib/core";
import bash from "highlight.js/lib/languages/bash";
import powershell from "highlight.js/lib/languages/powershell";
import json from "highlight.js/lib/languages/json";
import javascript from "highlight.js/lib/languages/javascript";
import typescript from "highlight.js/lib/languages/typescript";
import python from "highlight.js/lib/languages/python";
import rust from "highlight.js/lib/languages/rust";
import yaml from "highlight.js/lib/languages/yaml";
import css from "highlight.js/lib/languages/css";
import xml from "highlight.js/lib/languages/xml";
import markdown from "highlight.js/lib/languages/markdown";
import diff from "highlight.js/lib/languages/diff";
import "../styles/markdown.css";
import { createMemo } from "solid-js";
import { previewFile } from "../studio/Preview";
import { tell } from "../shell/actions";

for (const [name, lang] of Object.entries({ bash, powershell, json, javascript, typescript, python, rust, yaml, css, xml, markdown, diff })) hljs.registerLanguage(name, lang);
hljs.registerAliases(["sh", "shell", "console"], { languageName: "bash" });
hljs.registerAliases(["ps1", "pwsh"], { languageName: "powershell" });
hljs.registerAliases(["js", "mjs"], { languageName: "javascript" });
hljs.registerAliases(["ts", "tsx"], { languageName: "typescript" });
hljs.registerAliases(["py"], { languageName: "python" });
hljs.registerAliases(["rs"], { languageName: "rust" });
hljs.registerAliases(["yml"], { languageName: "yaml" });
hljs.registerAliases(["html", "svg"], { languageName: "xml" });
hljs.registerAliases(["md"], { languageName: "markdown" });

const esc = (s: string) => s.replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]!);
const tex = (src: string, display: boolean) => katex.renderToString(src, { throwOnError: false, displayMode: display, trust: false, strict: "ignore" });

// eslint-disable-next-line @typescript-eslint/no-explicit-any
function math(md: any) {
  // Inline $…$ and $$…$$. Prices stay prices: "$5 and $9" never becomes math (no space just inside the
  // dollars, and no digit right after the closing one).
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  md.inline.ruler.after("escape", "math_inline", (state: any, silent: boolean) => {
    const s: string = state.src;
    const p: number = state.pos;
    if (s[p] !== "$") return false;
    const dbl = s[p + 1] === "$";
    const open = dbl ? 2 : 1;
    if (!dbl && /\s/.test(s[p + 1] ?? " ")) return false;
    const close = s.indexOf(dbl ? "$$" : "$", p + open);
    if (close < 0 || close === p + open) return false;
    const body = s.slice(p + open, close);
    if (!dbl && (/\s$/.test(body) || /^\d/.test(s.slice(close + 1)))) return false;
    if (!silent) {
      const t = state.push("math_inline", "", 0);
      t.content = body;
      t.markup = dbl ? "$$" : "$";
    }
    state.pos = close + open;
    return true;
  });
  // A $$ block on its own lines.
  md.block.ruler.after(
    "blockquote",
    "math_block",
    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    (state: any, start: number, end: number, silent: boolean) => {
      const first = state.src.slice(state.bMarks[start] + state.tShift[start], state.eMarks[start]).trim();
      if (!first.startsWith("$$")) return false;
      if (silent) return true;
      let content = "";
      let next = start;
      let found = false;
      const rest = first.slice(2);
      if (rest.length > 2 && rest.endsWith("$$")) {
        content = rest.slice(0, -2);
        found = true;
      } else {
        content = rest ? `${rest}\n` : "";
        for (next = start + 1; next < end; next++) {
          const line = state.src.slice(state.bMarks[next] + state.tShift[next], state.eMarks[next]);
          if (line.trim().endsWith("$$")) {
            content += line.trim().slice(0, -2);
            found = true;
            break;
          }
          content += `${line}\n`;
        }
      }
      if (!found) return false;
      state.line = next + 1;
      const t = state.push("math_block", "div", 0);
      t.block = true;
      t.content = content;
      t.map = [start, state.line];
      return true;
    },
    { alt: ["paragraph", "reference", "blockquote", "list"] },
  );
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  md.renderer.rules.math_inline = (tokens: any[], i: number) => tex(tokens[i].content, tokens[i].markup === "$$");
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  md.renderer.rules.math_block = (tokens: any[], i: number) => `<div class="mathb">${tex(tokens[i].content, true)}</div>\n`;
}

const md = new MarkdownIt({
  html: false,
  linkify: true,
  breaks: true,
  highlight: (code: string, lang: string) => {
    const l = (lang || "").trim().toLowerCase();
    try {
      const out = l && hljs.getLanguage(l) ? hljs.highlight(code, { language: l, ignoreIllegals: true }).value : esc(code);
      return `<pre class="hljs"><code>${out}</code></pre>`;
    } catch {
      return `<pre class="hljs"><code>${esc(code)}</code></pre>`;
    }
  },
})
  .use(taskLists, { enabled: false, label: true })
  .use(math);

/** A file path a reply names: a relative path with a folder or an absolute Windows path, ending in an extension. */
const PATH = /^(?:[A-Za-z]:[\\/]|\.{0,2}[\\/])?(?:[\w.()@+-]+[\\/])*[\w.()@+ -]*\.(?:mp4|mov|webm|mkv|png|jpe?g|gif|webp|bmp|svg|wav|mp3|m4a|flac|ogg|aac|json|md|txt|srt|vtt|csv|log|blend|js|mjs|ts|py|html|css)$/i;
const looksLikeFile = (t: string) => t.length < 260 && PATH.test(t.trim()) && /[\\/]/.test(t.trim());

/** Render a reply: markdown to HTML, then the chips and copy buttons. */
export function renderMarkdown(text: string): string {
  const tpl = document.createElement("template");
  tpl.innerHTML = md.render(text);
  // Inline code that names a file becomes a chip that opens it.
  for (const code of Array.from(tpl.content.querySelectorAll("code"))) {
    if (code.closest("pre")) continue;
    const t = code.textContent ?? "";
    if (!looksLikeFile(t)) continue;
    const chip = document.createElement("button");
    chip.type = "button";
    chip.className = "fchip";
    chip.dataset.file = t.trim();
    chip.title = `Open ${t.trim()}`;
    chip.textContent = t.trim().split(/[\\/]/).pop() ?? t;
    code.replaceWith(chip);
  }
  // Code blocks get a Copy button.
  for (const pre of Array.from(tpl.content.querySelectorAll("pre"))) {
    const wrap = document.createElement("div");
    wrap.className = "cb";
    const copy = document.createElement("button");
    copy.type = "button";
    copy.className = "copy";
    copy.textContent = "Copy";
    pre.replaceWith(wrap);
    wrap.append(copy, pre);
  }
  // Tables scroll sideways in a narrow chat.
  for (const table of Array.from(tpl.content.querySelectorAll("table"))) {
    const wrap = document.createElement("div");
    wrap.className = "tw";
    table.replaceWith(wrap);
    wrap.append(table);
  }
  return tpl.innerHTML;
}

/** Clicks inside a rendered reply: file chips open the preview, Copy copies, links copy their address. */
function onClick(e: MouseEvent) {
  const el = e.target as HTMLElement;
  const chip = el.closest<HTMLElement>(".fchip");
  if (chip?.dataset.file) {
    e.preventDefault();
    void previewFile(chip.dataset.file);
    return;
  }
  const copy = el.closest<HTMLElement>(".cb .copy");
  if (copy) {
    e.preventDefault();
    const code = copy.parentElement?.querySelector("pre")?.textContent ?? "";
    void navigator.clipboard.writeText(code).then(() => {
      copy.textContent = "Copied";
      setTimeout(() => (copy.textContent = "Copy"), 1500);
    });
    return;
  }
  const a = el.closest<HTMLAnchorElement>("a[href]");
  if (a) {
    e.preventDefault();
    void navigator.clipboard.writeText(a.href).then(() => tell(`Link copied: ${a.href}`));
  }
}

export default function Markdown(props: { text: string }) {
  const html = createMemo(() => renderMarkdown(props.text));
  return <div class="md" innerHTML={html()} onClick={onClick} />;
}
