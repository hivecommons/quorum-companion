# Contributing to Quorum Companion

Every commit must carry a Developer Certificate of Origin sign-off (`git commit -s`), certifying you have the right to submit the change under the project license. See https://developercertificate.org/.

Open an issue before large changes. Keep pull requests focused, with tests for new behaviour. PR titles start with an emoji (`✨` feature, `🐛` fix, `📖` docs, `🌱` chore).

- The companion streams to hive's companion API; its contract lives in hive `src/docs/meetings.md` ("Desktop companion") and quorum `docs/contract.md` ("Companion audio"). A change to it changes those docs first.
- Consent is not optional: nothing may be captured or sent before the person confirmed the participants were told, and the "Betty is listening" indicator stays visible for the whole capture.
- Capture modules are per OS (`capture/macos`, `capture/windows`, `capture/linux`) and speak the same frame protocol on stdout (see `src-tauri/src/audio.rs`). They never touch the network. Code the Rust helpers share (PCM framing, the resampler, the stdout/stdin plumbing) lives in the platform-neutral `capture/common` crate (`quorum-capture-common`); the host's frame reader in `src-tauri/src/audio.rs` uses the crate too, for the channel bytes and the frame writer its tests use.
- No platform's bot detection is ever bypassed: the companion only reads audio from the person's own meeting app on their own computer.

Ask in the [Hive Commons Discord](https://hivecommons.dev/discord) if in doubt — but never for anything security-sensitive: report vulnerabilities privately as [SECURITY.md](SECURITY.md) describes, not in a public issue, PR or the Discord.

## Keeping the docs true

The hand-written docs are load-bearing: the Windows/Linux verification effort and every new contributor are sent to them. The strategy for keeping them aligned with the source (decided on [#169](https://github.com/hivecommons/quorum-companion/issues/169), after fourteen stale-docs issues in three weeks) is to verify the checkable claims in CI instead of reconciling them one by one. The checkable claims are guarded: the design.md "Parts" module map names every `src-tauri/src` file (a test in `src-tauri/src/main.rs`), and `scripts/ci/docs_claims.test.js` — which the Linux CI job runs on every PR and which needs only Node, no build — checks the macOS entitlements design.md names against `src-tauri/Entitlements.plist`, the Distribution section's release assets against `.github/workflows/release.yml`, NOTICE's Parakeet model entry against the SHA-256 pins in `src-tauri/src/parakeet/engine.rs`, NOTICE's smart-turn entry against the `src-tauri/src` files that call the module (a "dormant" claim fails while they do), the README's "Supported meeting apps" table against the three capture tables (`capture/macos/main.swift`, `capture/windows/src/apps.rs`, `capture/linux/src/apps.rs`), CONTRIBUTING's Rust toolchain line against the `rust-version` fields in the four `Cargo.toml` files, that release.yml's macos job also runs on a hand dispatch of the release workflow (so the `release-macos` artifact a dry run builds — the one `docs/verify-macos.md` and the README's unreleased-features note send a verifier of unreleased features to — exists, and the README's Building section and `runbooks/macos-signing.md` may not claim otherwise in prose), and that `runbooks/release-cut.md`'s version-bump list names exactly the version-bearing files in the tree. When your change alters what those documents describe — a new source module, a changed entitlement, a renamed or added release asset, a meeting app added to a capture table, a raised `rust-version`, a crate or lockfile added to the tree — update the docs in the same PR; the PR template asks for it. Claims CI cannot check (procedures, rationale, decisions) are still reconciled by issue, as before.

## Building locally

The build scripts are the same ones CI runs, so a green local build matches CI. Every OS needs Node 22 and a stable Rust toolchain (`rustup`): Rust 1.92 or later for the app crate (`src-tauri`, which every platform's build script builds) and Rust 1.80 or later for the capture helpers (`capture/`) — the `rust-version` fields the four `Cargo.toml` files declare, which Cargo checks itself, so an older toolchain stops at its version error rather than mid-build. The Tauri CLI is installed by `npm ci` from `package.json`. Run `npm ci` once at the repository root first.

- macOS (Apple silicon, 14.2 or later): Xcode command line tools for `swiftc`, then `scripts/build-macos.sh`.
- Windows (x64): Visual Studio Build Tools with the C++ workload and the WebView2 runtime, then `scripts/build-windows.sh` from Git Bash.
- Linux (x86_64): the system libraries below, then `scripts/build-linux.sh`.

  ```
  sudo apt-get install -y --no-install-recommends \
    build-essential pkg-config file patchelf libfuse2 xdg-utils \
    libwebkit2gtk-4.1-dev libayatana-appindicator3-dev librsvg2-dev libdbus-1-dev
  ```

Each script builds the per-OS capture helper into `src-tauri/binaries/`, stages smart-turn's ONNX Runtime library and model into `src-tauri/smart-turn/` (`scripts/fetch-smart-turn.sh`, pinned by SHA-256), generates the icons from `app-icon.png`, then runs `tauri build`. The app crate and the Rust capture helpers have unit tests: run `cargo test` in `src-tauri`, `capture/common`, `capture/windows` or `capture/linux`. The app crate's build and tests need the staged smart-turn files, so run `scripts/fetch-smart-turn.sh` once before `cargo test` in `src-tauri` if you have not run a build script. Testing a helper does not run the shared crate's tests, so run them in `capture/common` whenever you change it, and also run `cargo test` in `src-tauri`, since the app crate builds and tests against it too. CI runs `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings` before `cargo test` in each crate it tests, so run both in every crate you change before you push. The window script (`ui/main.js`, including the consent prompt) has its own test, which CI runs on every pull request and push: whenever you change `ui/main.js` or `ui/index.html`, run `node --test scripts/ci/ui_prompt.test.js` from the repository root. It needs only Node 22, no `npm ci` or build.

CI also runs three checks on every pull request that the list above does not name: a Linux and a Windows capture smoke test, and the smart-turn self-test. A green `cargo test` and `node --test` run does not cover them, so a pull request can pass every check named so far and still be red on one of these.

The Linux capture smoke test (`ci-linux.yml`, jobs `capture smoke (ubuntu-22.04)` and `capture smoke (ubuntu-24.04)` — one per PipeWire generation, 0.3.48 on 22.04 for the `parec` fallback and 1.x on 24.04) builds only the helper and runs it against a live headless audio graph the script starts itself: PipeWire, WirePlumber and pipewire-pulse around a null sink, so no sound card and no meeting app are needed. The two tones are played by copies of `pacat` renamed `zoom` and `slack`, which is how PipeWire tags them as meeting apps. Driven by `scripts/ci/linux_capture_smoke.py` (frame parsing shared with the Windows script through `scripts/ci/capture_frames.py`), it checks that `list` shows both players, that `capture` of each delivers its own tone and not the other's, that the helper exits by itself when the app goes away, that recording works through `pw-record` and, with `pw-record` removed from `PATH`, through the `parec` fallback, and that `detect` reports `call_started` then `call_ended`. It needs `pipewire pipewire-pulse wireplumber pipewire-bin pulseaudio-utils dbus` and `python3`, and it must run inside a D-Bus session:

  ```
  cargo build --locked --release --manifest-path capture/linux/Cargo.toml
  dbus-run-session -- scripts/ci/linux-capture-smoke.sh capture/linux/target/release/quorum-capture
  ```

The Windows capture smoke test (`ci.yml`, Windows job, step "Capture smoke test") plays the same two tones from processes named `zoom.exe` and `slack.exe` and captures them with WASAPI process loopback. Its mode argument comes from a probe for an audio render endpoint: `audio` needs a sound device and runs the real capture; `degraded` (hosted runners usually have no sound device) checks `list` against a real process snapshot plus the argument, not-running and no-endpoint error paths, and that `capture` fails with a specific error instead of crashing. With the helper built (`scripts/build-windows.sh`, or `cargo build --locked --release` in `capture/windows`), run from the repository root `python scripts/ci/windows_capture_smoke.py capture/windows/target/x86_64-pc-windows-msvc/release/quorum-capture.exe audio`, or `degraded` on a machine without a sound device.

Every platform job also runs the smart-turn self-test: it installs or unpacks the bundle the job just built (the `.app` on macOS, the `.msi` on Windows, the `.deb` and AppImage on Linux) and runs the app with `--smart-turn-selftest`, which loads the bundled ONNX Runtime library and smart-turn model (staged by `scripts/fetch-smart-turn.sh`) and scores one input through them. After a build script you can run the same flag on the app binary inside the bundle it produced.

### Running the app locally

The build scripts above produce installers; to see a change running you do not need one. `tauri dev` builds the app from the working tree, opens the real window and keeps watching while it runs. It needs the same staged files the app crate's build needs (`npm ci` and the platform prerequisites above), so either run your platform's build script once — it stages all of them — or stage them by hand:

- the capture helper, copied to `src-tauri/binaries/quorum-capture-<target-triple>` with the target triple in its name (`aarch64-apple-darwin` on Apple silicon, `x86_64-pc-windows-msvc`, `x86_64-unknown-linux-gnu`). Build it as the build script does: on macOS `swiftc -O -swift-version 5 -target arm64-apple-macos14.2 capture/macos/main.swift -o src-tauri/binaries/quorum-capture-aarch64-apple-darwin`; on Windows or Linux `cargo build --locked --release --manifest-path capture/windows/Cargo.toml --target <target-triple>` (or `capture/linux`), then copy `capture/<os>/target/<target-triple>/release/quorum-capture` there with the triple appended (and `.exe` on Windows). The `--release` and `--target` flags matter: a plain `cargo build` writes to `target/debug`, and without `--target` the output lands in `target/release`, not `target/<target-triple>/release`.
- the smart-turn files: `scripts/fetch-smart-turn.sh` (the app crate does not build without them).
- on Windows, the icons: `npx tauri icon app-icon.png --output src-tauri/icons` — the build embeds `icons/icon.ico` in the executable. macOS and Linux need the icons only when you bundle.

Then start the loop from the repository root:

  ```
  npm run tauri dev
  ```

Save a file in `ui/` (the window, the consent prompt, Settings) and the window reloads with your change, no rebuild. Save a Rust file in `src-tauri` or `capture/common` and the app rebuilds and restarts. The capture helpers are separate binaries staged into the app at build time: after changing one, rebuild it and re-copy it into `src-tauri/binaries/` as above, and the loop restarts with the new copy (or restart `npm run tauri dev` yourself). A dev run loads smart-turn from the same staged files, so its Settings toggle behaves as in a bundle.

What a running app needs is unchanged: the consent prompt appears only when a meeting app starts using the microphone, and the hive URL and companion token go into Settings first (README, "First launch"). On macOS a dev build is unsigned and is rebuilt on every Rust change, so macOS may re-ask for Microphone and Screen & System Audio Recording after a rebuild — the same known behaviour as a fresh ad-hoc signature on each bundle build, with the same `tccutil` remedy (README, "After an update").

## Cargo.lock

Each Rust crate root (`src-tauri`, `capture/linux`, `capture/windows`) commits its own `Cargo.lock` so CI and release builds use pinned, reviewable dependency versions. `capture/common` is a path dependency of `src-tauri` and both helpers and has no lockfile of its own, so when its dependencies change, refresh all three lockfiles. Never add `Cargo.lock` to `.gitignore`. When you change a `Cargo.toml`, run `cargo generate-lockfile` or `cargo update -p <crate>` in that crate and commit the lockfile diff in the same pull request. `scripts/build-linux.sh` and `scripts/build-windows.sh` pass `--locked` when they build the capture helpers, so a drifted lockfile fails fast; the CI workflows pass `--locked` to `cargo clippy`, `cargo test` and `cargo build` as well.
