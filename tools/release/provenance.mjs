// Records which commit and which bytes a staged build came from (written by build.ps1, checked by gen_release.mjs).
//   node tools/release/provenance.mjs <stage dir> <rw-motion Skia output dir>
// Fails if the shipping inputs (app, crates, assets, components, Cargo.toml, Cargo.lock) have uncommitted edits.
// Covers the installer, reelwright.exe, rw-worker.exe, every film-engine program and bundled resource in
// engine-programs.json (one commit, one record), the npm lock, the interface files and the Skia archive used.
import { skiaMemberHashes } from "./license-notices.mjs";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const repo = path.resolve(here, "..", "..");
const stage = path.resolve(process.argv[2] ?? "");
const git = (...a) => execFileSync("git", a, { cwd: repo, encoding: "utf8" });
const sha256 = (f) => createHash("sha256").update(fs.readFileSync(f)).digest("hex");
// components/ is shipping input: rw-components.exe compiles in the SHA-256 of its catalog.
// These inputs select and verify the OAuth registration compiled into the desktop host.
const SHIPPING = ["app", "crates", "assets", "components", "Cargo.toml", "Cargo.lock", "tools/release/oauth-clients.json", "tools/release/build.ps1", "tools/release/provenance.mjs"];
const dirty = git("status", "--porcelain", "--", ...SHIPPING).split("\n").filter((l) => l && !/^.. app\/(stage|dist|node_modules)\//.test(l));
if (dirty.length) throw new Error(`Refusing to record a build with uncommitted shipping changes:\n${dirty.join("\n")}`);
const engine = JSON.parse(fs.readFileSync(path.join(here, "engine-programs.json"), "utf8"));
const dd = path.join(repo, "app", "dist");
const all = (d) => fs.readdirSync(d, { withFileTypes: true }).flatMap((e) => (e.isDirectory() ? all(path.join(d, e.name)) : [path.join(d, e.name)]));
const dist = {};
for (const f of all(dd).sort()) dist[path.relative(dd, f).replace(/\\/g, "/")] = sha256(f);
const files = {};
const missing = [];
for (const n of ["installer.exe", "reelwright.exe", "rw-worker.exe", ...engine.programs.map((p) => p.file)]) {
  const staged = path.join(stage, n);
  const program = engine.programs.find((p) => p.file === n);
  if (!fs.existsSync(staged) && program?.needs) {
    missing.push({ file: n, needs: program.needs });
    continue;
  }
  files[n] = sha256(staged);
}
const resources = {};
for (const r of engine.resources) {
  const staged = path.join(stage, r.file);
  resources[r.file] = fs.existsSync(staged) ? { sha256: sha256(staged), source: r.source } : { missing: true, source: r.source };
}
files["package-lock.json"] = sha256(path.join(repo, "app", "package-lock.json"));
const skiaArchive = process.env.RW_SKIA_ARCHIVE ? path.resolve(process.env.RW_SKIA_ARCHIVE) : null;
const skia = skiaArchive
  ? { archive: path.basename(skiaArchive), sha256: sha256(skiaArchive), bytes: fs.statSync(skiaArchive).size }
  : { archive: null, note: "fetched by the skia-bindings build script (RW_SKIA_ARCHIVE not set)" };
if (!process.argv[3]) throw new Error("Missing rw-motion Skia build output directory");
skia.members = skiaMemberHashes(process.argv[3]);
const linkedinClient = process.env.RW_LINKEDIN_CLIENT_ID;
const linkedinClientConfigured = Boolean(linkedinClient);
if (linkedinClientConfigured) {
  const pin = JSON.parse(fs.readFileSync(path.join(here, "oauth-clients.json"), "utf8")).linkedinClientIdSha256;
  if (createHash("sha256").update(linkedinClient).digest("hex") !== pin ||
      !fs.readFileSync(path.join(stage, "reelwright.exe")).includes(Buffer.from(linkedinClient))) {
    throw new Error("The staged desktop host does not contain the approved LinkedIn public registration.");
  }
}
const record = { commit: git("rev-parse", "HEAD").trim(), dirty: false, linkedinClientConfigured, files, missing, resources, skia, dist };
fs.writeFileSync(path.join(stage, "build-provenance.json"), JSON.stringify(record, null, 2) + "\n");
console.log(`build provenance recorded for ${git("rev-parse", "--short", "HEAD").trim()}: ${Object.keys(files).length} files, ${Object.keys(resources).length} resources`);
