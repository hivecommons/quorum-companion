// The gate for logic the Rust capture helpers share (#524): a public type defined under the same
// name in both capture/linux/src and capture/windows/src is a per-helper copy of shared behavior,
// which belongs in capture/common (quorum-capture-common) — see docs/design.md, "Shared helper
// logic decision". The frame protocol (#135), the play WAV parser (#51) and the detect state
// machines (#524) each landed as per-helper copies and drifted before they were moved; this check
// makes a fourth copy fail CI instead of waiting for a review to notice. Not a docs claim: it
// rides `node --test scripts/ci/docs_claims.test.js`, which requires it, so it needs no workflow
// step. It needs only Node, no build.
"use strict";

const { test } = require("node:test");
const assert = require("node:assert");
const fs = require("node:fs");
const path = require("node:path");

const { root, designSection } = require("./docs_claims.test.js");

// Names both helpers may define, each with why it is not shared behavior. Every name here is also
// named in design.md's "Shared helper logic decision", and must still be defined in both helpers,
// so an exemption cannot outlive the type or go unrecorded.
const EXEMPT = new Map([
  [
    "MeetingApp",
    "a row of the per-platform meeting-app table: Linux matches binaries, Windows one executable",
  ],
]);

// The public struct and enum names a Rust source declares, outside comments.
function publicTypes(source) {
  const code = source.replace(/\/\*[\s\S]*?\*\//g, "").replace(/\/\/.*$/gm, "");
  return new Set([...code.matchAll(/^\s*pub(?:\([^)]*\))?\s+(?:struct|enum)\s+([A-Za-z_]\w*)/gm)].map((m) => m[1]));
}

// Every public type name declared in a helper's src tree.
function helperTypes(helper) {
  const dir = path.join(root, "capture", helper, "src");
  const names = new Set();
  const walk = (at) => {
    for (const entry of fs.readdirSync(at, { withFileTypes: true })) {
      const full = path.join(at, entry.name);
      if (entry.isDirectory()) walk(full);
      else if (entry.name.endsWith(".rs")) {
        for (const name of publicTypes(fs.readFileSync(full, "utf8"))) names.add(name);
      }
    }
  };
  walk(dir);
  return names;
}

test("publicTypes reads pub structs and enums, not private or commented ones", () => {
  const source = [
    "pub struct Detector<K> {",
    "    pub(crate) struct Inner;",
    "pub enum Event { A }",
    "struct Private;",
    "// pub struct Commented;",
    "/* pub enum Blocked { } */",
    "pub fn not_a_type() {}",
  ].join("\n");
  assert.deepEqual([...publicTypes(source)].sort(), ["Detector", "Event", "Inner"]);
});

test("the Linux and Windows helpers define no same-named public type outside capture/common", () => {
  const linux = helperTypes("linux");
  const windows = helperTypes("windows");
  const shared = [...linux].filter((name) => windows.has(name) && !EXEMPT.has(name)).sort();
  assert.deepEqual(
    shared,
    [],
    `capture/linux and capture/windows both define ${shared.join(", ")}: logic the helpers ` +
      "share lives in capture/common (docs/design.md, \"Shared helper logic decision\") — move it " +
      "there and use it from both, or, if the two are platform data rather than shared behavior, " +
      "add the name to EXEMPT in scripts/ci/shared_helper_types.test.js and to the decision"
  );
  for (const name of EXEMPT.keys()) {
    assert.ok(
      linux.has(name) && windows.has(name),
      `${name} is exempted in scripts/ci/shared_helper_types.test.js but no longer defined in ` +
        "both helpers — remove the exemption and its mention in the decision"
    );
  }
});

test("design.md's shared helper logic decision names every exemption the check allows", () => {
  const decision = designSection("Shared helper logic decision");
  for (const [name, why] of EXEMPT) {
    assert.ok(
      decision.includes(`\`${name}\``),
      `docs/design.md "Shared helper logic decision" does not name \`${name}\`, which ` +
        `scripts/ci/shared_helper_types.test.js exempts (${why})`
    );
  }
});
