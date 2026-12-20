// Tests for the consent prompt and Settings' "Test Betty's voice" in ui/main.js, run with
// `node --test`. The window's script is loaded into a sandbox with just enough of the DOM and the
// Tauri bridge.
"use strict";

const { test } = require("node:test");
const assert = require("node:assert");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const SOURCE = fs.readFileSync(path.join(__dirname, "../../ui/main.js"), "utf8");

const settle = () => new Promise((resolve) => setImmediate(resolve));

async function loadWindow(overrides = {}) {
  const elements = new Map();
  const listeners = new Map();
  const element = (hidden = false) => ({
    hidden,
    options: [],
    selectedOptions: [],
    dataset: {},
    on: {},
    addEventListener(type, handler) {
      this.on[type] = handler;
    },
    appendChild() {},
  });
  const $ = (id) => {
    // As in ui/index.html, the prompt and live sections start hidden.
    if (!elements.has(id)) elements.set(id, element(id === "prompt" || id === "live"));
    return elements.get(id);
  };
  const replies = {
    get_settings: { hive_url: "https://h.example", has_token: true },
    list_outputs: [],
    list_apps: [],
    current_session: null,
    companion_info: { consent_version: "v1", consent_text: "notice" },
    test_speech: null,
    ...overrides,
  };
  const calls = [];
  vm.runInNewContext(SOURCE, {
    window: {
      __TAURI__: {
        core: {
          invoke: async (command, args) => {
            calls.push({ command, args });
            const reply = replies[command];
            // Tauri rejects a failed command with its error string.
            if (reply instanceof Error) throw reply.message;
            return reply;
          },
        },
        event: { listen: (name, handler) => listeners.set(name, handler) },
      },
    },
    document: { getElementById: $, createElement: () => element() },
  });
  await settle();
  const emit = async (name, payload) => {
    listeners.get(name)({ payload });
    await settle();
  };
  const click = async (id) => {
    await $(id).on.click();
    await settle();
  };
  return { $, emit, click, calls };
}

test("another app's call ending leaves the consent prompt open", async () => {
  const { $, emit } = await loadWindow();
  await emit("call-started", { bundle_id: "zoom", app: "zoom" });
  assert.strictEqual($("prompt").hidden, false);
  await emit("call-ended", { bundle_id: "chrome", app: "browser" });
  assert.strictEqual($("prompt").hidden, false);
});

test("the prompted app's call ending closes the consent prompt", async () => {
  const { $, emit } = await loadWindow();
  await emit("call-started", { bundle_id: "zoom", app: "zoom" });
  assert.strictEqual($("prompt").hidden, false);
  await emit("call-ended", { bundle_id: "zoom", app: "zoom" });
  assert.strictEqual($("prompt").hidden, true);
  assert.strictEqual($("idle").hidden, false);
});

test("Test Betty's voice plays into the device picked in Speak through", async () => {
  const { $, click, calls } = await loadWindow();
  $("speech-device").value = "BlackHole2ch_UID";
  await click("test-speech");
  const played = calls.filter((c) => c.command === "test_speech");
  assert.deepStrictEqual(
    played.map((c) => c.args.device),
    ["BlackHole2ch_UID"],
  );
  assert.match($("test-speech-status").textContent, /^Played\./);
  assert.strictEqual($("test-speech").disabled, false);
});

test("Test Betty's voice asks for a device first and plays nothing", async () => {
  const { $, click, calls } = await loadWindow();
  $("speech-device").value = "";
  await click("test-speech");
  assert.strictEqual(calls.filter((c) => c.command === "test_speech").length, 0);
  assert.match($("test-speech-status").textContent, /Choose a device/);
});

test("Test Betty's voice shows why the test sound did not play", async () => {
  const { $, click } = await loadWindow({ test_speech: new Error("device not found") });
  $("speech-device").value = "gone";
  await click("test-speech");
  assert.match($("test-speech-status").textContent, /did not play: device not found/);
  assert.strictEqual($("test-speech").disabled, false);
});
