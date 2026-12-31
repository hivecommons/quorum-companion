// Guards the checkable written claims in docs/design.md and docs/front-door.md against the files
// they describe, so a claim that goes stale fails CI instead of waiting for a reader to notice
// (see CONTRIBUTING.md, "Keeping the docs true"). The Parts module map is guarded separately by a
// test in src-tauri/src/main.rs. Run with `node --test scripts/ci/docs_claims.test.js` from the
// repository root; it needs only Node, no build.
//
// The checks are split across four files (#472), so pull requests that guard different claims
// stop editing one file: this one holds the shared helpers and the design.md and NOTICE claims,
// docs_claims.test_release.js the release workflow's claims, docs_claims.test_readme.js the
// README's and the front-door listing's, and docs_claims.test_runbooks.js the runbooks' and the
// contributor docs'. Each of those is required below, so the one command above still runs every
// check and no documented invocation changes.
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

// One top-level "## <name>" section of a runbook, up to the next "## " heading.
function runbookSection(file, name) {
  const after = read(file).split(`## ${name}\n`)[1];
  assert.ok(after !== undefined, `${file} has no "## ${name}" section`);
  return after.split("\n## ")[0];
}

// The split units import these through require("./docs_claims.test.js"); the assignment sits
// before their requires below so they load a populated module.
module.exports = { root, read, designSection, runbookSection };

// The split units' checks, registered into this run so the documented command runs them all.
require("./docs_claims.test_release.js");
require("./docs_claims.test_readme.js");
require("./docs_claims.test_runbooks.js");
// Not a docs claim: the file-size ratchet rides this run so it needs no workflow step (#481).
require("./file_size_ratchet.test.js");
// Not a docs claim either: the shared helper logic gate (#524) rides the same run.
require("./shared_helper_types.test.js");
// Nor is this: the copies of quorum's segmentation rule agree with each other (#570).
require("./segmentation_rule.test.js");
// Nor is that: the macOS helper's mirror of capture/common's shared rules agrees with it (#598).
require("./macos_shared_rules.test.js");
// Nor is this one: the window's invoke/listen names agree with the Rust side's command
// registration and event emissions (#627).
require("./ui_contract.test.js");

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

test("NOTICE's Parakeet model entry names the SHA-256 validation engine.rs performs", () => {
  // engine.rs pins every artifact of the Parakeet model by SHA-256 (#113), checked after the
  // download and again before the load; NOTICE is the provenance document a downstream
  // packager or security reviewer reads to judge that first-use download, so its model entry
  // must say so (after #114 it still said "validated by exact artifact sizes" alone, #210).
  const pins = read("src-tauri/src/parakeet/engine.rs").match(/sha256: "[0-9a-f]{64}"/g) ?? [];
  assert.ok(
    pins.length >= 4,
    "src-tauri/src/parakeet/engine.rs no longer pins the model's artifacts by SHA-256 — " +
      "update NOTICE's Parakeet model entry in the same PR"
  );
  const entry = read("NOTICE").split("Parakeet TDT 0.6B v3 model")[1];
  assert.ok(entry !== undefined, 'NOTICE has no "Parakeet TDT 0.6B v3 model" entry');
  assert.match(
    entry.split("\n\n")[0],
    /SHA-256/,
    "NOTICE's Parakeet model entry does not name the SHA-256 pins engine.rs checks — " +
      "change NOTICE in the same PR as src-tauri/src/parakeet/engine.rs"
  );
});

test("NOTICE's smart-turn entry may not call the module dormant while the app calls it", () => {
  // NOTICE's smart-turn intro said "dormant: nothing in the capture path calls it yet" from the
  // PR that shipped the ONNX Runtime and model (#91), but #92 — in the same Unreleased batch —
  // wired them up: the capture session loads the model (src-tauri/src/session.rs) and turn.rs
  // scores each pause behind the off-by-default `smart_turn` Settings toggle, so with the toggle
  // on the model runs in-process during calls. NOTICE is the provenance document a downstream
  // packager or security reviewer reads to judge what the app runs; "dormant" told them the
  // bundled library and model never execute (#223). While any src-tauri/src file other than
  // smart_turn.rs itself and main.rs (which only declares the module and the
  // --smart-turn-selftest flag, neither the capture path) references the module, the intro may
  // not claim it is dormant and must name the Settings toggle that governs it.
  const intro = read("NOTICE").split("Smart-turn (")[1];
  assert.ok(intro !== undefined, 'NOTICE has no "Smart-turn (" intro');
  const introParagraph = intro.split("\n\n")[0];
  const rustFiles = [];
  const walk = (dir) => {
    for (const entry of fs.readdirSync(path.join(root, dir), { withFileTypes: true })) {
      const rel = `${dir}/${entry.name}`;
      if (entry.isDirectory()) walk(rel);
      else if (entry.name.endsWith(".rs")) rustFiles.push(rel);
    }
  };
  walk("src-tauri/src");
  const callers = rustFiles.filter(
    (rel) =>
      !rel.endsWith("src-tauri/src/smart_turn.rs") &&
      !rel.endsWith("src-tauri/src/main.rs") &&
      /smart_turn|SmartTurn/.test(read(rel))
  );
  if (callers.length === 0) return; // nothing calls the module; NOTICE may call it dormant
  assert.ok(
    !/\bdormant\b/.test(introParagraph),
    `NOTICE's smart-turn entry calls the module dormant, but ${callers.join(", ")} reference it — ` +
      "change NOTICE's smart-turn intro in the same PR as the code that calls the module"
  );
  assert.match(
    introParagraph,
    /Settings\s+toggle/,
    "NOTICE's smart-turn entry does not name the Settings toggle that governs the model, but " +
      `${callers.join(", ")} call it — change NOTICE's smart-turn intro in the same PR as the ` +
      "code that calls the module"
  );
});

test("design.md's Linux Playback bullet names the play exit codes the helper exits", () => {
  // The play exit codes are the host↔helper contract: the app surfaces the raw status to the
  // person and the diagnostics log ("the capture helper exited with {status}",
  // src-tauri/src/speech.rs), so a Linux failure report carries a number these docs must decode.
  // The macOS and Windows sections spelled their codes out, but the Linux bullet named none
  // (#286) — the codes lived only in run_play's Rust doc comment. Each code run_play can exit,
  // plus the usage exit in main.rs, must appear in the bullet, and the bullet may not name a
  // code the helper never exits.
  const runPlay = read("capture/linux/src/pipewire.rs").split("pub fn run_play")[1];
  assert.ok(runPlay !== undefined, "capture/linux/src/pipewire.rs has no run_play");
  const body = runPlay.split("\n}")[0];
  const exited = new Set(
    [...body.matchAll(/(?:fail|shutdown)\((\d+)[,)]/g)].map((m) => m[1])
  );
  const usage = read("capture/linux/src/main.rs").match(
    /log\(USAGE\);\s*std::process::exit\((\d+)\)/
  );
  assert.ok(
    usage !== null,
    "capture/linux/src/main.rs no longer exits a code after logging USAGE — update this test " +
      "and docs/design.md's Linux Playback bullet in the same PR"
  );
  exited.add(usage[1]);

  const bullet = designSection("Linux capture module").split("- **Playback")[1];
  assert.ok(bullet !== undefined, 'design.md "Linux capture module" has no Playback bullet');
  const documented = new Set(
    [...bullet.split("\n- ")[0].matchAll(/exits? (\d+)/g)].map((m) => m[1])
  );
  assert.deepEqual(
    [...documented].sort(),
    [...exited].sort(),
    'docs/design.md "Linux capture module" Playback bullet and capture/linux/src/pipewire.rs ' +
      "name different play exit codes — change the docs in the same PR as the helper"
  );
});
