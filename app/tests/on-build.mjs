// Runs one of these e2e suites against a development build on disk, with no dev server and no port: the browser
// asks for http://rw.test/ and Playwright's request routing answers from the build's folder. For a machine where a
// preview server can't be started, or to test two builds side by side (a fix and the commit before it).
//
// The browser preview (?chats=1, ?clip=1, its engine) is in development builds only (import.meta.env.DEV), so build
// with NODE_ENV=development, from app/:
//   PowerShell:  $env:NODE_ENV = "development"; node node_modules/vite/bin/vite.js build --outDir tests/out/dev-build; Remove-Item Env:NODE_ENV
//   bash:        NODE_ENV=development node node_modules/vite/bin/vite.js build --outDir tests/out/dev-build
// (tests/out is git-ignored), then run a suite on it (its own environment as usual: RW_PLAYWRIGHT, RW_SHOTS, RW_THEME, RW_BROWSER):
//   node tests/on-build.mjs tests/out/dev-build tests/autoplay.e2e.mjs [the suite's own arguments]
// RW_PREVIEW_URL is set to http://rw.test/ for the suite. The suite's own routes (the test clip for
// /preview-clip.mp4) still come first; anything not under rw.test goes to the network as usual.
import { createRequire } from "node:module";
import { readFile, stat } from "node:fs/promises";
import { extname, isAbsolute, join, relative, resolve } from "node:path";
import { pathToFileURL } from "node:url";

const [build, suite] = process.argv.slice(2);
if (!build || !suite) {
  console.error("Usage: node tests/on-build.mjs <development build folder> <tests/*.e2e.mjs> [the suite's arguments]");
  process.exit(2);
}
const root = resolve(build);
if (!(await stat(join(root, "index.html")).catch(() => null))) {
  console.error(`${root} has no index.html: build the app there first (see the top of this file).`);
  process.exit(2);
}
const HOST = "http://rw.test/";
const TYPES = {
  ".html": "text/html",
  ".js": "text/javascript",
  ".mjs": "text/javascript",
  ".css": "text/css",
  ".svg": "image/svg+xml",
  ".png": "image/png",
  ".jpg": "image/jpeg",
  ".json": "application/json",
  ".woff2": "font/woff2",
  ".woff": "font/woff",
  ".ttf": "font/ttf",
  ".mp4": "video/mp4",
  ".wasm": "application/wasm",
  ".cube": "text/plain",
};
async function serve(route) {
  const url = new URL(route.request().url());
  const file = resolve(root, `.${url.pathname === "/" ? "/index.html" : decodeURIComponent(url.pathname)}`);
  // Only files inside the build.
  const rel = relative(root, file);
  if (!rel || rel.startsWith("..") || isAbsolute(rel)) return route.fulfill({ status: 404, body: "" });
  try {
    await route.fulfill({ body: await readFile(file), contentType: TYPES[extname(file).toLowerCase()] ?? "application/octet-stream" });
  } catch {
    await route.fulfill({ status: 404, body: "" });
  }
}

// The suites load Playwright the same way (one module, so the browser they launch is this one).
const pw = process.env.RW_PLAYWRIGHT ? createRequire(join(process.env.RW_PLAYWRIGHT, "x.js"))("playwright") : await import("playwright");
const launch = pw.chromium.launch.bind(pw.chromium);
pw.chromium.launch = async (opts) => {
  const browser = await launch(opts);
  const newContext = browser.newContext.bind(browser);
  browser.newContext = async (o) => {
    const ctx = await newContext(o);
    await ctx.route(`${HOST}**`, serve);
    return ctx;
  };
  browser.newPage = async (o) => (await browser.newContext(o)).newPage();
  return browser;
};
process.env.RW_PREVIEW_URL = HOST;
// The suite sees its own arguments only, as when it's run directly: node <suite> ...
process.argv.splice(1, 2);
await import(pathToFileURL(resolve(suite)).href);
