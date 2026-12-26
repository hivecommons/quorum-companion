// Guards the checkable written claims in docs/design.md and docs/front-door.md against the files
// they describe, so a claim that goes stale fails CI instead of waiting for a reader to notice
// (see CONTRIBUTING.md, "Keeping the docs true"). The Parts module map is guarded separately by a
// test in src-tauri/src/main.rs. Run with `node --test scripts/ci/docs_claims.test.js` from the
// repository root; it needs only Node, no build.
"use strict";

const { test } = require("node:test");
const assert = require("node:assert");
const fs = require("node:fs");
const path = require("node:path");

const root = path.join(__dirname, "../..");
const read = (rel) => fs.readFileSync(path.join(root, rel), "utf8");

// One top-level "## <name>" section of docs/design.md, up to the next "## " heading.
function designSection(name) {
  const after = read("docs/design.md").split(`## ${name}\n`)[1];
  assert.ok(after !== undefined, `docs/design.md has no "## ${name}" section`);
  return after.split("\n## ")[0];
}

// One top-level "## <name>" section of a runbook, up to the next "## " heading.
function runbookSection(file, name) {
  const after = read(file).split(`## ${name}\n`)[1];
  assert.ok(after !== undefined, `${file} has no "## ${name}" section`);
  return after.split("\n## ")[0];
}

test("design.md names exactly the macOS entitlements in src-tauri/Entitlements.plist", () => {
  const documented = [
    ...designSection("Signing and permissions").matchAll(/`(com\.apple\.security\.[a-z0-9.-]+)`/g),
  ].map((m) => m[1]);
  const actual = [
    ...read("src-tauri/Entitlements.plist").matchAll(/<key>(com\.apple\.security\.[a-z0-9.-]+)<\/key>/g),
  ].map((m) => m[1]);
  assert.deepEqual(
    [...new Set(documented)].sort(),
    [...new Set(actual)].sort(),
    'docs/design.md "Signing and permissions" and src-tauri/Entitlements.plist name different ' +
      "entitlements — change the docs in the same PR as the plist"
  );
});

test("design.md's Distribution section names exactly the release assets release.yml produces", () => {
  // Full names are written as `QuorumCompanion-X.Y.Z-<platform>.<ext>`; a bare `.zip` after a
  // full name means that name with the .zip extension. Only the release bullets before the first
  // "### " subsection count: later subsections (e.g. "Updates") mention extensions in prose.
  const documented = new Set();
  let stem;
  for (const [, token] of designSection("Distribution").split("\n### ")[0].matchAll(/`([^`]+)`/g)) {
    if (/^QuorumCompanion-X\.Y\.Z-/.test(token)) {
      stem = token;
      documented.add(token);
    } else if (/^\.[A-Za-z0-9]+$/.test(token)) {
      assert.ok(
        stem !== undefined,
        `a bare "${token}" in the Distribution section must follow a full asset name`
      );
      documented.add(stem.replace(/\.[^.]+$/, token));
    } else if (token === "SHA256SUMS") {
      documented.add(token);
    }
  }

  // The workflow collects assets into dist/ as `QuorumCompanion-${version}-...`; the publish
  // job writes SHA256SUMS over whatever it found there.
  const release = read(".github/workflows/release.yml");
  const produced = new Set(
    [...release.matchAll(/QuorumCompanion-\$\{version\}-[A-Za-z0-9.-]+/g)].map((m) =>
      m[0].replace("${version}", "X.Y.Z")
    )
  );
  if (release.includes("SHA256SUMS")) produced.add("SHA256SUMS");

  assert.deepEqual(
    [...documented].sort(),
    [...produced].sort(),
    'docs/design.md "Distribution" and .github/workflows/release.yml name different release ' +
      "assets — change the docs in the same PR as the workflow"
  );
});

test("NOTICE's Parakeet model entry names the SHA-256 validation engine.rs performs", () => {
  // engine.rs pins every artifact of the Parakeet model by SHA-256 (#113), checked after the
  // download and again before the load; NOTICE is the provenance document a downstream
  // packager or security reviewer reads to judge that first-use download, so its model entry
  // must say so (after #114 it still said "validated by exact artifact sizes" alone, #210).
  const pins = read("src-tauri/src/parakeet/engine.rs").match(/sha256: "[0-9a-f]{64}"/g) ?? [];
  assert.ok(
    pins.length >= 4,
    "src-tauri/src/parakeet/engine.rs no longer pins the model's artifacts by SHA-256 — " +
      "update NOTICE's Parakeet model entry in the same PR"
  );
  const entry = read("NOTICE").split("Parakeet TDT 0.6B v3 model")[1];
  assert.ok(entry !== undefined, 'NOTICE has no "Parakeet TDT 0.6B v3 model" entry');
  assert.match(
    entry.split("\n\n")[0],
    /SHA-256/,
    "NOTICE's Parakeet model entry does not name the SHA-256 pins engine.rs checks — " +
      "change NOTICE in the same PR as src-tauri/src/parakeet/engine.rs"
  );
});

test("NOTICE's smart-turn entry may not call the module dormant while the app calls it", () => {
  // NOTICE's smart-turn intro said "dormant: nothing in the capture path calls it yet" from the
  // PR that shipped the ONNX Runtime and model (#91), but #92 — in the same Unreleased batch —
  // wired them up: the capture session loads the model (src-tauri/src/session.rs) and turn.rs
  // scores each pause behind the off-by-default `smart_turn` Settings toggle, so with the toggle
  // on the model runs in-process during calls. NOTICE is the provenance document a downstream
  // packager or security reviewer reads to judge what the app runs; "dormant" told them the
  // bundled library and model never execute (#223). While any src-tauri/src file other than
  // smart_turn.rs itself and main.rs (which only declares the module and the
  // --smart-turn-selftest flag, neither the capture path) references the module, the intro may
  // not claim it is dormant and must name the Settings toggle that governs it.
  const intro = read("NOTICE").split("Smart-turn (")[1];
  assert.ok(intro !== undefined, 'NOTICE has no "Smart-turn (" intro');
  const introParagraph = intro.split("\n\n")[0];
  const rustFiles = [];
  const walk = (dir) => {
    for (const entry of fs.readdirSync(path.join(root, dir), { withFileTypes: true })) {
      const rel = `${dir}/${entry.name}`;
      if (entry.isDirectory()) walk(rel);
      else if (entry.name.endsWith(".rs")) rustFiles.push(rel);
    }
  };
  walk("src-tauri/src");
  const callers = rustFiles.filter(
    (rel) =>
      !rel.endsWith("src-tauri/src/smart_turn.rs") &&
      !rel.endsWith("src-tauri/src/main.rs") &&
      /smart_turn|SmartTurn/.test(read(rel))
  );
  if (callers.length === 0) return; // nothing calls the module; NOTICE may call it dormant
  assert.ok(
    !/\bdormant\b/.test(introParagraph),
    `NOTICE's smart-turn entry calls the module dormant, but ${callers.join(", ")} reference it — ` +
      "change NOTICE's smart-turn intro in the same PR as the code that calls the module"
  );
  assert.match(
    introParagraph,
    /Settings\s+toggle/,
    "NOTICE's smart-turn entry does not name the Settings toggle that governs the model, but " +
      `${callers.join(", ")} call it — change NOTICE's smart-turn intro in the same PR as the ` +
      "code that calls the module"
  );
});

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

test("a Settings control the changelog calls unreleased is flagged where the docs say to press it", () => {
  // The install walkthroughs sent a v0.2.0 user to press Test connection, a button only `main`
  // had, and the README's unreleased-features note did not list it (#290). A changelog bullet
  // that introduces a control opens with "**<name>** in Settings"; while such a bullet sits
  // under "Unreleased", the README's note must name the control, and every install or verify
  // step that says to press it must say "not in vX.Y.Z". A cut release retitles the section,
  // which leaves nothing to check. A feature whose bullet opens any other way is not seen here.
  const unreleased = read("CHANGELOG.md").split("## Unreleased\n")[1];
  if (unreleased === undefined) return; // just after a release: everything listed has shipped
  const controls = [
    ...unreleased.split("\n## ")[0].matchAll(/^- \*\*([^*]+)\*\* in Settings\b/gm),
  ].map((m) => m[1]);
  if (controls.length === 0) return;

  const readme = read("README.md");
  const note = readme.split("\n\n").find((p) => p.startsWith("Unreleased features:"));
  assert.ok(note !== undefined, 'README.md has no "Unreleased features:" paragraph');
  // The Linux install walkthrough is the "Linux (prototype)" section, not an
  // "Install (Linux)" one, so it is named alongside them: its steps say to press
  // unreleased Settings controls too and get the same "not in vX.Y.Z" enforcement
  // (#355).
  const installs = readme
    .split("\n## ")
    .filter((s) => s.startsWith("Install (") || s.startsWith("Linux (prototype)"));
  assert.ok(installs.length > 0, 'README.md has no "## Install (<platform>)" section');
  const walkthroughs = [["README.md", installs.join("\n")]];
  for (const platform of ["macos", "windows", "linux"]) {
    const file = `docs/verify-${platform}.md`;
    walkthroughs.push([file, read(file)]);
  }

  for (const control of controls) {
    assert.ok(
      note.replace(/\s+/g, " ").includes(`**${control}**`),
      `CHANGELOG.md's "Unreleased" section introduces **${control}**, but the README's ` +
        '"Unreleased features" paragraph does not name it — list it there in the same PR'
    );
    for (const [file, text] of walkthroughs) {
      for (const line of text.split("\n")) {
        if (!line.toLowerCase().includes(`press **${control.toLowerCase()}**`)) continue;
        assert.match(
          line,
          /\bnot in v\d+\.\d+\.\d+/,
          `${file} says to press **${control}**, which is unreleased, without saying "not in ` +
            'vX.Y.Z" (the current release) — a person on the released build has no such button'
        );
      }
    }
  }
});

test("README's Supported meeting apps table names exactly the apps each capture table lists", () => {
  // The README's "Supported meeting apps" section is the documented supported-app list (decided
  // on #214): each row must name exactly the apps that platform's capture-helper table
  // recognizes, so a table entry and its documentation change in the same PR.
  const section = read("README.md").split("## Supported meeting apps\n")[1];
  assert.ok(section !== undefined, 'README.md has no "## Supported meeting apps" section');
  const documented = {};
  for (const [, platform, cell] of section
    .split("\n## ")[0]
    .matchAll(/^\| ([A-Za-z][A-Za-z ]*) \| (.+) \|$/gm)) {
    documented[platform] = new Set(cell.split(",").map((name) => name.trim()));
  }

  // Windows and Linux name each app in its table's third quoted argument.
  const rustNames = (file) =>
    new Set(
      [...read(file).matchAll(/meeting_app\(\s*"[^"]*",\s*"[^"]*",\s*"([^"]*)"/g)].map((m) => m[1])
    );

  // macOS's table holds bundle ids, not display names; map each bundle to the product name the
  // README uses. A bundle missing from the map fails below, so a new table entry cannot skip
  // its README line.
  const MACOS_BUNDLES = {
    "us.zoom.xos": "Zoom",
    "com.microsoft.teams2": "Microsoft Teams",
    "com.microsoft.teams": "Microsoft Teams",
    "com.tinyspeck.slackmacgap": "Slack",
    "Cisco-Systems.Spark": "Webex",
    "com.cisco.webexmeetingsapp": "Webex",
    "com.google.Chrome": "Google Chrome",
    "com.microsoft.edgemac": "Microsoft Edge",
    "company.thebrowser.Browser": "Arc",
    "com.apple.Safari": "Safari",
    "com.apple.WebKit": "Safari",
  };
  const swiftTable = read("capture/macos/core.swift").split("let meetingApps")[1].split("\n]")[0];
  const macosNames = new Set();
  for (const [, bundle] of swiftTable.matchAll(/\("[^"]*", "([^"]*)", "[^"]*"\)/g)) {
    assert.ok(
      MACOS_BUNDLES[bundle] !== undefined,
      `capture/macos/core.swift's meetingApps table names bundle "${bundle}", which this test ` +
        "cannot map to a product name — add it to MACOS_BUNDLES here and to the README's macOS " +
        "row in the same PR"
    );
    macosNames.add(MACOS_BUNDLES[bundle]);
  }

  const expected = {
    macOS: macosNames,
    Windows: rustNames("capture/windows/src/apps.rs"),
    Linux: rustNames("capture/linux/src/apps.rs"),
  };
  for (const [platform, names] of Object.entries(expected)) {
    assert.ok(documented[platform] !== undefined, `README's table has no ${platform} row`);
    assert.deepEqual(
      [...documented[platform]].sort(),
      [...names].sort(),
      `README's "${platform}" row and the ${platform} capture table name different meeting apps ` +
        "— change the docs in the same PR as the table"
    );
  }
});

test("design.md's Linux Playback bullet names the play exit codes the helper exits", () => {
  // The play exit codes are the host↔helper contract: the app surfaces the raw status to the
  // person and the diagnostics log ("the capture helper exited with {status}",
  // src-tauri/src/speech.rs), so a Linux failure report carries a number these docs must decode.
  // The macOS and Windows sections spelled their codes out, but the Linux bullet named none
  // (#286) — the codes lived only in run_play's Rust doc comment. Each code run_play can exit,
  // plus the usage exit in main.rs, must appear in the bullet, and the bullet may not name a
  // code the helper never exits.
  const runPlay = read("capture/linux/src/pipewire.rs").split("pub fn run_play")[1];
  assert.ok(runPlay !== undefined, "capture/linux/src/pipewire.rs has no run_play");
  const body = runPlay.split("\n}")[0];
  const exited = new Set(
    [...body.matchAll(/(?:fail|shutdown)\((\d+)[,)]/g)].map((m) => m[1])
  );
  const usage = read("capture/linux/src/main.rs").match(
    /log\(USAGE\);\s*std::process::exit\((\d+)\)/
  );
  assert.ok(
    usage !== null,
    "capture/linux/src/main.rs no longer exits a code after logging USAGE — update this test " +
      "and docs/design.md's Linux Playback bullet in the same PR"
  );
  exited.add(usage[1]);

  const bullet = designSection("Linux capture module").split("- **Playback")[1];
  assert.ok(bullet !== undefined, 'design.md "Linux capture module" has no Playback bullet');
  const documented = new Set(
    [...bullet.split("\n- ")[0].matchAll(/exits? (\d+)/g)].map((m) => m[1])
  );
  assert.deepEqual(
    [...documented].sort(),
    [...exited].sort(),
    'docs/design.md "Linux capture module" Playback bullet and capture/linux/src/pipewire.rs ' +
      "name different play exit codes — change the docs in the same PR as the helper"
  );
});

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

test("front-door.md's listing claims rest on the README facts they name", () => {
  // The org front door's listing for the companion (the hivecommons.dev project card and its
  // llms.txt line) is carried by hivecommons/hivecommons.github.io, but this repository owns the
  // claims (#317, its option A): docs/front-door.md holds the exact listing text and the site
  // copies it, so a claim that goes stale must fail CI here, in the PR that made it stale,
  // rather than on the front door after the fact. The checkable claims are the ones the README
  // states: the meeting-app list and the consent phrase (the README intro), the platform status
  // (the README Status paragraph) and the Homebrew install command (README "Install (macOS)").
  const frontDoor = read("docs/front-door.md");
  const section = (name) => {
    const after = frontDoor.split(`### ${name}\n`)[1];
    assert.ok(after !== undefined, `docs/front-door.md has no "### ${name}" section`);
    return after.split(/\n#{2,3} /)[0];
  };
  const quote = (text, what) => {
    const line = text.match(/^> (.+)$/m);
    assert.ok(line !== undefined, `docs/front-door.md's ${what} has no blockquote claim line`);
    return line[1];
  };
  const cardSection = section("Project card (homepage project family)");
  const llmsSection = section("llms.txt line (Projects list)");
  const card = quote(cardSection, "project card description");
  const llmsLine = quote(llmsSection, "llms.txt line");

  const readme = read("README.md");
  const paragraphs = readme.split("\n\n");

  // Betty and the consent confirmation are the two things the front door omitted entirely
  // (#317); the intro is also where "Nothing joins the meeting" is stated. The listing may
  // not drop them, and the README may not drop them out from under the listing.
  const intro = paragraphs[1];
  assert.ok(intro !== undefined, "README.md has no intro paragraph");
  for (const phrase of ["Betty", "confirm the participants were told", "Nothing joins the meeting"]) {
    assert.ok(
      intro.includes(phrase),
      `README.md's intro no longer says "${phrase}" — change docs/front-door.md in the same PR`
    );
  }

  // The meeting-app list is the README intro's own ("... and it works the same for Teams,
  // Google Meet in a browser, Webex and Slack huddles."), so the listing and the README
  // cannot name different apps. The llms.txt line also carries the Zoom constraint that
  // connects the companion to quorum's meeting coverage.
  const zoomStory = paragraphs[2];
  assert.ok(
    zoomStory !== undefined && zoomStory.startsWith("It is how Betty works on Zoom"),
    'README.md no longer opens its Zoom story with "It is how Betty works on Zoom" — update ' +
      "docs/front-door.md in the same PR"
  );
  const same = zoomStory.match(/it works the same for ([^.]+)\./);
  assert.ok(
    same !== undefined,
    'README.md no longer says "it works the same for ..." — update docs/front-door.md in the ' +
      "same PR"
  );
  const readmeApps = new Set(["Zoom", ...same[1].split(/, | and /)]);
  assert.ok(
    llmsLine.includes("automated web-client bots") && zoomStory.includes("automated web-client bots"),
    'docs/front-door.md\'s llms.txt line no longer names the "automated web-client bots" ' +
      "constraint that is the companion's reason to exist on Zoom — keep the README's claim"
  );
  for (const [what, text] of [
    ["project card description", card],
    ["llms.txt line", llmsLine],
  ]) {
    const list = text.match(/— (Zoom[^—]+) —/);
    assert.ok(
      list !== undefined,
      `docs/front-door.md's ${what} no longer names the meeting apps between dashes — keep the ` +
        "README intro's list"
    );
    assert.deepEqual(
      [...new Set(list[1].split(/, | and /))].sort(),
      [...readmeApps].sort(),
      `docs/front-door.md's ${what} and the README intro name different meeting apps — change ` +
        "the listing in the same PR as the README"
    );
    assert.ok(
      text.includes("Betty") && text.includes("confirm the participants were told"),
      `docs/front-door.md's ${what} no longer names Betty or the consent confirmation — the ` +
        "listing may not drop either (#317)"
    );
  }

  // Platform status: the listing's words are the README Status paragraph's own.
  const status = readme.split("Status: ")[1].split("\n\n")[0];
  for (const phrase of ["macOS v1 prototype", "Windows and Linux are experimental"]) {
    assert.ok(
      status !== undefined && status.includes(phrase),
      `README.md's Status paragraph no longer says "${phrase}" — change docs/front-door.md in ` +
        "the same PR"
    );
    for (const [what, text] of [
      ["project card description", card],
      ["llms.txt line", llmsLine],
    ]) {
      assert.ok(
        text.includes(phrase),
        `docs/front-door.md's ${what} does not say "${phrase}" — the listing's platform status ` +
          "is the README's own (#317)"
      );
    }
  }

  // The Homebrew command the llms.txt line offers must be the one the README offers.
  const brew = llmsLine.match(/brew install --cask [a-z0-9/-]+/);
  assert.ok(
    brew !== undefined,
    "docs/front-door.md's llms.txt line no longer offers a Homebrew install — keep the README's " +
      "command"
  );
  assert.ok(
    readme.includes(brew[0]),
    `docs/front-door.md's llms.txt line offers "${brew[0]}", which the README no longer offers — ` +
      "change the listing in the same PR as the README"
  );

  // The card's links and the llms.txt line must name one and the same docs URL.
  const docsUrls = [
    ...(cardSection + " " + llmsSection).matchAll(/https:\/\/docs\.hivecommons\.dev\/[^\s`)\]]+/g),
  ].map((m) => m[0]);
  assert.ok(
    docsUrls.length >= 2 && new Set(docsUrls).size === 1,
    "docs/front-door.md's project card and llms.txt line name different docs URLs — keep one"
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
