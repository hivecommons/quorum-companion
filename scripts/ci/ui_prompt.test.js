// Tests for the window script (ui/main.js), run with `node --test`: the consent prompt, the capture
// start and stop around it, Settings' "Test Betty's voice", "Test connection", the
// transcription-model pre-download and the update notice. The script is loaded into a sandbox with
// just enough of the DOM and the Tauri bridge.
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
    // A real input's .value is always a string (the DOM coerces on assignment), and the window
    // script relies on that — the sensitivity field is trimmed and parsed as text — so this
    // element coerces too, rather than leaving a number or undefined where the script reads one.
    _value: "",
    set value(v) {
      this._value = v === undefined || v === null ? "" : String(v);
    },
    get value() {
      return this._value;
    },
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
  // The settings view both settings commands return: get_settings reads it, and save_settings
  // hands the read-back view to the window after saving (main.rs), so a save sees the same
  // shape the real command returns. The sensitivity is the default the Rust side reports for
  // an unconfigured file, so a Save that never touched the field still holds a number.
  const settingsView = {
    hive_url: "https://h.example",
    has_token: true,
    vad_threshold: 0.5,
    menu_bar_only: false,
    menu_bar_supported: true,
  };
  const replies = {
    get_settings: settingsView,
    save_settings: settingsView,
    list_outputs: [],
    list_apps: [],
    current_session: null,
    companion_info: { consent_version: "v1", consent_text: "notice" },
    test_speech: null,
    test_connection: {
      consent_version: "v1",
      consent_text: "notice",
      // The values a hive the companion's format check (#365) passes reports: the 16 kHz rate
      // it records at, and a chunk limit at or above its 32,000-byte chunks.
      sample_rate: 16000,
      max_chunk_bytes: 1048576,
    },
    check_update: null,
    start_at_login: { supported: true, enabled: false, needs_approval: false },
    set_start_at_login: { supported: true, enabled: true, needs_approval: false },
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
            // After a start, the session it returned is the current one unless a test says
            // otherwise.
            const started =
              command === "current_session" &&
              !("current_session" in overrides) &&
              calls.some((c) => c.command === "start_capture");
            const reply = replies[started ? "start_capture" : command];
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

// #365: a hive whose handshake reports audio this companion cannot send is refused before the
// consent prompt opens, with the command's message naming both sides' numbers.
test("a hive that cannot take the companion's audio never opens the consent prompt", async () => {
  const { $, emit } = await loadWindow({
    companion_info: new Error(
      "this hive cannot take this companion's audio (its sample rate is 8000 Hz, not the 16000 Hz this companion records); a call now would be lost or garbled, and nothing on this computer changes that",
    ),
  });
  await emit("call-started", { bundle_id: "zoom", app: "zoom" });
  assert.strictEqual($("prompt").hidden, true, "the consent prompt never opens");
  assert.match($("status").textContent, /cannot take this companion's audio/);
  assert.match($("status").textContent, /8000 Hz/);
  assert.strictEqual($("idle").hidden, false);
});

// #326: the red listening indicator is visual-only and the #live section's appearance is
// announced nowhere, so the moment capture becomes true is spoken through the #status live
// region — and so is every way it ends, each of which already leaves its message there.
test("going live announces the listening state through the status live region", async () => {
  const { $, emit, click } = await loadWindow({
    start_capture: { meeting_id: "m1", app: "zoom" },
  });
  await emit("call-started", { bundle_id: "zoom", app: "zoom" });
  $("attest").checked = true;
  await click("start");
  assert.strictEqual($("live").hidden, false);
  assert.match($("status").textContent, /^Betty is listening to zoom\.$/);
});

// #444: the capture can end while the start is still returning; the window must not then show
// a live capture that no longer exists.
test("a capture that ended before the start returned is not shown as live", async () => {
  const { $, emit, click } = await loadWindow({
    start_capture: { meeting_id: "m1", app: "zoom" },
    current_session: null,
  });
  await emit("call-started", { bundle_id: "zoom", app: "zoom" });
  $("attest").checked = true;
  await click("start");
  assert.strictEqual($("live").hidden, true);
  assert.strictEqual($("idle").hidden, false);
  assert.doesNotMatch($("status").textContent ?? "", /Betty is listening/);
});

test("a capture restored at startup is announced too", async () => {
  const { $ } = await loadWindow({
    current_session: { meeting_id: "m1", app: "zoom" },
  });
  assert.strictEqual($("live").hidden, false);
  assert.match($("status").textContent, /^Betty is listening to zoom\.$/);
});

test("every way capture ends speaks through the same live region", async () => {
  const { $, emit, click } = await loadWindow({
    start_capture: { meeting_id: "m1", app: "zoom" },
  });
  await emit("call-started", { bundle_id: "zoom", app: "zoom" });
  $("attest").checked = true;
  await click("start");
  // The Stop button:
  await click("stop");
  assert.strictEqual($("live").hidden, true);
  assert.match($("status").textContent, /^Stopped\. Nothing more is sent to your hive\.$/);
  // The hive ending the meeting ("betty leave"):
  await emit("call-started", { bundle_id: "zoom", app: "zoom" });
  $("attest").checked = true;
  await click("start");
  await emit("meeting-ended", "ended");
  assert.strictEqual($("live").hidden, true);
  assert.match($("status").textContent, /The meeting ended on your hive\. Capture stopped\./);
  // A capture error (here: the helper stopping on its own) names the stop itself:
  await emit("call-started", { bundle_id: "zoom", app: "zoom" });
  $("attest").checked = true;
  await click("start");
  await emit("capture-error", "the capture stopped: the meeting app quit");
  assert.match($("status").textContent, /the capture stopped: the meeting app quit/);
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
  assert.match($("test-connection-status").textContent, /16000 Hz/);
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

test("a newer release shows the update notice with a link to it and its address as text", async () => {
  const { $ } = await loadWindow({
    check_update: {
      version: "0.3.0",
      url: "https://github.com/hivecommons/quorum-companion/releases/tag/v0.3.0",
    },
  });
  assert.strictEqual($("update-notice").hidden, false);
  const [lead, link, , address, , brew] = $("update-notice").appended[0];
  assert.strictEqual(lead, "A new version is available: ");
  assert.strictEqual(link.href, "https://github.com/hivecommons/quorum-companion/releases/tag/v0.3.0");
  assert.strictEqual(link.textContent, "Quorum Companion 0.3.0");
  assert.strictEqual(link.target, "_blank");
  assert.strictEqual(link.rel, "noopener");
  // #430: a webview may ignore a click on the link, so the address is readable text as well.
  assert.strictEqual(address.textContent, "https://github.com/hivecommons/quorum-companion/releases/tag/v0.3.0");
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

test("a credential store that cannot be read is not reported as no token saved", async () => {
  const { $ } = await loadWindow({
    get_settings: {
      hive_url: "https://h.example",
      has_token: false,
      token_error: "cannot read the companion token from the OS credential store: locked",
    },
  });
  assert.match($("settings-status").textContent, /Cannot read your system's credential store/);
  assert.doesNotMatch($("settings-status").textContent, /No token saved yet/);
  // Settings stays reachable, so the person sees the cause where the token would be re-pasted.
  assert.strictEqual($("settings").hidden, false);
});

// #360: a damaged settings file must not look like a fresh install either — the status line
// says the settings were lost (not "No token saved yet") and names the recovery: the token
// survives in the credential store under the old hive URL's account, so entering the same
// URL re-pairs it without a new token.
test("a settings file that could not be read is not reported as a fresh install", async () => {
  const { $ } = await loadWindow({
    get_settings: {
      hive_url: "",
      has_token: false,
      settings_error: "the settings file is damaged: expected value at line 1 column 1",
    },
  });
  assert.match($("settings-status").textContent, /could not be read/);
  assert.doesNotMatch($("settings-status").textContent, /No token saved yet/);
  assert.match($("settings-status").textContent, /credential store/);
  assert.match($("settings-status").textContent, /Re-enter your hive URL/);
  // The settings section is shown (the hive URL is empty), so the person can re-enter it.
  assert.strictEqual($("settings").hidden, false);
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

test("Start at login shows the OS's registration and hides on a platform without it", async () => {
  const on = await loadWindow({
    start_at_login: { supported: true, enabled: true, needs_approval: false },
  });
  assert.strictEqual(on.$("login-section").hidden, false);
  assert.strictEqual(on.$("start-at-login").checked, true);
  assert.strictEqual(on.$("start-at-login-status").textContent, "");
  const off = await loadWindow({
    start_at_login: { supported: false, enabled: false, needs_approval: false },
  });
  assert.strictEqual(off.$("login-section").hidden, true);
});

test("ticking Start at login asks the OS at once and shows macOS's approval request", async () => {
  const { $, calls } = await loadWindow({
    set_start_at_login: { supported: true, enabled: true, needs_approval: true },
  });
  $("start-at-login").checked = true;
  await $("start-at-login").on.change();
  const call = calls.find((c) => c.command === "set_start_at_login");
  // args is built inside the vm sandbox, so its prototype is that realm's
  // Object.prototype: compare the fields, not the object.
  assert.deepStrictEqual(Object.keys(call.args), ["enabled"]);
  assert.strictEqual(call.args.enabled, true);
  // No Save: the setting is the OS entry, so nothing goes through save_settings.
  assert.strictEqual(calls.some((c) => c.command === "save_settings"), false);
  assert.strictEqual($("start-at-login").checked, true);
  assert.strictEqual($("start-at-login").disabled, false);
  assert.match($("start-at-login-status").textContent, /System Settings, General, Login Items/);
});

test("a refused Start at login change puts the box back and says why", async () => {
  const { $ } = await loadWindow({
    set_start_at_login: new Error("cannot write the autostart entry: permission denied"),
  });
  $("start-at-login").checked = true;
  await $("start-at-login").on.change();
  assert.strictEqual($("start-at-login").checked, false);
  assert.strictEqual($("start-at-login").disabled, false);
  assert.strictEqual(
    $("start-at-login-status").textContent,
    "cannot write the autostart entry: permission denied",
  );
});

// #270: the menu-bar-only mode is a saved preference (unlike Start at login, which is the OS's
// own registration), shown only where the build offers it.
test("the menu-bar section follows the saved setting and hides where unsupported", async () => {
  const on = await loadWindow({
    get_settings: {
      hive_url: "https://h.example",
      has_token: true,
      menu_bar_only: true,
      menu_bar_supported: true,
    },
  });
  assert.strictEqual(on.$("menubar-section").hidden, false);
  assert.strictEqual(on.$("menu-bar-only").checked, true);
  const elsewhere = await loadWindow({
    get_settings: {
      hive_url: "https://h.example",
      has_token: true,
      menu_bar_only: false,
      menu_bar_supported: false,
    },
  });
  assert.strictEqual(elsewhere.$("menubar-section").hidden, true);
});

test("Save sends the menu-bar toggle under the key Tauri derives from menu_bar_only", async () => {
  const { $, click, calls } = await loadWindow();
  $("menu-bar-only").checked = true;
  await click("save-settings");
  const saved = calls.find((c) => c.command === "save_settings");
  assert.ok(saved, "save_settings was invoked");
  assert.strictEqual(saved.args.menuBarOnly, true);
  assert.ok(!("menu_bar_only" in saved.args));
});

// #631: an empty or unparseable Speech detection sensitivity must not silently save 0 —
// threshold 0 passes every window as speech, the opposite of what the person wanted — so Save
// refuses until the field holds a number.
test("Save refuses an empty Speech detection sensitivity instead of silently saving 0", async () => {
  const { $, click, calls } = await loadWindow();
  $("vad-threshold").value = "";
  await click("save-settings");
  assert.strictEqual(calls.filter((c) => c.command === "save_settings").length, 0);
  assert.match($("settings-status").textContent, /must be a number from 0 to 1/);
  assert.match($("settings-status").textContent, /nothing was saved/);
});

test("Save refuses a comma decimal instead of silently saving 0", async () => {
  const { $, click, calls } = await loadWindow();
  // The exact typo #593 cites for the env overrides: parseFloat would read "0" and stop at the
  // comma, so the field is parsed with Number(), which refuses it.
  $("vad-threshold").value = "0,5";
  await click("save-settings");
  assert.strictEqual(calls.filter((c) => c.command === "save_settings").length, 0);
  assert.match($("settings-status").textContent, /nothing was saved/);
});

// #631: a number outside 0..=1 is saved clamped, and the note the Rust side returns names the
// value as set and the one in effect — in the status line Save already speaks through (saving
// with a hive URL and token closes the Settings section) and in the Settings status line.
test("Save with an out-of-range sensitivity reports the clamped value in effect", async () => {
  const { $, click, calls } = await loadWindow({
    save_settings: {
      hive_url: "https://h.example",
      has_token: true,
      vad_threshold_note:
        "Speech detection sensitivity is 3, which cannot be used as set; running with 1",
    },
  });
  $("vad-threshold").value = "3";
  await click("save-settings");
  const saved = calls.find((c) => c.command === "save_settings");
  assert.ok(saved, "save_settings was invoked");
  assert.strictEqual(saved.args.vadThreshold, 3, "the out-of-range number is sent as typed");
  assert.match($("status").textContent, /^Saved\./);
  assert.match($("status").textContent, /is 3, which cannot be used as set/);
  assert.match($("status").textContent, /running with 1/);
  assert.match($("settings-status").textContent, /running with 1/);
});

// #631: a hand-edited settings file can hold an out-of-range sensitivity; the window shows the
// file's value, so the note says which value is in effect rather than leaving the clamp silent.
test("a settings file with an out-of-range sensitivity says which value is in effect", async () => {
  const { $ } = await loadWindow({
    get_settings: {
      hive_url: "https://h.example",
      has_token: true,
      vad_threshold: 3,
      vad_threshold_note:
        "Speech detection sensitivity is 3, which cannot be used as set; running with 1",
    },
  });
  assert.strictEqual($("vad-threshold").value, "3", "the file's value is shown as typed");
  assert.match($("settings-status").textContent, /Token saved/);
  assert.match($("settings-status").textContent, /running with 1/);
});

// A prompt for a call in "zoom" with the consent box ticked.
async function attestedPrompt(overrides) {
  const w = await loadWindow(overrides);
  await w.emit("call-started", { bundle_id: "us.zoom.xos", app: "zoom" });
  w.$("attest").checked = true;
  return w;
}
const started = (calls) => calls.filter((c) => c.command === "start_capture");

test("Start captures nothing until the consent box is ticked", async () => {
  const { emit, click, calls } = await loadWindow();
  await emit("call-started", { bundle_id: "us.zoom.xos", app: "zoom" });
  await click("start");
  assert.strictEqual(started(calls).length, 0);
});

test("dismissing the prompt drops the call, so a later Start captures nothing", async () => {
  const { $, click, calls } = await attestedPrompt();
  await click("dismiss");
  assert.strictEqual($("prompt").hidden, true);
  await click("start");
  assert.strictEqual(started(calls).length, 0);
});

test("Start sends the prompted app and the attested notice version, speech off unless ticked", async () => {
  const settings = { hive_url: "https://h.example", has_token: true, speech_device: "vmic" };
  const session = { app: "zoom" };
  const quiet = await attestedPrompt({ get_settings: settings, start_capture: session });
  await quiet.click("start");
  const [{ args }] = started(quiet.calls);
  assert.strictEqual(args.bundleId, "us.zoom.xos");
  assert.strictEqual(args.appName, "zoom");
  assert.strictEqual(args.consentVersion, "v1");
  assert.strictEqual(args.consentAttested, true);
  assert.strictEqual(args.speech, false);
  assert.strictEqual(quiet.$("live").hidden, false);
  assert.strictEqual(quiet.$("status").textContent, "Betty is listening to zoom.");

  const spoken = await attestedPrompt({ get_settings: settings, start_capture: session });
  spoken.$("speak").checked = true;
  await spoken.click("start");
  assert.strictEqual(started(spoken.calls)[0].args.speech, true);
});

test("speech stays off without a saved output device, even with the box ticked", async () => {
  const { $, click, calls } = await attestedPrompt({ start_capture: { app: "zoom" } });
  $("speak").checked = true;
  await click("start");
  assert.strictEqual(started(calls)[0].args.speech, false);
});

test("a refused start says why and leaves the prompt open to try again", async () => {
  const { $, click } = await attestedPrompt({ start_capture: new Error("hive refused") });
  await click("start");
  assert.strictEqual($("status").textContent, "hive refused");
  assert.strictEqual($("prompt").hidden, false);
  assert.strictEqual($("live").hidden, true);
  assert.strictEqual($("start").disabled, false);
});

test("Stop ends the capture and returns to idle", async () => {
  const { $, click, calls } = await loadWindow({ current_session: { app: "zoom" } });
  assert.strictEqual($("live").hidden, false);
  await click("stop");
  assert.ok(calls.some((c) => c.command === "stop_capture"));
  assert.strictEqual($("live").hidden, true);
  assert.strictEqual($("idle").hidden, false);
  assert.strictEqual($("status").textContent, "Stopped. Nothing more is sent to your hive.");
});

for (const event of ["meeting-ended", "session-stopped"]) {
  test(`${event} takes the window off the live view`, async () => {
    const { $, emit } = await loadWindow({ current_session: { app: "zoom" } });
    await emit(event);
    assert.strictEqual($("live").hidden, true);
    assert.strictEqual($("idle").hidden, false);
  });
}

test("another call starting during a capture does not replace the live view with a prompt", async () => {
  const { $, emit } = await loadWindow({ current_session: { app: "zoom" } });
  await emit("call-started", { bundle_id: "slack", app: "slack" });
  assert.strictEqual($("live").hidden, false);
  assert.strictEqual($("prompt").hidden, true);
});

test("a hive that cannot be reached shows the error and Settings, never the consent prompt", async () => {
  const { $, emit } = await loadWindow({ companion_info: new Error("hive unreachable") });
  await emit("call-started", { bundle_id: "us.zoom.xos", app: "zoom" });
  assert.strictEqual($("prompt").hidden, true);
  assert.strictEqual($("status").textContent, "hive unreachable");
  assert.strictEqual($("settings").hidden, false);
});

test("starting by hand asks for consent for the picked app, captures nothing by itself", async () => {
  const { $, click, calls } = await loadWindow();
  await click("manual-start");
  assert.strictEqual($("prompt").hidden, true, "nothing picked, nothing asked");

  $("apps").selectedOptions = [
    { value: "us.zoom.xos", dataset: { app: "zoom" }, textContent: "Zoom" },
  ];
  await click("manual-start");
  assert.strictEqual($("prompt").hidden, false);
  assert.strictEqual($("prompt-app").textContent, "Zoom is in a call.");
  assert.strictEqual(started(calls).length, 0);
});

test("Start is enabled only while the consent box is ticked", async () => {
  const { $, emit } = await loadWindow();
  await emit("call-started", { bundle_id: "us.zoom.xos", app: "zoom" });
  assert.strictEqual($("start").disabled, true);
  $("attest").checked = true;
  $("attest").on.change();
  assert.strictEqual($("start").disabled, false);
  $("attest").checked = false;
  $("attest").on.change();
  assert.strictEqual($("start").disabled, true);
});

test("Betty's replies are listed in the window, the spoken ones marked", async () => {
  const { $, emit } = await loadWindow({ current_session: { app: "zoom" } });
  const listed = [];
  $("replies").appendChild = (li) => listed.push(li.textContent);
  await emit("replies", [{ text: "Noted." }]);
  await emit("speech", "Yes, Friday.");
  assert.deepStrictEqual(listed, ["Noted.", "(spoken) Yes, Friday."]);
});
