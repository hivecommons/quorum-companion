// The doc-claims checks for the README and the front-door listing that rests on it — the
// unreleased Settings controls the walkthroughs flag, the supported meeting-app table, and
// docs/front-door.md's listing claims — split out of docs_claims.test.js (#472) so pull requests
// that guard different claims stop editing one file. Required by docs_claims.test.js:
// `node --test scripts/ci/docs_claims.test.js` runs these, and the shared helpers live there.
"use strict";

const { test } = require("node:test");
const assert = require("node:assert");

const { read } = require("./docs_claims.test.js");

test("a Settings control the changelog calls unreleased is flagged where the docs say to press it", () => {
  // The install walkthroughs sent a v0.2.0 user to press Test connection, a button only `main`
  // had, and the README's unreleased-features note did not list it (#290). A changelog bullet
  // that introduces a control opens with "**<name>** in Settings"; while such a bullet sits
  // under "Unreleased", the README's note must name the control, and every install or verify
  // step that says to press it must say "not in vX.Y.Z". A cut release retitles the section,
  // which leaves nothing to check. A feature whose bullet opens any other way is not seen here.
  const unreleased = read("CHANGELOG.md").split("## Unreleased\n")[1];
  if (unreleased === undefined) return; // just after a release: everything listed has shipped
  const controls = [
    ...unreleased.split("\n## ")[0].matchAll(/^- \*\*([^*]+)\*\* in Settings\b/gm),
  ].map((m) => m[1]);
  if (controls.length === 0) return;

  const readme = read("README.md");
  const note = readme.split("\n\n").find((p) => p.startsWith("Unreleased features:"));
  assert.ok(note !== undefined, 'README.md has no "Unreleased features:" paragraph');
  // The Linux install walkthrough is the "Linux (prototype)" section, not an
  // "Install (Linux)" one, so it is named alongside them: its steps say to press
  // unreleased Settings controls too and get the same "not in vX.Y.Z" enforcement
  // (#355).
  const installs = readme
    .split("\n## ")
    .filter((s) => s.startsWith("Install (") || s.startsWith("Linux (prototype)"));
  assert.ok(installs.length > 0, 'README.md has no "## Install (<platform>)" section');
  const walkthroughs = [["README.md", installs.join("\n")]];
  for (const platform of ["macos", "windows", "linux"]) {
    const file = `docs/verify-${platform}.md`;
    walkthroughs.push([file, read(file)]);
  }

  for (const control of controls) {
    assert.ok(
      note.replace(/\s+/g, " ").includes(`**${control}**`),
      `CHANGELOG.md's "Unreleased" section introduces **${control}**, but the README's ` +
        '"Unreleased features" paragraph does not name it — list it there in the same PR'
    );
    for (const [file, text] of walkthroughs) {
      for (const line of text.split("\n")) {
        if (!line.toLowerCase().includes(`press **${control.toLowerCase()}**`)) continue;
        assert.match(
          line,
          /\bnot in v\d+\.\d+\.\d+/,
          `${file} says to press **${control}**, which is unreleased, without saying "not in ` +
            'vX.Y.Z" (the current release) — a person on the released build has no such button'
        );
      }
    }
  }
});

test("README's Supported meeting apps table names exactly the apps each capture table lists", () => {
  // The README's "Supported meeting apps" section is the documented supported-app list (decided
  // on #214): each row must name exactly the apps that platform's capture-helper table
  // recognizes, so a table entry and its documentation change in the same PR.
  const section = read("README.md").split("## Supported meeting apps\n")[1];
  assert.ok(section !== undefined, 'README.md has no "## Supported meeting apps" section');
  const documented = {};
  for (const [, platform, cell] of section
    .split("\n## ")[0]
    .matchAll(/^\| ([A-Za-z][A-Za-z ]*) \| (.+) \|$/gm)) {
    documented[platform] = new Set(cell.split(",").map((name) => name.trim()));
  }

  // Windows and Linux name each app in its table's third quoted argument.
  const rustNames = (file) =>
    new Set(
      [...read(file).matchAll(/meeting_app\(\s*"[^"]*",\s*"[^"]*",\s*"([^"]*)"/g)].map((m) => m[1])
    );

  // macOS's table holds bundle ids, not display names; map each bundle to the product name the
  // README uses. A bundle missing from the map fails below, so a new table entry cannot skip
  // its README line.
  const MACOS_BUNDLES = {
    "us.zoom.xos": "Zoom",
    "com.microsoft.teams2": "Microsoft Teams",
    "com.microsoft.teams": "Microsoft Teams",
    "com.tinyspeck.slackmacgap": "Slack",
    "Cisco-Systems.Spark": "Webex",
    "com.cisco.webexmeetingsapp": "Webex",
    "com.google.Chrome": "Google Chrome",
    "com.microsoft.edgemac": "Microsoft Edge",
    "company.thebrowser.Browser": "Arc",
    "com.apple.Safari": "Safari",
    "com.apple.WebKit": "Safari",
  };
  const swiftTable = read("capture/macos/core.swift").split("let meetingApps")[1].split("\n]")[0];
  const macosNames = new Set();
  for (const [, bundle] of swiftTable.matchAll(/\("[^"]*", "([^"]*)", "[^"]*"\)/g)) {
    assert.ok(
      MACOS_BUNDLES[bundle] !== undefined,
      `capture/macos/core.swift's meetingApps table names bundle "${bundle}", which this test ` +
        "cannot map to a product name — add it to MACOS_BUNDLES here and to the README's macOS " +
        "row in the same PR"
    );
    macosNames.add(MACOS_BUNDLES[bundle]);
  }

  const expected = {
    macOS: macosNames,
    Windows: rustNames("capture/windows/src/apps.rs"),
    Linux: rustNames("capture/linux/src/apps.rs"),
  };
  for (const [platform, names] of Object.entries(expected)) {
    assert.ok(documented[platform] !== undefined, `README's table has no ${platform} row`);
    assert.deepEqual(
      [...documented[platform]].sort(),
      [...names].sort(),
      `README's "${platform}" row and the ${platform} capture table name different meeting apps ` +
        "— change the docs in the same PR as the table"
    );
  }
});

test("front-door.md's listing claims rest on the README facts they name", () => {
  // The org front door's listing for the companion (the hivecommons.dev project card and its
  // llms.txt line) is carried by hivecommons/hivecommons.github.io, but this repository owns the
  // claims (#317, its option A): docs/front-door.md holds the exact listing text and the site
  // copies it, so a claim that goes stale must fail CI here, in the PR that made it stale,
  // rather than on the front door after the fact. The checkable claims are the ones the README
  // states: the meeting-app list and the consent phrase (the README intro), the platform status
  // (the README Status paragraph) and the Homebrew install command (README "Install (macOS)").
  const frontDoor = read("docs/front-door.md");
  const section = (name) => {
    const after = frontDoor.split(`### ${name}\n`)[1];
    assert.ok(after !== undefined, `docs/front-door.md has no "### ${name}" section`);
    return after.split(/\n#{2,3} /)[0];
  };
  const quote = (text, what) => {
    const line = text.match(/^> (.+)$/m);
    assert.ok(line !== undefined, `docs/front-door.md's ${what} has no blockquote claim line`);
    return line[1];
  };
  const cardSection = section("Project card (homepage project family)");
  const llmsSection = section("llms.txt line (Projects list)");
  const card = quote(cardSection, "project card description");
  const llmsLine = quote(llmsSection, "llms.txt line");

  const readme = read("README.md");
  const paragraphs = readme.split("\n\n");

  // Betty and the consent confirmation are the two things the front door omitted entirely
  // (#317); the intro is also where "Nothing joins the meeting" is stated. The listing may
  // not drop them, and the README may not drop them out from under the listing.
  const intro = paragraphs[1];
  assert.ok(intro !== undefined, "README.md has no intro paragraph");
  for (const phrase of ["Betty", "confirm the participants were told", "Nothing joins the meeting"]) {
    assert.ok(
      intro.includes(phrase),
      `README.md's intro no longer says "${phrase}" — change docs/front-door.md in the same PR`
    );
  }

  // The meeting-app list is the README intro's own ("... and it works the same for Teams,
  // Google Meet in a browser, Webex and Slack huddles."), so the listing and the README
  // cannot name different apps. The llms.txt line also carries the Zoom constraint that
  // connects the companion to quorum's meeting coverage.
  const zoomStory = paragraphs[2];
  assert.ok(
    zoomStory !== undefined && zoomStory.startsWith("It is how Betty works on Zoom"),
    'README.md no longer opens its Zoom story with "It is how Betty works on Zoom" — update ' +
      "docs/front-door.md in the same PR"
  );
  const same = zoomStory.match(/it works the same for ([^.]+)\./);
  assert.ok(
    same !== undefined,
    'README.md no longer says "it works the same for ..." — update docs/front-door.md in the ' +
      "same PR"
  );
  const readmeApps = new Set(["Zoom", ...same[1].split(/, | and /)]);
  assert.ok(
    llmsLine.includes("automated web-client bots") && zoomStory.includes("automated web-client bots"),
    'docs/front-door.md\'s llms.txt line no longer names the "automated web-client bots" ' +
      "constraint that is the companion's reason to exist on Zoom — keep the README's claim"
  );
  for (const [what, text] of [
    ["project card description", card],
    ["llms.txt line", llmsLine],
  ]) {
    const list = text.match(/— (Zoom[^—]+) —/);
    assert.ok(
      list !== undefined,
      `docs/front-door.md's ${what} no longer names the meeting apps between dashes — keep the ` +
        "README intro's list"
    );
    assert.deepEqual(
      [...new Set(list[1].split(/, | and /))].sort(),
      [...readmeApps].sort(),
      `docs/front-door.md's ${what} and the README intro name different meeting apps — change ` +
        "the listing in the same PR as the README"
    );
    assert.ok(
      text.includes("Betty") && text.includes("confirm the participants were told"),
      `docs/front-door.md's ${what} no longer names Betty or the consent confirmation — the ` +
        "listing may not drop either (#317)"
    );
  }

  // Platform status: the listing's words are the README Status paragraph's own.
  const status = readme.split("Status: ")[1].split("\n\n")[0];
  for (const phrase of ["macOS v1 prototype", "Windows and Linux are experimental"]) {
    assert.ok(
      status !== undefined && status.includes(phrase),
      `README.md's Status paragraph no longer says "${phrase}" — change docs/front-door.md in ` +
        "the same PR"
    );
    for (const [what, text] of [
      ["project card description", card],
      ["llms.txt line", llmsLine],
    ]) {
      assert.ok(
        text.includes(phrase),
        `docs/front-door.md's ${what} does not say "${phrase}" — the listing's platform status ` +
          "is the README's own (#317)"
      );
    }
  }

  // The Homebrew command the llms.txt line offers must be the one the README offers.
  const brew = llmsLine.match(/brew install --cask [a-z0-9/-]+/);
  assert.ok(
    brew !== undefined,
    "docs/front-door.md's llms.txt line no longer offers a Homebrew install — keep the README's " +
      "command"
  );
  assert.ok(
    readme.includes(brew[0]),
    `docs/front-door.md's llms.txt line offers "${brew[0]}", which the README no longer offers — ` +
      "change the listing in the same PR as the README"
  );

  // The card's links and the llms.txt line must name one and the same docs URL.
  const docsUrls = [
    ...(cardSection + " " + llmsSection).matchAll(/https:\/\/docs\.hivecommons\.dev\/[^\s`)\]]+/g),
  ].map((m) => m[0]);
  assert.ok(
    docsUrls.length >= 2 && new Set(docsUrls).size === 1,
    "docs/front-door.md's project card and llms.txt line name different docs URLs — keep one"
  );
});
