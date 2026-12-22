// Tests for the window script (ui/main.js), run with `node --test`: the consent prompt, Settings'
// "Test Betty's voice", "Test connection", the transcription-model pre-download and the update
// notice. The script is loaded into a sandbox with just enough of the DOM and the Tauri bridge.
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
    appended: [],
    addEventListener(type, handler) {
      this.on[type] = handler;
    },
    appendChild() {},
    append(...args) {
      this.appended.push(args);
    },
  });
  const $ = (id) => {
    // As in ui/index.html, the prompt and live sections, the update notice and the record's
    // gap notice start hidden.
    if (!elements.has(id)) {
      elements.set(
        id,
        element(
          id === "prompt" || id === "live" || id === "update-notice" || id === "record-gap",
        ),
      );
    }
    return elements.get(id);
  };
  const replies = {
    get_settings: { hive_url: "https://h.example", has_token: true },
    list_outputs: [],
    list_apps: [],
    current_session: null,
    companion_info: { consent_version: "v1", consent_text: "notice" },
    test_speech: null,
    test_connection: {
      consent_version: "v1",
      consent_text: "notice",
      sample_rate: 24000,
      max_chunk_bytes: 1048576,
    },
    check_update: null,
    parakeet_status: { downloaded: false, total_bytes: 670619706 },
    download_parakeet: { downloaded: true, fetched_bytes: 670619706 },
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
    document: {
      getElementById: $,
      createElement: () => element(),
    },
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

test("the record's gap notice accumulates an outage's lost seconds and resets per call", async () => {
  const { $, emit, click } = await loadWindow({
    start_capture: { meeting_id: "m1", app: "zoom" },
  });
  await emit("call-started", { bundle_id: "zoom", app: "zoom" });
  $("attest").checked = true;
  await click("start");
  const gap = $("record-gap");
  assert.strictEqual(gap.hidden, true, "no gap notice before any audio is lost");
  // Two payments of lost audio accumulate into the one notice (#285).
  await emit("record-gap", 60);
  assert.strictEqual(gap.hidden, false);
  assert.match(gap.textContent, /gap of 60 s/);
  assert.match(gap.textContent, /sent as silence/);
  await emit("record-gap", 70);
  assert.match(gap.textContent, /gap of 2 min 10 s/, "payments add up");
  // The next call starts with a clean record.
  await click("stop");
  await emit("call-started", { bundle_id: "zoom", app: "zoom" });
  $("attest").checked = true;
  await click("start");
  assert.strictEqual(gap.hidden, true, "the notice is cleared for the next call");
  assert.strictEqual(gap.textContent, "");
  await emit("record-gap", 30);
  assert.match(gap.textContent, /gap of 30 s/);
});

// The capture-state announcement (#326): the red indicator is visual-only, so its appearance is
// spoken through the #announce live region and its disappearance is cleared there, while how the
// capture ended keeps speaking through #status (role="status") as every stop path already did.
test("starting a capture announces Betty is listening to the screen-reader region", async () => {
  const { $, emit, click } = await loadWindow({
    start_capture: { meeting_id: "m1", app: "zoom" },
  });
  await emit("call-started", { bundle_id: "zoom", app: "zoom" });
  $("attest").checked = true;
  await click("start");
  assert.match($("announce").textContent, /^Betty is listening to zoom\.$/);
});

test("a capture restored at launch is announced too", async () => {
  const { $ } = await loadWindow({
    current_session: { meeting_id: "m1", app: "teams" },
  });
  assert.strictEqual($("live").hidden, false);
  assert.match($("announce").textContent, /^Betty is listening to teams\.$/);
});

test("stopping clears the announcement and speaks the stop through the status live region", async () => {
  const { $, emit, click } = await loadWindow({
    start_capture: { meeting_id: "m1", app: "zoom" },
  });
  await emit("call-started", { bundle_id: "zoom", app: "zoom" });
  $("attest").checked = true;
  await click("start");
  await click("stop");
  // What stop_capture's Rust side emits once the session is down.
  await emit("session-stopped", "m1");
  assert.strictEqual($("announce").textContent, "");
  assert.match($("status").textContent, /Stopped\. Nothing more is sent to your hive\./);
});

test("the hive ending the meeting clears the announcement and speaks the stop", async () => {
  const { $, emit, click } = await loadWindow({
    start_capture: { meeting_id: "m1", app: "zoom" },
  });
  await emit("call-started", { bundle_id: "zoom", app: "zoom" });
  $("attest").checked = true;
  await click("start");
  await emit("meeting-ended", "ended");
  await emit("session-stopped", "m1");
  assert.strictEqual($("announce").textContent, "");
  assert.match($("status").textContent, /The meeting ended on your hive\. Capture stopped\./);
});

test("the announcement region is an always-present live region outside the hidden live section", () => {
  const html = fs.readFileSync(path.join(__dirname, "../../ui/index.html"), "utf8");
  const region = html.match(/<p id="announce"[^>]*>/);
  assert.ok(region, "ui/index.html has no #announce region");
  assert.match(region[0], /role="status"/, "#announce must be a live region to be spoken at all");
  // A live region inside #live never announces: the section is hidden until a capture starts,
  // and text set on a hidden region is not spoken when it appears.
  const live = html.split('<section id="live"');
  assert.ok(live.length === 2, 'ui/index.html has no #live section');
  assert.ok(
    !live[1].split("</section>")[0].includes('id="announce"'),
    "#announce sits inside #live, where a screen reader never hears it",
  );
  // Visually hidden, but not with display: none — that removes the region from the
  // accessibility tree, so nothing would ever be announced.
  const css = fs.readFileSync(path.join(__dirname, "../../ui/style.css"), "utf8");
  const rule = css.split(".sr-only")[1];
  assert.ok(rule !== undefined, "ui/style.css has no .sr-only rule");
  assert.ok(
    !/display\s*:\s*none/.test(rule.split("\n}")[0]),
    ".sr-only hides #announce with display: none, which removes it from the accessibility tree",
  );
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

test("Test connection asks the hive with the URL and token as entered, saved or not", async () => {
  const { $, click, calls } = await loadWindow();
  $("hive-url").value = "https://hive.example/";
  $("token").value = "fresh-token";
  await click("test-connection");
  const asked = calls.find((c) => c.command === "test_connection");
  assert.ok(asked, "test_connection was invoked");
  assert.strictEqual(asked.args.hiveUrl, "https://hive.example/");
  assert.strictEqual(asked.args.token, "fresh-token");
  assert.match($("test-connection-status").textContent, /^Connected/);
  assert.match($("test-connection-status").textContent, /consent notice v1/);
  assert.match($("test-connection-status").textContent, /24000 Hz/);
  assert.strictEqual($("test-connection").disabled, false);
});

test("Test connection with an empty token field passes null so the saved token is used", async () => {
  const { $, click, calls } = await loadWindow();
  $("hive-url").value = "https://h.example";
  $("token").value = "";
  await click("test-connection");
  const asked = calls.find((c) => c.command === "test_connection");
  assert.ok(asked, "test_connection was invoked");
  assert.strictEqual(asked.args.hiveUrl, "https://h.example");
  assert.strictEqual(asked.args.token, null);
});

test("Test connection shows the exact failure", async () => {
  const { $, click, calls } = await loadWindow({
    test_connection: new Error("cannot reach the hive: connection refused"),
  });
  await click("test-connection");
  assert.strictEqual(calls.filter((c) => c.command === "test_connection").length, 1);
  assert.match(
    $("test-connection-status").textContent,
    /The check failed: cannot reach the hive: connection refused/,
  );
  assert.strictEqual($("test-connection").disabled, false);
});

test("a newer release shows the update notice with a link to it", async () => {
  const { $ } = await loadWindow({
    check_update: {
      version: "0.3.0",
      url: "https://github.com/hivecommons/quorum-companion/releases/tag/v0.3.0",
    },
  });
  assert.strictEqual($("update-notice").hidden, false);
  const [lead, link, , brew] = $("update-notice").appended[0];
  assert.strictEqual(lead, "A new version is available: ");
  assert.strictEqual(link.href, "https://github.com/hivecommons/quorum-companion/releases/tag/v0.3.0");
  assert.strictEqual(link.textContent, "Quorum Companion 0.3.0");
  assert.strictEqual(link.target, "_blank");
  assert.strictEqual(link.rel, "noopener");
  // The notice also names the Homebrew path.
  assert.strictEqual(brew.textContent, "brew upgrade --cask hivecommons/hive/quorum-companion");
});

test("without a newer release the window shows no update notice", async () => {
  const { $ } = await loadWindow();
  assert.strictEqual($("update-notice").hidden, true);
});

test("a failed update check shows no notice and disturbs nothing", async () => {
  const { $ } = await loadWindow({ check_update: new Error("offline") });
  assert.strictEqual($("update-notice").hidden, true);
});

test("Save sends the update-check toggle under the key Tauri derives from check_for_updates", async () => {
  const { $, click, calls } = await loadWindow();
  $("check-updates").checked = false;
  await click("save-settings");
  const saved = calls.find((c) => c.command === "save_settings");
  assert.ok(saved, "save_settings was invoked");
  assert.strictEqual(saved.args.checkForUpdates, false);
  assert.ok(!("checkUpdates" in saved.args));
});

test("an already-downloaded model disables the pre-download button without invoking it", async () => {
  const { $, calls } = await loadWindow({
    parakeet_status: { downloaded: true, total_bytes: 670619706 },
  });
  assert.strictEqual($("download-model").disabled, true);
  assert.match($("download-model-status").textContent, /already on this computer/);
  assert.strictEqual(calls.filter((c) => c.command === "download_parakeet").length, 0);
});

test("a missing model is offered with its size, from the byte count the Rust side pins", async () => {
  const { $ } = await loadWindow({
    parakeet_status: { downloaded: false, total_bytes: 670619706 },
  });
  assert.strictEqual($("download-model").disabled, false);
  assert.match($("download-model-status").textContent, /Not downloaded yet \(about 671 MB\)/);
});

test("Download the transcription model now invokes the command and reports readiness", async () => {
  const { $, click, calls } = await loadWindow();
  await click("download-model");
  const asked = calls.find((c) => c.command === "download_parakeet");
  assert.ok(asked, "download_parakeet was invoked");
  assert.match($("download-model-status").textContent, /Downloaded and verified/);
  assert.strictEqual($("download-model").disabled, true);
});

test("a model that needed nothing reports the check, not a download", async () => {
  const { $, click } = await loadWindow({
    download_parakeet: { downloaded: true, fetched_bytes: 0 },
  });
  await click("download-model");
  assert.match($("download-model-status").textContent, /already on this computer and passed/);
  assert.strictEqual($("download-model").disabled, true);
});

test("a failed model download keeps the button for a resume", async () => {
  const { $, click, calls } = await loadWindow({
    download_parakeet: new Error("not enough space on this computer for the model"),
  });
  await click("download-model");
  assert.strictEqual(calls.filter((c) => c.command === "download_parakeet").length, 1);
  assert.match(
    $("download-model-status").textContent,
    /did not finish: not enough space on this computer for the model/,
  );
  assert.match($("download-model-status").textContent, /Press again to resume/);
  assert.strictEqual($("download-model").disabled, false);
});

test("model download progress reaches the main status, and Settings' row only while it downloads", async () => {
  const { $, emit } = await loadWindow();
  await emit("parakeet-download", 42);
  assert.match($("status").textContent, /Downloading the transcription model\.\.\. 42%/);
  // Not initiated from Settings: the Settings row keeps its own state.
  assert.doesNotMatch($("download-model-status").textContent, /42%/);
});
