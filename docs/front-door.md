# Front-door listing claims

The org's front door — the hivecommons.dev homepage project directory and its `llms.txt` summary — listed the nine other Hive Commons projects and never named the companion or Betty, while this repo's homepage URL pointed at that page. Decided on [#317](https://github.com/hivecommons/quorum-companion/issues/317) (its option A; see [Front-door listing decision](design.md#front-door-listing-decision) in the design doc): the companion becomes a first-class listing on the front door, the way Crux was ([hivecommons/hivecommons.github.io#301](https://github.com/hivecommons/hivecommons.github.io/pull/301)), and **this repository owns the listing's claims**. The listing change itself lands in the site repository — requested on [hivecommons/hivecommons.github.io#477](https://github.com/hivecommons/hivecommons.github.io/issues/477) — which copies the text below rather than paraphrasing it.

`scripts/ci/docs_claims.test.js` guards the checkable claims against the README — the meeting-app list, the platform status, the Homebrew install command, Betty and the consent confirmation — so a claim that goes stale fails CI in the PR that made it stale, not on the front door after the fact. Claims CI cannot check (the tag wording, the docs URL) name their source in this file.

## The claims

### Project card (homepage project family)

- Title: **Quorum Companion**
- Tag: `prototype`
- Description:

> Let hive's meeting assistant Betty take part in the call through your own meeting app — Zoom, Teams, Google Meet in a browser, Webex and Slack huddles — after you confirm the participants were told. Nothing joins the meeting. macOS v1 prototype; Windows and Linux are experimental.

- Links: source `https://github.com/hivecommons/quorum-companion`, docs `https://docs.hivecommons.dev/docs/hive/meetings`

### llms.txt line (Projects list)

> - [Quorum Companion](https://github.com/hivecommons/quorum-companion): desktop app that lets hive's meeting assistant Betty take part in a live call through the person's own meeting app — Zoom, Teams, Google Meet in a browser, Webex and Slack huddles — after they confirm the participants were told; the path quorum's meeting coverage takes on Zoom, which allows no automated web-client bots. Installs with Homebrew (brew install --cask hivecommons/hive/quorum-companion). macOS v1 prototype; Windows and Linux are experimental. Docs: https://docs.hivecommons.dev/docs/hive/meetings

## Why the claims are shaped this way

- **No version number.** A version on the card or in the `llms.txt` line is a claim the site repository would have to bump on every companion release, with no guard on its side. The status words instead are the README's own ("macOS v1 prototype", "Windows and Linux are experimental") and move only when the README's Status paragraph moves, in the same PR — the guard enforces that.
- **The meeting story is the companion's.** The front door's quorum line states the meeting capability without naming the path; this listing names it — through the person's own meeting app, which on Zoom (no automated web-client bots allowed) is the only path — because that connection is the companion's reason to exist. The app list is the README intro's own, so the guard can compare it verbatim.
- **Consent leads.** Nothing is captured before the person confirms the participants were told; the first sentence of each claim says so, and the listing does not get to drop it.

## Keeping it true

- A change to what the README claims — a platform leaving the experimental state, the meeting-app story moving, the install command changing — changes this file in the same PR (the guard fails otherwise), and the site's copy with it: comment on [hivecommons/hivecommons.github.io#477](https://github.com/hivecommons/hivecommons.github.io/issues/477) or open a new issue there quoting the updated text.
- This repo's homepage field (a repository setting, pointed at `https://hivecommons.dev` on [#9](https://github.com/hivecommons/quorum-companion/issues/9)) is an owner-only setting; per [#317](https://github.com/hivecommons/quorum-companion/issues/317)'s option B rider it should point at the docs coverage, `https://docs.hivecommons.dev/docs/hive/meetings`, which names the product, until an owner decides otherwise.
