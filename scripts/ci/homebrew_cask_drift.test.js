// Guards the version comparison in .github/workflows/homebrew-cask-drift.yml. The weekly check
// reads the cask's `version` pin from hivecommons/homebrew-hive and the latest release tag from
// this repository, and opens, updates or closes a single tracking issue labelled `cask/drifted`
// while they differ (hivecommons/quorum-companion#347). The plan line's cask and tag fields are
// echoed into that issue's body, so both must be digits and dots only (the tag may carry one
// leading `v`): anything else is refused, never cleaned — the #384 lesson the dogfood check's
// test set for its Target-date detail. The test extracts the workflow's comparison script and
// runs it on fixture casks, so it exercises the same code the runner executes. Run with
// `node --test scripts/ci/homebrew_cask_drift.test.js` from the repository root; it needs only
// Node and python3, no build.
"use strict";

const { test } = require("node:test");
const assert = require("node:assert");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { spawnSync } = require("node:child_process");

const root = path.join(__dirname, "../..");
const workflow = fs.readFileSync(
  path.join(root, ".github/workflows/homebrew-cask-drift.yml"),
  "utf8",
);

// The comparison script between the workflow's `<<'PY'` line and its `PY` terminator, dedented by
// the terminator's own indentation. If either marker is gone the workflow changed shape; fail
// loudly instead of silently testing nothing.
function comparisonScript() {
  const lines = workflow.split("\n");
  const start = lines.findIndex((line) => line.includes("<<'PY'"));
  assert.ok(start !== -1, "the workflow no longer feeds python3 a <<'PY' heredoc");
  const end = lines.findIndex((line, i) => i > start && line.trim() === "PY");
  assert.ok(end !== -1, "the workflow's heredoc no longer ends with a bare PY line");
  const base = lines[end].match(/^ */)[0].length;
  return lines
    .slice(start + 1, end)
    .map((line) => (line.trim() === "" ? "" : line.slice(base)))
    .join("\n");
}

// Runs the comparison script on the given cask file text and release tag the way the workflow
// does (cask file, then tag file) and returns the plan line it writes:
// `action<TAB>cask<TAB>tag<TAB>detail`.
function plan(caskText, tag) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "cask-drift-"));
  try {
    const cask = path.join(dir, "cask.rb");
    const tagFile = path.join(dir, "tag.txt");
    fs.writeFileSync(cask, caskText);
    fs.writeFileSync(tagFile, tag);
    const run = spawnSync("python3", ["-I", "-", cask, tagFile], {
      input: comparisonScript(),
      encoding: "utf8",
    });
    assert.equal(run.status, 0, `the comparison script failed:\n${run.stderr}`);
    return run.stdout.trimEnd();
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
}

// A cask in the shape the tap serves (hivecommons/homebrew-hive,
// Casks/quorum-companion.rb), with the version the fixture needs.
function cask(version) {
  return [
    'cask "quorum-companion" do',
    `  version "${version}"`,
    '  sha256 "1dc23bee85d8918c4f3ea5b9ac9cd17d4e04e6fe63d7e3026382bfa52592824b"',
    "",
    '  url "https://github.com/hivecommons/quorum-companion/releases/download/v#{version}/QuorumCompanion-#{version}-macos-arm64.zip"',
    '  name "Quorum Companion"',
    "end",
    "",
  ].join("\n");
}

test("a cask pinning an older version than the release plans a drift", () => {
  assert.equal(
    plan(cask("0.2.0"), "v0.2.3"),
    "drift\t0.2.0\tv0.2.3\t-",
  );
});

test("a cask pinning the latest release plans no action", () => {
  assert.equal(
    plan(cask("0.2.3"), "v0.2.3"),
    "match\t0.2.3\tv0.2.3\t-",
  );
});

test("a version carrying `::` and a carriage return cannot forge issue text or workflow commands", () => {
  // A quoted Ruby string can span lines, so the `version` stanza can carry line breaks and
  // whatever else whoever edits the tap put there.
  const hostile = "0.2.0::\r::error title=forged::spoofed command";
  const planLine = plan(cask(hostile), "v0.2.3");
  const fields = planLine.split("\t");
  assert.equal(fields[0], "nocaskversion");
  assert.equal(fields[1], "-", `the hostile version reached the plan: ${JSON.stringify(planLine)}`);
  // The detail is the only field the hostile text may reach, and it carries none of what would
  // let it break out of the `::warning` command it is echoed into: a carriage return, a newline
  // or a `::` pair.
  const detail = fields.slice(3).join("\t");
  assert.ok(!detail.includes("\r"), `detail carries a carriage return: ${JSON.stringify(detail)}`);
  assert.ok(!detail.includes("\n"), `detail carries a newline: ${JSON.stringify(detail)}`);
  assert.ok(!detail.includes("::"), `detail carries a :: sequence: ${JSON.stringify(detail)}`);
});

test("a version with a trailing line break is refused, not read as a plain version", () => {
  // Python's `$` also matches just before a final newline, so a `version "0.2.3\n"` stanza
  // must not pass the digits-and-dots check and split the plan line in two.
  const planLine = plan(cask("0.2.3\n"), "v0.2.3");
  assert.equal(planLine, "nocaskversion\t-\tv0.2.3\t0.2.3");
});

test("a cask with no version stanza is flagged, never guessed", () => {
  const planLine = plan('cask "quorum-companion" do\n  sha256 "abc"\nend\n', "v0.2.3");
  assert.match(planLine, /^nocaskversion\t-\tv0\.2\.3\tno version stanza in the cask$/);
});

test("a release tag that is not a v-prefixed dotted number is flagged, never guessed", () => {
  const planLine = plan(cask("0.2.3"), "2026-winter");
  assert.match(planLine, /^notag\t0\.2\.3\t-\t2026-winter$/);
});

test("the tracking issue's body records the pair the update path greps for", () => {
  // The body template's `Cask version:` and `Latest release:` lines are the state the update
  // path reads back with grep -qF; if either side of that coupling drifts, a moved drift
  // comments every week instead of once, or never.
  assert.match(
    workflow,
    /^ +Cask version: \$\{?cask\}?$/m,
    "the tracking issue's body no longer records the cask version the update path greps for",
  );
  assert.match(
    workflow,
    /^ +Latest release: \$\{?tag\}?$/m,
    "the tracking issue's body no longer records the release tag the update path greps for",
  );
  assert.match(
    workflow,
    /grep -qF "Cask version: \$\{?cask\}?"/,
    "the update path no longer greps for the body's Cask version line",
  );
  assert.match(
    workflow,
    /grep -qF "Latest release: \$\{?tag\}?"/,
    "the update path no longer greps for the body's Latest release line",
  );
});

test("the workflow echoes the plan's detail field inside its ::warning command", () => {
  // The sanitised field is the one the run log sees: the cannot-compare warning must read the
  // `${detail}` variable the plan line's fields were read into, not raw cask text.
  assert.match(
    workflow,
    /::warning title=cask drift check::[^\n]*\$\{detail\}/,
    "the cannot-compare warning no longer echoes the plan's ${detail} field",
  );
});

// Runs the step's opening release lookup with a `gh` that fails the given way, and returns the
// spawn result.
function lookupFailing(stderr) {
  const lines = workflow.split("\n");
  const start = lines.findIndex((line) => line.trim() === "run: |");
  const end = lines.findIndex((line) => line.includes("# The cask the tap serves today"));
  assert.ok(start !== -1 && end > start, "the workflow's release lookup changed shape");
  const script = `gh() { echo '${stderr}' >&2; return 1; }\n${lines.slice(start + 1, end).join("\n")}`;
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "cask-drift-"));
  try {
    return spawnSync("bash", ["-c", script], {
      encoding: "utf8",
      env: {
        ...process.env,
        GITHUB_REPOSITORY: "o/r",
        RUNNER_TEMP: dir,
        GITHUB_STEP_SUMMARY: path.join(dir, "summary"),
      },
    });
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
}

test("a repository with no release yet passes", () => {
  assert.equal(lookupFailing("gh: Not Found (HTTP 404)").status, 0);
});

test("a release lookup that fails any other way fails the run", () => {
  assert.equal(lookupFailing("gh: Service Unavailable (HTTP 503)").status, 1);
});
