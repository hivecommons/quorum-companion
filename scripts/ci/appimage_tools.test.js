// Pins the AppImage tooling pre-seed (#578): the Linux AppImage the release publishes is built
// by three tools tauri-bundler downloads at build time with no checksum verification — AppRun,
// linuxdeploy and the linuxdeploy-plugin-appimage plugin, the last from a mutable `continuous`
// release channel — plus a fourth download the plugin itself makes: its embedded appimagetool
// fetches the AppImage runtime from type2-runtime's own mutable `continuous` channel, checking
// only the HTTP status and byte count. scripts/fetch-appimage-tools.sh downloads all four
// first, verifies each against a pinned SHA-256, installs the tools into the bundler's tools
// cache under the filenames its cache-hit path checks, and stages the runtime where
// scripts/build-linux.sh can point appimagetool at it through LDAI_RUNTIME_FILE, so `npx tauri
// build` never fetches anything itself; scripts/build-linux.sh runs it before the build. The
// cache paths, the linuxdeploy commit hash and the arch names below mirror tauri-bundler 2.11.1,
// the version the pinned @tauri-apps/cli (package.json) bundles: a CLI bump that changes any of
// them must move this script, its pins and this test in the same PR, and a failing assertion
// here is what catches the drift. Needs only Node, no `npm ci` or build.
"use strict";

const { test } = require("node:test");
const assert = require("node:assert");
const fs = require("node:fs");
const path = require("node:path");

const root = path.resolve(__dirname, "..", "..");
const read = (file) => fs.readFileSync(path.join(root, file), "utf8");

const script = read("scripts/fetch-appimage-tools.sh");
const buildScript = read("scripts/build-linux.sh");

test("build-linux.sh stages the pinned AppImage tools before tauri build", () => {
  // The pre-seed only helps if it runs before the bundler: `npx tauri build` is the step whose
  // AppImage path would fetch the tools unverified, so a staging call after it (or a removed
  // one) silently restores #578. Both scripts document these steps in comments, and a comment
  // satisfies a bare includes() — only an executing line proves the call runs, so comments are
  // skipped when locating each step.
  const lines = buildScript.split("\n");
  const isCommand = (line, needle) =>
    line.includes(needle) && !line.trimStart().startsWith("#");
  const stageLine = lines.findIndex((line) => isCommand(line, "scripts/fetch-appimage-tools.sh"));
  assert.ok(
    stageLine !== -1,
    'scripts/build-linux.sh no longer calls scripts/fetch-appimage-tools.sh — the AppImage is ' +
      "built by tools downloaded unverified again (#578); restore the call"
  );
  const buildLine = lines.findIndex((line) => isCommand(line, "npx tauri build"));
  assert.ok(
    buildLine !== -1,
    "scripts/build-linux.sh no longer runs `npx tauri build` — the AppImage bundling path this " +
      "pre-seed protects is gone or renamed; re-check the guard against the new build step (#578)"
  );
  assert.ok(
    buildLine > stageLine,
    "scripts/build-linux.sh runs scripts/fetch-appimage-tools.sh after `npx tauri build` — the " +
      "bundler fetches the tools before the pre-seed lands; stage them first (#578)"
  );
  // The plugin's embedded appimagetool fetches the AppImage runtime (the bytes at offset 0 of
  // the published AppImage, executed on every launch) from a mutable `continuous` channel with
  // no digest check unless LDAI_RUNTIME_FILE points it at a file, and a missing file fails the
  // build rather than falling back to the download — so the export must exist, name the staged
  // runtime, and precede the build.
  const runtimeLine = lines.findIndex((line) => isCommand(line, "LDAI_RUNTIME_FILE"));
  assert.ok(
    runtimeLine !== -1,
    "scripts/build-linux.sh no longer sets LDAI_RUNTIME_FILE — the linuxdeploy appimage " +
      "plugin's appimagetool downloads the AppImage runtime unverified again (#578); point it " +
      "at the runtime scripts/fetch-appimage-tools.sh stages"
  );
  assert.ok(
    buildLine > runtimeLine,
    "scripts/build-linux.sh sets LDAI_RUNTIME_FILE after `npx tauri build` — the plugin's " +
      "appimagetool fetches the runtime before the variable lands; set it first (#578)"
  );
  assert.match(
    buildScript,
    /^export LDAI_RUNTIME_FILE="\$\{XDG_CACHE_HOME:-\$HOME\/\.cache\}\/tauri\/type2-runtime-\$tools_arch\/runtime-\$tools_arch"$/m,
    'scripts/build-linux.sh no longer exports LDAI_RUNTIME_FILE as "${XDG_CACHE_HOME:-' +
      '$HOME/.cache}/tauri/type2-runtime-$tools_arch/runtime-$tools_arch", the path ' +
      "scripts/fetch-appimage-tools.sh stages the runtime at — the two must name the same file " +
      "(#578)"
  );
});

test("every tool is pinned by a SHA-256 for every architecture the build accepts", () => {
  // fetch-smart-turn.sh's pins are the model for this: a tool fetched without a digest check is
  // the vulnerability #578 filed, so each of the four downloads — the three bundler tools and
  // the AppImage runtime the plugin's appimagetool would fetch — needs a pin per arch, and a
  // pin that is not a 64-hex SHA-256 verifies nothing.
  for (const arch of ["x86_64", "aarch64"]) {
    const archBlock = script.split(`  ${arch})\n`)[1];
    assert.ok(
      archBlock !== undefined,
      `scripts/fetch-appimage-tools.sh has no pin block for ${arch} — a build for that target ` +
        "would fetch the tools unverified (#578)"
    );
    const pins = {};
    for (const tool of ["apprun_sha", "linuxdeploy_sha", "plugin_sha", "runtime_sha"]) {
      const pin = archBlock.match(new RegExp(`${tool}=([0-9a-f]+)`));
      assert.ok(
        pin !== null,
        `scripts/fetch-appimage-tools.sh pins no ${tool} for ${arch} (#578)`
      );
      assert.match(
        pin[1],
        /^[0-9a-f]{64}$/,
        `scripts/fetch-appimage-tools.sh's ${tool} for ${arch} is not a SHA-256 digest (#578)`
      );
      pins[tool] = pin[1];
    }
    const unique = new Set(Object.values(pins));
    assert.ok(
      unique.size === Object.values(pins).length,
      `scripts/fetch-appimage-tools.sh reuses one digest for two tools in the ${arch} block — a ` +
        "copy-paste pin verifies the wrong binary (#578)"
    );
  }
});

test("the pre-seed installs the exact cache paths tauri-bundler's cache-hit path checks", () => {
  // tauri-bundler 2.11.1's prepare_tools (src/bundle/linux/appimage/linuxdeploy.rs) skips a
  // download when a file exists at these names under its tools cache, and its tools_directory
  // (src/bundle/linux/mod.rs) resolves that cache to dirs::cache_dir().join("tauri") when no
  // local tools directory is set — $XDG_CACHE_HOME or $HOME/.cache on Linux. A pre-seed that
  // misses any of them is never looked at, and the bundler fetches that tool unverified anyway.
  assert.match(
    script,
    /LINUXDEPLOY_COMMIT_HASH=07333c6/,
    "scripts/fetch-appimage-tools.sh no longer names tauri-bundler 2.11.1's " +
      "LINUXDEPLOY_COMMIT_HASH (07333c6) — check the bundled tauri-bundler's linuxdeploy.rs and " +
      "move the pre-seed with it (#578)"
  );
  assert.ok(
    script.includes('"$cache/AppRun-$tools_arch"'),
    'scripts/fetch-appimage-tools.sh does not stage "$cache/AppRun-$tools_arch", the filename ' +
      "tauri-bundler's cache-hit path checks for AppRun (#578)"
  );
  assert.ok(
    script.includes(
      '"$cache/linuxdeploy-$LINUXDEPLOY_COMMIT_HASH-$tools_arch/' +
        'linuxdeploy-$LINUXDEPLOY_COMMIT_HASH-$tools_arch.AppImage"'
    ),
    "scripts/fetch-appimage-tools.sh does not stage the linuxdeploy AppImage under " +
      "linuxdeploy-<commit>-<arch>/linuxdeploy-<commit>-<arch>.AppImage, the filename " +
      "tauri-bundler's cache-hit path checks (#578)"
  );
  assert.ok(
    script.includes(
      '"$cache/linuxdeploy-plugin-appimage-$tools_arch/linuxdeploy-plugin-appimage.AppImage"'
    ),
    "scripts/fetch-appimage-tools.sh does not stage the appimage plugin under " +
      "linuxdeploy-plugin-appimage-<arch>/linuxdeploy-plugin-appimage.AppImage, the filename " +
      "tauri-bundler's cache-hit path checks (#578)"
  );
  assert.ok(
    script.includes('"$cache/type2-runtime-$tools_arch/runtime-$tools_arch"'),
    "scripts/fetch-appimage-tools.sh does not stage the AppImage runtime under " +
      "type2-runtime-<arch>/runtime-<arch> — scripts/build-linux.sh's LDAI_RUNTIME_FILE names " +
      "that path, and a runtime staged elsewhere leaves the plugin's appimagetool downloading " +
      "it unverified (#578)"
  );
  // Anchored to the assignment, not a bare includes(): the header comment names the same
  // expression, and a comment satisfies includes() — repointing the real assignment elsewhere
  // has to fail here, or the seed lands where the bundler never looks.
  assert.match(
    script,
    /^cache="\$\{XDG_CACHE_HOME:-\$HOME\/\.cache\}\/tauri"$/m,
    'scripts/fetch-appimage-tools.sh no longer assigns cache to "${XDG_CACHE_HOME:-' +
      '$HOME/.cache}/tauri" — the seed must land where the bundler looks (#578)'
  );
});

test("the pre-seed fetches the same URLs the bundler would, and fails closed on a mismatch", () => {
  // The pins mean nothing if the script fetches from somewhere else than the bundler's own
  // sources (a re-host re-upload is the attack #578 describes), or if a digest mismatch is
  // anything but a hard failure. The runtime URL is the one the plugin's embedded appimagetool
  // would fetch (appimagetool_fetch_runtime.cpp): same rule, because those bytes land at
  // offset 0 of the published AppImage.
  for (const url of [
    "https://github.com/tauri-apps/binary-releases/releases/download/apprun-old/AppRun-$tools_arch",
    "https://github.com/tauri-apps/binary-releases/releases/download/linuxdeploy-$LINUXDEPLOY_COMMIT_HASH/linuxdeploy-$tools_arch.AppImage",
    "https://github.com/linuxdeploy/linuxdeploy-plugin-appimage/releases/download/continuous/linuxdeploy-plugin-appimage-$tools_arch.AppImage",
    "https://github.com/AppImage/type2-runtime/releases/download/continuous/runtime-$tools_arch",
  ]) {
    assert.ok(
      script.includes(`"${url}"`),
      `scripts/fetch-appimage-tools.sh does not fetch ${url} — pin the binary the bundler ` +
        "itself would run (#578)"
    );
  }
  assert.match(
    script,
    /SHA-256 mismatch for \$1: got \$got, expected \$3[\s\S]*?exit 1/,
    "scripts/fetch-appimage-tools.sh no longer exits on a SHA-256 mismatch — a mismatched tool " +
      "must fail the stage, not the build (#578)"
  );
});

test("the pins claim the tauri-bundler version package.json actually pins", () => {
  // The cache layout and the linuxdeploy commit hash are tauri-bundler internals reached
  // through the pinned @tauri-apps/cli. A CLI bump can change them silently; naming the CLI
  // version beside them makes the bump the prompt to re-check, and this assertion makes a
  // stale name fail here instead of in a release build.
  const cliVersion = JSON.parse(read("package.json")).devDependencies["@tauri-apps/cli"];
  assert.ok(
    cliVersion !== undefined,
    "package.json no longer pins @tauri-apps/cli — the AppImage pre-seed follows the " +
      "tauri-bundler that CLI bundles (#578)"
  );
  assert.ok(
    script.includes(cliVersion),
    `scripts/fetch-appimage-tools.sh does not name @tauri-apps/cli ${cliVersion}, the version ` +
      "package.json pins — a CLI bump changes the bundled tauri-bundler, so re-check the cache " +
      "paths, the linuxdeploy commit hash and the pins in the same PR (#578)"
  );
});
