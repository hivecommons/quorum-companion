// The file-size ratchet (#481): counts the non-test lines of the tracked Rust, Swift, JavaScript
// and Python files and compares them with scripts/ci/file_size_baseline.json. A file listed there
// may not grow past its entry, and any other file may not pass LIMIT lines. Test files and Rust
// inline test modules are left out, so adding tests never trips it. When a listed file is split,
// lower its entry (or remove it once the file is at or under LIMIT).
"use strict";

const fs = require("node:fs");
const path = require("node:path");
const { execFileSync } = require("node:child_process");

const LIMIT = 800;
// Warning-only for one release; set to true after it so that a violation fails CI (#481).
const ENFORCE = false;
const BASELINE = "scripts/ci/file_size_baseline.json";

function isTestFile(file, source) {
  return (
    /(^|\/)tests?\//.test(file) ||
    /\.test[._]([^/]*\.)?js$/.test(file) ||
    /(^|\/)(test_[^/]*|[^/]*_test)\.py$/.test(file) ||
    (file.endsWith(".rs") && /^#!\[cfg\(test\)\]/m.test(source))
  );
}

// The index of the last line of the `#[cfg(test)] mod … { … }` block whose attribute is at
// `start`, or -1 if there is none there. It relies on rustfmt, which CI enforces: a block's
// closing brace is alone on a line, at the indentation of its `mod` line.
function testModuleEnd(lines, start) {
  if (!/^\s*#\[cfg\((test|all\(test\b.*\))\)\]\s*$/.test(lines[start])) return -1;
  let i = start + 1;
  while (i < lines.length && /^\s*(#\[|\/\/)/.test(lines[i])) i += 1;
  const mod = (lines[i] || "").match(/^(\s*)(?:pub(?:\([^)]*\))?\s+)?mod\s+\w+\s*\{(\s*\})?/);
  if (mod === null) return -1;
  if (mod[2] !== undefined) return i;
  return lines.indexOf(`${mod[1]}}`, i + 1);
}

function countNonTestLines(file, source) {
  const lines = source.split(/\r?\n/);
  if (lines[lines.length - 1] === "") lines.pop();
  if (!file.endsWith(".rs")) return lines.length;
  let count = 0;
  for (let i = 0; i < lines.length; i += 1) {
    const end = testModuleEnd(lines, i);
    if (end === -1) count += 1;
    else i = end;
  }
  return count;
}

// The non-test line count of every tracked source file that is not a test file.
function measure(root) {
  const tracked = execFileSync("git", ["ls-files", "-z", "--", "*.rs", "*.swift", "*.js", "*.py"], {
    cwd: root,
    encoding: "utf8",
  });
  const sizes = {};
  for (const file of tracked.split("\0").filter(Boolean)) {
    const source = fs.readFileSync(path.join(root, file), "utf8");
    if (!isTestFile(file, source)) sizes[file] = countNonTestLines(file, source);
  }
  return sizes;
}

// `violations` are what the gate rejects; `stale` are baseline entries that can be lowered.
function compare(sizes, baseline) {
  const violations = [];
  const stale = [];
  for (const [file, lines] of Object.entries(sizes)) {
    const listed = Object.hasOwn(baseline, file);
    const allowed = listed ? baseline[file] : LIMIT;
    if (lines > allowed) {
      violations.push(
        `${file} has ${lines} non-test lines, over its ${listed ? "baseline" : "limit"} of ` +
          `${allowed}. Put the new code in another file.`
      );
    }
  }
  for (const [file, allowed] of Object.entries(baseline)) {
    const lines = Object.hasOwn(sizes, file) ? sizes[file] : 0;
    if (lines <= LIMIT) stale.push(`Remove ${file} from ${BASELINE}: it is no longer over ${LIMIT}.`);
    else if (lines < allowed) stale.push(`Lower ${file} in ${BASELINE} from ${allowed} to ${lines}.`);
  }
  return { violations, stale };
}

module.exports = { LIMIT, ENFORCE, BASELINE, isTestFile, countNonTestLines, measure, compare };
