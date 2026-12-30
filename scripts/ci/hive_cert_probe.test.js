// Guards .github/workflows/hive-certificate-check.yml and scripts/ci/hive_cert_probe.js (#506):
// that the root-set pin is read out of Cargo.lock, that a chain the last release cannot trust is
// told apart from an unreachable hive or a certificate no release repairs, and that only the
// former touches the tracking issue. TLS runs against a local server with certificates made by
// openssl; the workflow's script runs with `gh` and `node` stubbed. Run with
// `node --test scripts/ci/hive_cert_probe.test.js` from the repository root; it needs only Node
// and openssl, no build and no network.
"use strict";

const { test } = require("node:test");
const assert = require("node:assert");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const tls = require("node:tls");
const { execFileSync, spawnSync } = require("node:child_process");

const { readPin, readAnchors, readEndpoint, handshake, assess } = require("./hive_cert_probe.js");

const root = path.join(__dirname, "../..");
const read = (file) => fs.readFileSync(path.join(root, file), "utf8");

function tempDir(t) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "hive-cert-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  return dir;
}

test("the pin is read out of the app's Cargo.lock", () => {
  const pin = readPin(read("src-tauri/Cargo.lock"));
  assert.match(pin.version, /^\d+\.\d+\.\d+$/);
  assert.match(pin.checksum, /^[0-9a-f]{64}$/);
});

test("with two webpki-roots versions locked, the app's reqwest decides which one", () => {
  const pkg = (name, version, deps = [], checksum = "") =>
    `[[package]]\nname = "${name}"\nversion = "${version}"\n${checksum && `checksum = "${checksum}"\n`}` +
    `dependencies = [\n${deps.map((d) => ` "${d}",\n`).join("")}]\n\n`;
  const lock =
    pkg("quorum-companion", "0.3.0", ["reqwest 0.12.28"]) +
    pkg("reqwest", "0.12.28", ["webpki-roots 1.0.12"]) +
    pkg("reqwest", "0.13.5", ["webpki-roots 2.0.0"]) +
    pkg("webpki-roots", "2.0.0", [], "b".repeat(64)) +
    pkg("webpki-roots", "1.0.12", [], "a".repeat(64));
  assert.deepStrictEqual(readPin(lock), { version: "1.0.12", checksum: "a".repeat(64) });
  assert.throws(() => readPin(lock.replace('"webpki-roots 1.0.12",', "")), /cannot find/);
});

test("every trust anchor must come with its certificate", () => {
  const anchor = [
    "  /*",
    "   * -----BEGIN CERTIFICATE-----",
    "   * MIIB",
    "   * -----END CERTIFICATE-----",
    "   */",
    "  TrustAnchor {",
    "  },",
    "",
  ].join("\n");
  assert.deepStrictEqual(readAnchors(anchor), [
    "-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----\n",
  ]);
  assert.throws(() => readAnchors(`${anchor}  TrustAnchor {\n  },\n`), /2 trust anchors.*1 cert/);
  assert.throws(() => readAnchors(""), /0 trust anchors/);
});

test("only an https URL names a hive", () => {
  assert.deepStrictEqual(readEndpoint("https://hive.example.dev/path"), {
    host: "hive.example.dev",
    port: 443,
  });
  assert.deepStrictEqual(readEndpoint("https://[::1]:8443"), { host: "::1", port: 8443 });
  for (const value of ["http://hive.example.dev", "hive.example.dev", ""]) {
    assert.throws(() => readEndpoint(value), /not an https URL/);
  }
});

// A self-signed CA and a leaf it signs for 127.0.0.1.
function certificates(dir) {
  const openssl = (...args) => execFileSync("openssl", args, { cwd: dir, stdio: "pipe" });
  const key = ["-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1", "-nodes"];
  for (const name of ["ca", "other"]) {
    openssl("req", "-x509", ...key, "-days", "2", "-subj", `/CN=Test ${name}`,
      "-keyout", `${name}.key`, "-out", `${name}.pem`);
  }
  openssl("req", ...key, "-subj", "/CN=hive", "-keyout", "leaf.key", "-out", "leaf.csr");
  fs.writeFileSync(path.join(dir, "ext"), "subjectAltName=IP:127.0.0.1\n");
  openssl("x509", "-req", "-in", "leaf.csr", "-CA", "ca.pem", "-CAkey", "ca.key",
    "-CAcreateserial", "-days", "2", "-extfile", "ext", "-out", "leaf.pem");
  return (file) => fs.readFileSync(path.join(dir, file), "utf8");
}

test("a handshake trusts only the roots it is given", async (t) => {
  const pem = certificates(tempDir(t));
  const server = tls.createServer({ key: pem("leaf.key"), cert: pem("leaf.pem") }, (s) => s.end());
  server.on("tlsClientError", () => {});
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const { port } = server.address();
  const hive = { host: "127.0.0.1", port };

  assert.equal(await handshake(hive, [pem("ca.pem")]), null);
  assert.equal(await handshake(hive, [pem("other.pem")]), "UNABLE_TO_VERIFY_LEAF_SIGNATURE");
  assert.equal(
    await handshake({ host: "localhost", port }, [pem("ca.pem")]),
    "ERR_TLS_CERT_ALTNAME_INVALID",
  );
  await new Promise((resolve) => server.close(resolve));
  await assert.rejects(handshake(hive, [pem("ca.pem")]), /ECONNREFUSED/);
});

test("each pair of handshake results maps to one verdict", async () => {
  const unknown = "UNABLE_TO_GET_ISSUER_CERT_LOCALLY";
  const run = async (release, main) =>
    assess({ release: "r", main: "m" }, async (set) => (set === "r" ? release : main), async () => {});
  assert.deepStrictEqual(await run(null, null), { action: "trusted", detail: null });
  assert.deepStrictEqual(await run(null, unknown), { action: "trusted", detail: unknown });
  assert.deepStrictEqual(await run(unknown, null), { action: "stranded", detail: unknown });
  assert.deepStrictEqual(await run(unknown, unknown), { action: "unrepaired", detail: unknown });
  for (const other of ["CERT_HAS_EXPIRED", "ERR_TLS_CERT_ALTNAME_INVALID"]) {
    assert.deepStrictEqual(await run(other, other), { action: "invalid", detail: other });
    assert.deepStrictEqual(await run(unknown, other), { action: "invalid", detail: other });
  }
});

test("no answer is retried, then reported as not checked", async () => {
  let calls = 0;
  const down = async () => {
    calls++;
    throw Object.assign(new Error("connect"), { code: "ETIMEDOUT" });
  };
  const result = await assess({ release: [], main: [] }, down, async () => {});
  assert.deepStrictEqual(result, { action: "unreachable", detail: "ETIMEDOUT" });
  assert.equal(calls, 3);
});

// Runs the workflow's step with the probe's plan line, an open tracking issue (or none) and
// that issue's body stubbed, and returns the exit status and the `gh issue` calls that write.
function step(t, plan, { number = "", body = "", url = "https://hive.example.dev" } = {}) {
  const lines = read(".github/workflows/hive-certificate-check.yml").split("\n");
  const start = lines.findIndex((line) => line.trim() === "run: |");
  assert.ok(start !== -1, "the workflow no longer has a run block");
  const script = lines.slice(start + 1).map((line) => line.slice(10)).join("\n");
  const dir = tempDir(t);
  const stubs = `
    gh() {
      case "$1 $2" in
        "api repos/o/r/releases/latest") echo v0.3.0 ;;
        "api -H") echo lock ;;
        "label view") ;;
        "issue list") echo "$NUMBER" ;;
        "issue view") printf '%s' "$BODY" ;;
        *) echo "$1 $2" >> "$RUNNER_TEMP/writes"; cp "$RUNNER_TEMP/issue-body.md" "$RUNNER_TEMP/written" 2>/dev/null || true ;;
      esac
    }
    node() { printf '%s\\n' "$PLAN"; }
  `;
  const run = spawnSync("bash", ["-c", `${stubs}\n${script}`], {
    encoding: "utf8",
    env: {
      PATH: process.env.PATH,
      GITHUB_REPOSITORY: "o/r",
      GITHUB_STEP_SUMMARY: path.join(dir, "summary"),
      RUNNER_TEMP: dir,
      HIVE_TLS_PROBE_URL: url,
      PLAN: plan,
      NUMBER: number,
      BODY: body,
    },
  });
  const file = (name) => (fs.existsSync(path.join(dir, name)) ? fs.readFileSync(path.join(dir, name), "utf8") : "");
  return { status: run.status, writes: file("writes").split("\n").filter(Boolean), body: file("written") };
}

const plan = (action, detail = "UNABLE_TO_GET_ISSUER_CERT_LOCALLY") => `${action}\t1.0.0\t1.0.1\t${detail}`;

test("a stranded release opens the tracking issue once, and a changed finding updates it", (t) => {
  const opened = step(t, plan("stranded"));
  assert.equal(opened.status, 0);
  assert.deepStrictEqual(opened.writes, ["issue create"]);
  assert.match(opened.body, /^Verdict: stranded\n/);
  assert.match(opened.body, /Cut a release from `main`/);

  const same = step(t, plan("stranded"), { number: "7", body: opened.body });
  assert.deepStrictEqual(same.writes, []);

  const worse = step(t, plan("unrepaired"), { number: "7", body: opened.body });
  assert.deepStrictEqual(worse.writes, ["issue edit", "issue comment"]);
  assert.match(worse.body, /no release repairs it/);
});

test("a trusted chain closes the tracking issue", (t) => {
  const { status, writes } = step(t, plan("trusted", "-"), { number: "7" });
  assert.equal(status, 0);
  assert.deepStrictEqual(writes, ["issue comment", "issue close"]);
});

test("a chain only main's set refuses fails the run, so the scheduled-run alert reports it", (t) => {
  const quiet = step(t, plan("trusted"));
  assert.equal(quiet.status, 1);
  assert.deepStrictEqual(quiet.writes, []);

  const recovered = step(t, plan("trusted"), { number: "7" });
  assert.equal(recovered.status, 1);
  assert.deepStrictEqual(recovered.writes, ["issue comment", "issue close"]);

  assert.equal(step(t, plan("trusted", "-")).status, 0);
});

test("an unchecked or unrepairable certificate fails the run and leaves the issue alone", (t) => {
  for (const action of ["unreachable", "invalid"]) {
    for (const number of ["", "7"]) {
      const { status, writes } = step(t, plan(action), { number });
      assert.equal(status, 1, action);
      assert.deepStrictEqual(writes, []);
    }
  }
});

test("an unset probe URL fails the run, so the scheduled-run alert reports it", (t) => {
  const { status, writes } = step(t, plan("stranded"), { url: "" });
  assert.equal(status, 1);
  assert.deepStrictEqual(writes, []);
});
