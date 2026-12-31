// The doc-claims checks for the runbooks and the contributor docs — CONTRIBUTING's toolchain
// line, its pull-request check inventory, advisory-mutation paragraph and cargo-audit
// paragraph, the PR template's doc checklist, release-cut.md's version-bump list and scheduled-run
// sweep, release-rollback.md's downgrade steps and capture-not-streaming.md's retry claims —
// split out of docs_claims.test.js (#472) so pull requests that guard different claims stop
// editing one file. Required by docs_claims.test.js: `node --test scripts/ci/docs_claims.test.js`
// runs these, and the shared helpers live there.
"use strict";

const { test } = require("node:test");
const assert = require("node:assert");
const fs = require("node:fs");
const path = require("node:path");

const { root, read, runbookSection } = require("./docs_claims.test.js");

test("CONTRIBUTING's toolchain line names the rust-version every Cargo.toml requires", () => {
  // "Building locally" pins Node's version exactly but once said only "a stable Rust toolchain":
  // the app crate has required 1.92 since #131 (the Rust `ort` needs) and the capture helpers
  // 1.80, so a contributor on older Rust cleared every install step the doc lists and failed
  // only at the build (#218). Cargo checks the fields itself; this ties the doc to them so the
  // line cannot drift the way it did again after the raise.
  const required = new Map();
  for (const crate of ["src-tauri", "capture/common", "capture/linux", "capture/windows"]) {
    const field = read(`${crate}/Cargo.toml`).match(/^rust-version = "(\d+\.\d+)"$/m);
    assert.ok(field !== null, `${crate}/Cargo.toml declares no rust-version`);
    required.set(crate, field[1]);
  }
  const building = read("CONTRIBUTING.md").split("## Building locally\n")[1];
  assert.ok(building !== undefined, 'CONTRIBUTING.md has no "Building locally" section');
  const toolchain = building.split("\n## ")[0].match(/^.*stable Rust toolchain.*$/m);
  assert.ok(
    toolchain !== null,
    'CONTRIBUTING.md "Building locally" no longer names the Rust toolchain prerequisite'
  );
  for (const [crate, version] of required) {
    assert.ok(
      toolchain[0].includes(`Rust ${version}`),
      `CONTRIBUTING.md's toolchain line does not name Rust ${version}, but ${crate}/Cargo.toml ` +
        "requires it — change the docs in the same PR as the Cargo.toml"
    );
  }
});

test("CONTRIBUTING's PR-check inventory names every workflow that runs on a pull request", () => {
  // "Building locally" ends its inventory with the checks CI runs on a pull request beyond the
  // ones named above. The inventory went stale once: the advisory mutation run (#479) landed as
  // a fifth PR check no contributor doc named, while the section still said "four checks"
  // (#490). Guarded here like every other checkable claim (#169): every workflow under
  // .github/workflows/ that triggers on pull_request must be named in the section, so another
  // PR check cannot land with the inventory stale again. The workflows named only in
  // passing (a test to run when one changes) do not count as described; naming the file is what
  // the inventory claims.
  const building = read("CONTRIBUTING.md").split("## Building locally\n")[1];
  assert.ok(building !== undefined, 'CONTRIBUTING.md has no "Building locally" section');
  const section = building.split("\n## ")[0];
  const onPullRequest = [];
  for (const file of fs.readdirSync(path.join(root, ".github/workflows"))) {
    if (!file.endsWith(".yml")) continue;
    const source = read(`.github/workflows/${file}`);
    // The `on:` block: everything indented under the top-level key, up to the next key at
    // column 0. A workflow written with the array form (`on: [push, pull_request]`) or without
    // an `on:` line would silently count as not pull-request-triggered, so it fails here
    // instead and this guard learns the form.
    const block = source.split(/^on:\n/m)[1];
    assert.ok(
      block !== undefined,
      `.github/workflows/${file} has no \`on:\` trigger block — update this test if the trigger ` +
        "is written in a form it does not read"
    );
    const triggers = block.split(/^(?=\S)/m)[0];
    if (/^ {2}pull_request:/m.test(triggers)) onPullRequest.push(file);
  }
  assert.ok(
    onPullRequest.length > 0,
    "no workflow under .github/workflows/ triggers on pull_request any more — the PR-check " +
      'inventory in CONTRIBUTING.md "Building locally" and this guard both need rethinking'
  );
  for (const file of onPullRequest) {
    assert.ok(
      section.includes(`\`${file}\``),
      `.github/workflows/${file} runs on pull requests, but CONTRIBUTING.md "Building ` +
        'locally" does not name it — the PR-check inventory is the list a contributor reads to ' +
        "know what CI will do with their change; change the docs in the same PR as the workflow"
    );
  }
});

test("CONTRIBUTING's advisory-mutation paragraph matches what mutation-advisory.yml does", () => {
  // The paragraph tells a contributor the mutation run is advice only and never blocks a
  // merge, which crates' Rust changes trigger it, and the job's name. Each claim rests on the
  // workflow: the paths filter decides which pull requests get the run, the mutation step's
  // continue-on-error is what keeps a missed mutant from failing the job, and the job name is
  // what the contributor sees on their pull request. #490 filed the inventory stale; these keep
  // the paragraph itself from going stale the same way.
  const workflow = read(".github/workflows/mutation-advisory.yml");
  const building = read("CONTRIBUTING.md").split("## Building locally\n")[1];
  assert.ok(building !== undefined, 'CONTRIBUTING.md has no "Building locally" section');
  const paragraph = building.split("The advisory mutation run")[1];
  assert.ok(
    paragraph !== undefined,
    'CONTRIBUTING.md "Building locally" no longer describes the advisory mutation run — it is ' +
      "a pull-request check since #479; name it in the PR-check inventory"
  );
  const body = paragraph.split("\n\n")[0];

  const paths = workflow.match(/^\s+paths: \[([^\]]+)\]$/m);
  assert.ok(
    paths !== null,
    ".github/workflows/mutation-advisory.yml no longer filters its pull_request trigger by " +
      "paths — update CONTRIBUTING's mutation-run paragraph in the same PR"
  );
  for (const entry of paths[1].split(",")) {
    const crate = entry.trim().replace(/"/g, "").replace(/\/\*\*$/, "");
    assert.ok(
      body.includes(`\`${crate}\``),
      `CONTRIBUTING's mutation-run paragraph does not name \`${crate}\`, but ` +
        "mutation-advisory.yml runs on its changes — change the docs in the same PR as the workflow"
    );
  }

  const job = workflow.match(/^\s+name: (.+)$/m);
  assert.ok(
    job !== null,
    ".github/workflows/mutation-advisory.yml declares no job name — keep it greppable, " +
      "CONTRIBUTING's mutation-run paragraph names it"
  );
  assert.ok(
    body.includes(`\`${job[1].trim()}\``),
    `CONTRIBUTING's mutation-run paragraph does not name the job \`${job[1].trim()}\` the ` +
      "contributor sees on their pull request — change the docs in the same PR as the workflow"
  );

  assert.match(
    body,
    /never blocks a merge/,
    "CONTRIBUTING's mutation-run paragraph no longer says the run never blocks a merge — it " +
      "must, or a contributor cannot know what to do with a missed mutant"
  );
  assert.match(
    workflow,
    /continue-on-error: true/,
    ".github/workflows/mutation-advisory.yml no longer carries continue-on-error on its " +
      "mutation step, but CONTRIBUTING says the run never blocks a merge — change the two together"
  );
});

test("CONTRIBUTING's cargo-audit paragraph matches what cargo-audit.yml does", () => {
  // The paragraph tells a contributor the audit is advice only and never fails a pull request,
  // which crate roots' lockfiles it reads, and that the weekly scheduled run is the verdict a
  // red advisory turns into. Each claim rests on the workflow: the paths filter decides which
  // pull requests get the run, the audit step's loop names the lockfiles read, the
  // continue-on-error keyed on the pull_request event is what keeps a reported advisory from
  // failing a pull request (#548 left a required check to the maintainers), and the schedule
  // trigger is what makes a red run on `main` a signal the scheduled-run alert can see (#467).
  // Guarded like the mutation-run paragraph above so the paragraph cannot go stale the way the
  // PR-check inventory once did (#490).
  const workflow = read(".github/workflows/cargo-audit.yml");
  const building = read("CONTRIBUTING.md").split("## Building locally\n")[1];
  assert.ok(building !== undefined, 'CONTRIBUTING.md has no "Building locally" section');
  const paragraph = building.split("The cargo audit run")[1];
  assert.ok(
    paragraph !== undefined,
    'CONTRIBUTING.md "Building locally" no longer describes the cargo audit run — it is a ' +
      "pull-request check; name it in the PR-check inventory"
  );
  const body = paragraph.split("\n\n")[0];

  const paths = workflow.match(/^\s+paths: \[([^\]]+)\]$/m);
  assert.ok(
    paths !== null,
    ".github/workflows/cargo-audit.yml no longer filters its pull_request trigger by paths — " +
      "update CONTRIBUTING's cargo-audit paragraph in the same PR"
  );
  const crateRoots = [];
  for (const entry of paths[1].split(",")) {
    const path = entry.trim().replace(/"/g, "");
    // The workflow's own file is in the filter so a pull request changing the check runs it;
    // it names no crate root.
    if (path.startsWith(".github/")) continue;
    assert.ok(
      path.endsWith("/Cargo.lock"),
      `.github/workflows/cargo-audit.yml triggers on ${path}, which is no committed lockfile — ` +
        "the audit reads lockfiles (a manifest change that moves a resolved version moves a " +
        "lockfile too, or CI's --locked fails first); update this test together with the trigger"
    );
    const crate = path.replace("/Cargo.lock", "");
    crateRoots.push(crate);
    assert.ok(
      body.includes(`\`${crate}\``),
      `CONTRIBUTING's cargo-audit paragraph does not name \`${crate}\`, but ` +
        "cargo-audit.yml runs on its lockfile — change the docs in the same PR as the workflow"
    );
  }

  // The lockfiles the trigger names are the lockfiles the audit reads: the loop in the audit
  // step must audit exactly them, or a crate root could gain a lockfile the trigger reacts to
  // while the audit never reads it, or the other way round.
  const loop = workflow.match(/^ {10}for lock in ([^;]+); do$/m);
  assert.ok(
    loop !== null,
    ".github/workflows/cargo-audit.yml no longer loops `for lock in …` over the lockfiles — " +
      "update CONTRIBUTING's cargo-audit paragraph in the same PR"
  );
  assert.deepStrictEqual(
    loop[1].trim().split(/\s+/),
    crateRoots.map((crate) => `${crate}/Cargo.lock`),
    "the lockfiles cargo-audit.yml audits must be exactly the ones its paths filter names"
  );

  const job = workflow.match(/^\s+name: (.+)$/m);
  assert.ok(
    job !== null,
    ".github/workflows/cargo-audit.yml declares no job name — keep it greppable, " +
      "CONTRIBUTING's cargo-audit paragraph names it"
  );
  assert.ok(
    body.includes(`\`${job[1].trim()}\``),
    `CONTRIBUTING's cargo-audit paragraph does not name the job \`${job[1].trim()}\` the ` +
      "contributor sees on their pull request — change the docs in the same PR as the workflow"
  );

  assert.match(
    body,
    /never fails a pull request/,
    "CONTRIBUTING's cargo-audit paragraph no longer says the run never fails a pull request — " +
      "it must, or a contributor cannot know what to do with a reported advisory"
  );
  assert.match(
    workflow,
    /continue-on-error: \$\{\{ github\.event_name == 'pull_request' \}\}/,
    ".github/workflows/cargo-audit.yml no longer carries continue-on-error on its audit step " +
      "for pull requests, but CONTRIBUTING says the run never fails a pull request — change " +
      "the two together"
  );

  // The verdict the paragraph describes denies unmaintained advisories too, with the one accept
  // on record — the end-of-life zvariant/zbus_names/zvariant_derive line (#603) — ignored by
  // advisory ID in the audit command. Pin both: without the denial the weekly leg sees
  // unmaintained advisories only by omission (the blindness #603 filed), and an ignore left in
  // place after its crate was migrated away widens the accept silently.
  assert.match(
    workflow,
    /cargo audit --file "\$lock" --deny unmaintained/,
    ".github/workflows/cargo-audit.yml no longer denies unmaintained advisories in its audit " +
      "command, but CONTRIBUTING's cargo-audit paragraph says the weekly verdict denies them " +
      "(#603) — change the two together"
  );
  assert.deepStrictEqual(
    [...workflow.matchAll(/--ignore (RUSTSEC-\d{4}-\d{4})/g)].map((m) => m[1]),
    ["RUSTSEC-2026-0370", "RUSTSEC-2026-0371", "RUSTSEC-2026-0372"],
    "the advisory IDs cargo-audit.yml ignores must be exactly the accepted end-of-life " +
      "zvariant/zbus_names/zvariant_derive line (#603) — drop an ignore in the same pull " +
      "request as the crate it accepts"
  );
  assert.match(
    body,
    /--deny unmaintained/,
    "CONTRIBUTING's cargo-audit paragraph no longer says the weekly verdict denies " +
      "unmaintained advisories — it must, or a contributor cannot know what a red weekly run " +
      "means (#603)"
  );

  assert.match(
    body,
    /scheduled-run alert/,
    "CONTRIBUTING's cargo-audit paragraph no longer names the scheduled-run alert — a red " +
      "weekly run opening its tracking issue is the only thing that turns a finding nobody " +
      "caused into a signal somebody sees (#467)"
  );
  const triggers = workflow.split("\njobs:")[0];
  const schedule = triggers.match(/^  schedule:\n((?:    [^\n]*\n)*)/m);
  assert.ok(
    schedule !== null,
    ".github/workflows/cargo-audit.yml has no schedule trigger — the weekly run is the " +
      "verdict CONTRIBUTING's cargo-audit paragraph describes; change the two together"
  );
  assert.match(
    schedule[1],
    /^ {4}- cron: "/m,
    ".github/workflows/cargo-audit.yml's schedule trigger carries no cron — a schedule " +
      "without one never fires, and the weekly verdict would silently not exist"
  );
});

test("release-cut.md's version bump names exactly the files that carry the app version", () => {
  // The "Bump the version" section of the runbook lists, in backticks, every file whose
  // version field or lockfile entry must move with a release: the root package.json and
  // package-lock.json, tauri.conf.json, every Cargo.toml manifest of the project's crates,
  // and every committed Cargo.lock. If a crate root or a lockfile is added or removed, the
  // runbook must change with it (the 0.2.0 bump predates the lockfiles, so its pattern
  // already went stale once).
  const documented = new Set(
    [...runbookSection("runbooks/release-cut.md", "Bump the version").matchAll(/`([^`]+)`/g)]
      .map((m) => m[1])
      .filter((token) => /\.(json|toml|lock)$/.test(token))
  );

  // The manifests and lockfiles under the two crate trees (target/ and node_modules/ are
  // never part of a checkout's claim), plus the three files at the root and in src-tauri
  // that carry the version directly.
  const actual = new Set(["package.json", "package-lock.json", "src-tauri/tauri.conf.json"]);
  const walk = (dir) => {
    for (const entry of fs.readdirSync(path.join(root, dir), { withFileTypes: true })) {
      if (entry.name === "target" || entry.name === "node_modules") continue;
      const rel = `${dir}/${entry.name}`;
      if (entry.isDirectory()) walk(rel);
      else if (entry.name === "Cargo.toml" || entry.name === "Cargo.lock") actual.add(rel);
    }
  };
  walk("src-tauri");
  walk("capture");

  assert.deepEqual(
    [...documented].sort(),
    [...actual].sort(),
    'runbooks/release-cut.md "Bump the version" does not name exactly the version-bearing ' +
      "files — change the runbook in the same PR as the crate or lockfile it added or removed"
  );
});

test("the PR template's doc checklist covers every hand-written doc", () => {
  // The template's doc list went stale once: it named design.md, verify-windows.md and
  // verify-linux.md while docs/ had also gained verify-macos.md and verify-toggles.md, and it
  // never named NOTICE or the runbooks (#224) — so a contributor changing a Settings toggle or
  // anything the macOS procedure checks was not told those docs need updating in the same PR.
  // A doc is covered when the checklist names the file or the tree it lives in (README.md,
  // CONTRIBUTING.md and NOTICE live at the root and are named); a doc added to docs/ or
  // runbooks/ is covered by its tree without the template changing.
  const line = read(".github/PULL_REQUEST_TEMPLATE.md")
    .split("\n")
    .find((l) => l.includes("The docs change with the code"));
  assert.ok(
    line !== undefined,
    '.github/PULL_REQUEST_TEMPLATE.md has no "The docs change with the code" checklist item'
  );
  const covered = (doc) =>
    line.includes(`\`${doc}\``) ||
    (doc.includes("/") && line.includes(`\`${doc.split("/")[0]}/\``));
  const handWritten = ["README.md", "CONTRIBUTING.md", "NOTICE"];
  for (const dir of ["docs", "runbooks"]) {
    for (const entry of fs.readdirSync(path.join(root, dir))) {
      if (entry.endsWith(".md")) handWritten.push(`${dir}/${entry}`);
    }
  }
  for (const doc of handWritten) {
    assert.ok(
      covered(doc),
      `the PR template's doc checklist names neither ${doc} nor its tree — a PR changing ` +
        "what it describes would not be told to update it in the same PR"
    );
  }
});

test("release-rollback.md's downgrade steps cover start at login and menu-bar mode", () => {
  // Both outlive or block a reinstall: the login registration is kept by the OS, not the app,
  // and a menu-bar app keeps running after its window is closed (so the bad version can still
  // be running while someone replaces it). The steps must name the settings the window really
  // shows and the autostart file the app really writes, or a reader following them presses a
  // control that is not there.
  const section = runbookSection("runbooks/release-rollback.md", "Downgrade an installed copy");
  const ui = read("ui/index.html");
  for (const label of ["Start the companion when I log in", "Live in the menu bar"]) {
    assert.ok(ui.includes(label), `ui/index.html no longer has the "${label}" setting`);
    assert.ok(section.includes(label), `the downgrade steps do not name "${label}"`);
  }
  // The app writes the hardcoded DESKTOP_FILE constant (src-tauri/src/autostart.rs), not a name
  // derived from tauri.conf.json's identifier, so the guard must read the constant — otherwise
  // the two can drift and the check stays green while the steps name a file nothing writes.
  const rust = read("src-tauri/src/autostart.rs");
  const desktopFile = rust.match(/DESKTOP_FILE: &str = "([^"]+)"/);
  assert.ok(
    desktopFile !== null,
    'src-tauri/src/autostart.rs no longer names its autostart file constant — keep it greppable, ' +
      "the downgrade steps must name the file the app writes"
  );
  const { identifier } = JSON.parse(read("src-tauri/tauri.conf.json"));
  assert.ok(
    desktopFile[1] === `${identifier}.desktop`,
    `src-tauri/src/autostart.rs writes "${desktopFile[1]}" while tauri.conf.json's identifier is ` +
      `"${identifier}" — change the two together`
  );
  assert.ok(
    section.includes(`autostart/${desktopFile[1]}`),
    `the downgrade steps do not name the Linux autostart entry (${desktopFile[1]}) the app writes`
  );
});

test("the capture runbook says only the hive's own answer ends the meeting-end retries", () => {
  // end_retries retries a network failure and a gateway status (502/503/504, a proxy answering
  // for a restarting hive), so only the hive's own answer settles the meeting's fate. A reader
  // chasing a live meeting must not be told a proxy's 502 strands one.
  const rust = read("src-tauri/src/session.rs");
  assert.match(
    rust,
    /fn end_retries\(e: &HiveError\) -> bool \{\s*matches!\(\s*e,\s*HiveError::Network\(_\)\s*\| HiveError::Status \{\s*status: 502\.\.=504,\s*\.\.\s*\}\s*\)\s*\}/,
    "end_retries changed — update \"A meeting left live on the hive\" in the capture runbook"
  );
  const section = runbookSection(
    "runbooks/capture-not-streaming.md",
    "A meeting left live on the hive"
  );
  for (const claim of [/Only an HTTP error answer from the hive itself ends the attempts/, /`502`, `503` or `504`/, /kind `status`/]) {
    assert.match(section.replace(/\n/g, " "), claim);
  }
});

test("release-cut.md has the releaser read every scheduled build rehearsal", () => {
  // A red weekly rehearsal opens a tracking issue itself (the scheduled-run alert test below),
  // but that issue is the between-cuts signal: the "Before you cut" command is where the
  // releaser sees the runs at the cut. It has to name all three, and each has to still run on
  // a schedule, or `--event schedule` returns a stale or empty answer.
  const before = runbookSection("runbooks/release-cut.md", "Before you cut");
  const loop = before.match(/for w in ([^;\n]+); do/);
  assert.ok(loop !== null, "release-cut.md's \"Before you cut\" no longer lists scheduled runs");
  const named = loop[1].split(" ");
  assert.deepStrictEqual(named, ["release.yml", "ci.yml", "ci-linux.yml"]);
  assert.match(before, /--event schedule --limit 1/);
  for (const file of named) {
    assert.match(read(`.github/workflows/${file}`), /^  schedule:$/m, `${file} has no schedule`);
  }
});

test("a failed scheduled run opens the tracking issue release-cut.md names", () => {
  // A red weekly rehearsal used to notify nobody: GitHub's own failure notification for a
  // scheduled workflow run goes only to whoever last edited the schedule, so the runbook step
  // was the only place a red run got seen (#467). The alert workflow is the fix, and
  // release-cut.md's "Before you cut" names it — so the claims the two rest on are guarded
  // here like every other checkable claim: the alert watches the workflows the
  // runbook's loop lists, and only scheduled runs, or a red rehearsal still notifies
  // nobody while the runbook says it does not.
  const alert = read(".github/workflows/scheduled-run-alert.yml");
  const before = runbookSection("runbooks/release-cut.md", "Before you cut");
  assert.match(
    before,
    /scheduled-run-alert\.yml/,
    'release-cut.md\'s "Before you cut" no longer names the tracking issue a failed scheduled ' +
      "run opens — it says the run opens one (#467); change the runbook in the same PR as the " +
      "alert workflow"
  );
  const loop = before.match(/for w in ([^;\n]+); do/);
  assert.ok(loop !== null, "release-cut.md's \"Before you cut\" no longer lists scheduled runs");
  const watched = alert.match(/^ +workflows: \[([^\]]+)\]$/m);
  assert.ok(
    watched !== null,
    ".github/workflows/scheduled-run-alert.yml no longer names the workflows it watches"
  );
  // Besides the rehearsals, the alert watches the other scheduled checks: their own issues
  // report what they find, not that they failed to run. workflow_run matches a workflow's
  // `name:`, so a rename there would silently drop it from the watch list.
  const checks = [
    "homebrew-cask-drift.yml",
    "dogfood-cycle-overdue.yml",
    "hive-certificate-check.yml",
    "cargo-audit.yml",
  ].map((file) => {
    const name = read(`.github/workflows/${file}`).match(/^name: (.+)$/m);
    assert.ok(name !== null, `${file} declares no name`);
    return name[1];
  });
  // The alert cannot name itself in its own workflow_run trigger (GitHub rejects the file), so
  // the dogfood overdue check asserts its liveness instead (#516).
  const self = alert.match(/^name: (.+)$/m);
  assert.ok(self !== null, ".github/workflows/scheduled-run-alert.yml declares no name");
  assert.deepStrictEqual(
    watched[1].split(", "),
    [...loop[1].split(" ").map((file) => file.replace(/\.yml$/, "")), ...checks],
    "the scheduled-run alert must watch release-cut.md's \"Before you cut\" list and the " +
      "scheduled checks"
  );
  // Every workflow the alert watches must also be named in the runbook's prose, not only the
  // rehearsals its `for w in` loop lists: the tracking issue a red run opens sends the operator
  // to "Before you cut" for what the verdict means, so a watched check the section never names
  // is undecoded — the drift #606 filed, where the cargo audit landed under "Unreleased"
  // (#551) while the section still enumerated six of the seven watched workflows. The name the
  // prose must carry is the workflow's file, the greppable handle both sides share: the
  // workflow_run trigger matches a workflow's `name:`, which a rename silently changes, while
  // the runbook links the file the way it links scheduled-run-alert.yml above.
  const byName = new Map();
  for (const file of fs.readdirSync(path.join(root, ".github/workflows"))) {
    if (!file.endsWith(".yml")) continue;
    const name = read(`.github/workflows/${file}`).match(/^name: (.+)$/m);
    if (name !== null) byName.set(name[1].trim(), file);
  }
  for (const name of watched[1].split(", ")) {
    const file = byName.get(name);
    assert.ok(
      file !== undefined,
      `no workflow under .github/workflows/ declares the name "${name}" the scheduled-run ` +
        "alert watches — a rename or removal must change the watch list and this test together"
    );
    assert.ok(
      before.includes(file),
      `release-cut.md's "Before you cut" does not name ${file}, but the scheduled-run alert ` +
        `watches its workflow ("${name}") and sends a red run's tracking issue to that section ` +
        "for what the verdict means (#606) — change the runbook in the same PR as the watch list"
    );
  }
  const dogfood = read(".github/workflows/dogfood-cycle-overdue.yml");
  assert.ok(
    dogfood.includes(`ALERT: ${self[1]}`) && /^ +actions: read$/m.test(dogfood),
    "dogfood-cycle-overdue.yml no longer asserts the scheduled-run alert workflow is active " +
      "with a recent scheduled run (#516), or lost the `actions: read` permission it needs"
  );
  assert.ok(
    dogfood.includes('title="Scheduled ${ALERT} run is failing"') &&
      before.replace(/\s+/g, " ").includes(`"Scheduled ${self[1]} run is failing" issue`),
    "dogfood-cycle-overdue.yml and release-cut.md must both name the issue a failed scheduled " +
      "run of the alert workflow opens (#516)"
  );
  assert.match(
    alert,
    /github\.event\.workflow_run\.event == 'schedule'/,
    "the scheduled-run alert no longer gates on the run being scheduled — a failed pull " +
      "request or hand run would open a tracking issue too, and release-cut.md says the " +
      "issue tracks the weekly rehearsal"
  );
});

// The Linux helper's microphone-restart warnings reach the window and the diagnostics log like
// every helper log line, but the runbook's table — which claims to map each window message to
// its cause — had no row for either shape until #557: a person with a flapping microphone saw
// `microphone recorder stopped; restarting it` and holes in their own lines, and no remedy. The
// row rests on the helper's own strings, so it is guarded like every other checkable claim
// (#169): if the helper's lines change, the row must change in the same PR.
test("the capture runbook maps the Linux microphone-restart lines the helper logs", () => {
  const rust = read("capture/linux/src/pipewire.rs");
  const first = rust.match(/MIC_RESTART_LINE: &str = "([^"]+)"/);
  assert.ok(
    first !== null,
    "capture/linux/src/pipewire.rs no longer declares MIC_RESTART_LINE — keep it greppable, the " +
      "capture runbook's microphone-restart row names the line it logs"
  );
  assert.match(
    rust,
    /microphone recorder stopped \{count\} more \{times\}; restarting it/,
    "capture/linux/src/pipewire.rs no longer formats the counted mic-restart summary — update " +
      "the capture runbook's microphone-restart row in the same PR"
  );
  const runbook = read("runbooks/capture-not-streaming.md");
  assert.ok(
    runbook.includes(`\`${first[1]}\``),
    "runbooks/capture-not-streaming.md does not name the helper's microphone-restart line — its " +
      "table claims to map each window message to its cause; change the runbook in the same PR " +
      "as the helper's line"
  );
  assert.ok(
    runbook.includes("`microphone recorder stopped <n> more times; restarting it`"),
    "runbooks/capture-not-streaming.md does not name the counted mic-restart summary — its " +
      "table claims to map each window message to its cause; change the runbook in the same PR " +
      "as the helper's summary"
  );
});

// The microphone-unavailable degradation is exercised by every platform's verify procedure, with
// a matching results-template row (#497). The runbook documents the warning on all three
// platforms, and #414's step first landed in verify-macos.md only — the asymmetry that left a
// Windows or Linux report unable to say whether that platform's mic path degrades as documented.
test("each verify procedure exercises the microphone-unavailable degradation", () => {
  for (const platform of ["macos", "windows", "linux"]) {
    const doc = read(`docs/verify-${platform}.md`);
    assert.match(
      doc,
      /^\d+\. Microphone (denied|unavailable) \(once is enough/m,
      `docs/verify-${platform}.md has no microphone-denied or microphone-unavailable step — ` +
        "the runbook documents the degradation on every platform, so the procedure must exercise it"
    );
    assert.match(
      doc,
      /^Microphone (denied|unavailable) \(step [BC]\d+\)/m,
      `docs/verify-${platform}.md's results template has no microphone row, so a report cannot ` +
        "record the platform's most likely degraded mode"
    );
  }
});
