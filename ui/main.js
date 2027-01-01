// The companion window. Everything that touches audio or the network runs in the Rust side;
// this file only shows state and asks for the person's decisions.
"use strict";

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const $ = (id) => document.getElementById(id);
let info = null;
let pending = null; // { bundle_id, app, name }
// Betty's listening chime: the samples come from the Rust side (tone.rs, the same chime as
// quorum's); this only plays them on the default output. Never into the call.
const INT16_FULL_SCALE = 32767;
let chime = null; // { ctx, buffer }
let speechDevice = ""; // the saved output device id for spoken replies; empty = none
// Seconds of this call's audio a network outage lost past the two-minute hold (#285): the lost
// span is sent to the hive as digital silence, and the record's gap notice below accumulates it.
let gapSeconds = 0;

function show(section) {
  for (const id of ["idle", "prompt", "live"]) $(id).hidden = id !== section;
}

function status(text) {
  $("status").textContent = text || "";
}

async function loadSettings() {
  const s = await invoke("get_settings");
  $("hive-url").value = s.hive_url;
  $("host-name").value = s.host_name;
  $("offer").checked = s.offer_on_call;
  $("chime").checked = s.listening_chime;
  $("noise-suppression").checked = s.noise_suppression;
  $("vad-threshold").value = s.vad_threshold;
  $("smart-turn").checked = s.smart_turn;
  $("transcribe-locally").checked = s.transcribe_locally;
  $("check-updates").checked = s.check_for_updates;
  // The menu-bar-only mode (#270) is an ordinary saved preference; the section stays hidden on
  // a platform this build does not offer the mode on, like Start at login on Windows.
  $("menubar-section").hidden = !s.menu_bar_supported;
  $("menu-bar-only").checked = s.menu_bar_only;
  speechDevice = s.speech_device || "";
  selectOutput(speechDevice);
  $("settings").hidden = Boolean(s.hive_url && s.has_token);
  // A settings file that cannot be read is its own answer, not a fresh install (#360): the
  // values above are the defaults and the file was left in place, and the token saved for the
  // old hive URL is still in the credential store — re-entering the same URL finds it again.
  $("settings-status").textContent = s.settings_error
    ? "Your settings could not be read: the settings file on this computer is damaged, so every setting is back at its default (the file itself was left in place). Re-enter your hive URL and save — the token saved for it is still in your system's credential store, and entering the same URL finds it again."
    : s.token_error
      ? "Cannot read your system's credential store; it may be locked. Unlock it (on Linux, a Secret Service provider such as GNOME Keyring) and restart the app."
      : s.has_token
        ? "Token saved in your system's credential store."
        : "No token saved yet.";
  // A Speech detection sensitivity outside 0..=1 runs clamped (#631): the note names the value
  // as set and the one in effect, so a hand-edited settings file never shows a value the filter
  // does not run at without saying so — the treatment the launch-time overrides got (#593).
  if (s.vad_threshold_note) {
    $("settings-status").textContent += ` ${s.vad_threshold_note}.`;
  }
  return s;
}

async function saveSettings() {
  const token = $("token").value;
  // An empty or unparseable field must not silently save 0 (#631): threshold 0 passes every
  // window as speech, so nothing is saved until the field holds a number. Number() over the
  // trimmed text, not parseFloat, so a comma decimal ("0,5", the typo #593 cites) is refused
  // instead of read as 0.
  const raw = $("vad-threshold").value.trim();
  const vadThreshold = Number(raw);
  if (raw === "" || !Number.isFinite(vadThreshold)) {
    $("settings-status").textContent =
      "Speech detection sensitivity must be a number from 0 to 1, for example 0.5; nothing was saved.";
    return;
  }
  try {
    const saved = await invoke("save_settings", {
      hiveUrl: $("hive-url").value,
      hostName: $("host-name").value,
      offerOnCall: $("offer").checked,
      listeningChime: $("chime").checked,
      noiseSuppression: $("noise-suppression").checked,
      vadThreshold: vadThreshold,
      smartTurn: $("smart-turn").checked,
      transcribeLocally: $("transcribe-locally").checked,
      checkForUpdates: $("check-updates").checked,
      menuBarOnly: $("menu-bar-only").checked,
      speechDevice: $("speech-device").value,
      token: token ? token : null,
    });
    $("token").value = "";
    info = null;
    await loadSettings();
    // A number outside 0..=1 is saved clamped, and the Rust side returns the note naming the
    // value as set and the one in effect (#631). It rides with "Saved." in the status line
    // because saving with a hive URL and token closes the Settings section, and stays in the
    // Settings status line for while the section is open.
    status(
      saved.vad_threshold_note
        ? `Saved. ${saved.vad_threshold_note}.`
        : "Saved.",
    );
    if (saved.vad_threshold_note) {
      $("settings-status").textContent += ` ${saved.vad_threshold_note}.`;
    }
  } catch (e) {
    status(String(e));
  }
}

// "Start at login" (#270) is the OS's own registration, read back from the Rust side; the
// section stays hidden on a platform this build cannot register on.
function applyStartAtLogin(s) {
  $("login-section").hidden = !s.supported;
  $("start-at-login").checked = s.enabled;
  $("start-at-login-status").textContent = s.needs_approval
    ? "macOS lists the companion as needing your approval: allow it in System Settings, General, Login Items, or it will not start at login."
    : "";
}

async function loadStartAtLogin() {
  try {
    applyStartAtLogin(await invoke("start_at_login"));
  } catch (e) {
    $("login-section").hidden = false;
    $("start-at-login-status").textContent = `Cannot read the login setting: ${e}`;
  }
}

async function setStartAtLogin() {
  const box = $("start-at-login");
  box.disabled = true;
  try {
    applyStartAtLogin(await invoke("set_start_at_login", { enabled: box.checked }));
  } catch (e) {
    box.checked = !box.checked;
    $("start-at-login-status").textContent = String(e);
  } finally {
    box.disabled = false;
  }
}

async function refreshApps() {
  try {
    const apps = await invoke("list_apps");
    const sel = $("apps");
    sel.textContent = "";
    for (const a of apps) {
      const opt = document.createElement("option");
      opt.value = a.bundle_id;
      opt.dataset.app = a.app;
      opt.textContent = `${a.name}${a.in_call ? " (in a call)" : ""}`;
      sel.appendChild(opt);
    }
    $("manual-start").disabled = apps.length === 0;
  } catch (e) {
    status(String(e));
  }
}

// Selects the saved device, keeping it listed even when the helper does not report it now
// (unplugged, or a helper without the outputs mode).
function selectOutput(id) {
  const sel = $("speech-device");
  if (id && ![...sel.options].some((o) => o.value === id)) {
    const opt = document.createElement("option");
    opt.value = id;
    opt.textContent = `${id} (not found now)`;
    sel.appendChild(opt);
  }
  sel.value = id;
}

async function refreshOutputs() {
  const sel = $("speech-device");
  let outputs = [];
  try {
    outputs = await invoke("list_outputs");
  } catch (e) {
    status(String(e));
  }
  const keep = sel.value || speechDevice;
  sel.textContent = "";
  const none = document.createElement("option");
  none.value = "";
  none.textContent = "Nobody (Betty only writes)";
  sel.appendChild(none);
  for (const o of outputs) {
    const opt = document.createElement("option");
    opt.value = o.id;
    opt.textContent = o.virtual ? `${o.name} (virtual)` : o.name;
    sel.appendChild(opt);
  }
  selectOutput(keep);
}

// "Test Betty's voice" (#176): plays the test clip into the device picked in Speak through,
// saved or not, so the person can check the meeting app's microphone meter before a call.
let testingSpeech = false;

async function testSpeech() {
  if (testingSpeech) return;
  const device = $("speech-device").value;
  if (!device) {
    $("test-speech-status").textContent = "Choose a device in Speak through first.";
    return;
  }
  testingSpeech = true;
  $("test-speech").disabled = true;
  $("test-speech-status").textContent = "Playing the test sound...";
  try {
    await invoke("test_speech", { device });
    $("test-speech-status").textContent =
      "Played. Did your meeting app's microphone meter move three times?";
  } catch (e) {
    $("test-speech-status").textContent = `The test sound did not play: ${e}`;
  } finally {
    testingSpeech = false;
    $("test-speech").disabled = false;
  }
}

// The transcription model's pre-download (#275, decided as its option A): Settings shows whether
// the local-transcription model is already on this computer and offers to fetch it ahead of a
// call, so the first call with "Transcribe on this computer" on does not start with minutes of
// downloading. The Rust side does the fetching (same SHA-256 check and resume as a capture
// start); this only shows the state and the progress.
let downloadingModel = false;

function applyModelStatus(status) {
  const button = $("download-model");
  const label = $("download-model-status");
  if (status.downloaded) {
    button.disabled = true;
    label.textContent = "The transcription model is already on this computer.";
  } else {
    button.disabled = false;
    label.textContent = `Not downloaded yet (about ${Math.round(status.total_bytes / 1_000_000)} MB).`;
  }
}

async function refreshModelStatus() {
  try {
    applyModelStatus(await invoke("parakeet_status"));
  } catch (e) {
    // The button simply stays as it is; the download itself reports its own failures.
  }
}

async function downloadModel() {
  if (downloadingModel) return;
  downloadingModel = true;
  $("download-model").disabled = true;
  $("download-model-status").textContent = "Downloading the transcription model...";
  try {
    const r = await invoke("download_parakeet");
    $("download-model-status").textContent =
      r.fetched_bytes > 0
        ? "Downloaded and verified. The first call with the setting on will not wait for it."
        : "The model was already on this computer and passed its SHA-256 check.";
  } catch (e) {
    $("download-model-status").textContent = `The download did not finish: ${e} Press again to resume.`;
    $("download-model").disabled = false;
  } finally {
    downloadingModel = false;
  }
}

// "Test connection" (#220): checks the hive pairing with the URL and token as entered in Settings
// (saved or not; an empty token field uses the saved one), by asking the hive the same
// GET /api/companion/info question a capture starts with, so a wrong URL or a refused token
// surfaces here instead of in the middle of a call.
let testingConnection = false;

async function testConnection() {
  if (testingConnection) return;
  testingConnection = true;
  $("test-connection").disabled = true;
  $("test-connection-status").textContent = "Asking your hive...";
  try {
    const token = $("token").value;
    const i = await invoke("test_connection", {
      hiveUrl: $("hive-url").value,
      token: token ? token : null,
    });
    $("test-connection-status").textContent =
      `Connected: consent notice ${i.consent_version}, ${i.sample_rate} Hz audio in chunks up to ${i.max_chunk_bytes} bytes.`;
  } catch (e) {
    $("test-connection-status").textContent = `The check failed: ${e}`;
  } finally {
    testingConnection = false;
    $("test-connection").disabled = false;
  }
}

// The per-meeting speech tick: off every time the prompt opens, never stored, and only usable
// with an output device chosen in Settings.
function resetSpeak() {
  const sel = $("speech-device");
  const opt = [...sel.options].find((o) => o.value === speechDevice);
  $("speak").checked = false;
  $("speak").disabled = !speechDevice;
  $("speak-device").textContent = speechDevice
    ? `Virtual microphone: ${opt ? opt.textContent : speechDevice}. Pick its microphone side in your meeting app.`
    : "No virtual microphone chosen. To let Betty speak, choose one under Settings, Betty's voice.";
}

async function ask(app) {
  try {
    info = info || (await invoke("companion_info"));
  } catch (e) {
    // The hive was not reached, or it was reached and cannot take this companion's audio
    // (#365); the command's error already says which, so it is shown as it is.
    status(String(e));
    $("settings").hidden = false;
    return;
  }
  pending = app;
  $("prompt-app").textContent = `${app.name || app.app} is in a call.`;
  $("consent-text").textContent = info.consent_text;
  $("attest").checked = false;
  resetSpeak();
  $("start").disabled = true;
  show("prompt");
}

// Creates the audio context during a click (a webview may only start audio after one) and loads
// the chime once. A failure only costs the chime.
function prepareChime() {
  try {
    if (!chime) {
      const Ctx = window.AudioContext || window.webkitAudioContext;
      if (!Ctx) return;
      chime = { ctx: new Ctx(), buffer: null };
      invoke("listening_tone")
        .then((t) => {
          const buffer = chime.ctx.createBuffer(1, t.samples.length, t.sample_rate);
          const data = buffer.getChannelData(0);
          t.samples.forEach((s, i) => (data[i] = s / INT16_FULL_SCALE));
          chime.buffer = buffer;
        })
        .catch(() => {});
    }
    if (chime.ctx.state === "suspended") chime.ctx.resume().catch(() => {});
  } catch (e) {
    chime = null;
  }
}

function playChime() {
  if (!chime || !chime.buffer) return;
  try {
    const src = chime.ctx.createBufferSource();
    src.buffer = chime.buffer;
    src.connect(chime.ctx.destination);
    src.start();
  } catch (e) {
    // The chime is a courtesy; never let it disturb the window.
  }
}

let starting = false;

async function start() {
  if (starting || !pending || !$("attest").checked) return;
  starting = true;
  prepareChime();
  $("start").disabled = true;
  try {
    const s = await invoke("start_capture", {
      bundleId: pending.bundle_id,
      appName: pending.app,
      title: $("title").value,
      consentVersion: info.consent_version,
      consentAttested: true,
      speech: Boolean(speechDevice) && $("speak").checked,
    });
    // The capture can end before the start returns (#444): the session is then already gone,
    // and the status line keeps the reason the stop gave.
    if (await invoke("current_session")) goLive(s);
    else show("idle");
  } catch (e) {
    status(String(e));
    $("start").disabled = false;
  } finally {
    starting = false;
  }
}

function goLive(session) {
  $("live-app").textContent = session.app;
  $("replies").textContent = "";
  gapSeconds = 0;
  $("record-gap").hidden = true;
  $("record-gap").textContent = "";
  // The listening state is the one signal a screen reader cannot see: the red indicator is
  // visual-only and the #live section's appearance (toggled with hidden) is announced
  // nowhere, while the chime is optional and plays only when Betty is about to answer. So
  // the moment it becomes true is spoken through the #status live region the window already
  // uses — the same region every stop path leaves its message in (#326).
  status(`Betty is listening to ${session.app}.`);
  show("live");
}

async function copyNotice() {
  if (!info) return;
  try {
    await navigator.clipboard.writeText(info.consent_text);
    status("Notice copied. Paste it into the meeting chat.");
  } catch (e) {
    status("Copy failed; select the notice text instead.");
  }
}

function addReplies(lines, spoken) {
  const list = $("replies");
  for (const l of lines) {
    const li = document.createElement("li");
    li.textContent = spoken ? `(spoken) ${l.text}` : l.text;
    list.appendChild(li);
  }
}

// "60 s" or "3 min 12 s": the span of audio this call's record lost to network outages (#285).
function gapSpan(seconds) {
  if (seconds < 90) return `${seconds} s`;
  const min = Math.floor(seconds / 60);
  const rest = seconds % 60;
  return rest ? `${min} min ${rest} s` : `${min} min`;
}

$("open-settings").addEventListener("click", () => ($("settings").hidden = !$("settings").hidden));
$("save-settings").addEventListener("click", saveSettings);
$("refresh-apps").addEventListener("click", refreshApps);
$("refresh-outputs").addEventListener("click", refreshOutputs);
$("test-speech").addEventListener("click", testSpeech);
$("test-connection").addEventListener("click", testConnection);
$("download-model").addEventListener("click", downloadModel);
$("start-at-login").addEventListener("change", setStartAtLogin);
$("manual-start").addEventListener("click", () => {
  const opt = $("apps").selectedOptions[0];
  if (opt) ask({ bundle_id: opt.value, app: opt.dataset.app, name: opt.textContent });
});
$("attest").addEventListener(
  "change",
  () => ($("start").disabled = starting || !$("attest").checked),
);
$("start").addEventListener("click", start);
$("dismiss").addEventListener("click", () => {
  pending = null;
  show("idle");
});
$("stop").addEventListener("click", async () => {
  await invoke("stop_capture");
  show("idle");
  status("Stopped. Nothing more is sent to your hive.");
});
$("copy-notice").addEventListener("click", copyNotice);
$("copy-notice-live").addEventListener("click", copyNotice);

listen("call-started", (e) => {
  if (!$("live").hidden) return;
  ask(e.payload);
});
listen("call-ended", (e) => {
  // Detection tracks apps separately: only the prompted app's call ending closes the prompt.
  if (!$("prompt").hidden && pending && pending.bundle_id === e.payload.bundle_id) show("idle");
});
listen("replies", (e) => addReplies(e.payload));
listen("speech", (e) => addReplies([{ text: String(e.payload) }], true));
listen("listening-tone", () => {
  prepareChime();
  playChime();
});
listen("meeting-ended", () => {
  show("idle");
  status("The meeting ended on your hive. Capture stopped.");
});
listen("session-stopped", () => show("idle"));
listen("capture-error", (e) => status(String(e.payload)));
listen("capture-warning", (e) => status(String(e.payload)));
// Audio a network outage lost past the two-minute hold is sent to the hive as digital silence,
// so the record's timeline stays true (#285); each payment adds its seconds to the one gap
// notice, which stays visible for the rest of the call instead of scrolling away.
listen("record-gap", (e) => {
  gapSeconds += Math.max(0, Number(e.payload) || 0);
  const gap = $("record-gap");
  gap.textContent = `This call's record has a gap of ${gapSpan(gapSeconds)}: audio lost while the hive could not be reached, sent as silence in its place.`;
  gap.hidden = false;
});
// The local-transcription model downloading (percent): at a capture start (first use) or from
// the Settings pre-download, which also mirrors the progress next to its button.
listen("parakeet-download", (e) => {
  status(`Downloading the transcription model... ${e.payload}%`);
  if (downloadingModel) {
    $("download-model-status").textContent = `Downloading the transcription model... ${e.payload}%`;
  }
});

// The startup update check: the Rust side asks GitHub for the latest release at most once per
// launch and honours the Settings toggle; this only shows the notice when one is newer. A
// failed or offline check shows nothing, by design.
async function checkUpdate() {
  let update;
  try {
    update = await invoke("check_update");
  } catch (e) {
    return;
  }
  if (!update) return;
  const link = document.createElement("a");
  link.href = update.url;
  link.textContent = `Quorum Companion ${update.version}`;
  link.target = "_blank";
  link.rel = "noopener";
  // The address is spelled out too: the app registers no opener or new-window handler, so a
  // webview may ignore a click on the link (#430).
  const address = document.createElement("code");
  address.textContent = update.url;
  const brew = document.createElement("code");
  brew.textContent = "brew upgrade --cask hivecommons/hive/quorum-companion";
  const notice = $("update-notice");
  notice.textContent = "";
  notice.append("A new version is available: ", link, ". Get it from the release page, ", address, ", or run ", brew, " if you installed with Homebrew.");
  notice.hidden = false;
}

(async () => {
  await loadSettings();
  await loadStartAtLogin();
  await refreshOutputs();
  await refreshApps();
  await refreshModelStatus();
  const s = await invoke("current_session");
  if (s) goLive(s);
  checkUpdate();
})();
