// The gate for the macOS helper's mirror of capture/common (#598): Swift cannot link
// quorum-capture-common (#274), so capture/macos/core.swift hand-mirrors the shared rules — the
// two-poll grace, the play WAV rate, the channel bytes and the frame header, and the detect JSON
// keys and event wire names — and until now the prose rule "a change to a shared rule changes it
// in the same PR" (docs/design.md, "Shared helper logic decision") was all that held the mirror
// in step: each side's tests pin whatever that side already does, so the mirror drifted (the poll
// event order) with every CI check green, the exact failure shape capture/common was created to
// close for the Rust helpers (#524). This check reads the mirrored values out of both sides and
// fails when they disagree. Not a docs claim: it rides `node --test scripts/ci/docs_claims.test.js`,
// which requires it, so it needs no workflow step. It needs only Node, no build.
"use strict";

const { test } = require("node:test");
const assert = require("node:assert");

const { read, designSection } = require("./docs_claims.test.js");

// Each shared rule both sides declare as a constant, under the name each side gives it.
const RULES = [
  {
    rule: "the two-poll grace before a call ends",
    swift: ["capture/macos/core.swift", "missesToEnd"],
    rust: ["capture/common/src/detect.rs", "MISSES_TO_END"],
  },
  {
    rule: "the only WAV rate play accepts",
    swift: ["capture/macos/core.swift", "playSampleRate"],
    rust: ["capture/common/src/lib.rs", "PLAY_RATE"],
  },
  {
    rule: "the call channel byte",
    swift: ["capture/macos/core.swift", "channelCall"],
    rust: ["capture/common/src/lib.rs", "CHANNEL_CALL"],
  },
  {
    rule: "the microphone channel byte",
    swift: ["capture/macos/core.swift", "channelMic"],
    rust: ["capture/common/src/lib.rs", "CHANNEL_MIC"],
  },
];

// The mirror's recorded differences from the crate, each with why it stays. Every entry is also
// named in design.md's "Shared helper logic decision", and the check fails if the difference it
// names goes away, so an exemption cannot outlive what it exempts.
const EXEMPT = new Map([
  [
    "the poll event order",
    "capture/common's Detector::step emits a poll's ended events before its started ones, while " +
      "the macOS CallTracker.poll emits starts, then ends — inert today, since the host handles " +
      "each DetectLine independently, and recorded rather than aligned so the gate could land " +
      "without changing the v1 platform's behaviour",
  ],
]);

// The number a Swift constant is declared as (`let playSampleRate: UInt32 = 24000`,
// `static let missesToEnd = 2`). Anything but exactly one plain-number declaration fails, so a
// renamed, moved or computed constant is reported instead of silently leaving the comparison.
function swiftConstant(source, name, file) {
  const declaration =
    `^[ \\t]*(?:static[ \\t]+)?let ${name}(?:[ \\t]*:[ \\t]*[\\w<>]+)?[ \\t]*=[ \\t]*([\\d_]+)[ \\t]*$`;
  const found = [...source.matchAll(new RegExp(declaration, "gm"))];
  assert.equal(
    found.length,
    1,
    `${file} declares ${name} as a plain number ${found.length} times, expected once — if the ` +
      `constant moved or was renamed, update RULES in scripts/ci/macos_shared_rules.test.js`
  );
  return Number(found[0][1].replaceAll("_", ""));
}

// The number a Rust constant is declared as (`pub const MISSES_TO_END: u32 = 2;`), read the way
// scripts/ci/segmentation_rule.test.js reads its copies.
function rustConstant(source, name, file) {
  const declaration =
    `^(?:pub(?:\\([^)]*\\))?[ \\t]+)?const ${name}:[ \\t]*\\w+[ \\t]*=[ \\t]*([\\d_.]+);`;
  const found = [...source.matchAll(new RegExp(declaration, "gm"))];
  assert.equal(
    found.length,
    1,
    `${file} declares ${name} as a plain number ${found.length} times, expected once — if the ` +
      `constant moved or was renamed, update RULES in scripts/ci/macos_shared_rules.test.js`
  );
  return Number(found[0][1].replaceAll("_", ""));
}

// The body of one function, from its signature to the next column-0 closing brace.
function bodyOf(source, signature, file) {
  const at = source.indexOf(signature);
  assert.ok(
    at !== -1,
    `${file} has no ${JSON.stringify(signature)} — if it moved or was renamed, update ` +
      "scripts/ci/macos_shared_rules.test.js"
  );
  const end = source.indexOf("\n}", at);
  assert.ok(end !== -1, `${file}'s ${JSON.stringify(signature)} has no closing brace at column 0`);
  return source.slice(at, end);
}

test("swiftConstant, rustConstant and bodyOf read declarations, not comments or uses", () => {
  const swift = [
    "// let missesToEnd = 1",
    "    static let missesToEnd = 2",
    "let playSampleRate: UInt32 = 24000",
    "let channelCall: UInt8 = 0",
    "static let computed = 2 * POLL",
    "if missesToEnd == 3 {",
    "func frameHeader(channel: UInt8, length: Int) -> Data {",
    "    var header = Data([channel])",
    "    return header",
    "}",
  ].join("\n");
  assert.equal(swiftConstant(swift, "missesToEnd", "a.swift"), 2);
  assert.equal(swiftConstant(swift, "playSampleRate", "a.swift"), 24000);
  assert.equal(swiftConstant(swift, "channelCall", "a.swift"), 0);
  assert.throws(() => swiftConstant(swift, "computed", "a.swift"), /computed as a plain number 0 times/);
  assert.throws(() => swiftConstant(swift, "MISSING", "a.swift"), /MISSING as a plain number 0 times/);
  assert.throws(
    () => swiftConstant(`${swift}\nlet missesToEnd = 3\n`, "missesToEnd", "a.swift"),
    /missesToEnd as a plain number 2 times/
  );

  const rust = [
    "// const MISSES_TO_END: u32 = 1;",
    "pub const MISSES_TO_END: u32 = 2;",
    "pub(crate) const PLAY_RATE: u32 = 24_000;",
    "const COMPUTED: u32 = 2 * POLL;",
  ].join("\n");
  assert.equal(rustConstant(rust, "MISSES_TO_END", "a.rs"), 2);
  assert.equal(rustConstant(rust, "PLAY_RATE", "a.rs"), 24000);
  assert.throws(() => rustConstant(rust, "COMPUTED", "a.rs"), /COMPUTED as a plain number 0 times/);
  assert.throws(() => rustConstant(rust, "MISSING", "a.rs"), /MISSING as a plain number 0 times/);

  const body = bodyOf(swift, "func frameHeader", "a.swift");
  assert.ok(body.includes("Data([channel])"));
  assert.throws(() => bodyOf(swift, "func missing", "a.swift"), /has no "func missing"/);
});

test("every mirrored constant holds the same value on both sides", () => {
  const sources = new Map();
  const load = (file) => {
    if (!sources.has(file)) sources.set(file, read(file));
    return sources.get(file);
  };
  const disagreements = RULES
    .map(({ rule, swift, rust }) => {
      const is = swiftConstant(load(swift[0]), swift[1], swift[0]);
      const should = rustConstant(load(rust[0]), rust[1], rust[0]);
      return is === should ? null : `${rule}: ${swift[0]} ${swift[1]} = ${is}, ${rust[0]} ${rust[1]} = ${should}`;
    })
    .filter(Boolean);
  assert.deepEqual(
    disagreements,
    [],
    "the macOS helper's mirror of a shared rule disagrees with capture/common — change both " +
      `sides in the same pull request (docs/design.md, "Shared helper logic decision"):\n` +
      disagreements.join("\n")
  );
});

test("the detect event wire names agree between core.swift and capture/common", () => {
  // The `event` key's values the helpers print and the host matches on (#564): a renamed wire
  // name on one side made the window listen under a name nothing emits.
  const rust = read("capture/common/src/detect.rs").split("#[cfg(test)]")[0];
  const rustNames = new Set([...rust.matchAll(/EventKind::\w+ => "([a-z_]+)"/g)].map((m) => m[1]));
  assert.ok(
    rustNames.size > 0,
    "capture/common/src/detect.rs declares no EventKind wire names — update the regex in " +
      "scripts/ci/macos_shared_rules.test.js"
  );
  const swift = read("capture/macos/core.swift");
  const swiftNames = new Set([...swift.matchAll(/DetectEvent\(event: "([a-z_]+)"/g)].map((m) => m[1]));
  assert.ok(
    swiftNames.size > 0,
    "capture/macos/core.swift builds no DetectEvent — update the regex in " +
      "scripts/ci/macos_shared_rules.test.js"
  );
  const onlyRust = [...rustNames].filter((name) => !swiftNames.has(name));
  const onlySwift = [...swiftNames].filter((name) => !rustNames.has(name));
  assert.deepEqual(
    [onlyRust, onlySwift],
    [[], []],
    "the detect event wire names disagree — change both sides in the same pull request " +
      `(docs/design.md, "Shared helper logic decision"): capture/common prints ${[...rustNames].join(", ")}; ` +
      `core.swift prints ${[...swiftNames].join(", ")}`
  );
});

test("the detect JSON line keys agree between core.swift and capture/common", () => {
  const rust = read("capture/common/src/detect.rs").split("#[cfg(test)]")[0];
  const rustKeys = new Set();
  for (const macro of rust.matchAll(/json!\(\{([^}]*)\}\)/g)) {
    for (const key of macro[1].matchAll(/"([a-z_]+)":/g)) rustKeys.add(key[1]);
  }
  assert.ok(
    rustKeys.size > 0,
    "capture/common/src/detect.rs builds no json! lines — update the regex in " +
      "scripts/ci/macos_shared_rules.test.js"
  );
  const swift = read("capture/macos/core.swift");
  const struct = swift.slice(swift.indexOf("struct DetectEvent"), swift.indexOf("struct CallTracker"));
  assert.ok(struct.length > 0, "capture/macos/core.swift has no DetectEvent struct before CallTracker");
  const swiftKeys = new Set([...struct.matchAll(/"([a-z_]+)"/g)].map((m) => m[1]));
  const onlyRust = [...rustKeys].filter((key) => !swiftKeys.has(key));
  const onlySwift = [...swiftKeys].filter((key) => !rustKeys.has(key));
  assert.deepEqual(
    [onlyRust, onlySwift],
    [[], []],
    "the detect JSON line keys disagree — change both sides in the same pull request " +
      `(docs/design.md, "Shared helper logic decision"): capture/common writes ${[...rustKeys].join(", ")}; ` +
      `core.swift writes ${[...swiftKeys].join(", ")}`
  );
});

test("both sides write the frame header as the channel byte, then the length little-endian", () => {
  const swift = bodyOf(read("capture/macos/core.swift"), "func frameHeader", "capture/macos/core.swift");
  const channelFirst = swift.indexOf("Data([channel])");
  const length = swift.indexOf("UInt32(length).littleEndian");
  assert.ok(
    channelFirst !== -1 && length !== -1 && channelFirst < length &&
      swift.includes("MemoryLayout<UInt32>.size"),
    "capture/macos/core.swift's frameHeader no longer writes the channel byte followed by the " +
      "PCM length as 4 bytes little-endian — align it with capture/common's frame " +
      "(capture/common/src/lib.rs), or update what scripts/ci/macos_shared_rules.test.js reads"
  );
  const rust = bodyOf(read("capture/common/src/lib.rs"), "pub fn frame(", "capture/common/src/lib.rs");
  const push = rust.indexOf("out.push(channel)");
  const littleEndian = rust.indexOf("(pcm.len() as u32).to_le_bytes()");
  assert.ok(
    push !== -1 && littleEndian !== -1 && push < littleEndian,
    "capture/common's frame no longer writes the channel byte followed by the PCM length as 4 " +
      "bytes little-endian — align capture/macos/core.swift's frameHeader with it, or update " +
      "what scripts/ci/macos_shared_rules.test.js reads"
  );
});

test("every exemption still names a difference the two sides still state in their docs", () => {
  assert.ok(
    /the ended calls come first/.test(read("capture/common/src/detect.rs")),
    "capture/common's Detector no longer documents ended-before-started within one poll — if " +
      "the orders were aligned, remove the poll event order exemption from " +
      "scripts/ci/macos_shared_rules.test.js and design.md"
  );
  assert.ok(
    /starts, then ends, then unrecognized apps/.test(read("capture/macos/core.swift")),
    "core.swift's CallTracker.poll no longer documents starts-then-ends within one poll — if " +
      "the orders were aligned, remove the poll event order exemption from " +
      "scripts/ci/macos_shared_rules.test.js and design.md"
  );
});

test("design.md's shared helper logic decision names the mirror's gate and every exemption", () => {
  const decision = designSection("Shared helper logic decision");
  assert.ok(
    decision.includes("scripts/ci/macos_shared_rules.test.js"),
    'docs/design.md "Shared helper logic decision" does not name ' +
      "`scripts/ci/macos_shared_rules.test.js`, the gate for the macOS helper's mirror"
  );
  for (const [name, why] of EXEMPT) {
    assert.ok(
      decision.includes(name),
      `docs/design.md "Shared helper logic decision" does not name ${name}, which ` +
        `scripts/ci/macos_shared_rules.test.js exempts (${why})`
    );
  }
});
