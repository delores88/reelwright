import fs from "node:fs";
import path from "node:path";
import { createHash } from "node:crypto";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));

const nativeDir = path.join(here, "license-upstream");
const digest = (bytes) => createHash("sha256").update(bytes).digest("hex");
const auditedCrates = JSON.parse(fs.readFileSync(path.join(nativeDir, "audited-crates.json"), "utf8"));

const LICENSE_FILE = /^(licen[sc]e|copying|notice|unlicense|copyright)([-_. ].*)?$/i;
export const licenseText = (dir) => {
  if (!fs.existsSync(dir)) return "";
  const files = fs
    .readdirSync(dir, { withFileTypes: true })
    .filter((e) => e.isFile() && LICENSE_FILE.test(e.name) && !/\.(rs|toml|json)$/i.test(e.name))
    .map((e) => e.name)
    .sort();
  return files.map((f) => `--- ${f}\n${fs.readFileSync(path.join(dir, f), "utf8").trim()}\n`).join("\n");
};
// A few crates ship no license file in their crates.io source package. Where the same upstream repository or the
// identical, holder-less license text is available from another locked crate, use that and say so in the notice.
const LICENSE_FROM = {
  "alloc-stdlib": { crate: "alloc-no-stdlib", why: "same upstream repository (dropbox/rust-alloc-no-stdlib)" },
  selectors: { crate: "cssparser", why: "the unmodified Mozilla Public License 2.0 text, as shipped by the Servo project's cssparser" },
};
// Upstream license texts for packages whose crates.io source ships none, copied verbatim from the
// package's own repository and committed under license-upstream/<name>@<version>.txt (first line: source URL).
const upstreamText = (id) => {
  const f = path.join(nativeDir, id+".txt");
  const bytes = fs.existsSync(f) ? fs.readFileSync(f) : null;
  if (Object.hasOwn(auditedCrates, id) && (!bytes || digest(bytes) !== auditedCrates[id])) {
    throw new Error("Missing or changed audited upstream license for "+id+".");
  }
  return bytes ? bytes.toString("utf8").trim() : "";
};
export const licenseTextFor = (pkg, packages) => {
  const id = `${pkg.name}@${pkg.version}`;
  const own = Object.hasOwn(auditedCrates, id) ? "" : licenseText(path.dirname(pkg.manifest_path));
  if (own) return own;
  const upstream = upstreamText(id);
  if (upstream) return `(This package's crates.io source ships no license file. The text below is from its upstream repository.)\n\n${upstream}`;
  if (!LICENSE_FROM[pkg.name]) return own;
  const from = packages.find((p) => p.name === LICENSE_FROM[pkg.name].crate);
  const borrowed = from ? licenseText(path.dirname(from.manifest_path)) : "";
  return borrowed ? `(This package's crates.io source ships no license file. The text below is from ${from.name} ${from.version}: ${LICENSE_FROM[pkg.name].why}.)\n\n${borrowed}` : "";
};

const reviewed = JSON.parse(fs.readFileSync(path.join(nativeDir, "skia-native.json"), "utf8"));
// Stored as a list of {path, sha256} so a member literally named key.txt does not read as a key-value secret to scanners.
reviewed.members = Object.fromEntries(reviewed.member_list.map(({ path: name, sha256 }) => [name, sha256]));
const textDigest = (text) => digest(text.replaceAll("\r\n", "\n"));

// Font outlines are embedded by include_bytes!, so executable scanners cannot
// inventory them as separate packages. Verify and report each actual face.
export function bundledFontNotices(directory) {
  const catalog = JSON.parse(fs.readFileSync(path.join(directory, "catalog.json"), "utf8"));
  return catalog.map((font) => {
    const bytes = fs.readFileSync(path.join(directory, font.file));
    const text = fs.readFileSync(path.join(directory, font.licenseFile), "utf8");
    if (digest(bytes) !== font.sha256 || textDigest(text) !== font.licenseTextSha256) {
      throw new Error(`Bundled font or license differs from the recorded source for ${font.name}.`);
    }
    const purl = `pkg:generic/${font.name.replaceAll(" ", "-").toLowerCase()}@${font.version}`;
    return {
      component: {
        type: "data", "bom-ref": purl, purl, name: font.name, version: font.version,
        licenses: [{ expression: font.license }],
        hashes: [{ alg: "SHA-256", content: font.sha256 }],
        externalReferences: [{ type: "vcs", url: font.source }],
      },
      notice: { purl, name: font.name, version: font.version, license: font.license, repo: font.source, text },
    };
  });
}

// Workspaces can enable different features of the same package (for example
// resvg's text dependencies). Walk each resolved graph before combining IDs.
export function linkedCargoPackages(metadata, roots) {
  const packages = new Map(metadata.packages.map((p) => [p.id, p]));
  const nodes = new Map(metadata.resolve.nodes.map((n) => [n.id, n]));
  const linked = new Set();
  const visit = (id) => {
    if (linked.has(id)) return;
    linked.add(id);
    for (const dep of nodes.get(id).deps) {
      if (dep.dep_kinds.some((k) => k.kind === null) &&
          !packages.get(dep.pkg).targets.some((t) => t.kind.includes("proc-macro"))) visit(dep.pkg);
    }
  };
  roots.forEach(visit);
  return linked;
}

// The skia-bindings build script puts the publisher's members together in OUT_DIR/skia.
// Record extra native libraries/data too, so an added library invalidates the old inventory.
export function skiaMemberHashes(directory) {
  const members = {};
  for (const entry of fs.readdirSync(directory, { withFileTypes: true }).sort((a, b) => a.name.localeCompare(b.name))) {
    if (!Object.hasOwn(reviewed.members, entry.name) && !/\.(?:lib|a|obj|dll|dat)$/i.test(entry.name)) continue;
    if (!entry.isFile()) throw new Error(`Expected a regular native Skia member: ${entry.name}`);
    members[entry.name] = digest(fs.readFileSync(path.join(directory, entry.name)));
  }
  return members;
}

export function skiaNotices(version, build, licensePath) {
  if (version !== reviewed.version) throw new Error("No audited native Skia notices for skia-bindings "+version+".");
  if (!build?.members) throw new Error("Rebuild with native Skia member provenance. An archive selection alone does not identify the linked libraries.");
  if (Object.keys(build.members).length !== Object.keys(reviewed.members).length ||
      !Object.entries(reviewed.members).every(([name, hash]) => build.members[name] === hash)) {
    throw new Error("The built Skia members differ from the reviewed archive. Audit the native inputs before release.");
  }
  const license = fs.existsSync(licensePath) ? fs.readFileSync(licensePath, "utf8") : "";
  if (textDigest(license) !== reviewed.skiaLicenseSha256) throw new Error("Staged LICENSE_SKIA differs from the reviewed license or is missing.");
  const filename = path.join(nativeDir, reviewed.noticeFile);
  const notice = fs.existsSync(filename) ? fs.readFileSync(filename, "utf8") : "";
  if (textDigest(notice) !== reviewed.noticeSha256) throw new Error("The reviewed native Skia notices are missing or changed.");
  return {
    version,
    components: reviewed.components,
    text: `Native Skia, statically linked into rw-motion.exe\nSource: ${reviewed.source}\n\n${license}\n\n${notice}`,
  };
}

// Attach native notices to the Cargo identity emitted by Syft, so the offline dry run
// and the full package generator carry the same notices for the linked native code.
export function crateNotice(pkg, packages, native) {
  const wrapper = licenseTextFor(pkg, packages);
  if (pkg.name !== "skia-bindings") return wrapper;
  if (native?.version !== pkg.version) throw new Error("Missing matching Skia native provenance.");
  return `${wrapper || "PLACEHOLDER: Missing skia-bindings wrapper license."}\n\n${native.text}`;
}


export function noticeDocument(n) {
  // A placeholder is a visible failure: rw-release's notices check rejects any row whose text starts with this marker.
  const body = n.text || `PLACEHOLDER: no license file ships in this package's source (declared license: ${n.license}). Not a license text.`;
  const file = `${n.name.replace(/[^A-Za-z0-9._-]/g, "_")}@${n.version}.txt`;
  const source = n.repo ? `Source: ${n.repo}\n` : "";
  const text = `${n.name} ${n.version}\nLicense: ${n.license}\n${source}\n${body}\n`;
  const section = `\n==============================================================================\n${n.name} ${n.version}  (${n.purl})\nLicense: ${n.license}\n${source}\n${body}\n`;
  return { file, text, section };
}
