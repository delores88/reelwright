// Stages the npm side of the payload evidence that the installer carries as plain files.
//   node tools/release/stage_npm.mjs <app dir> <output dir>
// The interface is bundled by Vite into the executable, so no package files exist at run time.
// To make the bundled packages inspectable (Syft reads a lock file in a directory scan), this writes
//   <out>/package.json         production dependencies only
//   <out>/package-lock.json    app/package-lock.json pruned to the production dependency tree
//   <out>/node_modules/<pkg>/package.json and its license files, copied from the installed packages
// The same folder ships in the installer as third-party/npm/. Dev tool only; nothing here runs in the app.
import fs from "node:fs";
import path from "node:path";

const [appDir, outDir] = process.argv.slice(2).map((p) => path.resolve(p));
if (!appDir || !outDir) throw new Error("usage: stage_npm.mjs <app dir> <output dir>");
const lock = JSON.parse(fs.readFileSync(path.join(appDir, "package-lock.json"), "utf8"));
const root = lock.packages[""];
const keep = {};
for (const [p, info] of Object.entries(lock.packages)) {
  if (p === "" || (!info.dev && !info.link)) keep[p] = info;
}
const prodRoot = { name: root.name, version: root.version, license: root.license, dependencies: root.dependencies };
const pruned = { name: lock.name, version: lock.version, lockfileVersion: lock.lockfileVersion, requires: true, packages: { "": prodRoot } };
for (const [p, info] of Object.entries(keep)) if (p) pruned.packages[p] = info;

fs.rmSync(outDir, { recursive: true, force: true });
fs.mkdirSync(outDir, { recursive: true });
fs.writeFileSync(path.join(outDir, "package.json"), JSON.stringify({ ...prodRoot, private: true }, null, 2) + "\n");
fs.writeFileSync(path.join(outDir, "package-lock.json"), JSON.stringify(pruned, null, 2) + "\n");

const LICENSE_FILE = /^(licen[sc]e|copying|notice|unlicense|copyright)([-_. ].*)?$/i;
let packages = 0;
for (const p of Object.keys(keep)) {
  if (!p) continue;
  const from = path.join(appDir, p);
  if (!fs.existsSync(path.join(from, "package.json"))) throw new Error(`installed package missing: ${p} (run npm ci in app/ first)`);
  const to = path.join(outDir, p);
  fs.mkdirSync(to, { recursive: true });
  fs.copyFileSync(path.join(from, "package.json"), path.join(to, "package.json"));
  for (const e of fs.readdirSync(from, { withFileTypes: true })) {
    if (e.isFile() && LICENSE_FILE.test(e.name) && !/\.(js|ts|json)$/i.test(e.name)) fs.copyFileSync(path.join(from, e.name), path.join(to, e.name));
  }
  packages++;
}
console.log(`staged ${packages} production npm packages in ${outDir}`);
