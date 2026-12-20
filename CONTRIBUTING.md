# Contributing to Quorum Companion

Every commit must carry a Developer Certificate of Origin sign-off (`git commit -s`), certifying you have the right to submit the change under the project license. See https://developercertificate.org/.

Open an issue before large changes. Keep pull requests focused, with tests for new behaviour. PR titles start with an emoji (`✨` feature, `🐛` fix, `📖` docs, `🌱` chore).

- The companion streams to hive's companion API; its contract lives in hive `src/docs/meetings.md` ("Desktop companion") and quorum `docs/contract.md` ("Companion audio"). A change to it changes those docs first.
- Consent is not optional: nothing may be captured or sent before the person confirmed the participants were told, and the "Betty is listening" indicator stays visible for the whole capture.
- Capture modules are per OS (`capture/macos`, `capture/windows`, `capture/linux`) and speak the same frame protocol on stdout (see `src-tauri/src/audio.rs`). They never touch the network. Code the Rust helpers share (PCM framing, the resampler, the stdout/stdin plumbing) lives in the platform-neutral `capture/common` crate (`quorum-capture-common`); the host's frame reader in `src-tauri/src/audio.rs` uses the crate too, for the channel bytes and the frame writer its tests use.
- No platform's bot detection is ever bypassed: the companion only reads audio from the person's own meeting app on their own computer.

Ask in the [Hive Commons Discord](https://hivecommons.dev/discord) if in doubt.

## Keeping the docs true

The hand-written docs are load-bearing: the Windows/Linux verification effort and every new contributor are sent to them. The strategy for keeping them aligned with the source (decided on [#169](https://github.com/hivecommons/quorum-companion/issues/169), after fourteen stale-docs issues in three weeks) is to verify the checkable claims in CI instead of reconciling them one by one. Three claims are guarded: the design.md "Parts" module map names every `src-tauri/src` file (a test in `src-tauri/src/main.rs`), and `scripts/ci/docs_claims.test.js` — which the Linux CI job runs on every PR and which needs only Node, no build — checks the macOS entitlements design.md names against `src-tauri/Entitlements.plist` and the Distribution section's release assets against `.github/workflows/release.yml`. When your change alters what those documents describe — a new source module, a changed entitlement, a renamed or added release asset — update the docs in the same PR; the PR template asks for it. Claims CI cannot check (procedures, rationale, decisions) are still reconciled by issue, as before.

## Building locally

The build scripts are the same ones CI runs, so a green local build matches CI. Every OS needs Node 22 and a stable Rust toolchain (`rustup`); the Tauri CLI is installed by `npm ci` from `package.json`. Run `npm ci` once at the repository root first.

- macOS (Apple silicon, 14.2 or later): Xcode command line tools for `swiftc`, then `scripts/build-macos.sh`.
- Windows (x64): Visual Studio Build Tools with the C++ workload and the WebView2 runtime, then `scripts/build-windows.sh` from Git Bash.
- Linux (x86_64): the system libraries below, then `scripts/build-linux.sh`.

  ```
  sudo apt-get install -y --no-install-recommends \
    build-essential pkg-config file patchelf libfuse2 xdg-utils \
    libwebkit2gtk-4.1-dev libayatana-appindicator3-dev librsvg2-dev libdbus-1-dev
  ```

Each script builds the per-OS capture helper into `src-tauri/binaries/`, stages smart-turn's ONNX Runtime library and model into `src-tauri/smart-turn/` (`scripts/fetch-smart-turn.sh`, pinned by SHA-256), generates the icons from `app-icon.png`, then runs `tauri build`. The app crate and the Rust capture helpers have unit tests: run `cargo test` in `src-tauri`, `capture/common`, `capture/windows` or `capture/linux`. The app crate's build and tests need the staged smart-turn files, so run `scripts/fetch-smart-turn.sh` once before `cargo test` in `src-tauri` if you have not run a build script. Testing a helper does not run the shared crate's tests, so run them in `capture/common` whenever you change it, and also run `cargo test` in `src-tauri`, since the app crate builds and tests against it too. CI runs `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings` before `cargo test` in each crate it tests, so run both in every crate you change before you push. The window script (`ui/main.js`, including the consent prompt) has its own test, which CI runs on every pull request and push: whenever you change `ui/main.js` or `ui/index.html`, run `node --test scripts/ci/ui_prompt.test.js` from the repository root. It needs only Node 22, no `npm ci` or build.

## Cargo.lock

Each Rust crate root (`src-tauri`, `capture/linux`, `capture/windows`) commits its own `Cargo.lock` so CI and release builds use pinned, reviewable dependency versions. `capture/common` is a path dependency of `src-tauri` and both helpers and has no lockfile of its own, so when its dependencies change, refresh all three lockfiles. Never add `Cargo.lock` to `.gitignore`. When you change a `Cargo.toml`, run `cargo generate-lockfile` or `cargo update -p <crate>` in that crate and commit the lockfile diff in the same pull request. `scripts/build-linux.sh` and `scripts/build-windows.sh` pass `--locked` when they build the capture helpers, so a drifted lockfile fails fast; the CI workflows pass `--locked` to `cargo clippy`, `cargo test` and `cargo build` as well.
