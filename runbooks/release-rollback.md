# Runbook: rolling back a bad Quorum Companion release

Pushing a `v*` tag runs `.github/workflows/release.yml`, which builds macOS,
Windows and Linux assets and publishes one GitHub release with a single
`SHA256SUMS`. The macOS job alone gates publishing, so a release can go out
with Windows or Linux assets missing. The Homebrew cask in
`hivecommons/homebrew-hive` (`Casks/quorum-companion.rb`) pins the macOS
`.zip` of one release by URL and `sha256`.

There is no in-app updater: an installed copy only changes when a person
reinstalls. A rollback therefore means stopping new installs of the bad
version and telling people how to go back, then fixing forward.

Installed copies do learn that a new version exists: once per launch, with
"Check for updates when the app starts" on (it is on by default and can be
turned off in Settings), the app asks GitHub's `releases/latest` for the
newest release and shows a notice linking it (see "Updates" in
`docs/design.md`). It installs nothing. Containment therefore reaches
installed copies through that check: `releases/latest` skips pre-releases,
so the demote step below also stops the notice from offering the bad
version. People who turned the check off are reached only by release notes,
the issue tracker and the hive.

## Rules

- **Never delete an older release or its assets.** The cask rollback in
  homebrew-hive (`runbooks/rollback.md` there) restores the previous
  `version`/`sha256` and needs that archive to still be served.
- **Never re-upload assets under an existing tag.** A rebuilt archive has a
  different checksum, so the cask's pinned `sha256` stops matching and
  `brew install` fails. Re-running the workflow for an existing tag also
  fails, because `gh release create` refuses a tag that already has a release.
- **Never move or reuse a published tag.** Fix forward with a new patch version.

## Detect

- The issue the release workflow's completeness check opens when a published
  release is missing an asset: after `gh release create`, the publish job
  asserts the release carries every expected asset and a `SHA256SUMS` line
  for each attached file, and names any gap in an issue
  ([#329](https://github.com/hivecommons/quorum-companion/issues/329)).
- A report on this repository, on the hive, or on homebrew-hive naming the
  new version.
- Check what shipped and which assets are attached:

  ```sh
  gh release view vX.Y.Z --repo hivecommons/quorum-companion
  gh release download vX.Y.Z --repo hivecommons/quorum-companion -p SHA256SUMS -O -
  ```

- A missing Windows or Linux asset is not by itself a bad release: those jobs
  are allowed to fail (see the `publish` job). Treat it as a bad release only
  when an attached asset is broken.

## Contain

1. Demote the bad release so the README's Releases link, the cask's
   `livecheck` (`strategy :github_latest`) and the app's update check (it
   asks `releases/latest`) no longer point at it, and mark the
   last good release as Latest:

   ```sh
   gh release edit vX.Y.Z --repo hivecommons/quorum-companion --prerelease \
     --notes "Do not install: <one-line description>. Use vA.B.C instead."
   gh release edit vA.B.C --repo hivecommons/quorum-companion --latest
   ```

   This keeps the assets downloadable, so the `SHA256SUMS` and any pinned
   checksum stay valid. Delete the bad release only if an asset is unsafe to
   serve (for example, it leaks a secret); if you do, keep its tag so the
   version number is never reused.

2. If the cask in homebrew-hive was already bumped to the bad version, open an
   issue there and follow its `runbooks/rollback.md` ("Rolling back
   `quorum-companion`"): it reverts the cask to the last good `version` and
   `sha256`.

3. If only the Windows or Linux asset is broken, demote nothing on macOS's
   behalf: say in the release notes which asset not to use, and leave the
   cask alone.

## Downgrade an installed copy

Settings (hive URL, companion token in the system keyring) are kept across a
reinstall of the same app identifier, so a downgrade does not need a new token.
If the bad release changed the settings format, check that the older version
still reads it before telling people to downgrade. An app that instead opens
with every setting empty did not lose them to the reinstall: the settings file
was damaged (a crash or power loss mid-save on a build before
[#360](https://github.com/hivecommons/quorum-companion/issues/360) could do
it), and [capture-not-streaming.md](capture-not-streaming.md) ("Settings
lost") covers recovering it — including the token, which survives in the
keyring under the old hive URL's account.

Before replacing the app, on the bad version:

- **Quit it.** With **Live in the menu bar** on (macOS), closing the window
  only hides it: use **Quit** in the menu-bar dot's menu.
- **Turn off "Start the companion when I log in"** and turn it on again after
  the downgrade if the older version has it. The setting is an OS
  registration, not something in the settings file — on macOS an update in
  place keeps the login item (only deleting the app removes it, so replacing
  **Quorum Companion** in Applications as below leaves it registered), the
  `.msi` uninstall removes the Windows Run entry, and the Linux entry and the
  Windows portable-`.zip` entry survive the reinstall — and v0.3.0 and
  earlier have no toggle for it.

If the bad version cannot open, remove the registration by hand:

- macOS: **System Settings, General, Login Items**.
- Windows: disable **Quorum Companion** in Task Manager's Startup list.
- Linux: delete `~/.config/autostart/dev.hivecommons.quorum-companion.desktop`
  (under `$XDG_CONFIG_HOME` when set). Removing or downgrading the package
  leaves the file, and an AppImage entry keeps starting the bad file while
  that file exists.

Then install the older version:

- **macOS (Homebrew):** after the cask revert lands, `brew update` then
  `brew reinstall --cask hivecommons/hive/quorum-companion` (`brew upgrade`
  does not downgrade).
- **macOS (manual):** download the last good `.dmg` or `.zip` from Releases
  and replace **Quorum Companion** in Applications.
- **Windows:** uninstall Quorum Companion from **Settings, Apps**, then run the
  last good `.msi` (an MSI does not install over a newer version), or unzip the
  last good portable `.zip`.
- **Linux:** `sudo apt install --allow-downgrades ./QuorumCompanion-A.B.C-linux-x64.deb`,
  or run the last good AppImage.

On macOS the app is ad-hoc signed unless the release was signed with the
stable identity, so after a downgrade macOS may ask again for Open Anyway and
for Screen & System Audio Recording (see the README, "After an update"). This is
expected and not part of the fault.

## Fix forward

1. Fix the regression on a branch with a test, as `CONTRIBUTING.md` asks, and
   add a line to `CHANGELOG.md` under "Unreleased".
2. Bump `version` in `src-tauri/tauri.conf.json` to the next patch. The
   release jobs refuse a tag that does not match it.
3. After the PR merges, tag the merge commit `vX.Y.Z+1` and push the tag.
   To check the Windows and Linux packaging before tagging, run the release
   workflow by hand (Actions, release, Run workflow): it publishes nothing.
   A regression in a *security patch* fixes forward the way a security fix
   ships: another patch cut from the last release tag with the fix
   cherry-picked onto it, never from `main`'s tip — see
   [release-cut.md](release-cut.md), "Cut a security patch".
4. Ask homebrew-hive to bump the cask's `version` and `sha256` together to the
   new release.

The bump-and-tag steps here are the procedure every scheduled release follows;
[release-cut.md](release-cut.md) has it in full, including every file a
version bump touches (the committed lockfiles among them) and the checks
between the tag and the cask.

## After

- `gh release view --repo hivecommons/quorum-companion` (no tag) shows the
  fixed release as Latest, and the bad release is still marked pre-release.
- The update notice no longer offers the bad release — the containment step
  above, confirmed where it matters, the notice being the only channel that
  reaches installed copies ([#330](https://github.com/hivecommons/quorum-companion/issues/330)).
  Check the API answer first, so a silent check failure is not misread as
  containment:

  ```sh
  gh api repos/hivecommons/quorum-companion/releases/latest --jq .tag_name
  ```

  prints `vA.B.C`. Then launch an installed copy that has the check (any
  release since it ships; a v0.2.0 copy predates it and shows no notice
  whatever the API says): one running the bad version shows no notice (the
  last good release is not newer than it), and one older than vA.B.C offers
  vA.B.C. A notice still offering the bad version while the API answers
  `vA.B.C` means the check itself is broken — file it: this runbook's
  containment lever has failed, and the release notes, the issue tracker and
  the hive are the channels that remain.
- `brew info --cask hivecommons/hive/quorum-companion` shows the version you
  expect.
- Record what happened and which steps you used in the issue or PR that
  tracked the fix.
