// Guards scripts/ci/parakeet_pin_probe.js (#504): that it can still read the pin out of
// engine.rs, and that each way the download can fail maps to the right verdict. The network is
// stubbed. Run with `node --test scripts/ci/parakeet_pin_probe.test.js` from the repository
// root; it needs only Node, no build.
"use strict";

const { test } = require("node:test");
const assert = require("node:assert");
const fs = require("node:fs");
const path = require("node:path");

const { readPin, probe } = require("./parakeet_pin_probe.js");

const engine = fs.readFileSync(
  path.join(__dirname, "../../src-tauri/src/parakeet/engine.rs"),
  "utf8",
);
const pin = readPin(engine);

// Runs the probe against a stub. `answer(url, nth)` returns the status for the nth request of
// that URL, or an Error to stand for a request that got no answer.
async function run(answer) {
  const calls = [];
  const fetch = async (url, options) => {
    calls.push({ url, options });
    const status = answer(url, calls.filter((c) => c.url === url).length);
    if (status instanceof Error) throw status;
    return { status };
  };
  const result = await probe(pin, { fetch, wait: async () => {} });
  return { ...result, calls };
}

const isApi = (url) => url === pin.api;

test("the pin is read out of engine.rs with every SHA-256-pinned artifact", () => {
  // engine.rs's own unit tests declare fixture artifacts, so count only the shipped ones.
  const shipped = engine.split("#[cfg(test)]")[0];
  assert.equal(pin.artifacts.length, shipped.match(/sha256: "[0-9a-f]{64}"/g).length);
  for (const { file, url } of pin.artifacts) {
    assert.ok(url.endsWith(`/${pin.repo}/resolve/${pin.revision}/${file}`), url);
  }
});

test("an engine.rs the probe cannot read is an error, not an empty probe", () => {
  assert.throws(() => readPin(engine.replace("SOURCE_BASE_URL: &str", "BASE: &str")), /cannot read/);
  assert.throws(() => readPin(engine.replace("const ARTIFACTS", "const FILES")), /cannot read/);
});

test("every artifact served passes, asking each for one byte only", async () => {
  const { ok, calls } = await run(() => 206);
  assert.equal(ok, true);
  assert.deepStrictEqual(calls.map((c) => c.url), pin.artifacts.map((a) => a.url));
  for (const { options } of calls) assert.equal(options.headers.Range, "bytes=0-0");
});

test("404 on every artifact while the repository answers is a dead pin", async () => {
  const { ok, message } = await run((url) => (isApi(url) ? 200 : 404));
  assert.equal(ok, false);
  assert.match(message, /pin is dead.*SOURCE_BASE_URL.*item 5/);
});

test("404 on every artifact and on the repository is not reported as a pin move", async () => {
  const { ok, message } = await run((url) => (isApi(url) ? 401 : 404));
  assert.equal(ok, false);
  assert.match(message, /gone or no longer public/);
  assert.doesNotMatch(message, /pin is dead/);
});

test("server errors and unanswered requests are retried, then reported as an outage", async () => {
  for (const failure of [503, 429, new Error("connect ETIMEDOUT")]) {
    const { ok, message, calls } = await run(() => failure);
    assert.equal(ok, false);
    assert.match(message, /says nothing about the pin/);
    assert.equal(calls.length, pin.artifacts.length * 3);
  }
});

test("a failure that clears on retry passes", async () => {
  const { ok } = await run((url, nth) => (nth === 1 ? 502 : 206));
  assert.equal(ok, true);
});

test("one missing artifact fails and is named", async () => {
  const [missing] = pin.artifacts;
  const { ok, message } = await run((url) => (url === missing.url ? 404 : 206));
  assert.equal(ok, false);
  assert.ok(message.includes(`${missing.file} (404)`), message);
  assert.doesNotMatch(message, /pin is dead|says nothing/);
});
