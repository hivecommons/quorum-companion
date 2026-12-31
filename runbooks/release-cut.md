# Runbook: cutting a Quorum Companion release

A release is one tag push: pushing `vX.Y.Z` runs `.github/workflows/release.yml`,
which builds every platform and publishes the GitHub release with a single
`SHA256SUMS`. Everything before the tag is preparation, everything after it is
checking and telling people; this runbook walks the whole path. Rolling a bad
release back is [release-rollback.md](release-rollback.md) — the rules there
(never delete an older release, never re-upload under an existing tag, never
move a published tag) apply from the moment the tag is pushed.

Between cuts, the packaging path rehearses itself: the release workflow
dry-runs on a weekly schedule (Mondays, `.github/workflows/release.yml`'s
`schedule` trigger, [#372](https://github.com/hivecommons/quorum-companion/issues/372)),
building all three platforms from `main` on the runners and toolchains of the
day and publishing nothing — only a tag push reaches the publish job, so a
scheduled run is a dry run like a hand-dispatched one. `ci.yml` and
`ci-linux.yml` carry the same weekly trigger for the per-PR build checks. The
rehearsal is what the security-patch path below leans on: a patch is cut from
an old release tag but built by this same workflow on today's runners, and
runner retirement, toolchain drift or a dead pinned download
([#370](https://github.com/hivecommons/quorum-companion/issues/370)) then
surfaces as a red scheduled run on `main` — weeks before it could block an
emergency patch — rather than as a blocked release. A red scheduled run is a
signal between cuts that becomes a gate at the cut: between cuts, fix it
before the next one; at a cut, step 5 of the "Before you cut" list below
holds the tag until it is fixed.

## Before you cut

1. **The dogfood report of the cycle exists.** At least one real-call report
   per release cycle is the gate for cutting the release that ships the
   off-by-default features (decided on
   [#177](https://github.com/hivecommons/quorum-companion/issues/177); see
   [docs/design.md](../docs/design.md), "Real-usage signal (dogfood loop)")
   — and, decided on
   [#311](https://github.com/hivecommons/quorum-companion/issues/311) (its
   option A), for cutting every release, not only that one: one train, so
   the default-on fixes under "Unreleased" — the mid-call outage hold, the
   echo suppression, **Test connection**, the startup update check that
   would deliver them — wait on the cycle's dogfood report with the
   toggles rather than riding ahead of it. The posture is deliberate, not a default the
   runbook drifted into: the installed base is unmeasured and plausibly
   empty ([#177](https://github.com/hivecommons/quorum-companion/issues/177)'s
   own finding — zero outside reports, no telemetry), so nothing is being
   stranded that is known to exist, while the gate's session is scheduled
   and owned; and shipping the fixes ahead of the gate would mean keeping
   the security patch's branch-and-cherry-pick machinery true for a user
   set that may not exist. The event that reopens it is the same one the
   security-patch section names for its cost calculus: the first outside
   report ([#247](https://github.com/hivecommons/quorum-companion/issues/247))
   — an installed base large enough that holding fixes strands someone
   measurable — whose revisit edits this gate's posture, not the gate's
   existence. Every cycle's session has its own tracked item, opened with an owner and a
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
   v0.3.0 was cut without the report, by the owner's one-time decision
   recorded on [#153](https://github.com/hivecommons/quorum-companion/issues/153)
   (2026-12-23); this gate holds the release after v0.3.0, and the report it
   waits on is still the one tracked on
   [#194](https://github.com/hivecommons/quorum-companion/issues/194). The one standing exception is a
   security patch — [Cut a security patch](#cut-a-security-patch) below waives this gate
   and records the waiver on the release.
2. **The signing identity is in place.** All three `MACOS_SIGNING_*` secrets,
   or a deliberate decision to ship ad-hoc — never a partial setup: the
   workflow fails a tag build that has only some of them. An ad-hoc release
   means every macOS updater may be asked again for Microphone and Screen &
   System Audio Recording, which is the experience the stable identity exists
   to avoid (see [macos-signing.md](macos-signing.md); the decision is
   recorded on
   [#153](https://github.com/hivecommons/quorum-companion/issues/153)). Set
   the secrets before tagging, not after. v0.3.0 is such a deliberate ad-hoc
   release (the owner's decision on #153, 2026-12-23). The decision covers that
   release only: the release after v0.3.0 waits for the self-signed identity.
3. **Nothing is half-landed.** Everything under "Unreleased" in
   [CHANGELOG.md](../CHANGELOG.md) ships in this release, so anything that
   should ride it is merged before the bump retitles the section. A security
   patch holds this gate narrowed to its cherry-picked fix —
   [Cut a security patch](#cut-a-security-patch) below.
4. **Every hive-coupled feature the release ships is servable by a named
   released hive and quorum, or is named in the release notes as not yet
   usable through released hives.** The README's
   [Hive compatibility](../README.md#hive-compatibility) table is the lookup:
   each row names the first hive release (and quorum setting) its feature
   needs, or says no release serves it yet. A row in that second state is the
   half-landed case above spread across repositories: the companion ships its
   side while no hive release serves the other — through every released hive
   the feature degrades, as local transcription's toggle did before hive
   v6.363.0, each segment being refused with a warning, the meeting getting
   nothing from that person, on the path chosen for privacy, where no audio
   is uploaded as a fallback. Shipping such a feature is allowed
   only openly: the release notes must say it is not yet usable through
   released hives — the hive-coupled features sentence the workflow's notes
   template carries (`.github/workflows/release.yml`) must be true at the tag,
   not stale. A prerequisite no release serves yet is tracked dormant, the
   [#247](https://github.com/hivecommons/quorum-companion/issues/247) pattern,
   until the event it waits for fires. No row is in that state today. Local
   transcription's tracker,
   [#281](https://github.com/hivecommons/quorum-companion/issues/281)
   (decided on
   [#278](https://github.com/hivecommons/quorum-companion/issues/278), its
   option A), closed when both halves were released: Quorum v0.7.5 (tagged
   2026-12-21) carries the quorum side
   ([hivecommons/quorum#176](https://github.com/hivecommons/quorum/pull/176)),
   and hive v6.363.0 (2026-12-22) is the first hive release that serves the
   text-segment route
   ([hivecommons/hive#25922](https://github.com/hivecommons/hive/pull/25922))
   and bundles that quorum. The feature passes this check as servable — hive
   v6.363.0 or later with `QUORUM_COMPANION_TEXT_SEGMENTS=true` set on the
   hive — with no caveat in the notes template. Barge-in's quorum side, the
   `cancel_speech` path, was the second such tracker, on
   [#296](https://github.com/hivecommons/quorum-companion/issues/296), until
   the event it waited for fired: Quorum v0.7.5 is also the
   first tagged quorum release that carries the trigger
   ([hivecommons/quorum#162](https://github.com/hivecommons/quorum/pull/162),
   [#163](https://github.com/hivecommons/quorum/pull/163)), so that tracker
   closed and the compatibility table's barge-in row and the notes template's
   barge-in clause name it (decided on
   [#295](https://github.com/hivecommons/quorum-companion/issues/295), its
   option A). The path passes this check as servable — hive v6.103.1 or later
   relaying the cancel, `QUORUM_BARGE_IN` set on the hive's quorum, a quorum
   v0.7.5 or later — with no caveat in the notes template. The two
   prerequisites kept separate trackers because the events were independent:
   quorum tagged the barge-in trigger and the text-segment side together in
   v0.7.5, but the hive route came a day later, so one item whose unpark
   condition fired on the quorum tag alone would have skipped this check for
   the feature still missing.
5. **The last weekly rehearsals passed.** A failed scheduled run of
   `release.yml`, `ci.yml` or `ci-linux.yml` opens a tracking issue itself
   ([`.github/workflows/scheduled-run-alert.yml`](../.github/workflows/scheduled-run-alert.yml),
   [#467](https://github.com/hivecommons/quorum-companion/issues/467)), one
   per workflow, that the next passing scheduled run closes — a red rehearsal
   no longer sits unread between cuts. The same workflow opens one when the
   cask drift check
   ([`.github/workflows/homebrew-cask-drift.yml`](../.github/workflows/homebrew-cask-drift.yml)),
   the dogfood overdue check
   ([`.github/workflows/dogfood-cycle-overdue.yml`](../.github/workflows/dogfood-cycle-overdue.yml)),
   the hive certificate chain check or the cargo audit
   ([`.github/workflows/cargo-audit.yml`](../.github/workflows/cargo-audit.yml))
   fails on schedule. The cask drift, dogfood overdue and hive certificate
   chain checks do not hold a cut, except a certificate check that failed
   because `main`'s root set does not trust the hive (below); the cargo
   audit's red verdict does hold one, for the reason the paragraph after the
   liveness one gives. The issue is the between-cuts signal, not the
   check; look:

   ```sh
   for w in release.yml ci.yml ci-linux.yml; do
     gh run list --repo hivecommons/quorum-companion --workflow "$w" \
       --event schedule --limit 1
   done
   gh run list --repo hivecommons/quorum-companion \
     --workflow scheduled-run-alert.yml --event schedule --limit 1
   ```

   A weekly liveness job in the same workflow also opens a "Scheduled … runs
   have stopped" issue when a watched workflow is disabled or its newest
   scheduled run is more than 14 days old
   ([#494](https://github.com/hivecommons/quorum-companion/issues/494)). A
   workflow with no scheduled run yet gets 14 days from the day it was added
   ([#552](https://github.com/hivecommons/quorum-companion/issues/552)). For
   the three workflows listed above, treat that issue, or an empty listing,
   like a red run; for the cask drift, dogfood overdue and hive certificate
   chain checks it does not hold a cut, and for the cargo audit it does —
   an audit that has stopped running is the same hole a red one is, the
   week's advisories unseen. The alert workflow is watched too:
   the dogfood overdue check opens a "Scheduled Scheduled run alert runs
   have stopped" issue when the alert workflow is disabled or its newest
   scheduled run is more than 14 days old
   ([#516](https://github.com/hivecommons/quorum-companion/issues/516));
   an empty listing for it means the alerts above are not running, so treat
   it like a red rehearsal. The same check opens a "Scheduled Scheduled run
   alert run is failing" issue when the newest completed scheduled run of the
   alert workflow failed, and closes it once one passes; treat that, or a
   failed run in the listing, the same way.

   The cargo audit holds a cut because of what it audits: the release
   builds and ships exactly the three committed lockfiles the red run
   just flagged (`src-tauri/Cargo.lock`, `capture/linux/Cargo.lock`,
   `capture/windows/Cargo.lock`), so a cut on red ships the advisory the
   verdict names. Read the finding in the failed run's step summary and
   log — the workflow's report step writes both, one cargo-audit section
   per lockfile — and read the verdict on its own terms: it denies
   unmaintained advisories too, so red can name either shape. The one
   accept on record is the end-of-life `zvariant`, `zbus_names` and
   `zvariant_derive` line the app's Linux token store serializes its
   D-Bus traffic through (RUSTSEC-2026-0370/-0371/-0372, ignored because
   no fixed release exists to bump to;
   [#603](https://github.com/hivecommons/quorum-companion/issues/603)
   tracks the migration); any other advisory, vulnerability or
   unmaintained, on any crate, turns the verdict red. Fix it before
   tagging — bump the affected crate or its lockfile pin the way
   [CONTRIBUTING.md](../CONTRIBUTING.md)'s cargo-audit paragraph
   describes, refreshing the lockfiles as [Bump the
   version](#bump-the-version) does — and confirm the fix with a hand
   dispatch of the workflow (Actions, the cargo audit, Run workflow — it,
   like `release.yml`, declares `workflow_dispatch`) rather than waiting
   for Friday's slot. A vulnerability advisory against a lockfile the
   last release already shipped is the shape [Cut a security
   patch](#cut-a-security-patch) exists for — an installed copy stays
   exposed for exactly as long as no release carries the fix — so the
   patch branches from the release tag with the affected crate bumped in
   its lockfiles and ships as `vX.Y.(Z+1)` on that path's own timeline,
   not behind a green `main`.

   Fix a failed run before tagging. A workflow that lists no run has not been
   rehearsed on schedule yet. Of the three, only `release.yml` can be run by
   hand (Actions, the workflow, Run workflow — it alone of them declares
   `workflow_dispatch`), so read that run's result instead. `ci.yml` and
   `ci-linux.yml` declare no `workflow_dispatch`, so GitHub offers them no
   Run workflow button: read their latest run of any event — every pull
   request and every push to `main` runs both — and hold the cut on a
   workflow with no run at all.

One release trigger is time-sensitive rather than gated: the hive's TLS
certificate is validated against the public root set the app bundles at
build time (`webpki-roots`, the boundary decided on
[#282](https://github.com/hivecommons/quorum-companion/issues/282)), and a
hive-side certificate rotation — the chain re-issued under a root newer
than the set the last release bundles — strands every older installed copy
on `cannot trust the hive's certificate` while the hive itself is healthy
(the discriminator and the person-side fix are step 7 of
[capture-not-streaming.md](capture-not-streaming.md),
[#337](https://github.com/hivecommons/quorum-companion/issues/337)).
Dependabot's weekly cargo bumps reach only this repository's lockfile, and
installed copies change only on reinstall, so only a release carrying a
current root set repairs them: when the hive rotates its certificate, the
`webpki-roots` bump is time-sensitive and is not left to ride the ordinary
cadence. A rotation that strands a measured installed base is the event the
one-train posture's reopen trigger names (gate 1 above,
[#247](https://github.com/hivecommons/quorum-companion/issues/247) — an
installed base large enough that holding fixes strands someone measurable);
until then the bump rides the next train, cut promptly once the cycle's
report is filed.
The trigger's signal is the weekly
[hive certificate chain check](../.github/workflows/hive-certificate-check.yml)
([#506](https://github.com/hivecommons/quorum-companion/issues/506)): it
keeps an issue labelled `tls/stranded` while the last release's root set does
not trust the chain of the hive named by the `HIVE_TLS_PROBE_URL` repository
variable. While that variable is unset the run fails and the scheduled-run
alert keeps its issue open, so an unconfigured check reads as unchecked
rather than healthy ([#537](https://github.com/hivecommons/quorum-companion/issues/537)).
When only `main`'s root set does not trust that chain, the run fails and the
scheduled-run alert opens its issue: do not cut a release from `main` until
its `webpki-roots` validates the chain, or the release strands the copies that
take it.

## Cut a security patch

A fix for a vulnerability reported through [SECURITY.md](../SECURITY.md) does
not queue behind the gates above. An installed copy stays exposed for exactly
as long as no release carries the fix, and the startup update check
([#165](https://github.com/hivecommons/quorum-companion/issues/165)) can only
offer a release that exists — so the delivery step of the disclosure promise
is the tag push itself, and holding it for a gate about feature defaults buys
the patch nothing. A security fix therefore ships as its own patch release —
[#252](https://github.com/hivecommons/quorum-companion/issues/252) recommended
this, as its option A, and this runbook adopts it — cut like this:

1. **Branch from the last release tag, not the tip.** The patch is
   `vX.Y.(Z+1)` — one patch version above the release the fix applies to
   (`v0.3.0`'s is `v0.3.1`) — branched from that release's tag with the fix
   commits cherry-picked onto it. Never cut it from `main`'s tip: the tip
   carries every half-landed feature under "Unreleased" that gate 3 exists to
   hold back, and a security release that also ships feature work is a
   feature release wearing the exception.
2. **The dogfood gate is waived, on the record.** Gate 1 gates the release
   that ships the off-by-default features; a patch cut from a release tag
   ships no toggle and changes no default, so the report would tell the patch
   nothing. The waiver is not silent: the release notes carry a sentence of
   their own saying this release waives the dogfood gate as a security patch
   and naming where the report is tracked — the issue, or the coordinated
   disclosure timeline agreed with the reporter while the report is private.
   The release workflow writes the notes itself (the `gh release create …
   --notes` line in `.github/workflows/release.yml`'s "Publish the release"
   step), so the sentence is appended after publishing, carrying the
   workflow's text forward unchanged:

   ```sh
   { gh release view vX.Y.(Z+1) --json body -q .body; echo; echo "<the waiver sentence>"; } \
     | gh release edit vX.Y.(Z+1) --notes-file -
   ```

   The tag does not inherit the sentence from the changelog.
   Gate 2 holds as written — the signing identity is set before tagging — and
   gate 3 holds in the same spirit narrowed to the patch: it contains exactly
   the cherry-picked fix and nothing else, with "Unreleased" left for the
   next train (next step).
3. **The changelog section is the patch's, not Unreleased's.** Give the patch
   release its own `## X.Y.Z` section in [CHANGELOG.md](../CHANGELOG.md)
   holding only the security fix — cherry-picked with the fix commits if the
   entry was already public, written at the disclosure time the reporter
   agreed to if it was not — and leave `## Unreleased` untouched above it, so
   the next train still ships everything it was holding.
4. **Everything else runs unchanged, except where the branch decides it.**
   The version bump (the same version-bearing files and refreshed lockfiles),
   the checks, the Homebrew cask and the "say which release is current" sweep
   run exactly as the sections below describe. Two things differ, because the
   patch branch is cut from a release tag and is not `main`:
   - **The bump is a commit on the patch branch, not a pull request into
     `main`.** The [Bump the version](#bump-the-version) section's first
     bullet (retitle `## Unreleased`) does not apply — step 3 already gave the
     patch its own section and left `## Unreleased` alone — and its "one pull
     request" framing assumes a branch off `main`. Bump the version-bearing
     files on the patch branch in their own commit and tag *that* commit;
     the [Tag](#tag) section's merge commit is what a `main`-based release
     tags, and a branch off the tag has none. A pull request from the patch
     branch into `main` would also carry the tag's history backwards and try
     to undo everything merged since.
   - **The changelog section comes back to `main` by its own pull request.**
     Once the release is out, one small pull request against `main` applies
     the patch's `## X.Y.Z` section and the version bump, and removes the
     same fix's bullet from `## Unreleased` where `main` still held it. It
     applies those hunks rather than merging the patch branch, for the reason
     above. Without it, `main` keeps calling a shipped fix unreleased, and
     the next train's notes list the fix a second time.
   The docs that called the fix unreleased change with the patch, because a
   released fix is no longer unreleased.
5. **The reporter's timeline governs.** The patch is cut on the schedule
   coordinated with the reporter
   ([SECURITY.md](../SECURITY.md), "What to Expect"), and only the credit they
   agreed to appears in the release notes.
6. **A Windows- or Linux-side fix reopens the signing question.** Those builds
   are unsigned, so SmartScreen warns against the Windows installer that
   carries the fix. The first patch cut for such a fix is one of the two events
   that reopen
   [#288](https://github.com/hivecommons/quorum-companion/issues/288)
   ([docs/design.md](../docs/design.md), "Windows and Linux signing
   decision"): comment there once the release is out. The patch does not wait
   for that decision.

This is the exception's whole extent: every other release, security fixes
included when no report is waiting on them, rides the full gate — the
one-train posture decided on
[#311](https://github.com/hivecommons/quorum-companion/issues/311) (its
option A) and recorded, with its reasoning and reopen trigger, in gate 1
above. If the first outside report
([#247](https://github.com/hivecommons/quorum-companion/issues/247)) changes
the calculus — an installed base large enough to shift what an expedite costs
— that issue's revisit edits this section and gate 1's posture with it, not
the gate's existence.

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

Tag the bump pull request's merge commit and push the tag (a security patch
tags the bump commit on its own branch instead, since it is cut from a release
tag rather than `main` — [Cut a security patch](#cut-a-security-patch)):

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

- The workflow checks the asset set itself: right after `gh release create`,
  the publish job asserts that the release carries every expected asset
  (macOS `.zip` and `.dmg`, Windows `.msi` and portable `.zip`, Linux `.deb`
  and `.AppImage`) and that `SHA256SUMS` has a line for each attached file,
  and opens an issue naming whatever is missing
  ([#329](https://github.com/hivecommons/quorum-companion/issues/329)) — so a
  Windows or Linux build that failed while the macOS job succeeded leaves a
  tracked item, not only a red job on the Actions run. This is a signal, not
  a verdict: a missing asset is still not by itself a bad release
  ([release-rollback.md](release-rollback.md), "Detect").
- The signing identity, its designated requirement and what the run printed:
  [macos-signing.md](macos-signing.md), "Verify".
- `gh release view vX.Y.Z --repo hivecommons/quorum-companion`: the notes, the
  assets, and `SHA256SUMS` covering every attached file. For a security
  patch, this also checks the waiver sentence made it into the notes (step 2
  of [Cut a security patch](#cut-a-security-patch)); add it now if the edit
  was missed.
- The update notice offers the new release: with an installed copy of the
  previous release that has the check (until a release has shipped it, record
  n/a), launch it and confirm the window shows "a new version is available"
  linking `vX.Y.Z`. The startup update check
  ([#165](https://github.com/hivecommons/quorum-companion/issues/165)) is how
  installed copies learn the release exists, and publishing is the moment it
  turns over — its failures are silent by design, so this check is the
  signal ([#330](https://github.com/hivecommons/quorum-companion/issues/330);
  the dogfood-cycle exercise is step A4 of
  [docs/verify-macos.md](../docs/verify-macos.md), and the containment half —
  a demoted release no longer offered — is [release-rollback.md](release-rollback.md)'s
  After list).

## Update the Homebrew cask

The cask pins one release, so `brew install --cask
hivecommons/hive/quorum-companion` keeps serving the old version until it is
bumped. Open a pull request in `hivecommons/homebrew-hive` changing, together:

- the `version` in `Casks/quorum-companion.rb`,
- its `sha256`, which is the `QuorumCompanion-X.Y.Z-macos-arm64.zip` line of
  the release's `SHA256SUMS`,
- the macOS floor, if the app's `minimumSystemVersion`
  (`src-tauri/tauri.conf.json`) moved: `depends_on macos:` stays `:sonoma`,
  because it only accepts macOS release symbols and cannot express a minor
  version (an exact `"14.2"` fails to load with "unknown or unsupported macOS
  version"). What moves is the `14.2` literal inside the cask's
  `preflight_steps` guard, which compares `sw_vers -productVersion` against
  the floor; set it to the new minimum, and keep it in sync with the caveats
  text. `:sonoma` is macOS 14.0, so a floor below the app's own minimum hands
  a 14.0 or 14.1 machine an app macOS refuses to open, and `brew audit`
  cannot see an app's `LSMinimumSystemVersion` to catch the gap (that the
  floor moves with the app's minimum was decided on
  [#298](https://github.com/hivecommons/quorum-companion/issues/298), its
  option A; the cask the v0.2.0 release shipped drifted exactly this way, and
  the fix on the tap side is
  [hivecommons/homebrew-hive#512](https://github.com/hivecommons/homebrew-hive/pull/512),
  which replaced the exact-string approach that option A and
  [#498](https://github.com/hivecommons/homebrew-hive/issues/498) both
  proposed), and
- the caveats, if the signing state changed: they say "ad-hoc signed" while
  that is true, and must say signed with the project's stable self-signed
  certificate (still not notarized; Open Anyway once per install) when it is
  not.

Check with `brew info --cask hivecommons/hive/quorum-companion`.

That check is one-time and by hand, in the same sitting as the cut, so nothing
above watches the cask afterwards: a pull request forgotten or blocked here
leaves brew serving the previous version with no signal anywhere. The
repository's weekly drift check
([.github/workflows/homebrew-cask-drift.yml](../.github/workflows/homebrew-cask-drift.yml),
[#347](https://github.com/hivecommons/quorum-companion/issues/347)) compares
the cask's `version` pin with the latest release and keeps one tracking issue
labelled `cask/drifted` while they differ — its body says which version the
cask pins and which release is current, and the check closes the issue by
itself once the bump lands. It compares the version pin only; a moved
macOS floor (the guard's `14.2` literal) or stale caveats, the drifts this
section's list above guards against, are reported into that issue by hand
when noticed.

## Say which release is current

These name the current release or call fixes unreleased, so they go stale the
moment the tag is pushed. Update them in one pull request right after:

- [README.md](../README.md), the "Unreleased features" paragraph and the
  "not in vX.Y.Z" and "on `main` only" caveats in "How it works", the
  install sections and "Language scope",
- [docs/verify-macos.md](../docs/verify-macos.md),
  [docs/verify-windows.md](../docs/verify-windows.md),
  [docs/verify-linux.md](../docs/verify-linux.md) and
  [docs/verify-toggles.md](../docs/verify-toggles.md), the Setup lines saying
  which features are in the current release, plus the "not in vX.Y.Z",
  "n.a. on vX.Y.Z" and "on `main` only" caveats in the three verify
  procedures' steps and results templates,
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
  moved by editing it — a `YYYY-MM-DD` date on the item's **Target date.**
  line, the form
  [#194](https://github.com/hivecommons/quorum-companion/issues/194)'s item
  set and the one the weekly check below reads.

A date inside an issue body passes silently, and gate 1 above waits on this
item's report for exactly as long as nobody looks at it — so the repository's
weekly check
([.github/workflows/dogfood-cycle-overdue.yml](../.github/workflows/dogfood-cycle-overdue.yml),
[#324](https://github.com/hivecommons/quorum-companion/issues/324)) reads
each open item's **Target date.** line and labels a passed one
`cycle/overdue`; nobody is pinged. What an owner does with the label is what
this section already describes: move the date by editing the item — the next
run takes the label off — or hand the item over by re-assigning it. The label
is a signal, not a new gate: gate 1 keeps waiting on the report either way,
and the security-patch path is unaffected.

Cycle 1's item ([#194](https://github.com/hivecommons/quorum-companion/issues/194))
stayed open across the v0.3.0 cut and serves as the item for the release after
it, so that cut opened no second one. It also records the shared fixture, the resource-envelope stretches and the
overlap evidence, because one call served them all; a later cycle's item
needs only the call and its report, unless a waiting decision asks for the
fixture again. The loop stops being the only signal when the first outside
platform-verification report lands (see
[docs/design.md](../docs/design.md), "Real-usage signal (dogfood loop)") —
until then, this step runs every cycle.
