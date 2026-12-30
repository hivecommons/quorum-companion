// Guards the workflow-command escaping in .github/workflows/dogfood-cycle-overdue.yml. The
// weekly check echoes up to 60 characters of an issue's Target-date line into a `::warning`
// workflow command, so that text must not carry a line break or a `::` sequence: either would
// let whoever wrote the line forge further workflow commands in the run log (#384). The test
// extracts the workflow's planning script and runs it on fixture issues, so it exercises the
// same code the runner executes. Run with `node --test scripts/ci/dogfood_cycle_overdue.test.js`
// from the repository root; it needs only Node, python3 and jq, no build.
//
// It also runs the step that watches the scheduled-run alert workflow (#516), against a stub
// `gh` that serves fixtures and records the issue commands the step issues.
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

const ALERT_STEP = "Check the scheduled run alert still runs and passes";
const STOPPED = "Scheduled Scheduled run alert runs have stopped";
const FAILING = "Scheduled Scheduled run alert run is failing";

// The step's `run: |` script, dedented; it is the last step of the workflow's only job.
function alertScript() {
  const lines = workflow.split("\n");
  const step = lines.findIndex((line) => line.trim() === `- name: ${ALERT_STEP}`);
  assert.ok(step !== -1, `the workflow no longer has a step named "${ALERT_STEP}"`);
  const start = lines.findIndex((line, i) => i > step && line.trim() === "run: |");
  assert.ok(start !== -1, "the step no longer runs an inline script");
  const base = lines[start + 1].match(/^ */)[0].length;
  const end = lines.findIndex((line, i) => i > start && line.trim() !== "" && line.search(/\S/) < base);
  return lines
    .slice(start + 1, end === -1 ? undefined : end)
    .map((line) => line.slice(base))
    .join("\n");
}

// Stands in for `gh`: answers the API paths the step reads from $FIXTURES, applying --jq with
// the real jq, and appends each issue-changing command to $FIXTURES/calls as a JSON line.
const GH_STUB = `#!/usr/bin/env node
const fs = require("node:fs");
const { execFileSync } = require("node:child_process");
const args = process.argv.slice(2);
const fixture = JSON.parse(fs.readFileSync(process.env.FIXTURES + "/state.json", "utf8"));
if (args[0] === "issue" && args[1] === "list") {
  process.stdout.write(JSON.stringify(fixture.issues));
} else if (args[0] === "issue") {
  fs.appendFileSync(process.env.FIXTURES + "/calls", JSON.stringify(args.slice(1)) + "\\n");
} else {
  const url = new URL(args.find((a) => a.startsWith("repos/")), "https://api.invalid/");
  let reply;
  if (url.pathname === "/repos/o/r") reply = { default_branch: "main" };
  else if (url.pathname.endsWith("/actions/workflows")) reply = { workflows: fixture.workflows };
  else if (url.pathname.endsWith("/runs")) {
    const q = url.searchParams;
    if (q.get("event") !== "schedule" || q.get("branch") !== "main") process.exit(9);
    const done = q.get("status") === "completed";
    reply = { workflow_runs: fixture.runs.filter((r) => !done || r.conclusion).slice(0, 1) };
  } else reply = fixture.workflows.find((w) => url.pathname.endsWith("/" + w.id));
  const filter = args[args.indexOf("--jq") + 1];
  process.stdout.write(execFileSync("jq", ["-r", filter], { input: JSON.stringify(reply) }));
}
`;

// Runs the step on the given runs (newest first) and open issue titles; returns the issue
// commands it issued.
function watchAlert({ runs, open = [], state = "active", exists = true }) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "alert-watch-"));
  try {
    fs.writeFileSync(path.join(dir, "gh"), GH_STUB, { mode: 0o755 });
    fs.writeFileSync(
      path.join(dir, "state.json"),
      JSON.stringify({
        runs,
        workflows: exists ? [{ id: 7, name: "Scheduled run alert", state }] : [],
        issues: open.map((title, i) => ({
          number: i + 1,
          title,
          author: { login: "app/github-actions" },
        })),
      }),
    );
    const run = spawnSync("bash", ["-c", alertScript()], {
      encoding: "utf8",
      env: {
        ...process.env,
        PATH: `${dir}${path.delimiter}${process.env.PATH}`,
        FIXTURES: dir,
        GITHUB_REPOSITORY: "o/r",
        ALERT: "Scheduled run alert",
      },
    });
    assert.equal(run.status, 0, `the step failed:\n${run.stderr}`);
    const calls = path.join(dir, "calls");
    if (!fs.existsSync(calls)) return [];
    return fs.readFileSync(calls, "utf8").trim().split("\n").map((line) => JSON.parse(line));
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
}

function alertRun(conclusion, daysAgo = 5) {
  const created = new Date(Date.now() - daysAgo * 86400000).toISOString().replace(/\.\d+Z$/, "Z");
  return { conclusion, created_at: created, html_url: `https://example.invalid/${daysAgo}` };
}

const argOf = (call, flag) => call[call.indexOf(flag) + 1];

test("a failed scheduled run of the alert workflow opens one issue, then comments on it", () => {
  for (const conclusion of ["failure", "timed_out", "startup_failure"]) {
    const runs = [alertRun(conclusion)];
    const opened = watchAlert({ runs });
    assert.equal(opened.length, 1);
    assert.equal(opened[0][0], "create");
    assert.equal(argOf(opened[0], "--title"), FAILING);
    assert.match(argOf(opened[0], "--body"), new RegExp(`ended as ${conclusion}: https://`));

    const again = watchAlert({ runs, open: [FAILING] });
    assert.deepEqual(again.map((c) => c.slice(0, 2)), [["comment", "1"]]);
  }
});

test("a passing scheduled run of the alert workflow closes the issue, or does nothing", () => {
  const runs = [alertRun("success"), alertRun("failure", 12)];
  assert.deepEqual(watchAlert({ runs }), []);
  const closed = watchAlert({ runs, open: [FAILING] });
  assert.deepEqual(closed.map((c) => c.slice(0, 2)), [["close", "1"]]);
});

test("an unfinished run does not hide the failed one before it, and a cancelled run is neutral", () => {
  const pending = watchAlert({ runs: [alertRun(null, 0), alertRun("failure", 7)] });
  assert.deepEqual(pending.map((c) => argOf(c, "--title")), [FAILING]);
  assert.deepEqual(watchAlert({ runs: [alertRun("cancelled")], open: [FAILING] }), []);
});

test("a stopped alert workflow still opens the stopped issue, and a recent run closes it", () => {
  const titles = (calls) => calls.map((c) => argOf(c, "--title"));
  assert.deepEqual(titles(watchAlert({ runs: [], exists: false })), [STOPPED]);
  assert.deepEqual(titles(watchAlert({ runs: [] })), [STOPPED]);
  assert.deepEqual(titles(watchAlert({ runs: [alertRun("success", 15)] })), [STOPPED]);
  assert.deepEqual(
    titles(watchAlert({ runs: [alertRun("success")], state: "disabled_inactivity" })),
    [STOPPED],
  );
  const closed = watchAlert({ runs: [alertRun("success")], open: [STOPPED] });
  assert.deepEqual(closed.map((c) => c.slice(0, 2)), [["close", "1"]]);
});
