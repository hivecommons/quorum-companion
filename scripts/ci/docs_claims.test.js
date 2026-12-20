// Guards the checkable written claims in docs/design.md against the files they describe, so a
// claim that goes stale fails CI instead of waiting for a reader to notice (see CONTRIBUTING.md,
// "Keeping the docs true"). The Parts module map is guarded separately by a test in
// src-tauri/src/main.rs. Run with `node --test scripts/ci/docs_claims.test.js` from the
// repository root; it needs only Node, no build.
"use strict";

const { test } = require("node:test");
const assert = require("node:assert");
const fs = require("node:fs");
const path = require("node:path");

const root = path.join(__dirname, "../..");
const read = (rel) => fs.readFileSync(path.join(root, rel), "utf8");

// One top-level "## <name>" section of docs/design.md, up to the next "## " heading.
function designSection(name) {
  const after = read("docs/design.md").split(`## ${name}\n`)[1];
  assert.ok(after !== undefined, `docs/design.md has no "## ${name}" section`);
  return after.split("\n## ")[0];
}

test("design.md names exactly the macOS entitlements in src-tauri/Entitlements.plist", () => {
  const documented = [
    ...designSection("Signing and permissions").matchAll(/`(com\.apple\.security\.[a-z0-9.-]+)`/g),
  ].map((m) => m[1]);
  const actual = [
    ...read("src-tauri/Entitlements.plist").matchAll(/<key>(com\.apple\.security\.[a-z0-9.-]+)<\/key>/g),
  ].map((m) => m[1]);
  assert.deepEqual(
    [...new Set(documented)].sort(),
    [...new Set(actual)].sort(),
    'docs/design.md "Signing and permissions" and src-tauri/Entitlements.plist name different ' +
      "entitlements — change the docs in the same PR as the plist"
  );
});

test("design.md's Distribution section names exactly the release assets release.yml produces", () => {
  // Full names are written as `QuorumCompanion-X.Y.Z-<platform>.<ext>`; a bare `.zip` after a
  // full name means that name with the .zip extension. Only the release bullets before the first
  // "### " subsection count: later subsections (e.g. "Updates") mention extensions in prose.
  const documented = new Set();
  let stem;
  for (const [, token] of designSection("Distribution").split("\n### ")[0].matchAll(/`([^`]+)`/g)) {
    if (/^QuorumCompanion-X\.Y\.Z-/.test(token)) {
      stem = token;
      documented.add(token);
    } else if (/^\.[A-Za-z0-9]+$/.test(token)) {
      assert.ok(
        stem !== undefined,
        `a bare "${token}" in the Distribution section must follow a full asset name`
      );
      documented.add(stem.replace(/\.[^.]+$/, token));
    } else if (token === "SHA256SUMS") {
      documented.add(token);
    }
  }

  // The workflow collects assets into dist/ as `QuorumCompanion-${version}-...`; the publish
  // job writes SHA256SUMS over whatever it found there.
  const release = read(".github/workflows/release.yml");
  const produced = new Set(
    [...release.matchAll(/QuorumCompanion-\$\{version\}-[A-Za-z0-9.-]+/g)].map((m) =>
      m[0].replace("${version}", "X.Y.Z")
    )
  );
  if (release.includes("SHA256SUMS")) produced.add("SHA256SUMS");

  assert.deepEqual(
    [...documented].sort(),
    [...produced].sort(),
    'docs/design.md "Distribution" and .github/workflows/release.yml name different release ' +
      "assets — change the docs in the same PR as the workflow"
  );
});
