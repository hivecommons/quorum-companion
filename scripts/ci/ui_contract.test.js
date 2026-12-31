// The gate for the window boundary (#627): every command ui/main.js invokes and every event it
// listens for is a string the Rust side must declare somewhere else — a command in the
// generate_handler! list (src-tauri/src/main.rs), an event in an .emit("…") literal or in
// EventKind::ui_name() (capture/common/src/detect.rs). Neither side's own tests can see the
// other: cargo test compiles a renamed emit string (an emit takes no typed name), and
// ui_prompt.test.js loads ui/main.js into a sandbox whose invoke and listen are mocks, so a
// renamed command or event passed every CI job and failed only in the shipped app, as a button
// that does nothing — the shape the helper stdout contracts (#564) and the Settings↔SettingsView
// field drift (#566) were each closed with once already. session-started was the instance this
// gate was written on: emitted from the first release on, to no listener, because the window
// goes live on start_capture's return instead. Not a docs claim: it rides
// `node --test scripts/ci/docs_claims.test.js`, which requires it, so it needs no workflow
// step. It needs only Node, no build.
"use strict";

const { test } = require("node:test");
const assert = require("node:assert");
const fs = require("node:fs");
const path = require("node:path");

const { root } = require("./docs_claims.test.js");

// Commands registered but not invoked, each with why the window may not name them. Every name
// here is also named in the README, so an exemption cannot outlive the command or go
// unrecorded.
const EXEMPT_COMMANDS = new Map([
  [
    "recent_diagnostics",
    "support tooling, not a window control: the diagnostics command the README's Diagnostics " +
      "section names for reading the newest log entries",
  ],
]);

// Event names the Rust side declares but never emits to the window, each with why. Every name
// here must still be an EventKind::ui_name() arm (capture/common/src/detect.rs), so an
// exemption cannot outlive the name.
const EXEMPT_EVENTS = new Map([
  [
    "unrecognized-app",
    "recorded in the diagnostics log only: the detect loop continues past an UnrecognizedApp " +
      "event before the emit (src-tauri/src/main.rs) — the window has no use for it (#257)",
  ],
]);

// A Rust source with its `#[cfg(test)] mod … { … }` blocks cut, the way the file-size ratchet
// counts them (scripts/ci/file_size_ratchet.js): rustfmt, which CI enforces, puts a block's
// closing brace alone on a line at the indentation of its `mod` line. The window contract is a
// production contract; a test's emit strings must not count as one.
function withoutTestModules(source) {
  const lines = source.split(/\r?\n/);
  const out = [];
  for (let i = 0; i < lines.length; i += 1) {
    if (!/^\s*#\[cfg\((test|all\(test\b.*\))\)\]\s*$/.test(lines[i])) {
      out.push(lines[i]);
      continue;
    }
    let j = i + 1;
    while (j < lines.length && /^\s*(#\[|\/\/)/.test(lines[j])) j += 1;
    const mod = (lines[j] || "").match(
      /^(\s*)(?:pub(?:\([^)]*\))?\s+)?mod\s+\w+\s*\{(\s*\})?/
    );
    if (mod === null) {
      // `mod x;` keeps its code in another file; the attribute line stays, like the ratchet's.
      out.push(lines[i]);
      continue;
    }
    // `mod x { }` is empty and ends at its own line; otherwise the block ends at the brace
    // rustfmt puts alone on a line at the `mod` line's indentation.
    i = mod[2] !== undefined ? j : lines.indexOf(`${mod[1]}}`, j);
    assert.ok(i !== -1, "a #[cfg(test)] mod block in src-tauri/src has no closing brace");
  }
  return out.join("\n");
}

// A source with its comments cut. String literals are matched first so a `//` or `/*` inside
// one (a URL, say) is never taken for a comment; a comment cannot hide an invoke, listen or
// emit from the checks below.
function withoutComments(source) {
  return source.replace(
    /("(?:[^"\\\n]|\\.)*"|'(?:[^'\\\n]|\\.)*'|`(?:[^`\\]|\\.)*`)|\/\/[^\n]*|\/\*[\s\S]*?\*\//g,
    (m, str) => str ?? ""
  );
}

// The command names ui/main.js invokes, from its invoke("…") calls.
function invokedCommands(source) {
  return new Set(
    [...withoutComments(source).matchAll(/\binvoke\(\s*(['"`])([^'"`]+)\1/g)].map((m) => m[2])
  );
}

// The event names ui/main.js listens for, from its listen("…", …) calls.
function listenedEvents(source) {
  return new Set(
    [...withoutComments(source).matchAll(/\blisten\(\s*(['"`])([^'"`]+)\1/g)].map((m) => m[2])
  );
}

// The command names src-tauri/src/main.rs registers, from its generate_handler![…] list.
function registeredCommands(source) {
  const list = source.match(/generate_handler!\[([^\]]*)\]/);
  assert.ok(
    list !== null,
    "src-tauri/src/main.rs has no generate_handler![…] list — update registeredCommands in " +
      "scripts/ci/ui_contract.test.js"
  );
  return new Set([...list[1].matchAll(/\b([A-Za-z_][A-Za-z0-9_]*)\b/g)].map((m) => m[1]));
}

// The kebab-case window event names EventKind::ui_name() can hand the emit at
// src-tauri/src/main.rs: the arms of the ui_name match in capture/common/src/detect.rs.
function uiNameArms() {
  const source = fs.readFileSync(path.join(root, "capture/common/src/detect.rs"), "utf8");
  const body = source.split("pub fn ui_name")[1];
  assert.ok(
    body !== undefined,
    "capture/common/src/detect.rs has no ui_name — update uiNameArms in " +
      "scripts/ci/ui_contract.test.js"
  );
  // Just this function: up to the next `pub fn` or the impl block's closing brace.
  const fn = body.split(/\n    (?:pub )?fn |\n\}/)[0];
  return new Set([...fn.matchAll(/=>\s*"([a-z][a-z-]*)"/g)].map((m) => m[1]));
}

// The event names src-tauri/src emits to the window: every .emit("…") string literal outside
// test modules, plus the EventKind::ui_name() arms the detect loop forwards (that emit passes
// the name through ui_name(), so those arms are emissions too).
function emittedEvents() {
  const names = new Set();
  const walk = (dir) => {
    for (const entry of fs.readdirSync(path.join(root, dir), { withFileTypes: true })) {
      const rel = `${dir}/${entry.name}`;
      if (entry.isDirectory()) walk(rel);
      else if (entry.name.endsWith(".rs")) {
        const source = withoutComments(
          withoutTestModules(fs.readFileSync(path.join(root, rel), "utf8"))
        );
        for (const m of source.matchAll(/\.emit\(\s*"([^"]+)"/g)) names.add(m[1]);
      }
    }
  };
  walk("src-tauri/src");
  for (const name of uiNameArms()) {
    if (!EXEMPT_EVENTS.has(name)) names.add(name);
  }
  return names;
}

test("invokedCommands and listenedEvents read the window's invoke and listen calls", () => {
  const source = [
    'const a = await invoke("get_settings");',
    'invoke("save_settings", { x: 1 });',
    "// invoke(\"commented_out\");",
    'listen("call-started", (e) => {});',
    "listen(`record-gap`, () => {});",
    "// listen(\"never\", () => {});",
    'notAnInvoke("no");',
  ].join("\n");
  assert.deepEqual([...invokedCommands(source)].sort(), ["get_settings", "save_settings"]);
  assert.deepEqual([...listenedEvents(source)].sort(), ["call-started", "record-gap"]);
});

test("withoutTestModules drops #[cfg(test)] mod blocks and keeps the rest", () => {
  const source = [
    'fn a() { app.emit("keep", ()); }',
    "#[cfg(test)]",
    "mod tests {",
    '    fn b() { app.emit("drop", ()); }',
    "}",
    "fn c() {}",
    "#[cfg(test)]",
    "mod elsewhere;",
    "fn d() {}",
  ].join("\n");
  const kept = withoutTestModules(source);
  assert.match(kept, /keep/);
  assert.doesNotMatch(kept, /drop/);
  assert.match(kept, /fn c/);
  assert.match(kept, /fn d/);
});

test("every command the window invokes is registered, and every registered command is reached", () => {
  const invoked = invokedCommands(fs.readFileSync(path.join(root, "ui/main.js"), "utf8"));
  const registered = registeredCommands(
    fs.readFileSync(path.join(root, "src-tauri/src/main.rs"), "utf8")
  );
  assert.ok(invoked.size > 0, "ui/main.js invokes no commands — the extraction is broken");

  const unregistered = [...invoked].filter((name) => !registered.has(name)).sort();
  assert.deepEqual(
    unregistered,
    [],
    `ui/main.js invokes ${unregistered.join(", ")}, which src-tauri/src/main.rs's ` +
      "generate_handler![…] list does not register — the button or setting that invokes it does " +
      "nothing in the shipped app. Register the command or fix the name"
  );

  const unreached = [...registered]
    .filter((name) => !invoked.has(name) && !EXEMPT_COMMANDS.has(name))
    .sort();
  assert.deepEqual(
    unreached,
    [],
    `src-tauri/src/main.rs registers ${unreached.join(", ")}, which ui/main.js never invokes — ` +
      "either the window lost its caller or the command is dead. Invoke it from the window, " +
      "remove it, or, if it is support tooling the README names, add it to EXEMPT_COMMANDS in " +
      "scripts/ci/ui_contract.test.js"
  );

  for (const [name, why] of EXEMPT_COMMANDS) {
    assert.ok(
      registered.has(name),
      `${name} is exempted in scripts/ci/ui_contract.test.js but no longer registered — remove ` +
        `the exemption (${why})`
    );
  }
});

test("the README names every command the check exempts", () => {
  const readme = fs.readFileSync(path.join(root, "README.md"), "utf8");
  for (const [name, why] of EXEMPT_COMMANDS) {
    assert.ok(
      readme.includes(`\`${name}\``),
      `README.md does not name \`${name}\`, which scripts/ci/ui_contract.test.js exempts (${why})`
    );
  }
});

test("every event the window listens for is emitted, and every emitted event has a listener", () => {
  const listened = listenedEvents(fs.readFileSync(path.join(root, "ui/main.js"), "utf8"));
  const emitted = emittedEvents();
  assert.ok(listened.size > 0, "ui/main.js listens to no events — the extraction is broken");

  const silent = [...listened].filter((name) => !emitted.has(name)).sort();
  assert.deepEqual(
    silent,
    [],
    `ui/main.js listens for ${silent.join(", ")}, which nothing in src-tauri/src emits — the ` +
      "window never reacts. Emit it, fix the name, or remove the listener"
  );

  const unheard = [...emitted].filter((name) => !listened.has(name)).sort();
  assert.deepEqual(
    unheard,
    [],
    `src-tauri/src emits ${unheard.join(", ")} to no listener in ui/main.js — either the window ` +
      "lost its consumer or the emission is dead. Listen for it, remove the emission, or, if the " +
      "detect loop filters the kind out before its emit, add it to EXEMPT_EVENTS in " +
      "scripts/ci/ui_contract.test.js"
  );

  const arms = uiNameArms();
  for (const [name, why] of EXEMPT_EVENTS) {
    assert.ok(
      arms.has(name),
      `${name} is exempted in scripts/ci/ui_contract.test.js but is no longer an ` +
        `EventKind::ui_name() arm — remove the exemption (${why})`
    );
  }
});
