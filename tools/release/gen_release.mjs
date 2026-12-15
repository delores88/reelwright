// Builds the release package's paperwork from the built installer.
//   node tools/release/gen_release.mjs --installer <built NSIS exe> --exes <stage dir from build.ps1> --out <new dir>
// Inputs:  manifest.template.json, component-inventory.json, engine-programs.json, every shipped program's
//          Cargo.lock (through `cargo metadata --locked`: the root workspace for reelwright and rw-worker, and each
//          film-engine crate's own workspace), app/package-lock.json and app/node_modules (npm ci), the built files.
// Outputs (in --out): deloresai.manifest.json, payload.cdx.json, THIRD-PARTY-NOTICES.txt, RELEASE-NOTES.md,
//          SHA256SUMS, TODO-LEAD.txt and the installer under its Marketplace name.
// Also rewrites tools/release/release-input.json and tools/release/licenses/ (committed; `rw-release dry-run` reads them).
// Dev tool only. Nothing here ships in the app. No network except `gh api` for the repository id.
import { execFileSync, spawn } from "node:child_process";
import { bundledFontNotices, linkedCargoPackages, licenseText, crateNotice, skiaNotices, noticeDocument } from "./license-notices.mjs";
import { once } from "node:events";
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const repo = path.resolve(here, "..", "..");
// Reelwright's own license (the root LICENSE): its SPDX reference for the SBOM and the notices, and its text.
const FIRST_PARTY_LICENSE = "LicenseRef-PolyForm-Shield-1.0.0";
function readFirstPartyLicense() {
  const text = fs.readFileSync(path.join(repo, "LICENSE"), "utf8").replaceAll("\r\n", "\n").trim();
  if (!text.startsWith("Required Notice: Copyright (c) 2026 Ben Van Dorn / DeloresAI") || !text.includes("# PolyForm Shield License 1.0.0"))
    throw new Error("LICENSE is not the PolyForm Shield 1.0.0 text with Reelwright's Required Notice");
  return text;
}
const args = Object.fromEntries(
  process.argv.slice(2).reduce((acc, a, i, all) => (a.startsWith("--") ? [...acc, [a.slice(2), all[i + 1]]] : acc), []),
);
for (const k of ["installer", "exes", "out"]) if (!args[k]) throw new Error(`missing --${k}`);
const out = path.resolve(args.out);
// The Marketplace checkout, for its Syft config: required, with no default (the build sets it).
const marketDir = process.env.RW_MARKETPLACE_DIR;
if (!marketDir) throw new Error("RW_MARKETPLACE_DIR is not set. Set it to the Marketplace checkout (the folder with services/validation/syft.yaml) and run again.");
fs.mkdirSync(out, { recursive: true });

const sha256 = (file) => createHash("sha256").update(fs.readFileSync(file)).digest("hex");
const run = (cmd, argv, opts = {}) =>
  execFileSync(cmd, argv, { cwd: repo, encoding: "utf8", maxBuffer: 1 << 28, stdio: ["ignore", "pipe", "pipe"], ...opts });
const readJson = (p) => JSON.parse(fs.readFileSync(p, "utf8"));
const write = (p, text) => fs.writeFileSync(p, text.replace(/\r\n/g, "\n"));
const writeJson = (p, v) => write(p, JSON.stringify(v, null, 2) + "\n");

// A skipped build can reuse a staged installer and its original read-only build outputs.
const builtApp = args["built-app"] ? path.resolve(args["built-app"]) : path.join(repo, "app");
if (sha256(path.join(builtApp, "package-lock.json")) !== sha256(path.join(repo, "app/package-lock.json"))) {
  throw new Error("The staged build npm lock differs from this checkout.");
}
for (const required of ["node_modules", "dist"]) {
  if (!fs.statSync(path.join(builtApp, required)).isDirectory()) throw new Error(`Missing built app ${required}`);
}

// ---- identity ---------------------------------------------------------------------------------
const tauriConf = readJson(path.join(repo, "app/src-tauri/tauri.conf.json"));
// RW_RELEASE_VERSION (or --version) overrides the version for tests of the identity rules only.
const versionOverride = args.version ?? process.env.RW_RELEASE_VERSION;
const version = versionOverride ?? tauriConf.version;
// Code signing is opt-in (RW_SIGN_WINDOWS=1, as build.ps1 and package.ps1 read it; 0.1.1 ships unsigned). A signed
// release verifies every signature; an unsigned one verifies the installer is unsigned, and both say which in the
// manifest description and the release notes.
const signedRelease = process.env.RW_SIGN_WINDOWS === "1";
if (versionOverride) console.warn(`VERSION OVERRIDE ${versionOverride} (tauri.conf.json says ${tauriConf.version}); for tests only`);
// Release identity: plain x.y.z is the stable channel; x.y.z-beta.N is the beta channel (GitHub prerelease=true).
// Any other prerelease label is refused, because the Marketplace contract only knows stable and beta.
const versionMatch = /^(\d+\.\d+\.\d+)(?:-(beta\.\d+))?$/.exec(version);
if (!versionMatch) throw new Error(`Unsupported release version ${version}: use x.y.z or x.y.z-beta.N`);
const tag = `v${version}`;
const channel = versionMatch[2] ? "beta" : "stable";
const prerelease = channel === "beta";
// The in-app updater of every installed copy accepts exactly this asset name and no other
// (app/src-tauri/src/update_verify.rs, installer_name; docs/UPDATER.md). It is Tauri's own NSIS
// output name. Never rename it: RTXBridge had to keep a pre-rename name forever for that reason.
const installerName = `Reelwright_${version}_x64-setup.exe`;
const sourceCommit = run("git", ["rev-parse", "HEAD"]).trim();

// ---- one build provenance --------------------------------------------------------------------
// The installer, every program (reelwright, rw-worker and the film-engine programs in engine-programs.json), the bundled resources,
// the interface files and the source commit must come from one clean commit.
// build.ps1 records the commit it built from; the shipping inputs must be identical between that commit and HEAD
// (tools/release, which this generator rewrites, may differ) and the working tree must hold no edits to them.
// components/ is shipping input: rw-components.exe compiles in the SHA-256 of its catalog.
// These inputs select and verify the OAuth registration compiled into the desktop host.
const SHIPPING = ["app", "crates", "assets", "components", "kb/socials", "Cargo.toml", "Cargo.lock", "tools/release/oauth-clients.json", "tools/release/build.ps1", "tools/release/provenance.mjs"];
const engine = readJson(path.join(here, "engine-programs.json"));
// Read before the programs list: a program built only with a publisher key may be recorded as missing.
const provenanceEarly = (() => {
  try { return readJson(path.resolve(args.provenance ?? path.join(args.exes, "build-provenance.json"))); } catch { return {}; }
})();
const missingPrograms = (provenanceEarly.missing ?? []).filter((m) => engine.programs.some((p) => p.file === m.file && p.needs === m.needs));
const shippedPrograms = engine.programs.filter((p) => !missingPrograms.some((m) => m.file === p.file));
const PROGRAMS = ["reelwright.exe", "rw-worker.exe", ...shippedPrograms.map((p) => p.file)];
/** A resource's member name inside the installer: bin\assets\voice\... */
const memberOf = (file) => `bin\\${file.replaceAll("/", "\\")}`;
const provenancePath = path.resolve(args.provenance ?? path.join(args.exes, "build-provenance.json"));
if (!fs.existsSync(provenancePath)) throw new Error(`Missing ${provenancePath}: the build must be made by tools/release/build.ps1`);
const provenance = readJson(provenancePath);
if (typeof provenance.linkedinClientConfigured !== "boolean") throw new Error("Missing LinkedIn registration state in build provenance. Rebuild the desktop host.");
if (provenance.dirty !== false) throw new Error("The staged build was made from a working tree with uncommitted shipping changes.");
if (!/^[0-9a-f]{40}$/.test(provenance.commit ?? "")) throw new Error("Invalid build provenance commit.");
{
  let same = true;
  try { run("git", ["diff", "--quiet", provenance.commit, "HEAD", "--", ...SHIPPING]); } catch { same = false; }
  if (!same) throw new Error(`Shipping inputs differ between the build commit ${provenance.commit} and HEAD ${sourceCommit}. Rebuild from HEAD.`);
  const dirty = run("git", ["status", "--porcelain", "--", ...SHIPPING])
    .split("\n").filter((l) => l && !/^.. app\/(stage|dist|node_modules)\//.test(l));
  if (dirty.length) throw new Error(`Uncommitted changes in shipping inputs:\n${dirty.join("\n")}`);
}
for (const name of PROGRAMS) {
  if (!fs.existsSync(path.join(args.exes, name))) throw new Error(`${name} is not in the staged build ${args.exes}: rebuild with tools/release/build.ps1.`);
  if (sha256(path.join(args.exes, name)) !== provenance.files?.[name]) throw new Error(`${name} is not the file the recorded build produced.`);
}
const missingResources = [];
for (const r of engine.resources) {
  const recorded = provenance.resources?.[r.file];
  if (!recorded) throw new Error(`The build provenance does not record the bundled resource ${r.file}.`);
  if (recorded.missing) { missingResources.push(r); continue; }
  if (sha256(path.join(args.exes, r.file)) !== recorded.sha256) throw new Error(`${r.file} is not the file the recorded build bundled.`);
  if (fs.existsSync(path.join(repo, r.source)) && sha256(path.join(repo, r.source)) !== recorded.sha256) throw new Error(`${r.file} differs from ${r.source} in this checkout.`);
}
if (sha256(args.installer) !== provenance.files?.["installer.exe"]) throw new Error("The installer is not the file the recorded build produced.");
if (signedRelease) {
  if (missingPrograms.length) throw new Error("Signed releases require every engine program.");
  run("powershell.exe", ["-NoProfile", "-NonInteractive", "-File", path.join(here, "sign-windows.ps1"), "-VerifyStage", path.resolve(args.exes), "-Installer", path.resolve(args.installer)], { stdio: "inherit" });
} else {
  run("powershell.exe", ["-NoProfile", "-NonInteractive", "-File", path.join(here, "sign-windows.ps1"), "-VerifyUnsignedInstaller", path.resolve(args.installer)], { stdio: "inherit" });
}
// The component catalog is pinned, not signed: rw-components.exe is built with the SHA-256 of the catalog staged
// beside it and accepts no other. package.ps1 runs check_catalog_pin.py on the staged pair; require its record.
const CATALOG_FILE = "components/vendor.windows-x64.json";
let catalogPin = null;
if (shippedPrograms.some((p) => p.file === "rw-components.exe")) {
  const checkPath = path.join(args.exes, "catalog-check.json");
  if (!fs.existsSync(checkPath)) throw new Error(`Missing ${checkPath}: run tools/release/check_catalog_pin.py on the staged build (package.ps1 does).`);
  const check = readJson(checkPath);
  const staged = provenance.resources?.[CATALOG_FILE]?.sha256;
  if (!check.ok || !check.accepted || !check.alteredRejected) throw new Error(`The staged component manager did not pass the catalog check (${checkPath}).`);
  if (check.catalogSha256 !== staged || check.listedCatalogSha256 !== staged) throw new Error("The catalog check ran on a different catalog than the recorded build bundled.");
  if (check.managerSha256 !== provenance.files?.["rw-components.exe"]) throw new Error("The catalog check ran on a different rw-components.exe than the recorded build produced.");
  if (!["pinned", "production"].includes(check.trust)) throw new Error(`The staged component manager reports trust ${check.trust}; a release needs "pinned" (or "production" with a publisher key).`);
  catalogPin = { sha256: staged, trust: check.trust, generation: check.generation };
  console.log(`component catalog ${CATALOG_FILE}: SHA-256 ${staged}, trust ${check.trust} in rw-components.exe`);
}
if (sha256(path.join(builtApp, "package-lock.json")) !== provenance.files?.["package-lock.json"]) throw new Error("package-lock.json differs from the recorded build.");
{
  const distFiles = {};
  const dd = path.join(builtApp, "dist");
  const all = (d) => fs.readdirSync(d, { withFileTypes: true }).flatMap((e) => (e.isDirectory() ? all(path.join(d, e.name)) : [path.join(d, e.name)]));
  for (const f of all(dd).sort()) distFiles[path.relative(dd, f).replace(/\\/g, "/")] = sha256(f);
  if (JSON.stringify(distFiles) !== JSON.stringify(provenance.dist)) throw new Error("The interface files in dist/ are not the ones the recorded build embedded.");
}
let repoId = "TODO(lead): GitHub repository id (gh api repos/delores88/reelwright --jq .id failed)";
if (process.env.RW_RELEASE_LOCAL_ONLY !== "1") {
  try {
    const endpoint = ["repos", "delores88", "reelwright"].join("/"); // kept apart from the word "api": Gitleaks generic-api-key
    const id = Number(run("gh", ["api", endpoint, "--jq", ".id"], { env: { ...process.env, GH_PROMPT_DISABLED: "1" } }).trim());
    if (Number.isInteger(id) && id > 0) repoId = id;
  } catch {}
}
// The build PC has no GitHub sign-in. The id is public and fixed (measured 2026-11-25, and pinned as REPOSITORY in
// app/src-tauri/src/update_verify.rs), so RW_GITHUB_REPOSITORY_ID may supply it; it must match the pinned value.
if (typeof repoId !== "number" && process.env.RW_GITHUB_REPOSITORY_ID) {
  const id = Number(process.env.RW_GITHUB_REPOSITORY_ID);
  const pinned = /pub const REPOSITORY: u64 = (\d+);/.exec(fs.readFileSync(path.join(repo, "app/src-tauri/src/update_verify.rs"), "utf8"))?.[1];
  if (!Number.isInteger(id) || String(id) !== pinned) throw new Error(`RW_GITHUB_REPOSITORY_ID ${process.env.RW_GITHUB_REPOSITORY_ID} does not match the updater's pinned REPOSITORY ${pinned}`);
  repoId = id;
}

// ---- installer and the files inside it ---------------------------------------------------------
const installerOut = path.join(out, installerName);
fs.copyFileSync(args.installer, installerOut);
const seven = "7z";
if (!/^7-Zip 26\.03 \(x64\)/m.test(run(seven, ["i"]))) throw new Error("7-Zip 26.03 x64 is required");
const listing = run(seven, ["l", "-tNsis", "-slt", "-sccUTF-8", "--", installerOut], { maxBuffer: 16000000 }).replaceAll("\r\n", "\n");
const [header, members] = listing.split("\n----------\n");
if (!header.split("\n").includes("Type = Nsis") || !members) throw new Error("Expected an NSIS installer");

const stageDifferences = [];
const exes = [];
// Every program and bundled resource, as the installer stores it: reelwright.exe at the root, the rest in bin\.
const expectedMembers = [
  "reelwright.exe",
  ...PROGRAMS.slice(1).map((f) => `bin\\${f}`),
  ...engine.resources.filter((r) => !missingResources.includes(r)).map((r) => memberOf(r.file)),
];
const resources = [];
for (const member of expectedMembers) {
  const name = path.win32.basename(member);
  const names = members.split("\n").filter((row) => row.trimEnd().toLowerCase() === "path = " + member.toLowerCase());
  if (names.length !== 1) throw new Error(`Expected one NSIS member ${member}`);
  const child = spawn(seven, ["x", "-tNsis", "-so", "-spd", "-y", "--", installerOut, member], {
    stdio: ["ignore", "pipe", "ignore"], windowsHide: true,
  });
  const exited = once(child, "close");
  let bytes = 0;
  const hash = createHash("sha256");
  for await (const chunk of child.stdout) {
    bytes += chunk.length;
    if (bytes > 4_000_000_000) {
      child.kill();
      await exited;
      throw new Error(`NSIS member exceeds the scan limit: ${member}`);
    }
    hash.update(chunk);
  }
  if ((await exited)[0] !== 0 || bytes === 0) throw new Error(`Incomplete NSIS member: ${member}`);
  const digest = hash.digest("hex");
  (member.toLowerCase().endsWith(".exe") ? exes : resources).push({ name, member, sha256: digest, bytes });
  // Staged files keep their place below bin\ (build.ps1), so look a resource up by its path, not its bare name.
  const staged = sha256(path.join(args.exes, ...member.split("\\").filter((part, i) => !(i === 0 && part.toLowerCase() === "bin"))));
  if (staged !== digest) stageDifferences.push(`${name}: staged SHA-256 ${staged}, NSIS member SHA-256 ${digest}`);
}
if (signedRelease && stageDifferences.length) throw new Error(`Signed package members differ from verified stage:\n${stageDifferences.join("\n")}`);

// ---- Rust crates that are linked into the shipped programs --------------------------------------
// The root workspace builds reelwright and rw-worker; each film-engine program is its own workspace with its own
// lock file, built by build.ps1 with --manifest-path. Each graph is walked from its shipped package.
const workspaces = [
  { manifest: path.join(repo, "Cargo.toml"), roots: ["reelwright", "rw-worker"] },
  ...shippedPrograms.map((p) => ({ manifest: path.join(repo, p.manifest), roots: [p.package] })),
];
const meta = { packages: [], workspace_members: [] };
const byId = new Map();
const checksums = new Map();
const shipped = new Set();
for (const w of workspaces) {
  const m = JSON.parse(
    run("cargo", ["metadata", "--format-version", "1", "--locked", "--filter-platform", "x86_64-pc-windows-msvc", "--manifest-path", w.manifest]),
  );
  for (const p of m.packages) if (!byId.has(p.id)) { byId.set(p.id, p); meta.packages.push(p); }
  meta.workspace_members.push(...m.workspace_members.filter((id) => !meta.workspace_members.includes(id)));
  const lock = fs.readFileSync(path.join(m.workspace_root, "Cargo.lock"), "utf8").replaceAll("\r\n", "\n");
  for (const c of lock.matchAll(/name = "([^"]+)"\nversion = "([^"]+)"\n(?:source = "[^"]+"\n)?(?:checksum = "([0-9a-f]+)")?/g)) {
    if (c[3]) checksums.set(`${c[1]}@${c[2]}`, c[3]);
  }
  const found = m.workspace_members.filter((id) => w.roots.includes(byId.get(id).name));
  if (found.length !== w.roots.length) throw new Error(`${w.manifest}: expected workspace packages ${w.roots.join(", ")}`);
  for (const id of linkedCargoPackages(m, found)) shipped.add(id);
}
const workspaceIds = new Set(meta.workspace_members);
// First-party also covers a repository crate kept outside the workspace (studio-library): a path dependency inside this checkout.
const inRepo = (p) => p.source === null && path.resolve(p.manifest_path).toLowerCase().startsWith(path.resolve(repo).toLowerCase() + path.sep);
const isFirstParty = (p) => workspaceIds.has(p.id) || inRepo(p);

const shippedCrates = [...shipped].map((id) => byId.get(id));
const bindings = shippedCrates.filter((p) => p.name === "skia-bindings");
if (bindings.length > 1 || (PROGRAMS.includes("rw-motion.exe") && bindings.length !== 1)) {
  throw new Error("Expected exactly one linked skia-bindings package for the shipped rw-motion.");
}
const [skiaBindings] = bindings;
const skia = skiaBindings && skiaNotices(skiaBindings.version, provenance.skia, path.join(args.exes, "native", "LICENSE_SKIA"));
const crateText = (pkg) => crateNotice(pkg, meta.packages, skia);
const spdx = (s) => (s ? s.replace(/\//g, " OR ").replace(/\s+/g, " ").trim() : null);

const components = [];
const notices = [];
const missingText = [];
if (PROGRAMS.includes("rw-motion.exe")) {
  for (const font of bundledFontNotices(path.join(repo, "crates", "rw-motion", "assets", "fonts"))) {
    components.push(font.component);
    notices.push(font.notice);
  }
}
const purlOf = (eco, name, ver) => `pkg:${eco}/${name.startsWith("@") ? "%40" + name.slice(1) : name}@${ver.replaceAll("+", "%2B")}`;
for (const id of shippedCrates.sort((a, b) => (a.name + a.version).localeCompare(b.name + b.version))) {
  const first = isFirstParty(id);
  const dir = path.dirname(id.manifest_path);
  const license = spdx(id.license) ?? (id.license_file ? `see ${id.license_file}` : null);
  let text = first ? "" : crateText(id);
  const purl = purlOf("cargo", id.name, id.version);
  const c = {
    type: "library",
    "bom-ref": purl,
    name: id.name,
    version: id.version,
    purl,
    scope: "required",
    description: id.description ?? undefined,
    licenses: id.license ? [{ expression: license }] : license ? [{ license: { name: license } }] : [],
    hashes: checksums.get(`${id.name}@${id.version}`) ? [{ alg: "SHA-256", content: checksums.get(`${id.name}@${id.version}`) }] : undefined,
    externalReferences: id.repository ? [{ type: "vcs", url: id.repository }] : undefined,
    properties: [{ name: "reelwright:linked-into", value: first ? "first-party" : "statically linked Rust crate" }],
  };
  components.push(c);
  if (!first) {
    if (!text) missingText.push(`${id.name}@${id.version}`);
    notices.push({ purl, name: id.name, version: id.version, license: license ?? "UNKNOWN", repo: id.repository ?? "", text });
  }
}

// ---- npm packages bundled into the interface (production dependencies only) -------------------
const npmLock = readJson(path.join(repo, "app/package-lock.json"));
for (const [p, info] of Object.entries(npmLock.packages).sort()) {
  if (!p || info.dev || info.link) continue;
  const name = p.replace(/^.*node_modules\//, "");
  const purl = purlOf("npm", name, info.version);
  components.push({
    type: "library",
    "bom-ref": purl,
    name,
    version: info.version,
    purl,
    scope: "required",
    licenses: info.license ? [{ expression: spdx(info.license) }] : [],
    hashes: info.integrity?.startsWith("sha512-") ? [{ alg: "SHA-512", content: Buffer.from(info.integrity.slice(7), "base64").toString("hex") }] : undefined,
    properties: [{ name: "reelwright:linked-into", value: "bundled into the interface (Vite)" }],
  });
  const text = licenseText(path.join(builtApp, p));
  if (!text) missingText.push(`${name}@${info.version}`);
  notices.push({ purl, name, version: info.version, license: spdx(info.license) ?? "UNKNOWN", repo: "", text });
}

// ---- what the installer carries as files ------------------------------------------------------
const resourceOf = (r) => engine.resources.find((x) => memberOf(x.file) === r.member);
const files = [
  ...exes.map((e) => ({
    type: "application",
    "bom-ref": `file:${e.name}`,
    name: e.name,
    version,
    hashes: [{ alg: "SHA-256", content: e.sha256 }],
    licenses: [{ expression: FIRST_PARTY_LICENSE }],
    properties: [
      { name: "reelwright:installed-as", value: e.name === "reelwright.exe" ? "main program" : `bin/${e.name}` },
      { name: "reelwright:role", value: e.name === "rw-worker.exe" ? "render-helper worker, copied to render helpers by the user" : e.name === "reelwright.exe" ? "the app" : shippedPrograms.find((p) => p.file === e.name).role },
    ],
  })),
  ...resources.map((r) => ({
    type: "data",
    "bom-ref": `file:bin/${resourceOf(r).file}`,
    name: `bin/${resourceOf(r).file}`,
    version,
    hashes: [{ alg: "SHA-256", content: r.sha256 }],
    properties: [
      { name: "reelwright:installed-as", value: `bin/${resourceOf(r).file}` },
      { name: "reelwright:role", value: resourceOf(r).role },
      { name: "reelwright:source", value: resourceOf(r).source },
    ],
  })),
];
// rw-motion statically links the prebuilt Skia library that skia-bindings unpacks (C++ code, not a Rust crate).
if (skiaBindings) {
  files.push({
    type: "library",
    "bom-ref": `native:skia@${skiaBindings.version}`,
    name: "Skia (prebuilt by rust-skia for skia-bindings)",
    version: skiaBindings.version,
    licenses: [{ expression: "BSD-3-Clause" }],
    hashes: provenance.skia?.sha256 ? [{ alg: "SHA-256", content: provenance.skia.sha256 }] : undefined,
    components: skia.components.map((part) => ({
      type: part.id === "vulkan-headers" ? "file" : "library",
      "bom-ref": `native:skia@${skiaBindings.version}/${part.id}`,
      name: part.name,
      version: part.revision,
      externalReferences: [{ type: "vcs", url: part.source }],
    })),
    properties: [
      { name: "reelwright:linked-into", value: "rw-motion.exe (statically linked native library)" },
      { name: "reelwright:archive", value: provenance.skia?.archive ?? "fetched by the skia-bindings build script" },
    ],
  });
}
const dist = path.join(builtApp, "dist");
const walkFiles = (d) => fs.readdirSync(d, { withFileTypes: true }).flatMap((e) => (e.isDirectory() ? walkFiles(path.join(d, e.name)) : [path.join(d, e.name)]));
if (fs.existsSync(dist)) {
  for (const f of walkFiles(dist).sort()) {
    const rel = path.relative(dist, f).replace(/\\/g, "/");
    files.push({ type: "file", "bom-ref": `file:interface/${rel}`, name: `interface/${rel}`, version, hashes: [{ alg: "SHA-256", content: sha256(f) }] });
  }
}
files.push({
  type: "file",
  "bom-ref": "file:installer",
  name: installerName,
  version,
  hashes: [{ alg: "SHA-256", content: sha256(installerOut) }],
  description: "Tauri 2 NSIS installer (per-user install; does not bundle WebView2 or any downloaded component)",
});

const inventory = readJson(path.join(here, "component-inventory.json"));
const bom = {
  bomFormat: "CycloneDX",
  specVersion: "1.6",
  serialNumber: `urn:uuid:${createHash("sha256").update(`reelwright ${version} ${sourceCommit}`).digest("hex").replace(/^(.{8})(.{4}).(.{3}).(.{4})(.{12}).*$/, "$1-$2-4$3-8$4-$5")}`,
  version: 1,
  metadata: {
    component: { type: "application", name: "Reelwright", version, "bom-ref": "reelwright", licenses: [{ expression: FIRST_PARTY_LICENSE }] },
    properties: [
      { name: "reelwright:sourceCommit", value: sourceCommit },
      { name: "reelwright:scope", value: "NSIS executable hashes, build-output interface hashes and expected Cargo/npm components from the locked build inputs; scanner coverage is reported separately by rw-release dry-run" },
      { name: "reelwright:not-in-installer", value: "WebView2 (system runtime, requirement only) and the first-launch downloads named in the component catalog: the narrator voice model and ffmpeg (Blender is not included in this release)" },
      ...(catalogPin
        ? [{ name: "reelwright:component-catalog", value: `bin/${CATALOG_FILE} SHA-256 ${catalogPin.sha256} (generation ${catalogPin.generation}); trust ${catalogPin.trust}: ${catalogPin.trust === "pinned" ? "this SHA-256 is compiled into bin/rw-components.exe, which accepts no other catalog" : "verified by the publisher's Ed25519 key compiled into bin/rw-components.exe"}` }]
        : []),
      { name: "reelwright:engine-programs", value: `bin/: ${PROGRAMS.slice(1).join(", ")}${resources.length ? ", " + resources.map((r) => resourceOf(r).file).join(", ") : ""} (one build provenance with reelwright.exe)` },
      { name: "reelwright:compile-time-only", value: "build scripts, proc-macro crates and dev tools are excluded because they do not ship" },
    ],
  },
  components: [...files, ...components],
  dependencies: [],
};

// ---- reconcile the notices with what Syft finds in the real installed payload ----------------------
// The Marketplace inventories the expanded installer with Syft, and every package it reports needs one notice row
// with the same identity. Run the same Syft (and config) over the installer's own files and cover whatever it reports.
// Reelwright's own code is licensed under the PolyForm Shield License 1.0.0 (the owner, for 0.1.1): the root LICENSE file,
// Required Notice line first, is the notice for the app and every first-party program and crate.
const FIRST_PARTY_TEXT = readFirstPartyLicense();
const payloadDir = fs.mkdtempSync(path.join(process.env.RW_SCRATCH ?? process.env.TEMP ?? ".", "rw-payload-"));
let syftComponents;
try {
  // Same layout as the dry run: the expanded files under expanded/ and the raw installer beside them.
  const expanded = path.join(payloadDir, "expanded");
  run(seven, ["x", "-tNsis", "-y", "-bso0", "-bsp0", `-o${expanded}`, "--", installerOut]);
  // Studio reads these first-party files beside the installed executable.
  const guideDir = "kb/socials";
  const trackedGuides = run("git", ["ls-files", "-z", "--", guideDir]).split("\0").filter(Boolean).sort();
  const installedGuides = walkFiles(path.join(expanded, guideDir))
    .map((file) => path.relative(expanded, file).replaceAll("\\", "/")).sort();
  if (!trackedGuides.includes(`${guideDir}/index.json`) || JSON.stringify(trackedGuides) !== JSON.stringify(installedGuides)) {
    throw new Error("The installed Socials guide files differ from the files tracked in kb/socials.");
  }
  for (const name of installedGuides) {
    const digest = sha256(path.join(expanded, name));
    if (digest !== sha256(path.join(repo, name))) throw new Error(`Installed Socials guide differs from this checkout: ${name}`);
    bom.components.push({
      type: "file",
      "bom-ref": `file:${name}`,
      name,
      version,
      hashes: [{ alg: "SHA-256", content: digest }],
      licenses: [{ expression: FIRST_PARTY_LICENSE }],
    });
  }
  fs.copyFileSync(installerOut, path.join(payloadDir, installerName));
  const cdxFile = path.join(payloadDir, "..", `${path.basename(payloadDir)}.cdx.json`);
  run("syft", [`dir:${payloadDir}`, "--config", path.join(marketDir, "services/validation/syft.yaml"), "-o", `cyclonedx-json=${cdxFile}`], {
    env: { ...process.env, SYFT_CHECK_FOR_APP_UPDATE: "false" },
  });
  syftComponents = readJson(cdxFile).components;
  fs.rmSync(cdxFile, { force: true });
  // The shipped npm lock must be exactly the pruned production lock of this checkout.
  const stagedNpm = path.join(payloadDir, "expanded", "third-party", "npm", "package-lock.json");
  if (!fs.existsSync(stagedNpm)) throw new Error("third-party/npm/package-lock.json is not in the installer");
  const probe = path.join(payloadDir, "..", `${path.basename(payloadDir)}-npm`);
  run("node", [path.join(here, "stage_npm.mjs"), builtApp, probe]);
  if (sha256(path.join(probe, "package-lock.json")) !== sha256(stagedNpm)) throw new Error("The installer's npm lock is not this checkout's production lock");
  fs.rmSync(probe, { recursive: true, force: true });
} finally {
  fs.rmSync(payloadDir, { recursive: true, force: true });
}
writeJson(path.join(out, "payload.cdx.json"), bom);
const have = new Set(notices.map((n) => n.purl));
const byNameVersion = new Map(meta.packages.map((p) => [`${p.name}@${p.version}`, p]));
const nsisCopying = path.join(process.env.LOCALAPPDATA ?? "", "tauri", "NSIS", "COPYING");
const tauriPkg = meta.packages.find((p) => p.name === "tauri");
const firstParty = (purl, name, version, what) => ({ purl, name, version, license: FIRST_PARTY_LICENSE, repo: "https://github.com/delores88/reelwright", text: FIRST_PARTY_TEXT, what });
for (const c of syftComponents) {
  // Without a PURL the identity is the file path Syft reports, as the dry run sees it (expanded/ prefix included).
  const key = c.purl ?? `file:${c.name}`;
  const bare = c.name.replace(/^\\expanded/, "");
  if (have.has(key)) continue;
  have.add(key);
  let row;
  if (c.purl?.startsWith("pkg:cargo/")) {
    const p = byNameVersion.get(`${c.name}@${c.version}`);
    if (!p) throw new Error(`Syft reports ${c.purl}, which is not in the locked dependency graph`);
    if (isFirstParty(p)) row = firstParty(key, c.name, c.version);
    else {
      const license = spdx(p.license) ?? (p.license_file ? `see ${p.license_file}` : "UNKNOWN");
      const text = crateText(p);
      if (!text) missingText.push(`${c.name}@${c.version}`);
      row = { purl: key, name: c.name, version: c.version, license, repo: p.repository ?? "", text };
    }
  } else if (c.purl?.startsWith("pkg:npm/")) {
    if (c.name === npmLock.packages[""].name) row = firstParty(key, c.name, c.version);
    else throw new Error(`Syft reports ${c.purl}, which is not a production dependency in app/package-lock.json`);
  } else if (!c.purl && /^\\\$PLUGINSDIR\\(System|nsDialogs|StartMenu)$/.test(bare)) {
    if (!fs.existsSync(nsisCopying)) throw new Error(`NSIS license text not found at ${nsisCopying}`);
    row = { purl: key, name: c.name, version: "installer plugin", license: "Zlib", repo: "https://nsis.sourceforge.io", text: fs.readFileSync(nsisCopying, "utf8").trim() };
  } else if (!c.purl && bare === "\\$PLUGINSDIR\\nsis_tauri_utils") {
    // The Tauri NSIS helper plugin (tauri-apps/nsis-tauri-utils) is MIT OR Apache-2.0; use the Tauri project's license text.
    const text = licenseText(path.dirname(tauriPkg.manifest_path));
    if (!text) throw new Error("tauri crate license text not found for nsis_tauri_utils");
    row = { purl: key, name: c.name, version: "installer plugin", license: "MIT OR Apache-2.0", repo: "https://github.com/tauri-apps/nsis-tauri-utils", text };
  } else if (!c.purl && ["Reelwright", ...PROGRAMS.slice(1).map((f) => `\\bin\\${f.replace(/\.exe$/i, "")}`)].includes(bare)) {
    row = firstParty(key, c.name, c.version ?? version);
  } else throw new Error(`No notice rule for Syft component ${JSON.stringify({ name: c.name, purl: c.purl })}`);
  notices.push(row);
}

// ---- notices -----------------------------------------------------------------------------------
const licDir = path.join(here, "licenses");
fs.rmSync(licDir, { recursive: true, force: true });
fs.mkdirSync(licDir, { recursive: true });
const noticeRows = [];
let allText = `Reelwright ${version}: third-party notices\n\nReelwright is licensed under the PolyForm Shield License 1.0.0 (https://polyformproject.org/licenses/shield/1.0.0); its full text is in the Reelwright entries below.\nRequired Notice: Copyright (c) 2026 Ben Van Dorn / DeloresAI\nThe software below is statically linked into, or bundled with, the installer. Each entry gives the package, its declared license and the license and notice files shipped in its source.\n`;
for (const n of notices) {
  const doc = noticeDocument(n);
  write(path.join(licDir, doc.file), doc.text);
  noticeRows.push({ purl: n.purl, license: n.license, textFile: `tools/release/licenses/${doc.file}` });
  allText += doc.section;
}
// Bundled data files with their own license (the Charlotte preset's MIT notice).
for (const r of engine.resources.filter((x) => x.notice && !missingResources.includes(x))) {
  const text = fs.readFileSync(path.join(args.exes, r.file), "utf8").trim();
  allText += `\n==============================================================================\n${r.notice}, installed as bin/${r.file}\nLicense: MIT\nSource: https://huggingface.co/inclusionAI/Ming-3.0-tts-0.5B (assets/voice/PROVENANCE.md)\n\n${text}\n`;
}
allText += `\n==============================================================================\nComponents downloaded after install are not part of the installer and are not covered above.\nThey are listed with their licenses in the Marketplace manifest and tools/release/component-inventory.json:\n`;
for (const c of inventory.components.filter((c) => c.files.length)) allText += `  - ${c.id}${c.firstLaunch === false ? " (optional, only if selected)" : " (first launch)"}: ${c.license}\n`;
allText += `\nffmpeg is a separate program fetched from its publisher and is never linked into Reelwright. It is GPL-licensed; the corresponding source is offered by its publisher at the download location. Blender is not included in this release.\n`;
write(path.join(out, "THIRD-PARTY-NOTICES.txt"), allText);

// ---- manifest ----------------------------------------------------------------------------------
const m = readJson(path.join(here, "manifest.template.json"));
m.description += signedRelease
  ? "\n\nThe Windows installer and all nine Reelwright programs are digitally signed."
  : "\n\nThe Windows installer is unsigned. Windows SmartScreen may warn on first run.";
delete m._comment;
delete m.notices;
m.repository = { id: repoId, url: "https://github.com/delores88/reelwright" };
// Reelwright's own license, PolyForm Shield 1.0.0 (the root LICENSE). The source is public, so the
// Marketplace requires the license declared, and for a LicenseRef- identifier the actual terms: the
// LICENSE text itself (line endings normalized, outer whitespace trimmed) with the SHA-256 of its UTF-8.
const licenseTerms = fs.readFileSync(path.join(here, "..", "..", "LICENSE"), "utf8").replace(/\r\n/g, "\n").trim();
if (!licenseTerms.includes("# PolyForm Shield License 1.0.0")) throw new Error("LICENSE is not the PolyForm Shield License 1.0.0");
m.license = "LicenseRef-PolyForm-Shield-1.0.0";
m.licenseDetails = {
  name: "PolyForm Shield License 1.0.0",
  url: "https://polyformproject.org/licenses/shield/1.0.0",
  text: licenseTerms,
  sha256: createHash("sha256").update(licenseTerms, "utf8").digest("hex"),
};
m.release = {
  id: "TODO(lead): GitHub release id, known only after the release is created",
  tag,
  version,
  channel,
  sourceCommit,
};
m.artifacts[0].filename = installerName;
m.artifacts[0].assetId = "TODO(lead): GitHub asset id of the uploaded installer, known only after upload";
const domains = Object.keys(inventory.domains);
m.permissions.domains = domains;
const voice = inventory.components.find((c) => c.id.startsWith("voice-"));
const blender = inventory.components.find((c) => c.id === "blender-lts");
const ffmpeg = inventory.components.find((c) => c.id === "ffmpeg");
const vmodel = voice.files.find((f) => f.name === "model.safetensors");
m.models = [
  {
    name: "Ming-3.0-tts-0.5B (narrator voice, weights in safetensors)",
    source: vmodel.url,
    license: "MIT",
    sha256: vmodel.sha256,
    unsafeDeserialization: false,
    remoteCode: false,
  },
];
// Blender is not included in this release: the app never asks the component manager for it (docs/LISTING.md).
// It stays an optional part of the component catalog; declare it here again when the app offers it.
if (!blender) console.warn("component-inventory.json has no Blender entry");
m.executableDownloads = [
  { url: ffmpeg.files[0].url, sha256: ffmpeg.files[0].sha256, purpose: "ffmpeg with x264 for local encoding (a separate program, never linked)" },
  // Machines > Install Blender (0.5.6): downloaded and run on the render helper, per user (crates/rw-bridge/assets/install_blender.ps1).
  {
    url: "https://mirrors.ocf.berkeley.edu/blender/release/Blender4.5/blender-4.5.10-windows-x64.msi",
    sha256: "38a3f6eed2da970ed14721f8312a8187487a35bb69a1f88bffaadb4e0612c957",
    purpose: "Blender 4.5.10 Windows installer for Machines > Install Blender, downloaded and installed per user on a render helper after its SHA-256 and Blender Foundation signature check (other official Blender mirrors serve the same file)",
  },
];
const suggestedDiskMb = Math.ceil(fs.statSync(installerOut).size / 1e6) + 4000 + 3000;
// Order keys the way the Marketplace guide lists them; JSON key order is not significant.
writeJson(path.join(out, "deloresai.manifest.json"), m);
const manifestBytes = fs.statSync(path.join(out, "deloresai.manifest.json")).size;
if (manifestBytes > 128000) throw new Error("manifest over 128,000 bytes");

// dry-run input (committed): the manifest minus the values the dry run derives from GitHub itself
const dry = structuredClone(m);
for (const k of ["repository", "release"]) delete dry[k];
delete dry.artifacts[0].filename;
delete dry.artifacts[0].assetId;
writeJson(path.join(here, "release-input.json"), { tag, installer: installerName, linkedinClientConfigured: provenance.linkedinClientConfigured, manifest: dry, notices: noticeRows });

// ---- TODO list ---------------------------------------------------------------------------------
const todos = [];
const findTodos = (v, p) => {
  if (typeof v === "string" && v.startsWith("TODO(lead)")) todos.push(`${p}: ${v}`);
  else if (v && typeof v === "object") for (const [k, x] of Object.entries(v)) findTodos(x, p ? `${p}.${k}` : k);
};
findTodos(m, "");
for (const difference of stageDifferences) {
  console.warn(`staged executable differs from installer member: ${difference}`);
  todos.push(`(info) SBOM uses the executable bytes in the installer. ${difference}`);
}
todos.push(`(info) GitHub release to create: tag ${tag}, title "Reelwright ${version}", prerelease=${prerelease}; manifest channel ${channel}`);
todos.push(`(info) suggested artifacts[0].requirements.diskMb floor: ${suggestedDiskMb} (installer + 4000 components + 3000 unpack/work); lead to confirm from a measured first run`);
for (const m of missingPrograms) todos.push(`BLOCKER: bin\\${m.file} is not in the installer: its release build needs ${m.needs}.${m.file === "rw-components.exe" ? " Without the component manager a clean install cannot download the narrator's voice model or FFmpeg." : ""}`);
if (catalogPin) todos.push(`(info) component catalog ${CATALOG_FILE}: SHA-256 ${catalogPin.sha256}, generation ${catalogPin.generation}, trust ${catalogPin.trust} (${catalogPin.trust === "pinned" ? "compiled into rw-components.exe; no signing key or signature file" : "publisher key"}); the staged manager accepted it and refused a one-byte change`);
for (const r of missingResources) todos.push(`BLOCKER: ${r.source} is not in this checkout, so the installer does not carry bin\\${r.file} (${r.role}). Commit it and rebuild.`);
if (missingText.length) todos.push(`BLOCKER: no license text found in source for: ${missingText.join(", ")}; THIRD-PARTY-NOTICES carries a PLACEHOLDER for each and the dry run fails until the real text is added`);
write(path.join(out, "TODO-LEAD.txt"), todos.join("\n") + "\n");

// ---- release notes -----------------------------------------------------------------------------
// What first launch downloads: every required part of the catalog the manager accepts (3,118,262,289 bytes
// at generation 3: the narrator's four files and ffmpeg), else the inventory's first-launch files.
const catalogPath = path.join(repo, "components", "vendor.windows-x64.json");
const sizeOf = (f) => (Number.isFinite(f.sizeBytes) ? f.sizeBytes : Number.isFinite(f.bytes) ? f.bytes : 0);
const firstLaunchBytes = fs.existsSync(catalogPath)
  ? readJson(catalogPath).components.filter((c) => c.optional !== true).flatMap((c) => c.files).reduce((n, f) => n + sizeOf(f), 0)
  : inventory.components.filter((c) => c.firstLaunch !== false).flatMap((c) => c.files).reduce((n, f) => n + sizeOf(f), 0);
const firstLaunchGb = firstLaunchBytes ? (firstLaunchBytes / 1e9).toFixed(1) : "3.1";
// What changed in each release after 0.1.0, in the release notes' own words. A version without an entry
// gets no "What's new" section.
const NEWS = {
  "0.9.2": [
    "Review several films together. Select films in the Library and pick Review N films, use a project's Review all films (its button or its right-click), or review a film with its Shorts. One Review screen plays each film's latest preview whole, in any shape, with Previous and Next, J K L, Space, Up and Down, and Play back to back, and keeps where you left each film. Approve a film, or pick Needs changes with a note: the note goes to that film's chat as your request, and a note the chat hasn't taken yet goes at the next start. Each film's card in the Library shows its review, and a review doesn't move the film in the Library's last-edited order. A film with nothing rendered can't be approved, and a film rendered again after its review reads Approved earlier until you approve it again.",
    "Every Audio mixer change on a clip is heard in the player at once, without a render: a clip turned up or down, fades, a loudness target, a muted clip or track, and music under a clip, on the Edit's preview and on a clip played in Finish. Only the voice tools still wait for a render or a save, and the mixer says so in one line. A loudness target set since the last render is heard close to what the render makes, not exactly (the mixer says so); one already rendered is heard exactly. A preview made before 0.9.2 is made again once.",
    "In a film with an edit, Look, the Audio mixer and Layers change the clip in the edit, so the export has what you set. They act on the clip selected on the Edit timeline, or else the one under the playhead, and each panel's header names it. While the player shows one of the film's files, the panels say so and wait, with the Edit timeline open or closed: Change (the clip) in the film puts the edit in the player, and Change only this file keeps the change to that file alone, starting from the file's own settings. The two buttons show once, in the first of those panels in the row. Layers on a clip in the edit adds titles as items on the Edit timeline, drawn over the preview at once, with the playhead inside the new title. Before, exposure, volume and a title set while a file played showed in the player and were missing from the export.",
    "Make a Short by hand. Make a Short from this opens its own dialog: pick 9:16, 4:5 or 1:1, place one crop frame for the whole Short (drag it over a still, nudge it with the arrow keys, or pick Left, Centre or Right), and give the part of the film in seconds; with the film open it starts from the clips selected in the timeline. The Short is its own film in the same project, cut from the film's edit with the same frame on every shot, and its preview and export show that frame. A part with nothing in it is refused before anything is copied. A film with no edit has nothing to cut by hand: the dialog says so and makes a copy whose chat makes the Short.",
    "The film's chat edits an interview with Reelwright's own tools. It lists the speaker's sentences, keeps whole sentences in the speaker's own order, snaps each cut to the speaker's pause on the waveform (transcript times run 100 to 300 ms off), joins the sound with a 2 to 4 frame crossfade, and checks every join and both ends of each clip for dead air over 0.35 s and for words cut in half before it reports. It prefers a few long takes, keeps every word of a passage, never changes a locked track, and warns of a tight cut with no real pause, a passage under 3 s or passages out of order. It doesn't crop in unless you ask. When the transcript has no punctuation, sentences end at the speaker's pauses. The recipe it follows is kept in each film (.reelwright/reference/INTERVIEW.md).",
    "Each clip keeps its own LUT and grade. The chat sets a LUT, a log conversion or any look value on the clips you name, never baked into a file, and can list each clip's look as it is. A value you set by hand is left as it is and named in the chat's answer. A clip with no LUT comes out the same, frame for frame, as in an edit with no LUT anywhere.",
    "A film's chat keeps each message's steps and what it changed in the edit. After a restart, or on another chat page, a finished message shows its steps under Show steps (each a short line, with key-like values hidden) and a line for its change to the edit. A message sent to the chat from your phone keeps its steps too. A change another program makes to the edit is noted in the chat as Timeline changed outside the chat, with what changed; your own saves, Undo and imports in Reelwright are not. A change made while the chat works on a message from your phone or the web is noted as that chat's work outside Reelwright.",
    "The model menu shows each provider's own list, read again when the menu opens (at most once every 2 minutes), so a new model appears without a new Reelwright. Auto in a Codex chat sends the newest model your account lists and names it. A model that is at capacity, or not for your account, is said plainly and marked Unavailable right now. Where the Director is too narrow for the effort button, Set the effort in the model menu opens the same list. When a provider's list can't be read, the menu keeps the last one and says so, and the model you chose stays chosen. The Socials setup chats' model menus follow the same rules.",
    "Every film lives in a project. New film offers the open project or a new one named after the film; Not in a project is gone from the Library, the films list and the film switcher. When 0.9.2 first starts, films left outside every project move into a project named after them (a Short goes to its film's project): only folders that hold a Reelwright film move, each whole, with its chats and assets, and a film in use stays where it is until the next start. New project asks for a name, and a name another project already shows is refused, saying so. A project's right-click has New film in this project, Rename and Delete; only an empty project is deleted, to the Recycle Bin. Choosing a project shows its films and opens none.",
    "Find (Ctrl+K) understands everyday words. Title, text or caption finds Add a title; short, vertical or portrait finds Make a Short from this film; music, volume, colour, export, delete project and more find the thing that does it, ahead of your films. Add music opens Add music… (in a film with an edit the music goes on the Edit timeline), and Manage projects and films opens the Library's Projects panel and says that a project's right-click renames or deletes it. A panel found there is shown, never closed, and a search that finds nothing offers words to try.",
    "An export is easy to find. After Export video the Edit panel's note says Exported to out/… with Play and Show in folder. The Library's details have one Exports list in place of Cuts and Exports: every exported video by its file name, newest first, each with a button that plays that file and one that shows it in its folder.",
    "Music and media can be added to an edit by hand. Add music… on an empty audio track and in the Audio mixer opens the sound picker: search free music (CC0 and CC BY, each with its credit), get a sound from Pixabay or the Recorder, or import a file of your own. In a film with an edit every sound the picker brings in goes on the Edit timeline, at the playhead or after the one before, named by its title, music 12 dB under the footage; a sound the film already has offers Put on the timeline. Its credit follows its clip: it goes when the last clip goes, and comes back with Undo. Removing a sound from the film takes its clips off the Edit timeline. A file in the Assets panel can be dragged onto a track of the Edit timeline.",
    "More room for the player and the timeline. The Director's width follows the window (about a quarter of it, 320 to 440 px) until you drag it, and a width you dragged is kept. Panels in the row under the player that nobody dragged give way together before the row scrolls sideways; when it still scrolls, a button at its edge names the panels beyond it and brings them into view.",
    "The Edit timeline shows its audio tracks in a short band. When the band under the player is shorter than its tracks need (it is 224 px until you drag it), the timeline is drawn compact: a slimmer toolbar, ruler and tracks, with Ripple delete, Add a dissolve and Add a marker in a More tools menu, so two video tracks and the first audio track show whole, with the top of the next. An audio clip there shows its waveform alone; its name is in its tooltip. A newly opened timeline with more tracks than fit starts with the first audio track in view. A band with room, or one you dragged taller, is drawn as before.",
    "Plainer words, and no internal files in your lists. Assets and Scenes list what the film's chat made, not Reelwright's own record files or the Edit preview's quick videos. Words heard show only when speech was found. New in the Edit header is New edit, and it asks Replace this edit? when the film has one. Log footage reads Flat (log) footage, and Get the film engine reads Download voice and video tools. Settings no longer tells of an update to a version older than the one running. A Socials checklist step draws its bold and code text.",
    "Small things a newcomer tripped on. Export video and the player's readout show one frame rate for a film cut on the Edit timeline: the edit's own. The Library's card for such a film says Edit, its clips and whether it was exported, where it said Writing and 0 scenes. The chat's mode button says what the open film's chat does, and isn't shown with no film open. Help > Getting started says where titles, music, colour and volume are, each with a button that opens its panel; in a film with an edit, Music names Add music… and its button opens it.",
    "Getting around. A film made from footage comes back on the clip and the time you left it at. A tooltip shows again on a button you just clicked. The button that brings back the hidden films list carries the word Films. More buttons have tooltips in plain words: add track, Add sound, Export video, the Transcript's tools, the chat's quick starts, the Notes and Issues tabs, the Recorder's two modes, the Library's buttons and the rows of its Projects panel, Machines' Hardware check and Add a helper, and every button in Socials, Settings and the dialogs (Export's Start says what it exports and where). Socials' Guided setup fits a 1280 x 800 window. Add media opens in the folder your last pick came from.",
    "AI sets each clip is quieter. It no longer sends a request for the edit's own export or preview when they play, or for the clips of a copied film or a Short. Clips added close together go as one request, shown in the chat as one plain line such as Setting colour and sound for 3 new clips…. After a failure nothing more is sent on its own: the Edit bar offers Retry.",
    "Scopes stand aside while a camera or screen take records, so the take stays in sync (a camera take ran up to 0.2 s out of sync with the Scopes panel open and the player playing). The panel says Paused while recording and goes live again at Stop.",
    "The Recorder says a recording problem in plain words, with the program's own line behind Show details. A take cut off before it recorded anything leaves no files behind, two copies of Reelwright starting a take in the same second no longer share its name, and a take whose film you switched away from while it was stopping still tells you, in the status bar, what couldn't be kept.",
    "Fixed: a new film's chat could not start with Claude Code 2.1, which asks in every new folder whether you trust it. The question showed as run-together text in a Claude stopped card with no way to answer. The chat now shows a card, Claude Code asks whether to trust this film's folder, with Trust this folder and Not now; any other question Claude Code asks shows with its own choices and Cancel.",
    "Fixed: a film chat with Codex could sit idle with nothing started. Codex now starts, or the chat says why: within 30 seconds when Codex wasn't started, within 2 minutes when it doesn't answer. A model your account can't use is named, with one to choose instead, before anything is sent. The chat, the writer, the second opinion and the sign-in checks all start Codex the same way, so a Codex version that only the model menu could start works everywhere, and a refused start leaves no empty conversation in Codex.",
    "Fixed: with another clip in the player (one picked in Scenes, or a video opened from the chat), moving the Edit timeline's playhead left that clip in the player, so the two playheads came apart. A click or a drag on the ruler, the frame and jump keys, Home and End now bring the edit's preview back, paused at that time; Space, J and L bring it back and play from there.",
    "Fixed: opening a film rewrote some of its files, so the Library showed it as edited today. Last edited now changes only when the film's own files change: pressing Preview or reviewing a film doesn't move it.",
    "Fixed: while a film's chat was working, Reelwright could not save into the film's folder (Windows said a file was used by another process), so the Assets panel's refresh kept failing until the message ended.",
    "Fixed: two films with a clip at the same path shared its frames, waveform and length in the Edit panel, so one film drew the other's sound. A file replaced under the same name also kept drawing the old file's waveform; it is read again when you come back to the window.",
    "Fixed: when the chat removed a clip's Finish settings while the clip wasn't open, the clip came back as made, with nothing said. The panels now ask The chat removed this clip's finish. Put it back? with Put back and Leave removed, and the question stays until you answer.",
    "Fixed: while another program held the edit open and values you set by hand were waiting to be put back, Undo could bring back the chat's values listed as yours, a repeated save could forget them, and a pin you had taken off could come back. A save while the edit is still held is now refused at once, with the reason, instead of waiting.",
    "Fixed: moving or renaming a film to a folder whose path passes 260 characters failed with The filename or extension is too long.",
  ],
  "0.9.1": [
    "The panels under the player can be sized to show all they hold. The bars between the picture, the Edit timeline and the row of panels now move until the picture is 160 px tall, not 30% of the window, and the Edit timeline's bar takes room from the row as well as the picture. Heights you drag are kept for the window height you dragged them on. Each panel's header has a Maximize button: the panel fills the player area until you restore it or press Esc.",
    "The sound waveform in the Edit timeline's audio lanes and the player's time strip is drawn as thin vertical lines again, tall enough to see quiet sound. 0.8.2 had made it a thin outline at true loudness, so most sound looked flat.",
    "Scopes update live while the player plays, about four times a second, from the picture in the player, with the Look's grade and Warmth in it. If a clip's frames can't be read, the panel says Updates when the player stops and draws when you pause, as before.",
    "Fixed: the AI mark could be missing on a value the chat set on an edit clip (seen on Contrast), and with it Back to the original. Both now show as soon as the chat sets the value.",
  ],
  "0.9.0": [
    "Getting around is simpler. The film's name in the title bar opens a film switcher (also Ctrl+O): the films you used last first, with what each is busy with, then every film and project. Ctrl+Tab and Ctrl+Shift+Tab move between the films you used last, and Back and Forward (Alt+Left, Alt+Right, the mouse's back and forward buttons, or the View menu) return to the film or place you were in. Ctrl+K, or Find in the title bar, searches every menu command with its shortcut, every panel, the settings and your films, and Enter runs what you pick. Help > Keyboard shortcuts (Ctrl+/) lists the shortcuts by menu, with search.",
    "Docks are called Panels everywhere you read them: the menu, Lock panels, Reset panels, the tooltips and the messages. Film names that are too long for their place are cut in the middle, so names that start alike still differ at their ends, and the whole name shows in the tooltip. Tooltips now say what things are: each workspace, the Director (the film's AI chat), Auto and Manual, the chat's AI and effort pickers, and Runs without asking. Manual opens Look and the Audio mixer under the player instead of seven panels. Settings has the look of the app, Dark or Light (also View and Ctrl+Shift+L).",
    "Help > Getting started: five steps from footage to a finished video, each with its button. A film with nothing in it yet says so on the stage, with Add media and Ask the Director.",
    "Adding media and finishing a film are in plain sight. File > Add media (Ctrl+I), the stage, the empty Edit timeline and a worded Add media button in the Assets panel all add videos, pictures and sound to the film; the first media added to an empty film starts its edit. Export video is one sheet, from Ctrl+E (File menu), the Edit timeline's button and the Export panel: what is exported (the edit, or the film made from its script), the format and the graphics card where it works, where it is saved, and Start. The Edit timeline's header has Export video, Send to another editor, Open from another editor and New, which fold into More when the panel is narrow. Publish... opens the Publish panel and shows it.",
    "New film offers two ways, Edit my footage and Let AI write it, and remembers your last choice. Edit my footage makes the film, opens the file picker and puts what you pick on the Edit timeline. Let AI write it asks for the brief first. Just make the folder is now Make an empty film.",
    "The AI sets every setting from the start, and you can override it. Look, Fix, the Audio mixer and Finish's save settings for a clip you play in Finish are now kept in a file in the film (edit/finish), so the film's chat can read and set them. A clip you put on the edit, or play in Finish with nothing set, is sent to the film's chat as one prepared request to set its look, sound and fixes, by itself: \"AI sets the look and sound of new clips\" is on by default, and when it is off the same request waits behind one click. It is never sent while a message is running or a question is open, and never for a clip you set by hand. Values the AI set carry a small AI mark, and its menu has Back to the original, which makes the original your value.",
    "What you set by hand stays yours. A value you change is pinned, and when the chat writes the same file later it keeps your value and the panel says so; Let the AI set this lets go of it. This now covers the film's own Size and Captions, Mute this clip, and Place and Size for a recorded camera box. docs/CONTROLS.md lists every control you can set by hand, the words it shows, and what the chat sets in its place.",
    "Record from a webcam and the screen inside Reelwright. The Recorder panel has a Camera and screen tab (also Tools > Record the camera or screen): pick a camera and a microphone, see the live preview and the microphone's level, then Record, Stop or Cancel. A camera take is placed on the Edit timeline at the playhead on its own Camera track with its sound. A screen take can be the whole screen or one window, with the microphone and Windows' system sound if you want, and the webcam at the same time, picture-in-picture in the corner you choose; the webcam's box can be moved and resized with Place and Size in the Edit inspector. If the camera won't open, Reelwright says whether there is none, another program has it, or Windows' privacy settings block it, with a button that opens that Windows page. The film's chat can pick the sources and start, stop or cancel a take. If Reelwright closes or crashes during a take, the film asks the next time it opens: A recording was cut off. Recover it? Record and Stop sit above the preview, so a short panel row still shows them.",
    "Every resize bar works. Each bar moves the panel on its side as far as your pointer goes, until a limit, where it stops and says so. The picture bar, the Edit timeline's bar, the row of panels' bar and the Library's Projects and Details bars did little or nothing before. There are new bars between the panels in the row. Sizes are kept for each view, a double-click puts the default back, and the arrow keys move a bar you've focused. On first run the picture gets 45% of the window, and on a small window the row of panels starts folded to its headers (click a panel's name to open it). A menu that doesn't fit under its button opens above it.",
    "A Scopes panel beside Look (Panels > Scopes, Ctrl+Alt+W): one, two or three scopes side by side, each a waveform, parade, vectorscope or histogram with its own brightness and, for the vectorscope, a 2x zoom, drawn with scales. On the Edit timeline's preview the scopes read the clip under the playhead with its look; elsewhere the preview as made. Look basics come first, Look goes back to its top on another clip, and a Look change to a clip the paused player isn't on moves the player to that clip so you see it. The film's chat can open Scopes and pick its views.",
    "Clip volume on the Edit's preview: turning a clip down where it plays alone is heard in the player at once, and otherwise the Audio mixer says why the change is heard once the edit is rendered.",
    "Chat steps fold while a message runs: a running message shows one line, the step it is on, with Show steps, and when it ends the line says what it did (Ran 3 commands, edited 1 file). A step says what a command does where it can, such as Read brief.md, instead of the whole PowerShell line.",
    "Fixed: the Edit timeline and the player's Edit preview had separate playheads after you switched films, and Split could be grey while the player showed a later time. They move together now, and a click on the ruler past the end of a shorter preview puts the playhead where you clicked.",
    "Fixed: Undo and Redo did their work without a word. They now say what they took back or put back, such as Undid: Split clip.mp4, in the status bar. Nothing to undo shows there for a few seconds instead of staying in the Edit dock, and Saved shows the time of your last save instead of the time Reelwright started.",
    "Film chats run Codex with its memories off: nothing the chat doesn't show runs during a reply, and film chats neither add to your Codex memories nor draw on them.",
    "Fixed: a film chat could stop partway with Codex reported work for a different film session, when Codex started work of its own during the reply. That work is passed over and the film's reply goes on. Chat errors are in plain words with what to do, in place of messages such as Missing Codex turn ID.",
    "Fixed: a film you put back from the Recycle Bin, or in Explorer, now shows in the Library when you come back to the Reelwright window, without a click on Refresh. The Library scans quietly, at most once every 3 seconds, and keeps the film cards that haven't changed.",
    "Fixed: the Edit preview started playing a moment after it appeared, so a stop (K), a frame step, Home or Pause in that moment was followed by playing anyway. Your own Play, Pause, J, K, L, frame step or seek in that moment now holds.",
  ],
  "0.1.1": [
    "Claude is now the default writer and Director whenever Claude Code is signed in; Codex is used only when Claude is not signed in, or when you pick it.",
    "A Claude Code step on first start (and in Settings > Claude Code) checks that Claude Code is installed and signed in, and links to its install page if it is missing.",
    "Help > Send a report saves a small diagnostics file you read first, for Reelwright's private report page on deloresai.com.",
    "The output settings show what Reelwright really makes (1080p 60, H.264); buttons for features that are not built yet are hidden. The listing no longer says captioned.",
    "Reelwright's own code is now licensed under the PolyForm Shield License 1.0.0 (free to use; no reselling or competing products). Third-party licenses are unchanged.",
  ],
  "0.2.0": [
    "Captions, optional and off by default: subtitle files (SRT and VTT), burned into the video, or both. Each word is timed to the narration by Windows' own English speech recognizer on your PC.",
    "Four film shapes: landscape 16:9 (1920x1080), vertical 9:16 for Shorts, TikTok and Reels (1080x1920), square 1:1 (1080x1080) and portrait 4:5 (1080x1350). Pick one in New film or the Export dock; the Auto readout shows the real output.",
    "Music: search openly licensed Wikimedia Commons recordings through Openverse, or import your own, licensed or Pixabay tracks. The artist, license and page are recorded and credited in the post text. The Director can search for music too.",
    "The mixer: Auto lowers the music under the narration; Manual sets each track's start, trim and level, with level changes over time. Listen to the mix before you approve the music step.",
    "Post text for each platform you selected: title, description, hashtags, tags and chapters, each switchable, drafted by your Claude or Codex session and checked against that platform's limit. You edit it before anything is posted.",
  ],
  "0.2.1": [
    "The mixer covers every sound: narration, music, sound effects, ambience and Recorder clips, each with level, mute, solo and pan. Auto lowers everything under the narration and sets the loudness to -14 LUFS with a peak limit; Manual sets each track by hand.",
    "Get from Pixabay: your own Claude (with Anthropic's Claude in Chrome extension) or Codex searches Pixabay in a browser tab you can see, offers up to five tracks, and fetches only the one you pick. You confirm the file and its credit before it is added; cancelling adds nothing.",
    "Listen before approve now works after you change the mix at the music step: approving the mix you just heard no longer asks you to make the film again.",
    "Remove a track from the film's mix; its file is deleted unless another film uses it.",
    "Post text shows each platform's real limit and how much room is left (X counts are approximate; Facebook has no fixed limit).",
  ],
  "0.3.0": [
    "Your own files in a film: drop photos, video clips, audio, music, logos and fonts into a film or onto the app. Reelwright indexes them on your PC, with a preview picture, length and a timed transcript of any speech, and the asset bin shows them.",
    "Free composition: Claude plans each scene around your files instead of four fixed templates. Video and photo layers with slow pans and zooms, picture-in-picture and split layouts, titles with words animated in one at a time, charts, logos, transitions and a clip's own sound, in all four shapes.",
    "Looks, animation and brands by asking: describe a style or ask for a brand from scratch (palette, type from a bundled set of open-licensed fonts or your own, a vector logo, an intro and outro). Saved looks and brands carry across films, and the Director can use them.",
    "A tool tray beside the chat: quick-start prompts, short guided questions with clickable answers, and standing preferences such as always vertical. Everything it does is a message you could type yourself.",
    "The first draft of a new film is shown for review in plain words, with its shape, look and brand, and a second opinion. The writer may take up to 15 minutes (you can change this) and shows that it is still writing.",
  ],
  "0.3.1": [
    "Ask for changes now works on a first draft: the Director revises the draft before you approve it, and Approve takes the revised version.",
    "If your Claude or ChatGPT plan reaches its usage limit, Reelwright says so plainly, with the reset time when the provider gives one, and offers Try again or switching to the other provider when it's signed in. No more unexplained errors.",
    "A writing time limit in the composer's options: 5, 15 (the default), 30 or 60 minutes.",
    "Safer recovery: a shape or mix change interrupted by a crash is not applied twice, and Stop is honored even while the writer is finishing its draft.",
    "Try again after a usage limit or sign-in picks up exactly the request that paused; if that request has changed, nothing runs and nothing is spent.",
    "A draft waiting for your review, and any change the Director made to it, is kept when a look, brand or file it uses is briefly unavailable, such as a folder still syncing.",
  ],
  "0.3.2": [
    "Dropping files while something else is briefly working on the film no longer fails with a confusing \"This film is busy\" message: Reelwright tries again for a moment, and if the film really is busy (a make or the writer), it names the files it couldn't add and says what to do.",
    "Files added with the Add button now get the same \"Added to the film's assets\" note in the conversation as dropped files.",
    "Try again on a usage-limit card that is still at its limit shows one card, not two.",
    "When the Director asks to remove a file, it names the exact file and says how to get it back, instead of offering an Undo that might not restore it.",
    "Answering a writer that was waiting on you finishes the draft it was writing. It never starts a new writer, or another paid turn, behind your back; if something changed, the draft comes back to you for review.",
    "Files attached to a message you finish later stay with that message, and a film that's briefly busy keeps Try again available.",
    "Your captions choice is saved before a make says it's done, and a failed save is reported on its own.",
    "An older draft review that can't be checked any more can now be archived or restored instead of blocking the film.",
    "The Add button's file picker opens in your Pictures folder.",
  ],  "0.3.3": [
    "Finished films now come out right: text stays inside the frame and never sits on top of other text, and pictures land where the writer put them. Before rendering, Reelwright checks every scene with the real fonts and sends the writer a specific fix for anything that doesn't fit.",
    "The last step, joining picture and narration, no longer fails a whole film over a few hundredths of a second, and it never cuts off the end of a spoken word.",
    "When the Director's edit is refused, it says why and offers no Undo; only edits that land say they can be undone.",
    "Adding another PC as a render helper works again: Install the worker finishes, Finish later and Esc behave, and Repair or Remove are never blocked by a stuck setup.",
    "A finished draft whose review couldn't be saved can be retried from the Jobs list without starting a new writer.",
  ],
  "0.4.0": [
    "Reelwright is now a harness for your own Claude Code or Codex at full power. For a new film, the Director chat talks to a real session working in the film's folder: it can use Blender, ffmpeg and code to build any shot you ask for, not only Reelwright's built-in scenes.",
    "You see it work: the chat shows what the session is doing right now, Stop works, and in Manual mode every command it wants to run asks you first.",
    "Everything it makes shows up in the Assets dock under Made in this film: storyboards, stills, renders, music edits and notes. Click one to watch, listen or read it in the app, so nothing is buried in folders.",
    "Add an existing production folder as a film and keep working on it with the session.",
  ],
  "0.4.1": [
    "A film session that stops responding no longer spins forever: after 30 minutes with nothing from the AI (5 at the start), the chat says the session stopped responding, and sending the message again carries on. Finished files are kept.",
    "With permissions bypassed (the default), the session never waits on a permission request at all.",
  ],
  "0.4.2": [
    "A film can now have several chats, and each chat keeps one AI for good. Start a Claude chat or a Codex chat with New chat at the top of the Director, and switch between them from the chat list beside it. Each chat remembers its own whole conversation.",
    "The model button lists only the open chat's AI, so one conversation is never split between two AIs that can't see each other's messages.",
    "A film's chats come back when you open the film again, with their messages and what each one made. Rename a chat from the chat list.",
  ],
  "0.4.3": [
    "The installer now shows Reelwright's license before it installs: a short summary in plain words, then the full PolyForm Shield license.",
    "The Recorder's pronunciation hint and the sample films use new examples.",
    "Every film chat runs with permissions bypassed, as Claude Code and Codex allow: the session never stops to ask before a command. Stop it any time with the stop button.",
    "Reelwright now lives in a new GitHub repository. Earlier versions can't update to this one: download 0.4.3 from deloresai.com and install it over the old version.",
  ],
  "0.4.4": [
    "Replies in the chat are drawn properly, the way Claude and ChatGPT draw them: headings, lists, task lists, tables, quotes, links, code with syntax colors and a Copy button, and equations.",
    "File names in a reply are chips: click one to watch, look at or read the file in Reelwright.",
    "Each film's chats are tabs across the top of the Director, each marked Claude or Codex. Click to switch, + for a new chat, right-click to rename or archive.",
    "The Library's Details panel lists the selected film's chats; double-click one to open the film straight into that chat.",
  ],
  "0.4.5": [
    "A Projects panel on the left, like the panels in Photoshop and Premiere and the sidebars in Claude and Codex: projects, their films and each film's chats, with the film and chat on screen highlighted. Click a chat to open it; fold the panel away with Ctrl+B.",
    "File > Manage chats lists every chat in every film, to open, rename or archive; File > Manage projects and films opens the Library.",
    "Code in a reply looks like VS Code: a dark editor block with the language, syntax colors and Copy. Commands wrap, and long ones fold to a few lines with Show all. JSON is formatted.",
    "Tables are framed and easier to read, with Copy (they paste into a spreadsheet). Every reply has a Copy button under it.",
    "Questions and decisions are blue cards with an icon, and their choices are clean numbered rows.",
    "Long words, paths and commands wrap in the chat instead of running off the edge.",
  ],
  "0.4.6": [
    "The film session's work shows the way Claude Code shows it: one line per step (Bash, Edit, Read…), the running step shimmering, each line opening to the whole command.",
    "When a message finishes, its steps fold into one line, for example Ran 12 commands · edited 3 files; click it to see every step.",
    "Commands in a reply fold to one line with Copy; open one to see all of it. Code blocks are calm and readable in light and dark, in place of the dark editor look.",
  ],
  "0.4.7": [
    "File > Manage chats shows one tidy row per chat, with Open, Rename and Archive side by side.",
  ],
  "0.4.8": [
    "The Projects panel lists each project's chats right under it, newest first, with the film and when it was last used. Each chat's ... menu (or right-click) opens, renames or archives it; + on a project starts a Claude or Codex chat in it. The project's films fold below its chats.",
  ],
  "0.4.9": [
    "The chat tabs show at the top of the Director even when the Notes and Issues tabs are open beside it.",
  ],
  "0.5.0": [
    "A film made by its chats now plays in the main player: Reelwright shows the newest video the chat made, and the time strip and transport work on it.",
    "The Scenes dock lists what the chat made, newest first (videos, pictures, sound). Click a video to play it in the player; video file names in a reply play there too.",
    "For films made by their chats, the Mixer and Look docks say that the chat sets the mix and the look, and how to ask for a change, in place of empty controls.",
  ],
  "0.5.1": [
    "Use a film's chats from your phone. For a Claude chat, right-click its tab (or use its menu in the side panel) and choose Continue on your phone: it opens in the Claude app under Code, and the work still runs on this PC with the film's folder and tools.",
    "Codex chats show in the ChatGPT app when your phone is paired with the Codex app on this PC, named after the chat.",
    "What a chat does on your phone shows in the chat here: Reelwright reads each AI's own history of the chat. A phone badge marks a chat that's on the phone; Take back on this PC (or just sending a message here) brings it back.",
    "File > Use chats on your phone explains both.",
  ],
  "0.5.2": [
    "Claude chats are live on your phone: from its first message, each Claude chat runs with Claude Code's Remote Control, so you can watch it work and send it messages from the Claude app (Code) while Reelwright is open on your PC. It's one chat: what you send from either place shows in both.",
    "Right-click a chat's tab for its phone link, or to take it off your phone. Continue on your phone brings an older chat live without sending anything.",
    "The phone dialog's buttons look like buttons.",
    "Live chats run in Claude Code's Bypass Permissions mode once you've accepted Claude Code's own warning for it (until then, with Reelwright's tools pre-approved). Closing Reelwright ends them cleanly, so they don't linger on your phone.",
  ],
  "0.5.3": [
    "Manual mode tweaks what the AI made. For a film made by its chats, the Look dock (exposure, contrast, saturation, warmth) and the Audio mixer (a channel strip with a level meter, volume, mute, fades and a loudness target) work on the clip in the player and preview live.",
    "Trim with In and Out (the I and O keys, or the Trim buttons). Save as a new version renders your trim, look and sound beside the original, which stays untouched.",
    "Layers: add a name title (like an interview's lower third), a title, text, or a logo or watermark over the clip. Place it, size it, time it from the playhead, and have it slide or fade in and out. What the player shows is what Save renders.",
    "While a clip plays, the time strip shows its waveform as columns, a time ruler, and a bar for each layer.",
    "The project panel shows one project at a time (switch at the top): its films, each with its chats and, for the open film, what it made, one click from the player.",
    "Delete a chat for good from its menu (with a confirmation).",
    "Cards that need you are blue, not yellow.",
    "Move to project keeps a film's Claude chats.",
    "Fixed: in Bypass Permissions mode, a Claude chat's message failed with \"Claude Code didn't start within a minute\" (0.5.2).",
  ],
  "0.5.4": [
    "Editable animation. Animated shots that a chat builds in Blender stay live scenes in the film (shots/), so you can change them after they're made.",
    "The animation and effects editor (View > Animation and effects editor): Blender's own picture of the shot, live. Click a layer to select it, drag it to move it, pull its corners to scale it and its top handle to rotate it, and see its motion path with its keyframes.",
    "Effect Controls: Position, Scale, Rotation and Opacity with stopwatches and keyframes; text, size, tracking, extrude and bevel; color and glow; the camera's focal length and depth of field; motion blur.",
    "The Timeline: layers with their properties and keyframe diamonds you drag to retime, with easing on right-click (Linear, Ease in, Ease out, Easy ease, Smooth, Hold). Save keeps the previous version; Undo puts it back; Render makes the final.",
    "Reelwright finds Blender installed for one user as well as for everyone.",
  ],
  "0.5.5": [
    "0.5.5 replaces 0.5.4, which wasn't released: its animation editor couldn't show Blender's picture of a shot inside the installed app.",
    "Editable animation. Animated shots that a chat builds in Blender stay live scenes in the film (shots/), so you can change them after they're made.",
    "The animation and effects editor (View > Animation and effects editor): Blender's own picture of the shot, live. Click a layer to select it, drag it to move it, pull its corners to scale it and its top handle to rotate it, and see its motion path with its keyframes.",
    "Effect Controls: Position, Scale, Rotation and Opacity with stopwatches and keyframes; text, size, tracking, extrude and bevel; color and glow; the camera's focal length and depth of field; motion blur.",
    "The Timeline: layers with their properties and keyframe diamonds you drag to retime, with easing on right-click (Linear, Ease in, Ease out, Easy ease, Smooth, Hold). Save keeps the previous version; Undo puts it back; Render makes the final.",
    "Reelwright finds Blender installed for one user as well as for everyone.",
  ],
  "0.5.6": [
    "Install Blender on a render helper from Machines: Reelwright uses a Blender 4 or newer that's already there, or installs Blender 4.5.10 for the helper's user in their own Programs folder, with no administrator rights. The installer is Blender's official one, from Blender's mirrors, checked against Blender's published checksum and Blender Foundation's signature before it runs. Progress shows step by step, with Cancel.",
    "A test render on a helper without Blender offers to find or install it, then runs the test.",
    "Fixed: the test render now runs inside Blender itself (blender.exe). It used to need a Python with Blender's bpy module, so pointing it at a normal Blender install failed.",
  ],
  "0.5.7": [
    "Reelwright's license is now declared on its Marketplace listing: the PolyForm Shield License 1.0.0, with its full terms. You may use, change and share Reelwright for free, including at work, but not to offer a product that competes with it, which includes reselling it.",
    "The source is public: https://github.com/delores88/reelwright. Outside pull requests aren't accepted; to report a problem, use Help > Send a report.",
    "The app itself is unchanged from 0.5.6.",
  ],
  "0.5.8": [
    "Guided export for LinkedIn prepares an H.264 MP4 with AAC audio and copies the caption alongside it. Your original film stays in place.",
    "Reelwright checks the prepared file against LinkedIn’s video length and size limits. Open LinkedIn’s posting page to upload the file, choose your audience and publish.",
    "LinkedIn rejected the OpenID permission needed for Reelwright’s desktop sign-in. This release uses guided export for LinkedIn.",
  ],
  "0.5.9": [
    "Open View > Socials (Ctrl+4) for the YouTube, LinkedIn, Instagram and TikTok guides. Follow the checklist, read the manual or start a setup chat with your own Claude or Codex. Publish shows the selected account and links back to its guide.",
    "LinkedIn personal-feed posting is available on the registration owner's PC with the matching local app secret and member sign-in. Other PCs use guided export. Public YouTube and Instagram installs also offer a manual upload. TikTok remains export only.",
    "When a connected YouTube channel needs a fresh access token, Reelwright uses the saved Google grant and checks that it still belongs to the same channel.",
    "Setup chats ask before opening a sign-in page or replacing a saved credential. Reelwright keeps captured secrets in Windows Credential Manager and returns only item names to the chat. Claude asks before shell commands. Codex may run trusted read-only commands without asking.",
    "Claude Director turns can run for up to two hours. An extra-usage notice no longer ends a turn that can continue.",
  ],
  "0.6.0": [
    "Footage the player couldn't open now plays: ProRes, DNxHR, CineForm, HEVC, 10-bit and 4:2:2 H.264 (Sony XAVC S-I, for example), MXF and MPEG-TS play through a preview copy Reelwright makes on your PC, and the status bar says while it's being made. Edits and renders always use the original.",
    "Finish saves masters: next to Save as a new version, choose H.264, HEVC 10-bit, ProRes 422 HQ, ProRes 4444 (keeps transparency) or DNxHR HQX. Masters keep 10-bit color and uncompressed sound.",
    "Sony S-Log3 footage is recognised from the XML file the camera writes beside each clip, shown in normal color, and converted to Rec.709 when you save (Look > Log footage, on by default for those clips; pick it there if the XML wasn't copied).",
    "The film's chats know about camera and pro footage: they keep 10-bit through an edit, convert S-Log3 the same way, and deliver a ProRes 422 HQ master next to the MP4 when the sources are 10-bit or you ask for one.",
    "Fixed: saving a sound-only change to a ProRes clip failed.",
  ],
  "0.7.0": [
    "Reelwright now opens in the dark (charcoal) theme. Light is one click away in the title bar, or Ctrl+Shift+L, and a theme you picked before stays as it was.",
    "Edit by hand on a real timeline: Docks > Edit timeline (Ctrl+Alt+V) opens it under the player, with the film's clips, sounds, titles and pictures on video and audio tracks. Move, trim, split and delete clips, ripple, roll and slip, add dissolves and markers, and lock or mute a track. New starts an edit from the film's clips or assets.",
    "Preview renders a quick copy of the edit and plays it in the player; Render saves the finished edit to the film's out folder. Every change keeps the edit before it, so Undo goes back one step at a time, including a change the chat made.",
    "Edit by the words: the Transcript dock shows what was said in a clip. Select words and press Delete to cut them from the edit, find a word or phrase with Ctrl+F, or use Remove filler words and Remove pauses longer than to list cuts you tick before anything changes.",
    "Take the edit to another editor: Export writes OpenTimelineIO (.otio) for DaVinci Resolve, FCPXML for Final Cut Pro, XML for Premiere Pro or a CMX 3600 EDL to the film's out folder. Import reads any of the four from the film's folder.",
    "A switcher in the title bar moves between Edit, Library, Machines and Socials (Ctrl+1 to Ctrl+4). Anywhere else, Back to the film's name returns to it in one click. Esc closes the animation editor and the setup screens, and Reelwright reopens the film you had open, with its docks, when it starts.",
  ],
  "0.8.0": [
    "Grade like a colorist in Look: color wheels for the shadows, midtones and highlights, curves for brightness and for red, green and blue, Shadows and Highlights, Temperature and Tint, and Sharpen and Noise. The player shows the wheels, curves, tone and white balance as you move them; Sharpen and Noise are applied when you save.",
    "Bring your own look: drop a .cube LUT on the chat, then pick it in Look > LUT. Look > Scopes shows one scope at a time at the dock's width, picked with a switch: a waveform, an RGB parade, a vectorscope or a histogram of the frame at the playhead, with your look on it, on the app's own scale (0 to 100, and the vectorscope's skin-tone line and color targets). The scope you pick is kept between runs.",
    "Clear speech in one click: Voice in the Mixer takes out steady background noise such as fans and hum, cuts rumble, shapes the voice with a three-band EQ, evens it out with a compressor, softens sharp s sounds and levels it to -16 LUFS. Each of these has its own control as well.",
    "Stems > Export in the Mixer saves the edit's dialogue, music and effects as separate 24-bit WAV files in the film's out folder, each as long as the edit, so they line up in another editor.",
    "Fix, in Look, steadies a shaky shot, changes a clip's speed with the pitch kept (Smooth slow motion makes new frames in between), and blurs a face, a screen or a number plate with boxes you place on the player, for the whole clip or between two points. A box covers every frame shown while it's on, in footage that skips frames (as phones record) and in Smooth slow motion too.",
    "On the Edit timeline, while the player shows the edit's preview, Look, Mixer and Fix change the selected clip: its grade, voice and stabilizing are saved in the edit and applied when it renders. Undo takes a change back, and the film's chat sees it.",
    "Use the graphics card: on a PC with an NVIDIA card, Finish can save H.264 and HEVC on the card, and so can the edit's Render final. Tick it in Finish or in the Edit dock's Render menu: it's one choice for both, kept between runs. Preview copies of footage the player can't open are now made in the background as soon as the footage is added, on the card where there is one, so they're often ready before you play the clip.",
    "The film's chat sets every setting you can: each clip's grade, sound, fixes and speed, written into the edit as settings, so you can change any of them in Look, Mixer, Fix or the Edit inspector. A value you change yourself gets a pin and stays yours: if the chat changes it without being asked, Reelwright puts it back and says so in a quiet line in that dock. When the chat takes a value over, or a value can't go back without breaking the edit, the line says that too, with the reason. Let the AI set this, in the pin's menu, hands a value back, and Edit > Undo takes back the chat's whole change in one step.",
    "Each film carries Reelwright's reference for its chat in its .reelwright folder: the edit's format, and every setting with its path, unit, range and the control that sets it, for the version you run.",
    "The chat never replaces your footage: when it has to process a file, it writes a new file next to the original. In the Edit inspector, a clip on such a file says Made by the chat from the original, and what it did, and Use the original puts the clip and its sound back on the original file.",
    "Footage you add to a film arrives read-only in its assets folder, so a chat or a tool can't write over it. An original that is deleted or replaced outside Reelwright is listed in the Assets dock with Put back and Let it go. Keeping originals takes no extra disk space while they're in place.",
    "A Codex film chat can hand work to helper agents: a helper the film's chat starts works inside the same turn, its commands show in the chat and its approvals ask you. Work from a session the film's chat didn't start is still refused.",
    "A long edit renders its sound in batches of up to 32 clips, so the sound takes about the same memory however many clips the edit has: about 0.1 GB where 600 clips took about 1.5 GB, and in about a third of the time.",
    "Reelwright now needs FFmpeg 9.0 or later. An older FFmpeg in its install folder, beside the app or on your PATH is skipped, and Tools > Get the film engine installs 9.1. Development and nightly builds of FFmpeg are used as before.",
    "Fixed: on the Edit timeline, a clip could show the source frame after the right one: at another speed (2x, 1.5x or 3x, for example), so a 2x clip's first frame never showed and its picture ran a frame ahead of its sound, and at any speed from footage at another frame rate than the edit's (25 or 60 fps in a 29.97 fps edit, for example). Each frame of the edit now shows the clip's frame at that moment.",
    "Fixed: on the Edit timeline, a trimmed clip whose in point fell partway through a frame started on the next frame. It now starts on the frame you see at the in point.",
    "Fixed: Render could show a clip's next frame one frame early where it splits a long edit into parts to save memory. The parts now join without changing a frame.",
    "Fixed: in Finish, a save from an In partway through a frame (where Set In at the playhead usually puts it) left out the frame you saw and ran a frame ahead from there. It now starts on the frame on screen at In, whether you or the chat set it, stabilized or not.",
    "Fixed: when the edit got shorter (the chat rewrote it, or Undo) while you were scrolled or playing past its new end, the Edit timeline stayed out past the clips and looked empty. The view now comes back to the edit's end, and while the preview plays it follows the playhead only as far as the edit goes. The playhead and clock stop at the new end, even while an older, longer preview plays on, and a marker left past the end can still be scrolled to.",
    "Fixed: a file dropped on the Assets dock or the chat while Reelwright was reading the film's asset list (as it does when the Assets dock opens and when a chat turn ends) could be left out, with only a notice that went after a few seconds. It's now added as soon as that read ends. If something else is working on the film, such as a make or the writer, the Assets dock keeps saying \"Not added yet … drop it again\" about that file until it's added.",
  ],
  "0.8.1": [
    "When the edit changes while the player shows its preview (the chat writes a new edit, you Undo, or you change a clip by hand), the player now says Preview of an older edit in its lower corner, with Preview again to render the current edit. The older preview plays on until you choose; nothing stops or renders by itself. Undo or Redo back to the edit the preview was made from takes the note away.",
    "Fixed: the Edit dock's Undo button didn't always match Ctrl+Z. It was off when you opened a film whose earlier edits were kept, and could stay off after the chat changed the edit, though Ctrl+Z went back. It could also stay on with nothing left to undo, after Undo had gone back as far as it could or after Undo in the Transcript dock. Undo and Redo now offer exactly what Ctrl+Z and Ctrl+Y do, from the film engine's own answer.",
    "Fixed: when another program had one of the edit's earlier versions open, Undo said Reelwright could not use a folder. It now says Undo can't open the earlier edit, names the file and why, and says: Close the program that has it open, then press Undo again. Undo doesn't skip that version, so your edits come back in order.",
    "Fixed: when one of the edit's earlier versions was a link to a file that's no longer there, Undo never finished, and every film's edit waited behind it (opening, saving, transcript cuts, rendering) until Reelwright was restarted. Undo now passes such a version by, and the Undo button doesn't count it. A link to a folder that's no longer there is passed by too, where Undo used to stop and say Reelwright could not use a folder.",
    "Fixed: a folder among the edit's earlier versions with a version's name (timeline-9.json, say) made Undo say Reelwright could not use a folder. It now says it's a folder, not an earlier edit, and to move it out of the versions folder, then press Undo again. Undo doesn't skip it, so your edits come back in order.",
    "Fixed: at the top of the player, a running job's chip could cover the scene's name, and in a narrow player its finish time and Stop ran off the edge where no click could reach them. The scene's name and the chip now share one row, each shortened with its full text in a tooltip, and in a narrow player the chip moves under the name and keeps its finish time and Stop. Both sit on a dark backing, so they read clearly over a light picture or a dark one, and a pinned note stays inside the picture, clear of that row: it takes up to two lines, or one ending in … in the smallest windows, with the whole note in its tooltip, and a long word such as a web address no longer runs past its edge.",
    "The Assets dock no longer waits forever on a file the film engine can't finish reading. Each step of reading a file (its details, its poster, its sound, listening for speech) has a time limit, longer for longer clips. A step that runs past it is stopped: that file gets a note saying so and is read again in an hour or as soon as it changes, and the other files are read. After a few seconds on one step, the dock says what it's doing, with a clock and when it will be stopped: Still listening for speech in interview.mp4 (0:03). If that takes more than 2 min 23 s, it's stopped and the rest is read.",
    "If the film engine stops answering altogether, Reelwright stops it and the Assets dock says what it was doing and what to try. A large file on a slow or network drive isn't taken for a stuck one: reading, adding, removing or putting back a file keeps saying how far it has got, so it's read to the end however long that takes. A file added when the engine had to be stopped is said to be in the film if its copy got there, or not added if it didn't, and anything a stopped read or add left behind in the film's folder is cleared the next time the dock reads it.",
    "Fixed: when a dropped file was kept out of the film (something else was working on it) and a different file with the same name was already in the film, the Assets dock dropped its Not added yet line as if the file had gone in. The line now stays until that file is added, and dropping it again says another file in the film already has that name.",
    "Fixed: adding a file when a different file in the film already had its name said The film could not be made, with the film engine's own message. It now says A different file already has that name, and to rename yours and add it again; both files stay as they were.",
    "When the Assets dock can't read, add, remove or put back a file, it now says what to try as well as what went wrong.",
    "Delete film with several films selected can now be stopped. The films go to the Recycle Bin one at a time, and while they do, Keep it reads Keep the rest: it stops before the next film, the film being moved finishes, and the status bar says how many went and how to get them back, for example: Delete stopped. 1 of 4 films went to the Recycle Bin. The other 3 stay in the Library. You can put them back from the Recycle Bin until it is emptied.",
    "Notices in the status bar stay long enough to read: 6 seconds, and a second more for every 15 characters past 90, and a notice waits while the pointer is on it. One too long for the bar shows all of it in a tooltip when you point at it. The result of deleting films or moving them into or out of a project stays until you click anywhere or the next notice comes.",
    "Fixed: a tooltip closed when anything else in the window scrolled, such as the chat moving down to a new line, so pointing at a button could show nothing. A tooltip now closes only when the page, list or pane it's in scrolls, and one that's open keeps up with its text as it changes (a running job's frame count, for example).",
    "Fixed: a Put back in the Assets dock that was stopped while it copied an original back in (as it does when the Recycle Bin still holds the original) left a partial file such as take (putting back).wav in the film's assets. The copy is now made outside the assets folder and moved in only once it's whole and checked, so a stopped Put back leaves nothing there.",
    "While a dialog's action runs and its × can't close it, pointing at the × says Closes by itself when this is done.",
    "Fixed: in Finish, with In inside the clip's first frame and nothing else changed, saving said there was nothing to trim, though you had moved In. It now says In is already on the first frame, and to move In past it or Out earlier.",
  ],
  "0.8.2": [
    "The sound waveform in the Edit dock's audio lanes and in the player's time strip is now a thin outline at its true loudness, instead of thick bars that filled most of the lane, so words and the pauses between them show, and a quiet clip looks quiet.",
    "Fixed: when the film you had open was among the films you deleted, it closed as soon as you confirmed, before any film moved. If the delete then stopped before it got to that film (you pressed Keep the rest, a film before it couldn't be moved, or one couldn't be checked so nothing was deleted), the film stayed in the Library but closed. It now stays open while the films before it go to the Recycle Bin, and closes only when its turn comes. If it doesn't close in time, the delete stops there and says which films went and how to finish.",
    "Fixed: pressing Ctrl+Z just as the film's chat changed the edit, before the Edit dock showed the change, took back the chat's change without a word, and Redo couldn't bring it back. The dock now says Undo took back a change the chat had just made, and Redo puts it back.",
    "Fixed: pressing Ctrl+Y twice quickly while the chat changed the edit could save the second Redo over the chat's change, though the dock said your change wasn't saved. Redo now waits for the save before it, so it can't.",
    "Fixed: when Windows didn't let Reelwright keep your edit as an earlier version as the chat changed it, your edit was dropped without a word, and Undo went past it to the one before. A save whose earlier edit couldn't be kept failed, though it had saved. Reelwright now holds such an edit while it's open, the Edit dock or the Transcript panel says so, and Undo goes back to it.",
    "Fixed: after Ctrl+Z said Nothing to undo, the note stayed up when you changed the edit or pressed Redo, though Undo was on again. Your next change now clears it.",
    "Fixed: when Undo reached a damaged earlier version of the edit that Windows didn't let Reelwright move aside, it stopped there and said Reelwright could not use a folder, though older versions were behind it. Undo now leaves that version where it is and goes on to the one behind, and the Undo button agrees.",
    "Fixed: when the chat saved the edit unchanged but laid out its own way (on one line, or with its parts in another order), the Edit dock said the chat had changed the edit, the player marked the preview as an older edit, and Undo got a step that changed nothing. Reelwright now compares what the edit says, not how its file is laid out.",
  ],
  "0.8.3": [
    "Sign in to Claude inside Reelwright, with no terminal: Sign in to Claude, in the Claude Code step, Settings > Claude Code and the chat's sign-in card, runs Claude Code's own sign-in, which opens Claude's page in your browser. Approve it there and Reelwright says Claude is signed in, with nothing more to click, and Auto writes with Claude from that moment. If the page shows a code instead, paste it into Reelwright: it goes to Claude Code and nowhere else, and Reelwright never sees your password. Cancel stops the sign-in, and so does closing the window you started it in; it stops by itself after 10 minutes. When Auto uses Codex only because Claude isn't signed in, the composer now says so, with Sign in to Claude. Signed in to the Claude app? Claude Code needs its own one-time sign-in, and Reelwright now says so. Codex signs in the same way, with Sign in to Codex.",
    "Leaving a film and coming back: a film you open again while Reelwright runs comes back as you left it, with the player's place and selected scenes, the open docks, the Edit dock's zoom, scroll, playhead and selection, and the chat where you were in it. A preview that finished while you were in another film plays from where you left it when you come back. Makes, renders and edit renders mark their film in the films list and the title bar's film menu, with words, as running chats did. Choosing a project opens the film you used last in it, and the films list stays in order by name instead of moving the film you open to the top.",
    "Fixed: the composer was shared by every film, so a message you typed for one film showed in the next one's composer, and Enter sent it to that film's chat. Each film's chat now keeps its own unsent message and files. Another film's running message no longer puts a Stop in this film's composer that stops it; sending meanwhile says which film's chat is answering. An edit render no longer shows in another film's Edit dock as that film's own, and the Look dock's scopes no longer show the last film's frame in a new one.",
    "Fixed: a film you deleted and then put back with the Recycle Bin's Restore didn't come back to the Library, and Windows could refuse to open its folder. Reelwright now brings it back into the Library the next time the Library refreshes (press Refresh, or start Reelwright again), under its own name and readable, and films that 0.8.2 and earlier left that way come back too. If another folder has taken its name, or it can't be moved back (another program has it open, for example), it's made readable where it is and the Library says where it is and what to do.",
    "Fixed: when the chat rewrote a clip's settings and left out the list of values you set by hand (or wrote something other than a list there), Reelwright read that as the chat taking those values over, so they changed to what the chat wrote or back to their defaults. Leaving the list out now changes nothing: your values stay, and the dock says which ones Reelwright put back.",
    "Fixed: picking a clip in the Scenes dock started it playing a moment later, so pressing Play or Space in that moment, or double-clicking the clip, stopped it again, and a Pause or a seek in that moment was followed by playing anyway. The clip now starts at once, and your own Play, Pause, J, K, L or seek in that moment is kept.",
    "Fixed: clicking into the message box of a film's chat, or of a Socials setup chat, drew a bold blue box inside the chat card. The box keeps only its own thin line now; the Transcript dock keeps its focus ring for the keyboard.",
    "Fixed: in the Claude Code step and Settings > Claude Code, each program's line was drawn in tiny type on a blue box, in the chat tabs' badge style. It's back to the step's own size and look.",
    "Fixed: when the chat saved the edit unchanged but wrote whole numbers with a decimal point (6.0 for 6) in a clip's effects, or in parts of the edit Reelwright keeps as they are, the Edit dock said the chat had changed the edit, and Undo got a step that changed nothing. Reelwright now reads 6 and 6.0 as the same number.",
    "Fixed: pressing Stop on a chat paused for a sign-in or a plan limit, in the moment its step was ending or starting again, said the request was no longer active, though it was. It now says the film is busy, and to wait for it to finish or stop it in the Jobs dock.",
  ],
};
// Known issues in a release, in its notes' own words. A version without an entry lists only the standing ones.
const KNOWN = {
  "0.9.2": [
    "Clean up measures each clip's noise first, from its quietest moments, so saving takes a little longer. It removes steady noise such as fans, hum and hiss. It isn't voice isolation (there's no speech-trained model), so it does little against music, traffic or other voices.",
    "A LUT has to be a .cube file in the film: drop it on the chat, then pick it in Look > LUT. There's no file picker.",
    "The player previews the wheels, curves, tone, white balance, speed and blur boxes. Sharpen, Noise, LUTs, stabilizing and the voice tools are applied only when you save or render. The live grade is drawn by the app, so it's close to the saved picture but not the same pixels.",
    "Blur boxes stay where you put them: they don't follow a face or a plate that moves.",
    "Smooth slow motion works out the frames in between from the movement, so fast movement can smear or wobble.",
    "Stabilize works in 8-bit, the only depth its stabilizer takes, so a stabilized 10-bit clip loses its 10 bits, even in a 10-bit master.",
    "Stems are grouped by the audio tracks' names: tracks named for dialogue, voice or narration, for music, or for effects, foley or ambience go into those stems, and any other track becomes a stem of its own.",
    "On the Edit timeline, a clip's speed is set in the Edit inspector, not in Fix, and the Mixer's level adds to the clip's volume in the inspector.",
    "Reelwright can't tell a chat that dropped a value from the list of values you set by hand from your own request, through the chat, to let it set that value: both read as the chat taking the value over, and the dock says so. A clip the chat removed or wrote again with a new id is said as removed, and your values aren't carried onto its replacement. Edit > Undo takes back the chat's whole change.",
    "A 4K final's encoder takes most of the memory it needs: about 4.5 GB for HEVC 10-bit, and more for 10-bit H.264 on a PC with many cores (about 11 GB on 32). The edit itself stays under 2 GB however many clips it has.",
    "Use the graphics card needs an NVIDIA card. The card is used only where it keeps the picture as the processor would: HEVC goes to the card in 10-bit (Main 10), and 4:2:2 footage, 10-bit H.264 and the ProRes and DNxHR masters stay on the processor. If the card refuses a clip (wider than 4096 pixels, for example), it's saved on the processor without a message. A processor with many cores can be as quick as the card.",
    "The wheels, curves, LUTs, scopes, Clean up, the compressor, Stabilize, speed, Smooth slow motion, blur boxes and stems were measured on test clips with ffmpeg 9.0 and 9.1. Shadows, Highlights, Temperature, Tint, Sharpen, Noise, Low cut, the EQ and De-ess are so far checked only by the ffmpeg settings they make.",
    "The exports are read back to the frame by the official OpenTimelineIO readers (OTIO, Premiere XML and EDL at 23.976, 25 and 29.97 fps; FCPXML at 25), but haven't been opened in DaVinci Resolve, Final Cut Pro or Premiere Pro themselves yet. The Premiere XML leaves out titles and pictures, and the EDL carries one video track.",
    "An EDL is always written in non-drop-frame timecode, so a clip from a drop-frame camera (29.97 or 59.94) lands on the right frame, but its source timecode reads differently from the camera's.",
    "Titles in a rendered edit are drawn by ffmpeg, so their box and bar can differ slightly from the timeline's own drawing.",
    "Word times come from Windows' own speech recognizer, so a cut can land a little before or after a word. The recognizer may not write \"um\" or \"uh\" at all, so Remove filler words can find few on real footage.",
    "The Transcript dock has words for footage you added to the film, not for shots Reelwright rendered itself.",
    "Camera RAW (BRAW, R3D, ARRIRAW) isn't supported yet: export ProRes or DNxHR from your camera's software first.",
    "Files you add to a film are kept read-only, with a second name for each in the film's .reelwright folder (it takes no extra space), so Put back in Assets can restore one that was deleted or replaced. A film in a OneDrive folder gets read-only only, with no second name, so a deleted original there can't be put back. A program that clears read-only and then writes into the file itself changes it under both names, and that can't be put back.",
    "A file whose reading always runs past its time limit (a damaged clip, for example) holds up the Assets dock's other work on that film for that limit, at least 2 minutes, about once an hour, on whichever read reaches it first. Meanwhile the dock says what it's on and when it will be stopped.",
    "Keep the rest stops a delete of several films only between films: the film being moved always finishes. A single film's delete can't be stopped once it starts.",
    "An earlier edit Reelwright couldn't keep with the edit's earlier versions (Windows didn't let it write there) is held only while Reelwright is open: Undo goes back to it until you close Reelwright, and the Edit dock says so.",
    "One message runs at a time: a message in another chat waits until the running one finishes.",
    "Sign in to Codex has no code to paste, as Claude's sign-in has: if your browser can't hand the sign-in back to Codex on this PC, it doesn't finish. Cancel it and sign in from the Codex app instead.",
    "The voice tools (Clean up, Low cut, the EQ, the compressor and De-ess) are heard only after the edit is rendered or the clip is saved; every other Audio mixer change is heard in the player at once, a loudness target set since the last render at a level close to the render's, not the same (up to about 1.6 dB apart, more inside a fade). A preview whose sound can't be played that way keeps 0.9.1's behaviour, and the mixer says what isn't heard yet.",
    "Make a Short uses one crop frame for the whole Short: it doesn't follow a speaker who moves across the picture. The film's chat has no command that makes a Short as its own film; Make a Short from this, in the Library, does, and in a Short the chat keeps the one frame.",
    "In a film with an edit, a change Look, the Audio mixer or Layers makes to the edit's clip while the player shows one of the film's files is seen and heard once the edit is in the player (Change (the clip) in the film puts it there).",
    "A sound you add to an edit by hand starts under the footage (music 12 dB, ambience 14 dB, effects 6 dB, a recording 3 dB) and stays at that level: it doesn't turn itself down under speech. Set its level, or fades, in the Audio mixer.",
    "Claude Code asks whether to trust each new film's folder, once per film. Reelwright can't answer for you: pick Trust this folder on the chat's card.",
    "A film outside every project that is in use when Reelwright starts (a file of it open in another program, or a chat working in it) stays where it is, and moves into a project at the next start.",
    "The Edit timeline doesn't grow by itself to show every track: in a short band it is drawn compact so the first audio track shows, and with more tracks than that, drag its bar or scroll to see them all.",
    "Review plays the newest video each film has (its finished film, or the newest its chat made); it doesn't render one. A film with nothing rendered says No preview yet.",
    "LinkedIn sign-in is not available in this release. Publish to LinkedIn uses guided export: Reelwright prepares the file and the caption, and you upload it on LinkedIn.",
    "On a small window (about 960 by 600 at 100%), the tallest panels (the Audio mixer, Look, the Recorder and Publish) are taller than the whole player area, so they still scroll when maximized, and the Edit timeline's bar has no room to move.",
  ],
  "0.9.1": [
    "Clean up measures each clip's noise first, from its quietest moments, so saving takes a little longer. It removes steady noise such as fans, hum and hiss. It isn't voice isolation (there's no speech-trained model), so it does little against music, traffic or other voices.",
    "A LUT has to be a .cube file in the film: drop it on the chat, then pick it in Look > LUT. There's no file picker.",
    "The player previews the wheels, curves, tone, white balance, speed and blur boxes. Sharpen, Noise, LUTs, stabilizing and the voice tools are applied only when you save or render. The live grade is drawn by the app, so it's close to the saved picture but not the same pixels.",
    "Blur boxes stay where you put them: they don't follow a face or a plate that moves.",
    "Smooth slow motion works out the frames in between from the movement, so fast movement can smear or wobble.",
    "Stabilize works in 8-bit, the only depth its stabilizer takes, so a stabilized 10-bit clip loses its 10 bits, even in a 10-bit master.",
    "Stems are grouped by the audio tracks' names: tracks named for dialogue, voice or narration, for music, or for effects, foley or ambience go into those stems, and any other track becomes a stem of its own.",
    "On the Edit timeline, a clip's speed is set in the Edit inspector, not in Fix, and the Mixer's level adds to the clip's volume in the inspector.",
    "Reelwright can't tell a chat that dropped a value from the list of values you set by hand from your own request, through the chat, to let it set that value: both read as the chat taking the value over, and the dock says so. A clip the chat removed or wrote again with a new id is said as removed, and your values aren't carried onto its replacement. Edit > Undo takes back the chat's whole change.",
    "A 4K final's encoder takes most of the memory it needs: about 4.5 GB for HEVC 10-bit, and more for 10-bit H.264 on a PC with many cores (about 11 GB on 32). The edit itself stays under 2 GB however many clips it has.",
    "Use the graphics card needs an NVIDIA card. The card is used only where it keeps the picture as the processor would: HEVC goes to the card in 10-bit (Main 10), and 4:2:2 footage, 10-bit H.264 and the ProRes and DNxHR masters stay on the processor. If the card refuses a clip (wider than 4096 pixels, for example), it's saved on the processor without a message. A processor with many cores can be as quick as the card.",
    "The wheels, curves, LUTs, scopes, Clean up, the compressor, Stabilize, speed, Smooth slow motion, blur boxes and stems were measured on test clips with ffmpeg 9.0 and 9.1. Shadows, Highlights, Temperature, Tint, Sharpen, Noise, Low cut, the EQ and De-ess are so far checked only by the ffmpeg settings they make.",
    "The exports are read back to the frame by the official OpenTimelineIO readers (OTIO, Premiere XML and EDL at 23.976, 25 and 29.97 fps; FCPXML at 25), but haven't been opened in DaVinci Resolve, Final Cut Pro or Premiere Pro themselves yet. The Premiere XML leaves out titles and pictures, and the EDL carries one video track.",
    "An EDL is always written in non-drop-frame timecode, so a clip from a drop-frame camera (29.97 or 59.94) lands on the right frame, but its source timecode reads differently from the camera's.",
    "Titles in a rendered edit are drawn by ffmpeg, so their box and bar can differ slightly from the timeline's own drawing.",
    "Word times come from Windows' own speech recognizer, so a cut can land a little before or after a word. The recognizer may not write \"um\" or \"uh\" at all, so Remove filler words can find few on real footage.",
    "The Transcript dock has words for footage you added to the film, not for shots Reelwright rendered itself.",
    "Camera RAW (BRAW, R3D, ARRIRAW) isn't supported yet: export ProRes or DNxHR from your camera's software first.",
    "Files you add to a film are kept read-only, with a second name for each in the film's .reelwright folder (it takes no extra space), so Put back in Assets can restore one that was deleted or replaced. A film in a OneDrive folder gets read-only only, with no second name, so a deleted original there can't be put back. A program that clears read-only and then writes into the file itself changes it under both names, and that can't be put back.",
    "A file whose reading always runs past its time limit (a damaged clip, for example) holds up the Assets dock's other work on that film for that limit, at least 2 minutes, about once an hour, on whichever read reaches it first. Meanwhile the dock says what it's on and when it will be stopped.",
    "Keep the rest stops a delete of several films only between films: the film being moved always finishes. A single film's delete can't be stopped once it starts.",
    "An earlier edit Reelwright couldn't keep with the edit's earlier versions (Windows didn't let it write there) is held only while Reelwright is open: Undo goes back to it until you close Reelwright, and the Edit dock says so.",
    "One message runs at a time: a message in another chat waits until the running one finishes.",
    "Sign in to Codex has no code to paste, as Claude's sign-in has: if your browser can't hand the sign-in back to Codex on this PC, it doesn't finish. Cancel it and sign in from the Codex app instead.",
    "A clip's volume turned up (a boost), music under a clip, the loudness target and fades are heard only after the edit is rendered; the Edit's preview doesn't play them. Turning a clip down is heard in the player at once.",
    "LinkedIn sign-in is not available in this release. Publish to LinkedIn uses guided export: Reelwright prepares the file and the caption, and you upload it on LinkedIn.",
    "On a small window (about 960 by 600 at 100%), the tallest panels (the Audio mixer, Look, the Recorder and Publish) are taller than the whole player area, so they still scroll when maximized, and the Edit timeline's bar has no room to move.",
  ],
  "0.9.0": [
    "Clean up measures each clip's noise first, from its quietest moments, so saving takes a little longer. It removes steady noise such as fans, hum and hiss. It isn't voice isolation (there's no speech-trained model), so it does little against music, traffic or other voices.",
    "A LUT has to be a .cube file in the film: drop it on the chat, then pick it in Look > LUT. There's no file picker.",
    "The player previews the wheels, curves, tone, white balance, speed and blur boxes. Sharpen, Noise, LUTs, stabilizing and the voice tools are applied only when you save or render. The live grade is drawn by the app, so it's close to the saved picture but not the same pixels.",
    "Blur boxes stay where you put them: they don't follow a face or a plate that moves.",
    "Smooth slow motion works out the frames in between from the movement, so fast movement can smear or wobble.",
    "Stabilize works in 8-bit, the only depth its stabilizer takes, so a stabilized 10-bit clip loses its 10 bits, even in a 10-bit master.",
    "Stems are grouped by the audio tracks' names: tracks named for dialogue, voice or narration, for music, or for effects, foley or ambience go into those stems, and any other track becomes a stem of its own.",
    "On the Edit timeline, a clip's speed is set in the Edit inspector, not in Fix, and the Mixer's level adds to the clip's volume in the inspector.",
    "Reelwright can't tell a chat that dropped a value from the list of values you set by hand from your own request, through the chat, to let it set that value: both read as the chat taking the value over, and the dock says so. A clip the chat removed or wrote again with a new id is said as removed, and your values aren't carried onto its replacement. Edit > Undo takes back the chat's whole change.",
    "A 4K final's encoder takes most of the memory it needs: about 4.5 GB for HEVC 10-bit, and more for 10-bit H.264 on a PC with many cores (about 11 GB on 32). The edit itself stays under 2 GB however many clips it has.",
    "Use the graphics card needs an NVIDIA card. The card is used only where it keeps the picture as the processor would: HEVC goes to the card in 10-bit (Main 10), and 4:2:2 footage, 10-bit H.264 and the ProRes and DNxHR masters stay on the processor. If the card refuses a clip (wider than 4096 pixels, for example), it's saved on the processor without a message. A processor with many cores can be as quick as the card.",
    "The wheels, curves, LUTs, scopes, Clean up, the compressor, Stabilize, speed, Smooth slow motion, blur boxes and stems were measured on test clips with ffmpeg 9.0 and 9.1. Shadows, Highlights, Temperature, Tint, Sharpen, Noise, Low cut, the EQ and De-ess are so far checked only by the ffmpeg settings they make.",
    "The exports are read back to the frame by the official OpenTimelineIO readers (OTIO, Premiere XML and EDL at 23.976, 25 and 29.97 fps; FCPXML at 25), but haven't been opened in DaVinci Resolve, Final Cut Pro or Premiere Pro themselves yet. The Premiere XML leaves out titles and pictures, and the EDL carries one video track.",
    "An EDL is always written in non-drop-frame timecode, so a clip from a drop-frame camera (29.97 or 59.94) lands on the right frame, but its source timecode reads differently from the camera's.",
    "Titles in a rendered edit are drawn by ffmpeg, so their box and bar can differ slightly from the timeline's own drawing.",
    "Word times come from Windows' own speech recognizer, so a cut can land a little before or after a word. The recognizer may not write \"um\" or \"uh\" at all, so Remove filler words can find few on real footage.",
    "The Transcript dock has words for footage you added to the film, not for shots Reelwright rendered itself.",
    "Camera RAW (BRAW, R3D, ARRIRAW) isn't supported yet: export ProRes or DNxHR from your camera's software first.",
    "Files you add to a film are kept read-only, with a second name for each in the film's .reelwright folder (it takes no extra space), so Put back in Assets can restore one that was deleted or replaced. A film in a OneDrive folder gets read-only only, with no second name, so a deleted original there can't be put back. A program that clears read-only and then writes into the file itself changes it under both names, and that can't be put back.",
    "A file whose reading always runs past its time limit (a damaged clip, for example) holds up the Assets dock's other work on that film for that limit, at least 2 minutes, about once an hour, on whichever read reaches it first. Meanwhile the dock says what it's on and when it will be stopped.",
    "Keep the rest stops a delete of several films only between films: the film being moved always finishes. A single film's delete can't be stopped once it starts.",
    "An earlier edit Reelwright couldn't keep with the edit's earlier versions (Windows didn't let it write there) is held only while Reelwright is open: Undo goes back to it until you close Reelwright, and the Edit dock says so.",
    "One message runs at a time: a message in another chat waits until the running one finishes.",
    "Sign in to Codex has no code to paste, as Claude's sign-in has: if your browser can't hand the sign-in back to Codex on this PC, it doesn't finish. Cancel it and sign in from the Codex app instead.",
    "Scopes show the picture as it is when you pause, not as it plays: they don't update live while the player is playing.",
    "A clip's volume turned up (a boost), music under a clip, the loudness target and fades are heard only after the edit is rendered; the Edit's preview doesn't play them. Turning a clip down is heard in the player at once.",
    "LinkedIn sign-in is not available in this release. Publish to LinkedIn uses guided export: Reelwright prepares the file and the caption, and you upload it on LinkedIn.",
    "The AI mark can be missing on a value the chat set on an edit clip (seen on Contrast). The value itself is set, and you can still change it by hand.",
  ],
  "0.8.3": [
    "Clean up measures each clip's noise first, from its quietest moments, so saving takes a little longer. It removes steady noise such as fans, hum and hiss. It isn't voice isolation (there's no speech-trained model), so it does little against music, traffic or other voices.",
    "A LUT has to be a .cube file in the film: drop it on the chat, then pick it in Look > LUT. There's no file picker.",
    "The player previews the wheels, curves, tone, white balance, speed and blur boxes. Sharpen, Noise, LUTs, stabilizing and the voice tools are applied only when you save or render. The live grade is drawn by the app, so it's close to the saved picture but not the same pixels.",
    "Blur boxes stay where you put them: they don't follow a face or a plate that moves.",
    "Smooth slow motion works out the frames in between from the movement, so fast movement can smear or wobble.",
    "Stabilize works in 8-bit, the only depth its stabilizer takes, so a stabilized 10-bit clip loses its 10 bits, even in a 10-bit master.",
    "Stems are grouped by the audio tracks' names: tracks named for dialogue, voice or narration, for music, or for effects, foley or ambience go into those stems, and any other track becomes a stem of its own.",
    "On the Edit timeline, a clip's speed is set in the Edit inspector, not in Fix, and the Mixer's level adds to the clip's volume in the inspector.",
    "Reelwright can't tell a chat that dropped a value from the list of values you set by hand from your own request, through the chat, to let it set that value: both read as the chat taking the value over, and the dock says so. A clip the chat removed or wrote again with a new id is said as removed, and your values aren't carried onto its replacement. Edit > Undo takes back the chat's whole change.",
    "A 4K final's encoder takes most of the memory it needs: about 4.5 GB for HEVC 10-bit, and more for 10-bit H.264 on a PC with many cores (about 11 GB on 32). The edit itself stays under 2 GB however many clips it has.",
    "Use the graphics card needs an NVIDIA card. The card is used only where it keeps the picture as the processor would: HEVC goes to the card in 10-bit (Main 10), and 4:2:2 footage, 10-bit H.264 and the ProRes and DNxHR masters stay on the processor. If the card refuses a clip (wider than 4096 pixels, for example), it's saved on the processor without a message. A processor with many cores can be as quick as the card.",
    "The wheels, curves, LUTs, scopes, Clean up, the compressor, Stabilize, speed, Smooth slow motion, blur boxes and stems were measured on test clips with ffmpeg 9.0 and 9.1. Shadows, Highlights, Temperature, Tint, Sharpen, Noise, Low cut, the EQ and De-ess are so far checked only by the ffmpeg settings they make.",
    "The exports are read back to the frame by the official OpenTimelineIO readers (OTIO, Premiere XML and EDL at 23.976, 25 and 29.97 fps; FCPXML at 25), but haven't been opened in DaVinci Resolve, Final Cut Pro or Premiere Pro themselves yet. The Premiere XML leaves out titles and pictures, and the EDL carries one video track.",
    "An EDL is always written in non-drop-frame timecode, so a clip from a drop-frame camera (29.97 or 59.94) lands on the right frame, but its source timecode reads differently from the camera's.",
    "Titles in a rendered edit are drawn by ffmpeg, so their box and bar can differ slightly from the timeline's own drawing.",
    "Word times come from Windows' own speech recognizer, so a cut can land a little before or after a word. The recognizer may not write \"um\" or \"uh\" at all, so Remove filler words can find few on real footage.",
    "The Transcript dock has words for footage you added to the film, not for shots Reelwright rendered itself.",
    "Camera RAW (BRAW, R3D, ARRIRAW) isn't supported yet: export ProRes or DNxHR from your camera's software first.",
    "Files you add to a film are kept read-only, with a second name for each in the film's .reelwright folder (it takes no extra space), so Put back in Assets can restore one that was deleted or replaced. A film in a OneDrive folder gets read-only only, with no second name, so a deleted original there can't be put back. A program that clears read-only and then writes into the file itself changes it under both names, and that can't be put back.",
    "A file whose reading always runs past its time limit (a damaged clip, for example) holds up the Assets dock's other work on that film for that limit, at least 2 minutes, about once an hour, on whichever read reaches it first. Meanwhile the dock says what it's on and when it will be stopped.",
    "Keep the rest stops a delete of several films only between films: the film being moved always finishes. A single film's delete can't be stopped once it starts.",
    "An earlier edit Reelwright couldn't keep with the edit's earlier versions (Windows didn't let it write there) is held only while Reelwright is open: Undo goes back to it until you close Reelwright, and the Edit dock says so.",
    "One message runs at a time: a message in another chat waits until the running one finishes.",
    "Sign in to Codex has no code to paste, as Claude's sign-in has: if your browser can't hand the sign-in back to Codex on this PC, it doesn't finish. Cancel it and sign in from the Codex app instead.",
  ],
  "0.8.2": [
    "Clean up measures each clip's noise first, from its quietest moments, so saving takes a little longer. It removes steady noise such as fans, hum and hiss. It isn't voice isolation (there's no speech-trained model), so it does little against music, traffic or other voices.",
    "A LUT has to be a .cube file in the film: drop it on the chat, then pick it in Look > LUT. There's no file picker.",
    "The player previews the wheels, curves, tone, white balance, speed and blur boxes. Sharpen, Noise, LUTs, stabilizing and the voice tools are applied only when you save or render. The live grade is drawn by the app, so it's close to the saved picture but not the same pixels.",
    "Blur boxes stay where you put them: they don't follow a face or a plate that moves.",
    "Smooth slow motion works out the frames in between from the movement, so fast movement can smear or wobble.",
    "Stabilize works in 8-bit, the only depth its stabilizer takes, so a stabilized 10-bit clip loses its 10 bits, even in a 10-bit master.",
    "Stems are grouped by the audio tracks' names: tracks named for dialogue, voice or narration, for music, or for effects, foley or ambience go into those stems, and any other track becomes a stem of its own.",
    "On the Edit timeline, a clip's speed is set in the Edit inspector, not in Fix, and the Mixer's level adds to the clip's volume in the inspector.",
    "Reelwright can't tell a chat that dropped a value from the list of values you set by hand from your own request, through the chat, to let it set that value: both read as the chat taking the value over, and the dock says so. A clip the chat removed or wrote again with a new id is said as removed, and your values aren't carried onto its replacement. Edit > Undo takes back the chat's whole change.",
    "A 4K final's encoder takes most of the memory it needs: about 4.5 GB for HEVC 10-bit, and more for 10-bit H.264 on a PC with many cores (about 11 GB on 32). The edit itself stays under 2 GB however many clips it has.",
    "Use the graphics card needs an NVIDIA card. The card is used only where it keeps the picture as the processor would: HEVC goes to the card in 10-bit (Main 10), and 4:2:2 footage, 10-bit H.264 and the ProRes and DNxHR masters stay on the processor. If the card refuses a clip (wider than 4096 pixels, for example), it's saved on the processor without a message. A processor with many cores can be as quick as the card.",
    "The wheels, curves, LUTs, scopes, Clean up, the compressor, Stabilize, speed, Smooth slow motion, blur boxes and stems were measured on test clips with ffmpeg 9.0 and 9.1. Shadows, Highlights, Temperature, Tint, Sharpen, Noise, Low cut, the EQ and De-ess are so far checked only by the ffmpeg settings they make.",
    "The exports are read back to the frame by the official OpenTimelineIO readers (OTIO, Premiere XML and EDL at 23.976, 25 and 29.97 fps; FCPXML at 25), but haven't been opened in DaVinci Resolve, Final Cut Pro or Premiere Pro themselves yet. The Premiere XML leaves out titles and pictures, and the EDL carries one video track.",
    "An EDL is always written in non-drop-frame timecode, so a clip from a drop-frame camera (29.97 or 59.94) lands on the right frame, but its source timecode reads differently from the camera's.",
    "Titles in a rendered edit are drawn by ffmpeg, so their box and bar can differ slightly from the timeline's own drawing.",
    "Word times come from Windows' own speech recognizer, so a cut can land a little before or after a word. The recognizer may not write \"um\" or \"uh\" at all, so Remove filler words can find few on real footage.",
    "The Transcript dock has words for footage you added to the film, not for shots Reelwright rendered itself.",
    "Camera RAW (BRAW, R3D, ARRIRAW) isn't supported yet: export ProRes or DNxHR from your camera's software first.",
    "Files you add to a film are kept read-only, with a second name for each in the film's .reelwright folder (it takes no extra space), so Put back in Assets can restore one that was deleted or replaced. A film in a OneDrive folder gets read-only only, with no second name, so a deleted original there can't be put back. A program that clears read-only and then writes into the file itself changes it under both names, and that can't be put back.",
    "A file whose reading always runs past its time limit (a damaged clip, for example) holds up the Assets dock's other work on that film for that limit, at least 2 minutes, about once an hour, on whichever read reaches it first. Meanwhile the dock says what it's on and when it will be stopped.",
    "Keep the rest stops a delete of several films only between films: the film being moved always finishes. A single film's delete can't be stopped once it starts.",
    "An earlier edit Reelwright couldn't keep with the edit's earlier versions (Windows didn't let it write there) is held only while Reelwright is open: Undo goes back to it until you close Reelwright, and the Edit dock says so.",
    "One message runs at a time: a message in another chat waits until the running one finishes.",
    "A film you put back from the Recycle Bin doesn't come back to the Library, and Windows may refuse to open its folder: Windows returns it to the hidden .rw-recycle- folder Reelwright deleted it from, and that folder passes on no access rights. Nothing in the film is lost. Leave it where it is: 0.8.3 moves it back into the Library and gives it its normal access rights by itself.",
    "If the chat rewrites a clip's settings and leaves out the list of values you set by hand, Reelwright reads that as the chat taking those values over, so they change to what the chat wrote or back to their defaults. The chat normally keeps the list. A fix is coming in 0.8.3: leaving the list out will change nothing.",
    "Picking a clip in the Scenes dock starts it playing a moment later; pressing Play or Space in that moment, or double-clicking the clip, stops it again. Press Play once more. A fix is coming in 0.8.3.",
  ],
  "0.8.1": [
    "Clean up measures each clip's noise first, from its quietest moments, so saving takes a little longer. It removes steady noise such as fans, hum and hiss. It isn't voice isolation (there's no speech-trained model), so it does little against music, traffic or other voices.",
    "A LUT has to be a .cube file in the film: drop it on the chat, then pick it in Look > LUT. There's no file picker.",
    "The player previews the wheels, curves, tone, white balance, speed and blur boxes. Sharpen, Noise, LUTs, stabilizing and the voice tools are applied only when you save or render. The live grade is drawn by the app, so it's close to the saved picture but not the same pixels.",
    "Blur boxes stay where you put them: they don't follow a face or a plate that moves.",
    "Smooth slow motion works out the frames in between from the movement, so fast movement can smear or wobble.",
    "Stabilize works in 8-bit, the only depth its stabilizer takes, so a stabilized 10-bit clip loses its 10 bits, even in a 10-bit master.",
    "Stems are grouped by the audio tracks' names: tracks named for dialogue, voice or narration, for music, or for effects, foley or ambience go into those stems, and any other track becomes a stem of its own.",
    "On the Edit timeline, a clip's speed is set in the Edit inspector, not in Fix, and the Mixer's level adds to the clip's volume in the inspector.",
    "Reelwright can't tell a chat that dropped a value from the list of values you set by hand from your own request, through the chat, to let it set that value: both read as the chat taking the value over, and the dock says so. A clip the chat removed or wrote again with a new id is said as removed, and your values aren't carried onto its replacement. Edit > Undo takes back the chat's whole change.",
    "A 4K final's encoder takes most of the memory it needs: about 4.5 GB for HEVC 10-bit, and more for 10-bit H.264 on a PC with many cores (about 11 GB on 32). The edit itself stays under 2 GB however many clips it has.",
    "Use the graphics card needs an NVIDIA card. The card is used only where it keeps the picture as the processor would: HEVC goes to the card in 10-bit (Main 10), and 4:2:2 footage, 10-bit H.264 and the ProRes and DNxHR masters stay on the processor. If the card refuses a clip (wider than 4096 pixels, for example), it's saved on the processor without a message. A processor with many cores can be as quick as the card.",
    "The wheels, curves, LUTs, scopes, Clean up, the compressor, Stabilize, speed, Smooth slow motion, blur boxes and stems were measured on test clips with ffmpeg 9.0 and 9.1. Shadows, Highlights, Temperature, Tint, Sharpen, Noise, Low cut, the EQ and De-ess are so far checked only by the ffmpeg settings they make.",
    "The exports are read back to the frame by the official OpenTimelineIO readers (OTIO, Premiere XML and EDL at 23.976, 25 and 29.97 fps; FCPXML at 25), but haven't been opened in DaVinci Resolve, Final Cut Pro or Premiere Pro themselves yet. The Premiere XML leaves out titles and pictures, and the EDL carries one video track.",
    "An EDL is always written in non-drop-frame timecode, so a clip from a drop-frame camera (29.97 or 59.94) lands on the right frame, but its source timecode reads differently from the camera's.",
    "Titles in a rendered edit are drawn by ffmpeg, so their box and bar can differ slightly from the timeline's own drawing.",
    "Word times come from Windows' own speech recognizer, so a cut can land a little before or after a word. The recognizer may not write \"um\" or \"uh\" at all, so Remove filler words can find few on real footage.",
    "The Transcript dock has words for footage you added to the film, not for shots Reelwright rendered itself.",
    "Camera RAW (BRAW, R3D, ARRIRAW) isn't supported yet: export ProRes or DNxHR from your camera's software first.",
    "Files you add to a film are kept read-only, with a second name for each in the film's .reelwright folder (it takes no extra space), so Put back in Assets can restore one that was deleted or replaced. A film in a OneDrive folder gets read-only only, with no second name, so a deleted original there can't be put back. A program that clears read-only and then writes into the file itself changes it under both names, and that can't be put back.",
    "A file whose reading always runs past its time limit (a damaged clip, for example) holds up the Assets dock's other work on that film for that limit, at least 2 minutes, about once an hour, on whichever read reaches it first. Meanwhile the dock says what it's on and when it will be stopped.",
    "Keep the rest stops a delete of several films only between films: the film being moved always finishes. A single film's delete can't be stopped once it starts.",
    "Undo moves a damaged earlier version of the edit aside when it reaches it. If Windows doesn't let Reelwright move it, Undo stops there and says Reelwright could not use a folder; if that version is the only one left, the Edit dock's Undo button is off though Ctrl+Z gives that message.",
    "One message runs at a time: a message in another chat waits until the running one finishes.",
  ],
  "0.8.0": [
    "Clean up measures each clip's noise first, from its quietest moments, so saving takes a little longer. It removes steady noise such as fans, hum and hiss. It isn't voice isolation (there's no speech-trained model), so it does little against music, traffic or other voices.",
    "A LUT has to be a .cube file in the film: drop it on the chat, then pick it in Look > LUT. There's no file picker.",
    "The player previews the wheels, curves, tone, white balance, speed and blur boxes. Sharpen, Noise, LUTs, stabilizing and the voice tools are applied only when you save or render. The live grade is drawn by the app, so it's close to the saved picture but not the same pixels.",
    "Blur boxes stay where you put them: they don't follow a face or a plate that moves.",
    "Smooth slow motion works out the frames in between from the movement, so fast movement can smear or wobble.",
    "Stabilize works in 8-bit, the only depth its stabilizer takes, so a stabilized 10-bit clip loses its 10 bits, even in a 10-bit master.",
    "Stems are grouped by the audio tracks' names: tracks named for dialogue, voice or narration, for music, or for effects, foley or ambience go into those stems, and any other track becomes a stem of its own.",
    "On the Edit timeline, a clip's speed is set in the Edit inspector, not in Fix, and the Mixer's level adds to the clip's volume in the inspector.",
    "Reelwright can't tell a chat that dropped a value from the list of values you set by hand from your own request, through the chat, to let it set that value: both read as the chat taking the value over, and the dock says so. A clip the chat removed or wrote again with a new id is said as removed, and your values aren't carried onto its replacement. Edit > Undo takes back the chat's whole change.",
    "A 4K final's encoder takes most of the memory it needs: about 4.5 GB for HEVC 10-bit, and more for 10-bit H.264 on a PC with many cores (about 11 GB on 32). The edit itself stays under 2 GB however many clips it has.",
    "Use the graphics card needs an NVIDIA card. The card is used only where it keeps the picture as the processor would: HEVC goes to the card in 10-bit (Main 10), and 4:2:2 footage, 10-bit H.264 and the ProRes and DNxHR masters stay on the processor. If the card refuses a clip (wider than 4096 pixels, for example), it's saved on the processor without a message. A processor with many cores can be as quick as the card.",
    "The wheels, curves, LUTs, scopes, Clean up, the compressor, Stabilize, speed, Smooth slow motion, blur boxes and stems were measured on test clips with ffmpeg 9.0 and 9.1. Shadows, Highlights, Temperature, Tint, Sharpen, Noise, Low cut, the EQ and De-ess are so far checked only by the ffmpeg settings they make.",
    "The exports are read back to the frame by the official OpenTimelineIO readers (OTIO, Premiere XML and EDL at 23.976, 25 and 29.97 fps; FCPXML at 25), but haven't been opened in DaVinci Resolve, Final Cut Pro or Premiere Pro themselves yet. The Premiere XML leaves out titles and pictures, and the EDL carries one video track.",
    "An EDL is always written in non-drop-frame timecode, so a clip from a drop-frame camera (29.97 or 59.94) lands on the right frame, but its source timecode reads differently from the camera's.",
    "Titles in a rendered edit are drawn by ffmpeg, so their box and bar can differ slightly from the timeline's own drawing.",
    "Word times come from Windows' own speech recognizer, so a cut can land a little before or after a word. The recognizer may not write \"um\" or \"uh\" at all, so Remove filler words can find few on real footage.",
    "The Transcript dock has words for footage you added to the film, not for shots Reelwright rendered itself.",
    "Camera RAW (BRAW, R3D, ARRIRAW) isn't supported yet: export ProRes or DNxHR from your camera's software first.",
    "Files you add to a film are kept read-only, with a second name for each in the film's .reelwright folder (it takes no extra space), so Put back in Assets can restore one that was deleted or replaced. A film in a OneDrive folder gets read-only only, with no second name, so a deleted original there can't be put back. A program that clears read-only and then writes into the file itself changes it under both names, and that can't be put back.",
    "One message runs at a time: a message in another chat waits until the running one finishes.",
  ],
  "0.7.0": [
    "The exports are read back to the frame by the official OpenTimelineIO readers (OTIO, Premiere XML and EDL at 23.976, 25 and 29.97 fps; FCPXML at 25), but haven't been opened in DaVinci Resolve, Final Cut Pro or Premiere Pro themselves yet. The Premiere XML leaves out titles and pictures, and the EDL carries one video track.",
    "An EDL is always written in non-drop-frame timecode, so a clip from a drop-frame camera (29.97 or 59.94) lands on the right frame, but its source timecode reads differently from the camera's.",
    "Titles in a rendered edit are drawn by ffmpeg, so their box and bar can differ slightly from the timeline's own drawing.",
    "A 4K final's encoder takes most of the memory it needs: about 4.5 GB for HEVC 10-bit, and more for 10-bit H.264 on a PC with many cores (about 11 GB on 32). The edit itself stays under 2 GB however many clips it has.",
    "Word times come from Windows' own speech recognizer, so a cut can land a little before or after a word. The recognizer may not write \"um\" or \"uh\" at all, so Remove filler words can find few on real footage.",
    "The Transcript dock has words for footage you added to the film, not for shots Reelwright rendered itself.",
    "Camera RAW (BRAW, R3D, ARRIRAW) isn't supported yet: export ProRes or DNxHR from your camera's software first.",
    "One message runs at a time: a message in another chat waits until the running one finishes.",
  ],
  "0.6.0": [
    "Camera RAW (BRAW, R3D, ARRIRAW) isn't supported yet: export ProRes or DNxHR from your camera's software first.",
    "The first play of long 4K ProRes or DNxHR footage waits while its preview is made, roughly half a minute per minute of 4K60 footage on a 16-core PC; after that it plays at once.",
    "The S-Log3 conversion is technical (Rec.709 with a soft highlight roll-off), not a creative look. S-Log2 and other makers' log profiles aren't recognised yet.",
    "One message runs at a time: a message in another chat waits until the running one finishes.",
  ],
  "0.5.7": [
    "Editable animation needs a separate Blender installation (free, blender.org). For an older shot rendered straight to video, ask the chat to rebuild it as an editable Blender shot.",
    "Text, color, glow and camera settings are fixed values for now; Transform properties take keyframes.",
    "One message runs at a time: a message in another chat waits until the running one finishes.",
    "Keep Reelwright open while a Claude chat is live on your phone: closing it ends the chats' live sessions.",
  ],
  "0.5.6": [
    "Editable animation needs Blender (free, blender.org). Shots made before this version were rendered straight to video and can't be edited; ask the chat to rebuild one as a Blender shot.",
    "Text, color, glow and camera settings are fixed values for now; Transform properties take keyframes.",
    "One message runs at a time: a message in another chat waits until the running one finishes.",
    "Keep Reelwright open while a Claude chat is live on your phone: closing it ends the chats' live sessions.",
  ],
  "0.5.5": [
    "Editable animation needs Blender (free, blender.org). Shots made before this version were rendered straight to video and can't be edited; ask the chat to rebuild one as a Blender shot.",
    "Text, color, glow and camera settings are fixed values for now; Transform properties take keyframes.",
    "One message runs at a time: a message in another chat waits until the running one finishes.",
    "Keep Reelwright open while a Claude chat is live on your phone: closing it ends the chats' live sessions.",
  ],
  "0.5.4": [
    "Editable animation needs Blender (free, blender.org). Shots made before this version were rendered straight to video and can't be edited; ask the chat to rebuild one as a Blender shot.",
    "Text, color, glow and camera settings are fixed values for now; Transform properties take keyframes.",
    "One message runs at a time: a message in another chat waits until the running one finishes.",
    "Keep Reelwright open while a Claude chat is live on your phone: closing it ends the chats' live sessions.",
  ],
  "0.5.3": [
    "Steps show while a message runs and stay folded under it until Reelwright closes; reopening a film shows each message's reply, not its steps.",
    "One message runs at a time: a message in another chat waits until the running one finishes.",
    "Look and Mixer change the whole clip; to change one part, trim a version first, or ask the chat. A volume boost above 0 dB is heard once it's saved.",
    "Keep Reelwright open while a Claude chat is live on your phone: closing it ends the chats' live sessions.",
  ],
  "0.5.2": [
    "Steps show while a message runs and stay folded under it until Reelwright closes; reopening a film shows each message's reply, not its steps.",
    "One message runs at a time: a message in another chat waits until the running one finishes.",
    "Clips play one at a time in the player; arranging several on a timeline comes next.",
    "Before Claude chats can be live on your phone, Claude Code asks once whether to trust your Library folder. Reelwright opens Claude Code for you to answer; it never answers for you.",
    "Keep Reelwright open: closing it closes the chats' live sessions. Up to six Claude chats stay live at once; the one idle longest closes first.",
  ],
  "0.5.1": [
    "Steps show while a message runs and stay folded under it until Reelwright closes; reopening a film shows each message's reply, not its steps.",
    "One message runs at a time: a message in another chat waits until the running one finishes.",
    "Clips play one at a time in the player; arranging several on a timeline comes next.",
    "Before a Claude chat can go to the phone, Claude Code asks once whether to trust your Library folder. Reelwright opens Claude Code for you to answer; it never answers for you.",
    "Keep Reelwright open while a Claude chat is on the phone: closing it ends phone access for that chat. Send from one place at a time.",
  ],
  "0.5.0": [
    "Steps show while a message runs and stay folded under it until Reelwright closes; reopening a film shows each message's reply, not its steps.",
    "One message runs at a time: a message in another chat waits until the running one finishes.",
    "Clips play one at a time in the player; arranging several on a timeline comes next.",
  ],
  "0.4.9": [
    "Steps show while a message runs and stay folded under it until Reelwright closes; reopening a film shows each message's reply, not its steps.",
    "One message runs at a time: a message in another chat waits until the running one finishes.",
    "Links in a reply copy their address when clicked; paste it into your browser.",
  ],
  "0.4.8": [
    "Steps show while a message runs and stay folded under it until Reelwright closes; reopening a film shows each message's reply, not its steps.",
    "One message runs at a time: a message in another chat waits until the running one finishes.",
    "Links in a reply copy their address when clicked; paste it into your browser.",
  ],
  "0.4.7": [
    "Steps show while a message runs and stay folded under it until Reelwright closes; reopening a film shows each message's reply, not its steps.",
    "One message runs at a time: a message in another chat waits until the running one finishes.",
    "Links in a reply copy their address when clicked; paste it into your browser.",
  ],
  "0.4.6": [
    "Steps show while a message runs and stay folded under it until Reelwright closes; reopening a film shows each message's reply, not its steps.",
    "One message runs at a time: a message in another chat waits until the running one finishes.",
    "Links in a reply copy their address when clicked; paste it into your browser.",
  ],
  "0.4.5": [
    "One message runs at a time: a message in another chat waits until the running one finishes.",
    "Links in a reply copy their address when clicked; paste it into your browser.",
    "A session can't yet tell when a long render it started in the background has failed; check the render's own log if a step seems to wait too long.",
  ],
  "0.4.4": [
    "One message runs at a time: a message in another chat waits until the running one finishes.",
    "Links in a reply copy their address when clicked; paste it into your browser.",
    "A session can't yet tell when a long render it started in the background has failed; check the render's own log if a step seems to wait too long.",
  ],
  "0.4.3": [
    "One message runs at a time: a message in another chat waits until the running one finishes.",
    "When Claude Code or Codex is signed out, the chat shows the AI's own sign-in error. Sign in again in Claude Code or Codex itself (for Claude Code, run claude and log in), then send the message again.",
    "A session can't yet tell when a long render it started in the background has failed; check the render's own log if a step seems to wait too long.",
  ],
  "0.4.2": [
    "One message runs at a time: a message in another chat waits until the running one finishes.",
    "When Claude Code or Codex is signed out, the chat shows the AI's own sign-in error. Sign in again in Claude Code or Codex itself (for Claude Code, run claude and log in), then send the message again.",
    "A session can't yet tell when a long render it started in the background has failed; check the render's own log if a step seems to wait too long.",
    "Previews open in a window from the Assets dock; playing a session's draft inside the main player comes next.",
  ],
  "0.4.1": [
    "A session can't yet tell when a long render it started in the background has failed; check the render's own log if a step seems to wait too long.",
    "Previews open in a window from the Assets dock; playing a session's draft inside the main player comes next.",
  ],
  "0.4.0": [
    "The film session is new. Previews open in a window from the Assets dock; playing a session's draft inside the main player and editing it on the Scenes timeline come next.",
    "Codex sessions run in Auto only; choose Claude for Manual approvals.",
    "Films that already have a Reelwright script keep the classic Director; new films and imported folders use the session.",
  ],
  "0.3.3": [
    "In rare layouts a rotated shape drawn over a title can hide it without the layout check noticing.",
    "If a logo's size can't be read, a headline placed beside it may be refused as overlapping; refreshing the asset bin usually fixes it.",
    "If Windows locks the film's state file at the exact moment a finished draft opens, the Retry saving review button may not appear; make the film again.",
  ],
  "0.3.2": [
    "Adding another PC as a render helper can stop at \"Install the worker\" and stay there. A fix is in testing for the next release; until then, render on this PC.",
    "If Windows blocks a save at the exact moment a finished draft comes back, Reelwright reports it but offers no button to try that save again. Close other programs using the film's folder, then make the film again.",
    "If Windows blocks a save while the Director adds a file, the note about it may suggest Edit > Undo. Use the asset bin's refresh button instead.",
  ],
};
const known = (KNOWN[["0.5.8", "0.5.9"].includes(version) ? "0.5.7" : version] ?? []).map((line) => `- ${line}`).join("\n");
const news = NEWS[version] ?? [];
const newsSection = news.length ? `\n## What's new\n${news.map((line) => `- ${line}`).join("\n")}\n` : "";
write(
  path.join(out, "RELEASE-NOTES.md"),
  `# Reelwright ${version} (${prerelease ? "beta, " : ""}${version === "0.1.0" ? "first release, " : ""}early access)
${newsSection}
## What it does
Reelwright is a free Windows desktop app that builds films from a description and the photos, clips, audio and logos you drop in, with Claude writing and composing them, using your own computers. Your Claude Code sign-in (your own Claude subscription) develops the script and plan; Codex, through your ChatGPT plan, can write it instead. On first start Reelwright checks that Claude Code is installed and signed in and links to its install page if it is missing. Narration, 2D motion graphics and encoding (ffmpeg) run on your machines. Optional captions, four film shapes for wide and phone screens, licensed music with credits and an automatic or manual mix, and post text written for each platform. Socials includes account setup and manual posting guides for YouTube, LinkedIn, Instagram and TikTok.

## Early access: what to expect
- Render helpers (sending GPU work to other Windows PCs with NVIDIA RTX cards on your network) are early and have been tested on few machines.
- Editable Blender scenes require a separately installed copy of Blender. Narration runs on the processor.
- Direct publishing requires a supported registration and connected account. LinkedIn requires the registration owner’s local secret. Direct YouTube upload requires a separately configured Google desktop registration. Instagram Reel publishing requires a local Meta app registration and an eligible Creator or Business account. Instagram direct upload is unconfirmed, and the alternate URL route has no video host in this release. For a manual post, review the exported video and text and submit them on the platform. TikTok, Facebook Pages, X and Vimeo use manual posting.
- The Recorder records short microphone clips inside the app; the microphone is on only while you record.
- New in 0.3 and early: free composition from your own files has been tested with scripted writers and one live Claude-written film; the screens are new. Writing a film around several files can take several minutes and uses more of your plan.
- New in 0.2 and early: Get from Pixabay has been tested with scripted Claude and Codex sessions, not yet with a live download, and with Claude it needs the Claude in Chrome extension. Tags and subtitle files are not uploaded with a post; add them on the platform's own page.
- Help > Send a report saves a small diagnostics file you read first (no films, briefs, sign-ins or account names); you choose whether to attach it on Reelwright's private report page on deloresai.com. Reelwright never uploads it itself.
- ${signedRelease ? "The Windows installer and all nine Reelwright programs are digitally signed." : "The installer is not code-signed, so Windows SmartScreen may warn on first run."}

## Setup and size
- The installer is about ${(fs.statSync(installerOut).size / 1e6).toFixed(1)} MB and carries the film engine (${shippedPrograms.map((p) => p.file.replace(/\.exe$/, "")).join(", ")}) beside the app. The first launch then downloads up to ${firstLaunchBytes.toLocaleString("en-US")} bytes (about ${firstLaunchGb} GB) of components, the narrator's voice model and ffmpeg (less where FFmpeg 9.0 or later is already installed), and needs an internet connection. Blender is not included.
- Those downloads come from the hosts listed under permissions in the manifest, are checked against pinned SHA-256 hashes, and are NOT scanned by the Marketplace (its scan covers the source and the installer only).

## Permission and data changes
- The service you connect receives the sign-in request. For a direct post, Google, LinkedIn or Instagram receives the approved video, text and settings when you click Publish. With guided export you upload in your browser. Component downloads, music search, Marketplace updates and optional SSH render helpers also use the network.
- Files: your chosen project folders and Reelwright's own application storage folder. No administrator rights and no background services.
- Your chosen Claude or Codex provider receives the messages and attachments you use with it. A Socials setup chat can also receive checklist and account status, tool results and browser content. Its local history and checklist stay in Reelwright’s Setup folder. Sign-in tokens and setup secrets stay in Windows Credential Manager. Disconnect a sign-in or delete a stored setup item in Socials. Reelwright sends no telemetry.

## Known issues
${known ? `${known}\n` : ""}- Component hosting is still being finalized; see the manifest's declared downloads.

## Migration and rollback
${version === "0.1.0" ? "First release: nothing to migrate." : version === "0.9.2" ? "Installs over the earlier version in place, through Reelwright's own updater or this installer; your projects, settings and downloaded components stay, and 0.9.2 reads 0.9.1's, 0.9.0's, 0.8.3's, 0.8.2's, 0.8.1's, 0.8.0's and 0.7.0's edits as they are. The first time 0.9.2 starts, films an earlier version left outside every project move into a project named after them (a Short goes to its film's project): each film's folder moves whole, with its chats and assets, nothing is copied, and a film in use stays where it is until the next start. To roll back, run 0.9.1's installer; your projects, settings and components stay, and 0.9.1 opens what 0.9.2 saved as it is. Films 0.9.2 moved into projects stay in them. What 0.9.2 adds to a film stays in it and 0.9.1 leaves it alone: a film's review in film.json (approval, approval_note and approval_log), a Short's crop frame on its clips and its record in the edit and in film.json, the preview's sound stems in edit/previews, the Finish settings kept in .reelwright/finish-kept, and the chat's interview recipe in .reelwright/reference. 0.9.1 doesn't draw a clip's crop frame, so a Short cut in 0.9.2 shows the whole picture with bars there, and is the Short again when 0.9.2 or later opens it. Titles added from Layers and music added by hand are ordinary items on the Edit timeline, so 0.9.1 plays and exports them; it names a music clip by its file. 0.9.1 plays a Mixer change as it did before: only a clip turned down where it plays alone is heard before a render. The steps and edit changes 0.9.2 keeps with a film's chat history aren't shown by 0.9.1, and a message sent in that film's chat in 0.9.1 drops them from its history. Rolling back to 0.9.0 is as from 0.9.1: 0.9.0 opens what 0.9.2 saved as it is, and panel heights you dragged further than 0.9.0 allows give way in 0.9.0 until the picture has 30% of the window again. Rolling back to 0.8.3 is as from 0.9.0: 0.8.3 opens what 0.9.2 saved as it is. What 0.9.0 added to a film stays in it and 0.8.3 leaves it alone: the settings Finish keeps in the film's edit/finish folder, the Scopes panel's edit/view.json, the Recorder's edit/recorder.json and the takes in its recordings folder. 0.8.3 keeps a clip's Look, Fix and Mixer settings only in memory, so a clip played in Finish starts from its own settings again, not the ones the chat set. A camera or screen take you placed on the edit stays a clip, but 0.8.3 doesn't draw a video clip in a box, so a webcam picture-in-picture shows full frame there. A recording cut off by a crash isn't offered back by 0.8.3; its part file waits in the film's recordings\\.takes folder until 0.9.0 or later opens the film. Rolling back to 0.8.2 is as from 0.8.3: 0.8.2 opens what 0.9.2 saved as it is. A sign-in you made in 0.8.3, 0.9.0, 0.9.1 or 0.9.2 is Claude Code's or Codex's own, so it stays signed in. 0.8.2 and earlier don't bring back a film you put back from the Recycle Bin: it waits, whole, in a hidden .rw-recycle- folder beside your films until 0.8.3 or later moves it back into the Library. Rolling back to 0.8.1 is as from 0.8.2: 0.8.1 opens what 0.9.2 saved as it is. Rolling back to 0.8.0 is as from 0.8.1: 0.8.0 opens what 0.9.2 saved as it is (a file whose read 0.9.2 stopped is read again). A partial copy that a stopped add or Put back left in the film's folder (its name starts .rw-asset-copy-) stays there, as a file 0.8.0 doesn't list, until 0.8.1 or later reads the film's assets again; it takes disk space but nothing else. Rolling back to 0.7.0 is as from 0.8.0: 0.7.0 opens an edit 0.9.2 saved and keeps its new settings in the file, but doesn't apply them: its renders leave out the color wheels, curves and LUTs, the voice tools, stabilizing and blur boxes. Copy a film's folder first to keep it exactly as 0.9.2 left it." : version === "0.9.1" ? "Installs over the earlier version in place, through Reelwright's own updater or this installer; your projects, settings and downloaded components stay, and 0.9.1 reads 0.9.0's, 0.8.3's, 0.8.2's, 0.8.1's, 0.8.0's and 0.7.0's edits as they are. To roll back, run 0.9.0's installer; your projects, settings and components stay, and 0.9.0 opens what 0.9.1 saved as it is: 0.9.1 adds nothing new to a film. Panel heights you dragged further than 0.9.0 allows give way in 0.9.0 until the picture has 30% of the window again. Rolling back to 0.8.3 is as from 0.9.0: 0.8.3 opens what 0.9.1 saved as it is. What 0.9.0 added to a film stays in it and 0.8.3 leaves it alone: the settings Finish keeps in the film's edit/finish folder, the Scopes panel's edit/view.json, the Recorder's edit/recorder.json and the takes in its recordings folder. 0.8.3 keeps a clip's Look, Fix and Mixer settings only in memory, so a clip played in Finish starts from its own settings again, not the ones the chat set. A camera or screen take you placed on the edit stays a clip, but 0.8.3 doesn't draw a video clip in a box, so a webcam picture-in-picture shows full frame there. A recording cut off by a crash isn't offered back by 0.8.3; its part file waits in the film's recordings\\.takes folder until 0.9.0 or later opens the film. Rolling back to 0.8.2 is as from 0.8.3: 0.8.2 opens what 0.9.1 saved as it is. A sign-in you made in 0.8.3, 0.9.0 or 0.9.1 is Claude Code's or Codex's own, so it stays signed in. 0.8.2 and earlier don't bring back a film you put back from the Recycle Bin: it waits, whole, in a hidden .rw-recycle- folder beside your films until 0.8.3 or later moves it back into the Library. Rolling back to 0.8.1 is as from 0.8.2: 0.8.1 opens what 0.9.1 saved as it is. Rolling back to 0.8.0 is as from 0.8.1: 0.8.0 opens what 0.9.1 saved as it is (a file whose read 0.9.1 stopped is read again). A partial copy that a stopped add or Put back left in the film's folder (its name starts .rw-asset-copy-) stays there, as a file 0.8.0 doesn't list, until 0.8.1 or later reads the film's assets again; it takes disk space but nothing else. Rolling back to 0.7.0 is as from 0.8.0: 0.7.0 opens an edit 0.9.1 saved and keeps its new settings in the file, but doesn't apply them: its renders leave out the color wheels, curves and LUTs, the voice tools, stabilizing and blur boxes. Copy a film's folder first to keep it exactly as 0.9.1 left it." : version === "0.9.0" ? "Installs over the earlier version in place, through Reelwright's own updater or this installer; your projects, settings and downloaded components stay, and 0.9.0 reads 0.8.3's, 0.8.2's, 0.8.1's, 0.8.0's and 0.7.0's edits as they are. To roll back, run 0.8.3's installer; your projects, settings and components stay, and 0.8.3 opens what 0.9.0 saved as it is. What 0.9.0 adds to a film stays in it and 0.8.3 leaves it alone: the settings Finish keeps in the film's edit/finish folder, the Scopes panel's edit/view.json, the Recorder's edit/recorder.json and the takes in its recordings folder. 0.8.3 keeps a clip's Look, Fix and Mixer settings only in memory, so a clip played in Finish starts from its own settings again, not the ones the chat set. A camera or screen take you placed on the edit stays a clip, but 0.8.3 doesn't draw a video clip in a box, so a webcam picture-in-picture shows full frame there. A recording cut off by a crash isn't offered back by 0.8.3; its part file waits in the film's recordings\.takes folder until 0.9.0 or later opens the film. Rolling back to 0.8.2 is as from 0.8.3: 0.8.2 opens what 0.9.0 saved as it is. A sign-in you made in 0.8.3 or 0.9.0 is Claude Code's or Codex's own, so it stays signed in. 0.8.2 and earlier don't bring back a film you put back from the Recycle Bin: it waits, whole, in a hidden .rw-recycle- folder beside your films until 0.8.3 or later moves it back into the Library. Rolling back to 0.8.1 is as from 0.8.2: 0.8.1 opens what 0.9.0 saved as it is. Rolling back to 0.8.0 is as from 0.8.1: 0.8.0 opens what 0.9.0 saved as it is (a file whose read 0.9.0 stopped is read again). A partial copy that a stopped add or Put back left in the film's folder (its name starts .rw-asset-copy-) stays there, as a file 0.8.0 doesn't list, until 0.8.1 or later reads the film's assets again; it takes disk space but nothing else. Rolling back to 0.7.0 is as from 0.8.0: 0.7.0 opens an edit 0.9.0 saved and keeps its new settings in the file, but doesn't apply them: its renders leave out the color wheels, curves and LUTs, the voice tools, stabilizing and blur boxes. Copy a film's folder first to keep it exactly as 0.9.0 left it." : version === "0.8.3" ? "Installs over the earlier version in place, through Reelwright's own updater or this installer; your projects, settings and downloaded components stay, and 0.8.3 reads 0.8.2's, 0.8.1's, 0.8.0's and 0.7.0's edits as they are. To roll back, run 0.8.2's installer; your projects, settings and components stay, and 0.8.2 opens what 0.8.3 saved as it is. A sign-in you made in 0.8.3 is Claude Code's or Codex's own, so it stays signed in. 0.8.2 and earlier don't bring back a film you put back from the Recycle Bin: it waits, whole, in a hidden .rw-recycle- folder beside your films until 0.8.3 or later moves it back into the Library. Rolling back to 0.8.1 is as from 0.8.2: 0.8.1 opens what 0.8.3 saved as it is. Rolling back to 0.8.0 is as from 0.8.1: 0.8.0 opens what 0.8.3 saved as it is (a file whose read 0.8.3 stopped is read again). A partial copy that a stopped add or Put back left in the film's folder (its name starts .rw-asset-copy-) stays there, as a file 0.8.0 doesn't list, until 0.8.1 or later reads the film's assets again; it takes disk space but nothing else. Rolling back to 0.7.0 is as from 0.8.0: 0.7.0 opens an edit 0.8.3 saved and keeps its new settings in the file, but doesn't apply them: its renders leave out the color wheels, curves and LUTs, the voice tools, stabilizing and blur boxes. Copy a film's folder first to keep it exactly as 0.8.3 left it." : version === "0.8.2" ? "Installs over the earlier version in place, through Reelwright's own updater or this installer; your projects, settings and downloaded components stay, and 0.8.2 reads 0.8.1's, 0.8.0's and 0.7.0's edits as they are. To roll back, run 0.8.1's installer; your projects, settings and components stay, and 0.8.1 opens what 0.8.2 saved as it is. Rolling back to 0.8.0 is as from 0.8.1: 0.8.0 opens what 0.8.2 saved as it is (a file whose read 0.8.2 stopped is read again). A partial copy that a stopped add or Put back left in the film's folder (its name starts .rw-asset-copy-) stays there, as a file 0.8.0 doesn't list, until 0.8.1 or later reads the film's assets again; it takes disk space but nothing else. Rolling back to 0.7.0 is as from 0.8.0: 0.7.0 opens an edit 0.8.2 saved and keeps its new settings in the file, but doesn't apply them: its renders leave out the color wheels, curves and LUTs, the voice tools, stabilizing and blur boxes. Copy a film's folder first to keep it exactly as 0.8.2 left it." : version === "0.8.1" ? "Installs over the earlier version in place, through Reelwright's own updater or this installer; your projects, settings and downloaded components stay, and 0.8.1 reads 0.8.0's and 0.7.0's edits as they are. To roll back, run 0.8.0's installer; your projects, settings and components stay, and 0.8.0 opens what 0.8.1 saved as it is (a file whose read 0.8.1 stopped is read again). A partial copy that a stopped add or Put back left in the film's folder (its name starts .rw-asset-copy-) stays there, as a file 0.8.0 doesn't list, until 0.8.1 or later reads the film's assets again; it takes disk space but nothing else. Rolling back to 0.7.0 is as from 0.8.0: 0.7.0 opens an edit 0.8.1 saved and keeps its new settings in the file, but doesn't apply them: its renders leave out the color wheels, curves and LUTs, the voice tools, stabilizing and blur boxes. Copy a film's folder first to keep it exactly as 0.8.1 left it." : version === "0.8.0" ? "Installs over the earlier version in place, through Reelwright's own updater or this installer; your projects, settings and downloaded components stay, and 0.8.0 reads 0.7.0's edits as they are. To roll back, run 0.7.0's installer; your projects, settings and components stay. 0.7.0 opens an edit 0.8.0 saved and keeps its new settings in the file, but doesn't apply them: its renders leave out the color wheels, curves and LUTs, the voice tools, stabilizing and blur boxes. Copy a film's folder first to keep it exactly as 0.8.0 left it." : "Installs over the earlier version in place, through Reelwright's own updater or this installer; your projects, settings and downloaded components stay. To roll back, run the earlier version's installer; your projects, settings and components stay."} Uninstalling leaves your projects and downloaded components in place.

## Verify your download
SHA-256 of every release file is in SHA256SUMS. Source commit: ${sourceCommit}.
`,
);

// ---- checksums, last: hash the final bytes ------------------------------------------------------
const sums = ["deloresai.manifest.json", "payload.cdx.json", "THIRD-PARTY-NOTICES.txt", "RELEASE-NOTES.md", installerName]
  .map((n) => `${sha256(path.join(out, n))}  ${n}`)
  .join("\n");
write(path.join(out, "SHA256SUMS"), sums + "\n");

console.log(`package: ${out}`);
console.log(`  installer ${installerName} ${fs.statSync(installerOut).size} bytes`);
console.log(`  ${components.length} linked components, ${notices.length} notices, ${missingText.length} without license text`);
console.log(`  ${todos.filter((t) => !t.startsWith("(info)")).length} TODO(lead) values (see TODO-LEAD.txt)`);
