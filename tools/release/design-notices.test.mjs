import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import { fileURLToPath } from "node:url";
import { bundledFontNotices, linkedCargoPackages, noticeDocument } from "./license-notices.mjs";

test("every embedded font has its checked digest and full OFL distribution notice", () => {
  const dir = fileURLToPath(new URL("../../crates/rw-motion/assets/fonts/", import.meta.url));
  const records = bundledFontNotices(dir);
  const engine = JSON.parse(fs.readFileSync(new URL("engine-programs.json", import.meta.url), "utf8"));
  const staged = engine.resources.filter((r) => r.file.startsWith("assets/fonts/") && r.required).map((r) => r.source);
  assert.deepEqual(staged.sort(), ["crates/rw-motion/assets/fonts/Inter-OFL.txt", "crates/rw-motion/assets/fonts/SourceSerif4-OFL.txt"]);
  assert.deepEqual(records.map((r) => r.notice.name), ["Inter Regular", "Inter SemiBold", "Source Serif 4 Regular"]);
  for (const { component, notice } of records) {
    assert.equal(notice.license, "OFL-1.1");
    assert.match(component.hashes[0].content, /^[0-9a-f]{64}$/);
    assert.equal(component.purl, notice.purl);
    assert.match(noticeDocument(notice).text, /SIL OPEN FONT LICENSE Version 1\.1/i);
    assert.match(notice.text, /THE FONT SOFTWARE IS PROVIDED/i);
  }
});

test("release inventory preserves per-executable SVG features and excludes build tools", () => {
  const packages = ["rw", "rw-motion", "resvg", "usvg", "fontdb", "generator"].map((id) =>
    ({ id, targets: [{ kind: ["lib"] }] }));
  const edge = (pkg, kind = null) => ({ pkg, dep_kinds: [{ kind }] });
  const graph = (program, text) => ({ packages, resolve: { nodes: [
    { id: program, deps: [edge("resvg")] },
    { id: "resvg", deps: [edge("usvg"), edge("generator", "build")] },
    { id: "usvg", deps: text ? [edge("fontdb")] : [] },
    { id: "fontdb", deps: [] },
  ] } });
  const linked = new Set([
    ...linkedCargoPackages(graph("rw-motion", false), ["rw-motion"]),
    ...linkedCargoPackages(graph("rw", true), ["rw"]),
  ]);
  assert.deepEqual([...linked].sort(), ["fontdb", "resvg", "rw", "rw-motion", "usvg"]);
});
