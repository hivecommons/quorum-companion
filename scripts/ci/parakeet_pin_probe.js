// Asks Hugging Face whether the local-transcription model's pinned revision still serves every
// artifact (hivecommons/quorum-companion#504). The model is downloaded on people's computers and
// by no build, so without this a dead pin (#370) leaves every other check green. ci-linux.yml
// runs it on the weekly schedule; a failure there opens the scheduled-run alert's tracking issue.
// The pin and the filenames are read out of engine.rs, so a pin move needs no change here. Run
// with `node scripts/ci/parakeet_pin_probe.js`; it needs only Node and the network.
"use strict";

const fs = require("node:fs");
const path = require("node:path");

const ENGINE = "src-tauri/src/parakeet/engine.rs";
const RUNBOOK = `runbooks/capture-not-streaming.md, "The transcription model's download"`;
const ATTEMPTS = 3;

function readPin(source) {
  const url = source.match(
    /const SOURCE_BASE_URL: &str = "(https:\/\/[^/"]+)\/([^/"]+\/[^/"]+)\/resolve\/([^/"]+)";/,
  );
  const list = source.match(/const ARTIFACTS: &\[Artifact\] = &\[([\s\S]*?)\n\];/);
  const files = list ? [...list[1].matchAll(/filename: "([^"]+)"/g)].map((m) => m[1]) : [];
  if (!url || files.length === 0) {
    throw new Error(
      `cannot read SOURCE_BASE_URL and ARTIFACTS out of ${ENGINE}; ` +
        "update scripts/ci/parakeet_pin_probe.js to match it",
    );
  }
  const [, host, repo, revision] = url;
  return {
    repo,
    revision,
    api: `${host}/api/models/${repo}`,
    artifacts: files.map((file) => ({ file, url: `${host}/${repo}/resolve/${revision}/${file}` })),
  };
}

// No answer, rate limiting and server errors say nothing about the pin.
const transient = (status) => status === null || status === 429 || status >= 500;
const served = (status) => status >= 200 && status < 300;

// A one-byte ranged GET that follows redirects, as the app's download does.
async function request(url, { fetch, wait }) {
  for (let attempt = 1; ; attempt++) {
    let status = null;
    let error;
    try {
      const response = await fetch(url, {
        headers: { Range: "bytes=0-0", "User-Agent": "quorum-companion-ci" },
        signal: AbortSignal.timeout(30_000),
      });
      status = response.status;
      await response.body?.cancel();
    } catch (e) {
      error = e.cause?.message ?? e.message;
    }
    if (!transient(status) || attempt === ATTEMPTS) return { status, answer: status ?? error };
    await wait(attempt * 5000);
  }
}

async function probe(pin, deps) {
  const results = await Promise.all(
    pin.artifacts.map(async ({ file, url }) => ({ file, ...(await request(url, deps)) })),
  );
  const lines = results.map((r) => `${r.file}: ${r.answer}`);
  const report = (ok, message) => ({ ok, lines, message });
  const failed = results.filter((r) => !served(r.status));
  if (failed.length === 0) {
    return report(true, `all ${results.length} artifacts resolve at ${pin.revision}`);
  }
  const named = failed.map((r) => `${r.file} (${r.answer})`).join(", ");
  const outage =
    `Hugging Face did not serve ${named}. This says nothing about the pin: re-run the job ` +
    `later (${RUNBOOK}, item 3).`;

  if (results.every((r) => r.status === 404)) {
    const api = await request(pin.api, deps);
    if (served(api.status)) {
      return report(
        false,
        `the pin is dead: every artifact answered 404 while ${pin.repo} still answers. Move ` +
          `SOURCE_BASE_URL in ${ENGINE} to a live revision (${RUNBOOK}, item 5).`,
      );
    }
    if (transient(api.status)) return report(false, outage);
    return report(
      false,
      `every artifact answered 404 and ${pin.repo} itself answered ${api.answer}: the ` +
        "repository is gone or no longer public, so moving the revision cannot repair this.",
    );
  }
  if (failed.every((r) => transient(r.status))) return report(false, outage);
  return report(
    false,
    `a fresh download fails on ${named}. Check SOURCE_BASE_URL and ARTIFACTS in ${ENGINE} ` +
      `against ${pin.repo} on Hugging Face.`,
  );
}

async function main() {
  const source = fs.readFileSync(path.join(__dirname, "../..", ENGINE), "utf8");
  const { ok, lines, message } = await probe(readPin(source), {
    fetch,
    wait: (ms) => new Promise((resolve) => setTimeout(resolve, ms)),
  });
  console.log(lines.join("\n"));
  console.log(ok ? message : `::error title=Parakeet model pin::${message}`);
  process.exitCode = ok ? 0 : 1;
}

if (require.main === module) {
  main().catch((error) => {
    console.log(`::error title=Parakeet model pin::${error.message}`);
    process.exitCode = 1;
  });
}

module.exports = { readPin, probe };
