// The file-size ratchet's own tests and its check of this tree (see file_size_ratchet.js).
// Required by docs_claims.test.js, so the Linux CI job runs it on every pull request.
"use strict";

const { test } = require("node:test");
const assert = require("node:assert");
const fs = require("node:fs");
const path = require("node:path");

const ratchet = require("./file_size_ratchet.js");

const root = path.join(__dirname, "../..");

test("the file-size ratchet leaves inline Rust test modules out of the count", () => {
  const source = [
    "fn a() {}",
    "#[cfg(test)]",
    "mod tests {",
    "    fn b() {",
    "    }",
    "}",
    "fn c() {}",
    "#[cfg(all(test, unix))]",
    "#[allow(dead_code)]",
    "pub(crate) mod more {",
    "}",
    "#[cfg(test)]",
    "mod elsewhere;",
    "",
  ].join("\n");
  // fn a, fn c, and the two lines declaring a module kept in its own file.
  assert.equal(ratchet.countNonTestLines("src/a.rs", source), 4);
});

test("the file-size ratchet counts test-only items that are not modules, and every other language", () => {
  assert.equal(ratchet.countNonTestLines("src/a.rs", "#[cfg(test)]\nfn helper() {}\n"), 2);
  assert.equal(ratchet.countNonTestLines("ui/a.js", "a\nb"), 2);
});

test("the file-size ratchet skips test files", () => {
  for (const file of ["capture/macos/tests/main.swift", "ci/a.test.js", "ci/a.test_b.js", "test_a.py"]) {
    assert.ok(ratchet.isTestFile(file, ""), file);
  }
  assert.ok(ratchet.isTestFile("src/soak.rs", "//! Soak.\n#![cfg(test)]\n"));
  assert.ok(!ratchet.isTestFile("src/main.rs", "#[cfg(test)]\nmod tests {}\n"));
  assert.ok(!ratchet.isTestFile("ui/main.js", ""));
});

test("the file-size ratchet rejects growth and new large files, and reports entries to lower", () => {
  const { violations, stale } = ratchet.compare(
    { "grew.rs": 901, "new.rs": 801, "ok.rs": 800, "shrank.rs": 850, "split.rs": 100 },
    { "grew.rs": 900, "shrank.rs": 900, "split.rs": 900 }
  );
  assert.deepEqual(
    violations.map((v) => v.split(" ")[0]),
    ["grew.rs", "new.rs"]
  );
  assert.equal(stale.length, 2);
  assert.match(stale[0], /Lower shrank\.rs .* from 900 to 850/);
  assert.match(stale[1], /Remove split\.rs/);
});

test("no source file outgrows the file-size baseline (warning-only until enforced)", () => {
  const baseline = JSON.parse(fs.readFileSync(path.join(root, ratchet.BASELINE), "utf8"));
  const { violations, stale } = ratchet.compare(ratchet.measure(root), baseline);
  const report = [...violations, ...stale].map((line) => `file-size ratchet: ${line}`);
  for (const line of report) console.log(line);
  // The test runner prefixes a test file's output, so a warning is also put in the run summary.
  if (report.length > 0 && process.env.GITHUB_STEP_SUMMARY) {
    fs.appendFileSync(process.env.GITHUB_STEP_SUMMARY, `${report.map((l) => `- ${l}`).join("\n")}\n`);
  }
  if (ratchet.ENFORCE) assert.deepEqual(violations, []);
});
