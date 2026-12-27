// The doc-claims checks for the release workflow and its rehearsals — the macos job a hand
// dispatch builds, the prose that may not deny it, the weekly schedule that rehearses the build
// and packaging path, and the .msi's start-at-login uninstall — split out of docs_claims.test.js
// (#472) so pull requests that guard different claims stop editing one file. Required by
// docs_claims.test.js: `node --test scripts/ci/docs_claims.test.js` runs these, and the shared
// helpers live there.
"use strict";

const { test } = require("node:test");
const assert = require("node:assert");

const { read } = require("./docs_claims.test.js");

test("release.yml's macos job builds the dry-run artifact verify-macos.md and the README point at", () => {
  // docs/verify-macos.md's Setup sends a verifier of unreleased features to "the
  // `release-macos` artifact of a dry-run of the release workflow", and the README's
  // unreleased-features note says the same for `release-*`. Both claims rest on the macos
  // job running on a manual dry run (workflow_dispatch), not only on a tag push.
  const release = read(".github/workflows/release.yml");
  const macosJob = release.split("\n  macos:\n")[1];
  assert.ok(macosJob !== undefined, "release.yml has no macos job");
  const jobGate = macosJob.split("\n  windows:\n")[0].match(/^ {4}if: ([^\n]+)/m);
  assert.ok(jobGate !== null, "release.yml's macos job has no if:");
  assert.match(
    jobGate[1],
    /github\.event_name == 'workflow_dispatch'/,
    "docs/verify-macos.md and the README send unreleased-feature builds to the release-macos " +
      "artifact of a dry run, but release.yml's macos job does not run on workflow_dispatch — " +
      "change the workflow in the same PR as the docs"
  );
  // A dry run is dispatched on a branch, so the tag-only version check must stay tag-only
  // (the windows and linux jobs gate it), or the macos dry run fails it.
  const tagCheck = macosJob.match(/- name: Tag matches the app version\n {8}if: ([^\n]+)/);
  assert.ok(
    tagCheck !== null && tagCheck[1].includes("startsWith(github.ref, 'refs/tags/v')"),
    'release.yml\'s macos job runs "Tag matches the app version" outside a tag push, so a dry ' +
      "run dispatched on a branch fails it — gate the step like the windows and linux jobs do"
  );
});

test("the docs do not deny that a hand run of the release workflow builds the macOS job", () => {
  // The test above guards release.yml's side: the macos job runs on a hand dispatch. Two docs
  // describe the same workflow in prose and both claimed the opposite while the workflow was
  // being fixed — README "Building" said a hand run builds "only the Windows and Linux jobs"
  // and runbooks/macos-signing.md said the macOS job "runs only for a tag push" — so a reader
  // following them would conclude the release-macos artifact the unreleased-features note
  // sends them to cannot be built by hand.
  const readme = read("README.md").split("## Building\n")[1];
  assert.ok(readme !== undefined, 'README.md has no "## Building" section');
  const handRun = readme
    .split("\n## ")[0]
    .match(/[^.]*run the release workflow by hand[^.]*\.?/);
  assert.ok(
    handRun !== null,
    'README "Building" no longer explains how to run the release workflow by hand — keep the ' +
      "instruction, and keep it true"
  );
  assert.ok(
    !/only the Windows and Linux jobs/.test(handRun[0]),
    'README "Building" couples running the release workflow by hand with "only the Windows and ' +
      'Linux jobs", but release.yml\'s macos job runs on a hand dispatch too — change the README ' +
      "in the same PR as the workflow"
  );

  assert.ok(
    !/macOS job runs only for a tag push/.test(read("runbooks/macos-signing.md")),
    'runbooks/macos-signing.md says the macOS job runs only for a tag push, but release.yml\'s ' +
      "macos job runs on a hand dispatch too — change the runbook in the same PR as the workflow"
  );
});

test("the weekly schedule that rehearses the build and packaging path stays in place", () => {
  // Between pull requests and release cuts nothing re-verified that main still builds and
  // packages on all three platforms: runner images retire on GitHub's own clock, toolchains
  // and apt packages move, and a pinned download can die (#370) — so the first discovery of
  // build rot was the next PR or the next tag push, the worst moment for both (the tag push
  // IS the release), and the security-patch path (runbooks/release-cut.md, "Cut a security
  // patch"), which builds from an old release tag on the runners of the day, had had no
  // rehearsal since that tag was pushed (#372). The fix is a weekly schedule on both CI
  // workflows and on a dry run of the release workflow, and the runbook's intro tells a
  // reader that rehearsal exists — so the triggers that claim rests on are guarded here like
  // every other checkable claim.
  for (const file of [
    ".github/workflows/ci.yml",
    ".github/workflows/ci-linux.yml",
    ".github/workflows/release.yml",
  ]) {
    const triggers = read(file).split("\njobs:")[0];
    const schedule = triggers.match(/^  schedule:\n((?:    [^\n]*\n)*)/m);
    assert.ok(
      schedule !== null,
      `${file} has no schedule trigger — runbooks/release-cut.md says the weekly run rehearses ` +
        "the build and packaging path between cuts; change the workflow in the same PR as the " +
        "runbook (#372)"
    );
    assert.match(
      schedule[1],
      /^ {4}- cron: "/m,
      `${file}'s schedule trigger carries no cron — a schedule without one never fires; keep ` +
        "the weekly trigger the runbook names"
    );
  }

  // The scheduled release dry run must rehearse all three platforms: the macos job's gate has
  // to admit the schedule event, or the weekly run quietly degrades to a Windows-and-Linux
  // rehearsal while the runbook claims the full path (the gate is what a PR dry run uses to
  // skip the job; schedule has to be named beside workflow_dispatch).
  const release = read(".github/workflows/release.yml");
  const macosJob = release.split("\n  macos:\n")[1];
  assert.ok(macosJob !== undefined, "release.yml has no macos job");
  const macosGate = macosJob.split("\n  windows:\n")[0].match(/^ {4}if: ([^\n]+)/m);
  assert.ok(macosGate !== null, "release.yml's macos job has no if:");
  assert.match(
    macosGate[1],
    /github\.event_name == 'schedule'/,
    "runbooks/release-cut.md says the weekly dry run rehearses the full three-platform " +
      "packaging path, but release.yml's macos job does not run on schedule — change the " +
      "workflow in the same PR as the runbook"
  );

  // And it must publish nothing: the publish job stays tag-gated, so a scheduled run cannot
  // ship a release.
  const publishJob = release.split("\n  publish:\n")[1];
  assert.ok(publishJob !== undefined, "release.yml has no publish job");
  const publishGate = publishJob.match(/^ {4}if: ([^\n]+)/m);
  assert.ok(publishGate !== null, "release.yml's publish job has no if:");
  assert.ok(
    publishGate[1].includes("startsWith(github.ref, 'refs/tags/v')"),
    "release.yml's publish job no longer requires a tag ref — a scheduled or dispatched dry " +
      "run would publish a release; keep the tag gate"
  );

  // The artifact a scheduled run uploads is the same one docs/verify-macos.md sends a
  // verifier of unreleased features to ("the release-macos artifact of a dry run of the
  // release workflow on current main"), and that doc says to check the download against
  // SHA256SUMS — so the checksums step has to run on schedule too, not only on a hand
  // dispatch, or the weekly artifact is the one dry-run artifact without a checksums file.
  const checksums = macosJob
    .split("\n  windows:\n")[0]
    .match(/- name: Checksums \(dry run only\)\n(?:      [^\n]*\n)*? {8}if: ([^\n]+)/);
  assert.ok(
    checksums !== null,
    'release.yml\'s macos job has no "Checksums (dry run only)" step'
  );
  assert.match(
    checksums[1],
    /github\.event_name == 'schedule'/,
    'release.yml\'s "Checksums (dry run only)" step does not run on schedule, but the weekly ' +
      "scheduled dry run's release-macos artifact is one docs/verify-macos.md tells a verifier " +
      "to check against SHA256SUMS — change the workflow in the same PR as the docs"
  );
});

test("the .msi's uninstall removes the same Run entry autostart.rs writes", () => {
  // Start at login on Windows (#270) writes a per-user Run entry at runtime
  // (src-tauri/src/autostart.rs); the design doc's "Residency decision" claims the .msi's
  // uninstall removes it, which rests on the WiX fragment deleting the same value name from
  // the same key — and on the Windows bundle config still pulling that fragment in. WiX
  // drops an unreferenced fragment without a word, so a dropped reference is silently no
  // cleanup at all.
  const rust = read("src-tauri/src/autostart.rs");
  const valueName = rust.match(/RUN_VALUE_NAME: &str = "([^"]+)"/);
  const runKey = rust.match(/RUN_KEY: &str = r"([^"]+)"/);
  assert.ok(
    valueName !== null && runKey !== null,
    'src-tauri/src/autostart.rs no longer names its Run entry constants — keep them greppable, ' +
      "the .msi's uninstall step must name the same value"
  );

  const conf = read("src-tauri/tauri.windows.conf.json");
  const fragment = conf.match(/"fragmentPaths": \[\s*"([^"]+)"/);
  const group = conf.match(/"componentGroupRefs": \[\s*"([^"]+)"/);
  assert.ok(
    fragment !== null && group !== null,
    "src-tauri/tauri.windows.conf.json no longer pulls in the login-run-entry WiX fragment — " +
      "an unreferenced fragment is dropped from the .msi, so uninstalling would leave the Run " +
      "entry behind (#270)"
  );

  const wxs = read(`src-tauri/${fragment[1]}`);
  assert.ok(
    wxs.includes(`HKCU\\${runKey[1]}`) && wxs.includes(`/v &quot;${valueName[1]}&quot;`),
    `src-tauri/${fragment[1]} does not delete the value "${valueName[1]}" from ` +
      `"HKCU\\${runKey[1]}" that src-tauri/src/autostart.rs writes — change the two together`
  );
  assert.ok(
    wxs.includes(`Id="${group[1]}"`),
    `src-tauri/tauri.windows.conf.json references component group "${group[1]}", which ` +
      `src-tauri/${fragment[1]} does not define — the fragment would fail the .msi build`
  );
});
