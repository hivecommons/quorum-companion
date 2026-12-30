// Guards the liveness job in .github/workflows/scheduled-run-alert.yml (#494). The alert fires
// only on runs that complete, so a watched workflow that is disabled or whose schedule stopped
// firing opens nothing; the weekly liveness job reports it. The test extracts the job's planning
// script and runs it on fixture API answers, so it exercises the code the runner executes. Run
// with `node --test scripts/ci/scheduled_run_liveness.test.js` from the repository root; it needs
// only Node, python3 and jq, no build.
"use strict";

const { test } = require("node:test");
const assert = require("node:assert");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { spawnSync } = require("node:child_process");

const root = path.join(__dirname, "../..");
const workflow = fs.readFileSync(
  path.join(root, ".github/workflows/scheduled-run-alert.yml"),
  "utf8",
);

// The planning script between the workflow's `<<'PY'` line and its `PY` terminator, dedented by
// the terminator's own indentation. Fail loudly if the workflow changed shape.
function planningScript() {
  const lines = workflow.split("\n");
  const start = lines.findIndex((line) => line.includes("<<'PY'"));
  assert.ok(start !== -1, "the liveness job no longer feeds python3 a <<'PY' heredoc");
  const end = lines.findIndex((line, i) => i > start && line.trim() === "PY");
  assert.ok(end !== -1, "the liveness heredoc no longer ends with a bare PY line");
  const base = lines[end].match(/^ */)[0].length;
  return lines
    .slice(start + 1, end)
    .map((line) => (line.trim() === "" ? "" : line.slice(base)))
    .join("\n");
}

// The names the job's WATCHED block lists, one per line.
function watchedNames() {
  const lines = workflow.split("\n");
  const start = lines.findIndex((line) => /^ +WATCHED: \|$/.test(line));
  assert.ok(start !== -1, "the liveness job no longer declares a WATCHED block");
  const indent = lines[start + 1].match(/^ */)[0].length;
  const names = [];
  for (const line of lines.slice(start + 1)) {
    if (line.trim() === "" || line.match(/^ */)[0].length < indent) break;
    names.push(line.trim());
  }
  return names;
}

const NOW = "2026-12-29T12:00:00Z";

// Runs the planning script. `workflows` is the repository's workflow list, `runs` maps a
// workflow id to its newest scheduled runs. Returns { name: [status, detail] }.
function plan(workflows, runs, watched = watchedNames()) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "liveness-"));
  try {
    fs.writeFileSync(path.join(dir, "workflows.json"), JSON.stringify(workflows));
    for (const [id, list] of Object.entries(runs)) {
      fs.writeFileSync(path.join(dir, `runs-${id}.json`), JSON.stringify({ workflow_runs: list }));
    }
    const run = spawnSync("python3", ["-I", "-", dir, NOW], {
      input: planningScript(),
      encoding: "utf8",
      env: { ...process.env, WATCHED: watched.join("\n") + "\n" },
    });
    assert.equal(run.status, 0, `the planning script failed:\n${run.stderr}`);
    const result = {};
    for (const line of run.stdout.split("\n").filter(Boolean)) {
      const [name, status, detail] = line.split("\t");
      result[name] = [status, detail];
    }
    return result;
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
}

const fresh = { created_at: "2026-12-28T06:00:00Z", html_url: "https://example.test/run/1" };
const stale = { created_at: "2026-12-01T06:00:00Z", html_url: "https://example.test/run/2" };

function healthy() {
  const names = watchedNames();
  const workflows = names.map((name, i) => ({
    id: i + 1,
    name,
    state: "active",
    created_at: "2026-11-17T03:47:35.000+01:00",
  }));
  const runs = Object.fromEntries(workflows.map((w) => [w.id, [fresh]]));
  return { names, workflows, runs };
}

test("every watched workflow with a recent scheduled run and an active state is ok", () => {
  const { names, workflows, runs } = healthy();
  const result = plan(workflows, runs);
  assert.deepStrictEqual(Object.keys(result), names);
  for (const name of names) assert.equal(result[name][0], "ok", name);
});

test("a disabled workflow is reported as stopped with its state", () => {
  const { names, workflows, runs } = healthy();
  workflows[0].state = "disabled_inactivity";
  const result = plan(workflows, runs);
  assert.equal(result[names[0]][0], "stopped");
  assert.match(result[names[0]][1], /disabled_inactivity/);
});

test("a workflow whose last scheduled run is older than 14 days is reported as stopped", () => {
  const { names, workflows, runs } = healthy();
  runs[2] = [stale];
  const result = plan(workflows, runs);
  assert.equal(result[names[1]][0], "stopped");
  assert.match(result[names[1]][1], /2026-12-01/);
  assert.equal(result[names[0]][0], "ok");
});

test("a workflow with no scheduled run, or missing from the repository, is stopped", () => {
  const { names, workflows, runs } = healthy();
  runs[3] = [];
  const result = plan(workflows.slice(0, 3), runs);
  assert.equal(result[names[2]][0], "stopped");
  assert.equal(result[names[3]][0], "stopped");
  assert.match(result[names[3]][1], /no workflow of that name/);
});

test("a workflow added less than 14 days ago with no scheduled run yet is pending, not stopped", () => {
  const { names, workflows, runs } = healthy();
  runs[1] = [];
  // The API stamps workflows with fractional seconds and an offset, not the runs' `Z` form.
  workflows[0].created_at = "2026-12-29T00:48:54.000+01:00";
  assert.equal(plan(workflows, runs)[names[0]][0], "pending");
  // Two weekly slots have passed without a run.
  workflows[0].created_at = "2026-12-15T12:59:59.000+01:00";
  assert.equal(plan(workflows, runs)[names[0]][0], "stopped");
  // Being new excuses a missing run only, not a disabled workflow.
  workflows[0].created_at = "2026-12-29T00:48:54.000+01:00";
  workflows[0].state = "disabled_manually";
  assert.equal(plan(workflows, runs)[names[0]][0], "stopped");
});

test("the liveness list is the list the completed-run alert watches", () => {
  const watched = workflow.match(/^ +workflows: \[([^\]]+)\]$/m);
  assert.ok(watched !== null, "the alert no longer names the workflows it watches");
  const names = watched[1].split(", ");
  const self = workflow.match(/^name: (.+)$/m);
  assert.ok(self !== null, "scheduled-run-alert.yml declares no name");
  // A workflow_run trigger cannot name its own workflow (GitHub rejects the file), and the
  // liveness job cannot watch itself: a dropped schedule is the case in which it never runs. The
  // dogfood overdue check asserts the alert's liveness instead (#516).
  assert.ok(!names.includes(self[1]), "the alert names itself in its workflow_run trigger");
  assert.deepStrictEqual(watchedNames(), names);
});

test("the liveness job runs on a schedule, and the completed-run alert still gates on events", () => {
  assert.match(workflow, /^  schedule:$/m, "the alert has no schedule trigger for the liveness job");
  assert.match(workflow, /liveness:\n    if: github\.event_name != 'workflow_run'/);
  assert.match(workflow, /if: github\.event_name == 'workflow_run' && /);
});

// The jq program each issue lookup runs, taken from the workflow text. The title reaches jq as
// data through `--arg title`, never by shell interpolation into the program (a title with quotes
// or jq syntax must neither break nor change the filter).
function lookupPrograms() {
  const found = [...workflow.matchAll(/jq -r --arg title "\$title" '([^']+)'/g)].map((m) => m[1]);
  assert.equal(found.length, 2, "expected the alert and liveness lookups to both use jq --arg title");
  return found;
}

test("no jq program in the workflow has a shell variable spliced into it", () => {
  assert.doesNotMatch(workflow, /--jq "/, "gh --jq with a double-quoted, interpolated program");
  assert.doesNotMatch(workflow, /select\(\.title == \\"/);
});

test("issue lookups match a title holding quotes and jq syntax as plain data", () => {
  const hostile = 'Scheduled x" or true) | .number #\\"}] runs have stopped';
  const issues = [
    { number: 1, title: "Scheduled other runs have stopped", author: { login: "app/github-actions" } },
    { number: 2, title: hostile, author: { login: "app/github-actions" } },
    { number: 3, title: hostile, author: { login: "someone-else" } },
  ];
  for (const program of lookupPrograms()) {
    const run = (title) =>
      spawnSync("jq", ["-r", "--arg", "title", title, program], {
        input: JSON.stringify(issues),
        encoding: "utf8",
      });
    const hit = run(hostile);
    assert.equal(hit.status, 0, hit.stderr);
    assert.equal(hit.stdout.trim(), "2", "only the bot-authored issue with the exact title matches");
    const miss = run('no such title" or true');
    assert.equal(miss.status, 0, miss.stderr);
    assert.equal(miss.stdout.trim(), "", "jq syntax in the title must not widen the match");
  }
});
