# Runbook: cutting a Quorum Companion release

A release is one tag push: pushing `vX.Y.Z` runs `.github/workflows/release.yml`,
which builds every platform and publishes the GitHub release with a single
`SHA256SUMS`. Everything before the tag is preparation, everything after it is
checking and telling people; this runbook walks the whole path. Rolling a bad
release back is [release-rollback.md](release-rollback.md) — the rules there
(never delete an older release, never re-upload under an existing tag, never
move a published tag) apply from the moment the tag is pushed.

## Before you cut

1. **The dogfood report of the cycle exists.** At least one real-call report
   per release cycle is the gate for cutting the release that ships the
   off-by-default features (decided on
   [#177](https://github.com/hivecommons/quorum-companion/issues/177); see
   [docs/design.md](../docs/design.md), "Real-usage signal (dogfood loop)").
   Every cycle's session has its own tracked item, opened with an owner and a
   target date as the first act of the cycle — the pattern
   [#193](https://github.com/hivecommons/quorum-companion/issues/193) set for
   cycle 1 on
   [#194](https://github.com/hivecommons/quorum-companion/issues/194), and
   decided for every later cycle on
   [#237](https://github.com/hivecommons/quorum-companion/issues/237) — so
   this check is: the item for this cycle exists and its report is filed. If
   no item exists, the cycle was never opened: open one (see
   [Open the next cycle's dogfood session](#open-the-next-cycles-dogfood-session))
   rather than judging the gate on a session nobody scheduled. The report is a
   gate, not the quality bar: the feature decisions (smart-turn
   [#148](https://github.com/hivecommons/quorum-companion/issues/148), barge-in
   [#154](https://github.com/hivecommons/quorum-companion/issues/154)) are
   judged on their own evidence and their toggles can stay off.
2. **The signing identity is in place.** All three `MACOS_SIGNING_*` secrets,
   or a deliberate decision to ship ad-hoc — never a partial setup: the
   workflow fails a tag build that has only some of them. An ad-hoc release
   means every macOS updater may be asked again for Microphone and Screen &
   System Audio Recording, which is the experience the stable identity exists
   to avoid (see [macos-signing.md](macos-signing.md); the decision is
   recorded on
   [#153](https://github.com/hivecommons/quorum-companion/issues/153)). Set
   the secrets before tagging, not after.
3. **Nothing is half-landed.** Everything under "Unreleased" in
   [CHANGELOG.md](../CHANGELOG.md) ships in this release, so anything that
   should ride it is merged before the bump retitles the section.

## Bump the version

One pull request, the pattern of the 0.2.0 bump plus the lockfiles, which were
committed after it:

- Retitle `## Unreleased` to `## X.Y.Z` in [CHANGELOG.md](../CHANGELOG.md).
- Bump the version in `package.json`, `package-lock.json` (both `version`
  fields), `src-tauri/tauri.conf.json`, `src-tauri/Cargo.toml`,
  `capture/common/Cargo.toml`, `capture/linux/Cargo.toml` and
  `capture/windows/Cargo.toml`.
- Refresh the three committed lockfiles — `src-tauri/Cargo.lock`,
  `capture/linux/Cargo.lock`, `capture/windows/Cargo.lock` — so they record
  the new version, the way [CONTRIBUTING.md](../CONTRIBUTING.md) asks for any
  manifest change (`cargo update -p <crate>` or `cargo generate-lockfile` in
  the crate root, lockfile diff committed in the same pull request). CI and
  the release build scripts run cargo with `--locked`, so a lockfile that
  still records the old version fails the bump pull request's checks.
  `capture/common` has no lockfile of its own; its consumers' lockfiles pin
  it, and the platform-specific tauri conf files carry no version.
- To exercise the Windows and Linux packaging before tagging, run the release
  workflow by hand on the branch (Actions, release, Run workflow): it
  publishes nothing.

## Tag

Tag the bump pull request's merge commit and push the tag:

```sh
git tag vX.Y.Z <merge-commit> && git push origin vX.Y.Z
```

- Every platform job refuses a tag that does not match the version in
  `src-tauri/tauri.conf.json`.
- The macOS job gates publishing: when it succeeds the release goes out, with
  the Windows and Linux assets attached only if their builds succeeded too.
- The release notes say which macOS signature shipped (stable self-signed
  certificate or ad-hoc) — the workflow writes that sentence itself.

## Check the release

- The signing identity, its designated requirement and what the run printed:
  [macos-signing.md](macos-signing.md), "Verify on the next release".
- `gh release view vX.Y.Z --repo hivecommons/quorum-companion`: the notes, the
  assets, and `SHA256SUMS` covering every attached file.

## Update the Homebrew cask

The cask pins one release, so `brew install --cask
hivecommons/hive/quorum-companion` keeps serving the old version until it is
bumped. Open a pull request in `hivecommons/homebrew-hive` changing, together:

- the `version` in `Casks/quorum-companion.rb`,
- its `sha256`, which is the `QuorumCompanion-X.Y.Z-macos-arm64.zip` line of
  the release's `SHA256SUMS`, and
- the caveats, if the signing state changed: they say "ad-hoc signed" while
  that is true, and must say signed with the project's stable self-signed
  certificate (still not notarized; Open Anyway once per install) when it is
  not.

Check with `brew info --cask hivecommons/hive/quorum-companion`.

## Say which release is current

These name the current release or call fixes unreleased, so they go stale the
moment the tag is pushed. Update them in one pull request right after:

- [README.md](../README.md), the "Unreleased features" paragraph,
- [docs/verify-macos.md](../docs/verify-macos.md),
  [docs/verify-windows.md](../docs/verify-windows.md),
  [docs/verify-linux.md](../docs/verify-linux.md) and
  [docs/verify-toggles.md](../docs/verify-toggles.md), the Setup lines saying
  which features are in the current release,
- [runbooks/capture-not-streaming.md](capture-not-streaming.md), which names
  the current release,
- [docs/design.md](../docs/design.md), "Updates", which cites fixes as under
  "Unreleased" in the changelog while they are.

## Open the next cycle's dogfood session

Cutting this release starts the next cycle, and that cycle's first act is
scheduling its dogfood session — without it, the release gate above waits on a
report nothing produces, which is the state
[#193](https://github.com/hivecommons/quorum-companion/issues/193) diagnosed
for the first session (a commitment no issue said who runs or when) and
[#237](https://github.com/hivecommons/quorum-companion/issues/237) ended for
every later cycle. Open a tracked item in
[#194](https://github.com/hivecommons/quorum-companion/issues/194)'s pattern —
or claim it, if a maintainer or community member already opened one — with:

- **What it is**: this cycle's consented real call(s) on a current-`main`
  macOS build, run through [Verify on macOS](../docs/verify-macos.md) and
  filed through the platform-verification form as a dogfood report;
- **An owner**, the person running the calls, who can hand the item over by
  re-assigning it;
- **A target date** inside the cycle, proposed when the item is opened and
  moved by editing it.

Cycle 1's item ([#194](https://github.com/hivecommons/quorum-companion/issues/194))
also records the shared fixture, the resource-envelope stretches and the
overlap evidence, because one call served them all; a later cycle's item
needs only the call and its report, unless a waiting decision asks for the
fixture again. The loop stops being the only signal when the first outside
platform-verification report lands (see
[docs/design.md](../docs/design.md), "Real-usage signal (dogfood loop)") —
until then, this step runs every cycle.
