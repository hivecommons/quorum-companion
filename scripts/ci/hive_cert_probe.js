// Validates the certificate chain a hive serves against the public root set a build of the
// companion bundles (hivecommons/quorum-companion#506): once with the webpki-roots the last
// release's Cargo.lock records (what installed copies carry), once with main's (what the next
// release will carry). .github/workflows/hive-certificate-check.yml runs it weekly and keeps the
// tracking issue. Each set is rebuilt from the published crate, whose SHA-256 is the lockfile's
// checksum, and nothing but a TLS handshake is sent to the hive. Run with
// `HIVE_TLS_PROBE_URL=https://… node scripts/ci/hive_cert_probe.js <release Cargo.lock>
// <main Cargo.lock>`; it needs only Node, tar and the network.
//
// Prints one line, `action<TAB>release pin<TAB>main pin<TAB>detail`. The actions: `trusted` (the
// last release validates the chain; detail is main's error, if it has one), `stranded` (only main
// does), `unrepaired` (neither knows the issuer), `invalid` (the certificate fails for a reason no
// root set repairs) and `unreachable` (no TLS answer, so nothing was checked).
"use strict";

const crypto = require("node:crypto");
const fs = require("node:fs");
const net = require("node:net");
const tls = require("node:tls");
const { spawnSync } = require("node:child_process");

const ATTEMPTS = 3;

// The verification errors that mean "no root in this set vouches for the chain". A private CA
// or a missing intermediate reads the same way; a newer set cannot tell them apart from a
// rotation unless it validates the chain.
const UNKNOWN_ISSUER = new Set([
  "CERT_UNTRUSTED",
  "DEPTH_ZERO_SELF_SIGNED_CERT",
  "SELF_SIGNED_CERT_IN_CHAIN",
  "UNABLE_TO_GET_ISSUER_CERT",
  "UNABLE_TO_GET_ISSUER_CERT_LOCALLY",
  "UNABLE_TO_VERIFY_LEAF_SIGNATURE",
]);

// The webpki-roots the app's own reqwest builds with, as a Cargo.lock records it.
function readPin(lock) {
  const packages = lock
    .split("[[package]]")
    .slice(1)
    .map((block) => {
      const list = block.match(/^dependencies = \[([\s\S]*?)^\]/m)?.[1] ?? "";
      return {
        name: block.match(/^name = "([^"]+)"/m)?.[1],
        version: block.match(/^version = "([^"]+)"/m)?.[1],
        checksum: block.match(/^checksum = "([0-9a-f]{64})"/m)?.[1],
        dependencies: [...list.matchAll(/"([^"]+)"/g)].map((m) => m[1]),
      };
    });
  // A dependency is "name", or "name version" when the lockfile holds more than one version.
  const dependency = (from, name) => {
    const entry = from?.dependencies.find((d) => d === name || d.startsWith(`${name} `));
    const version = entry?.split(" ")[1];
    return entry && packages.find((p) => p.name === name && (!version || p.version === version));
  };
  const app = packages.find((p) => p.name === "quorum-companion");
  const roots = dependency(dependency(app, "reqwest"), "webpki-roots");
  if (!/^\d+\.\d+\.\d+$/.test(roots?.version) || !roots.checksum) {
    throw new Error(
      "cannot find the app's reqwest -> webpki-roots pin in Cargo.lock; " +
        "update scripts/ci/hive_cert_probe.js to match it",
    );
  }
  return { version: roots.version, checksum: roots.checksum };
}

// webpki-roots carries each anchor's certificate as PEM in the comment above it.
function readAnchors(source) {
  const pems = [...source.matchAll(/-----BEGIN CERTIFICATE-----[\s\S]*?-----END CERTIFICATE-----/g)]
    .map(([block]) => `${block.replace(/^\s*\*\s*/gm, "")}\n`);
  const declared = source.match(/^\s*TrustAnchor \{/gm)?.length ?? 0;
  if (declared === 0 || pems.length !== declared) {
    throw new Error(
      `webpki-roots declares ${declared} trust anchors but carries ${pems.length} certificates; ` +
        "update scripts/ci/hive_cert_probe.js to match the crate",
    );
  }
  return pems;
}

async function loadRoots({ version, checksum }) {
  const url = `https://static.crates.io/crates/webpki-roots/webpki-roots-${version}.crate`;
  const response = await fetch(url, { signal: AbortSignal.timeout(60_000) });
  if (!response.ok) throw new Error(`${url} answered ${response.status}`);
  const crate = Buffer.from(await response.arrayBuffer());
  if (crypto.createHash("sha256").update(crate).digest("hex") !== checksum) {
    throw new Error(`${url} does not match the checksum Cargo.lock records`);
  }
  const tar = spawnSync("tar", ["-xzOf", "-", `webpki-roots-${version}/src/lib.rs`], {
    input: crate,
    encoding: "utf8",
    maxBuffer: 16 * 1024 * 1024,
  });
  if (tar.status !== 0) throw new Error(`cannot unpack webpki-roots ${version}: ${tar.stderr}`);
  return readAnchors(tar.stdout);
}

// What a client trusting only `ca` makes of the endpoint: null when the chain and name validate,
// otherwise the verification error code. Rejects when no TLS answer arrived.
function handshake({ host, port }, ca, timeout = 15_000) {
  return new Promise((resolve, reject) => {
    const servername = net.isIP(host) ? undefined : host;
    const socket = tls.connect({ host, port, servername, ca, rejectUnauthorized: false });
    const timer = setTimeout(
      () => socket.destroy(new Error(`no TLS answer within ${timeout / 1000}s`)),
      timeout,
    );
    socket.once("secureConnect", () => {
      clearTimeout(timer);
      resolve(socket.authorizationError ? String(socket.authorizationError) : null);
      socket.destroy();
    });
    socket.once("error", (error) => {
      clearTimeout(timer);
      reject(error);
    });
  });
}

async function retried(attempt, wait) {
  for (let n = 1; ; n++) {
    try {
      return await attempt();
    } catch (error) {
      if (n === ATTEMPTS) throw error;
      await wait(n * 5000);
    }
  }
}

// `check(roots)` is `handshake` bound to the hive.
async function assess({ release, main }, check, wait) {
  let released;
  let next;
  try {
    released = await retried(() => check(release), wait);
    next = await retried(() => check(main), wait);
  } catch (error) {
    return { action: "unreachable", detail: error.code ?? error.message };
  }
  if (released === null) return { action: "trusted", detail: next };
  if (!UNKNOWN_ISSUER.has(released)) return { action: "invalid", detail: released };
  if (next === null) return { action: "stranded", detail: released };
  if (!UNKNOWN_ISSUER.has(next)) return { action: "invalid", detail: next };
  return { action: "unrepaired", detail: released };
}

function readEndpoint(value) {
  const url = URL.canParse(value) ? new URL(value) : null;
  if (url?.protocol !== "https:") throw new Error("HIVE_TLS_PROBE_URL is not an https URL");
  return { host: url.hostname.replace(/^\[|\]$/g, ""), port: Number(url.port || 443) };
}

async function main([releaseLock, mainLock]) {
  const endpoint = readEndpoint(process.env.HIVE_TLS_PROBE_URL);
  const pins = [releaseLock, mainLock].map((file) => readPin(fs.readFileSync(file, "utf8")));
  const [release, next] = await Promise.all(pins.map(loadRoots));
  const { action, detail } = await assess(
    { release, main: next },
    (roots) => handshake(endpoint, roots),
    (ms) => new Promise((resolve) => setTimeout(resolve, ms)),
  );
  // The detail reaches `::warning` workflow commands: one line, no `::`.
  const clean = String(detail ?? "-").replace(/[\t\r\n]+/g, " ").replace(/:{2,}/g, ":").slice(0, 120);
  console.log([action, pins[0].version, pins[1].version, clean].join("\t"));
}

if (require.main === module) {
  main(process.argv.slice(2)).catch((error) => {
    console.error(`::error title=hive certificate check::${error.message}`);
    process.exitCode = 1;
  });
}

module.exports = { readPin, readAnchors, readEndpoint, handshake, assess };
