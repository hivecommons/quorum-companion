// The doc-claims checks for the runbooks and the contributor docs — CONTRIBUTING's toolchain
// line, the PR template's doc checklist, release-cut.md's version-bump list and scheduled-run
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
  // here like every other checkable claim: the alert watches exactly the workflows the
  // runbook's loop lists, and only their scheduled runs, or a red rehearsal still notifies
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
  assert.deepStrictEqual(
    watched[1].split(", ").map((name) => `${name}.yml`),
    loop[1].split(" "),
    "the scheduled-run alert and release-cut.md's \"Before you cut\" list watch different " +
      "workflows — change the two together"
  );
  assert.match(
    alert,
    /github\.event\.workflow_run\.event == 'schedule'/,
    "the scheduled-run alert no longer gates on the run being scheduled — a failed pull " +
      "request or hand run would open a tracking issue too, and release-cut.md says the " +
      "issue tracks the weekly rehearsal"
  );
});
