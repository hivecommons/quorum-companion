// Guards the workflow-command escaping in .github/workflows/dogfood-cycle-overdue.yml. The
// weekly check echoes up to 60 characters of an issue's Target-date line into a `::warning`
// workflow command, so that text must not carry a line break or a `::` sequence: either would
// let whoever wrote the line forge further workflow commands in the run log (#384). The test
// extracts the workflow's planning script and runs it on fixture issues, so it exercises the
// same code the runner executes. Run with `node --test scripts/ci/dogfood_cycle_overdue.test.js`
// from the repository root; it needs only Node and python3, no build.
"use strict";

const { test } = require("node:test");
const assert = require("node:assert");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { spawnSync } = require("node:child_process");

const root = path.join(__dirname, "../..");
const workflow = fs.readFileSync(
  path.join(root, ".github/workflows/dogfood-cycle-overdue.yml"),
  "utf8",
);

// The planning script between the workflow's `<<'PY'` line and its `PY` terminator, dedented by
// the terminator's own indentation. If either marker is gone the workflow changed shape; fail
// loudly instead of silently testing nothing.
function planningScript() {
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

// Runs the planning script on the given issues the way the workflow does (issues JSON, then
// today) and returns the plan it writes: one `number<TAB>action<TAB>date<TAB>detail` line per
// item needing an action.
function plan(issues, today) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "dogfood-plan-"));
  try {
    const fixture = path.join(dir, "issues.json");
    fs.writeFileSync(fixture, JSON.stringify(issues));
    const run = spawnSync("python3", ["-I", "-", fixture, today], {
      input: planningScript(),
      encoding: "utf8",
    });
    assert.equal(run.status, 0, `the planning script failed:\n${run.stderr}`);
    return run.stdout;
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
}

// The `detail` field of item `number`'s plan line: everything after the third tab (a detail
// could itself hold tabs; the field is the remainder of the line, as `read -r` reads it).
function detailFor(planTsv, number) {
  const line = planTsv.split("\n").find((l) => l.startsWith(`${number}\t`));
  assert.ok(line !== undefined, `the plan has no line for issue ${number}`);
  return line.split("\t").slice(3).join("\t");
}

test("a Target-date line carrying `::` and a carriage return cannot forge workflow commands", () => {
  const hostile = "TBD — ask the owner::\r::error title=forged::spoofed command";
  const planTsv = plan(
    [
      {
        number: 1,
        title: "Dogfood cycle 2",
        body: `**Target date.** ${hostile}`,
        labels: [],
      },
    ],
    "2026-12-22",
  );
  const detail = detailFor(planTsv, 1);
  // The text survives — the warning still says what the line said — but it carries none of
  // what would let it break out of the `::warning` message: a carriage return, a newline, or
  // a `::` pair.
  assert.ok(detail.includes("TBD"), `detail lost the line's text: ${JSON.stringify(detail)}`);
  assert.ok(!detail.includes("\r"), `detail carries a carriage return: ${JSON.stringify(detail)}`);
  assert.ok(!detail.includes("\n"), `detail carries a newline: ${JSON.stringify(detail)}`);
  assert.ok(!detail.includes("::"), `detail carries a :: sequence: ${JSON.stringify(detail)}`);
});

test("the plan's other rows are unchanged: dates still plan label edits, clean text passes through", () => {
  const planTsv = plan(
    [
      {
        number: 1,
        title: "Dogfood cycle 2",
        body: "**Target date.** 2026-01-01",
        labels: [],
      },
      {
        number: 2,
        title: "Dogfood cycle 3",
        body: "**Target date.** 2027-01-01",
        labels: [{ name: "cycle/overdue" }],
      },
      {
        number: 3,
        title: "Dogfood cycle 4",
        body: "**Target date.** soon, date TBD",
        labels: [],
      },
      { number: 4, title: "Not a cycle item", body: "no target date line", labels: [] },
    ],
    "2026-12-22",
  );
  const rows = planTsv.split("\n").filter((l) => l !== "");
  assert.deepEqual(rows.sort(), [
    "1\tadd\t2026-01-01\tDogfood cycle 2",
    "2\tremove\t2027-01-01\tDogfood cycle 3",
    "3\tnodate\t-\tsoon, date TBD",
  ].sort());
});

test("the workflow echoes the plan's detail field inside its ::warning command", () => {
  // The sanitised field is the one the run log sees: the nodate warning must read the
  // `${detail}` variable the loop reads from the plan, not the raw issue text.
  assert.match(
    workflow,
    /::warning title=#\$n::[^\n]*\$\{detail\}/,
    "the nodate warning no longer echoes the plan's ${detail} field",
  );
});
