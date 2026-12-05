// Tests for the consent prompt in ui/main.js, run with `node --test`. The window's script is
// loaded into a sandbox with just enough of the DOM and the Tauri bridge.
"use strict";

const { test } = require("node:test");
const assert = require("node:assert");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const SOURCE = fs.readFileSync(path.join(__dirname, "../../ui/main.js"), "utf8");

const settle = () => new Promise((resolve) => setImmediate(resolve));

async function loadWindow() {
  const elements = new Map();
  const listeners = new Map();
  const element = (hidden = false) => ({
    hidden,
    options: [],
    selectedOptions: [],
    dataset: {},
    addEventListener() {},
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
  };
  vm.runInNewContext(SOURCE, {
    window: {
      __TAURI__: {
        core: { invoke: async (command) => replies[command] },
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
  return { $, emit };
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
