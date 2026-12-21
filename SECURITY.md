# Security Policy

The companion captures meeting audio on a person's own computer, stores a
companion token in the OS keychain, and streams to a hive. We take the
security of that seriously. Thank you for disclosing vulnerabilities
responsibly.

## Reporting a Vulnerability

**Please do not report security vulnerabilities through public GitHub
issues, pull requests, discussions, or the Hive Commons Discord.** Public
reports expose users to the very weakness being reported before a fix is
available.

Report it privately by email to **security@hivecommons.dev**, the contact
published in the organization's
[security.txt](https://hivecommons.dev/.well-known/security.txt). If that
address is unreachable, contact a repository maintainer directly (see the
maintainers listed on the
[hivecommons organization](https://github.com/hivecommons)).

Please include:

- The affected component (the app, a capture helper, the upload path) and
  the commit or release version.
- A description of the issue and its potential impact.
- Steps to reproduce, with any proof-of-concept or logs.

Do not include live meeting audio, transcripts or tokens; redact them.

## What to Expect

We aim to acknowledge reports within 5 business days, investigate, and
coordinate a fix and disclosure timeline with you. Please allow a
reasonable time to remediate before public disclosure. With your
permission, we are happy to credit you for the report.

A fix for the current release ships as its own security-patch release
rather than waiting for the next scheduled one — the procedure is
[runbooks/release-cut.md](runbooks/release-cut.md), "Cut a security
patch" — so the coordinated timeline is the time to write and review the
fix, not the time to the next release train.

## Scope

Reports about the code in this repository are in scope: the app
(`src-tauri`), the per-OS capture helpers (`capture/`), and what the
release pipeline stages and pins. When in doubt, report it privately and
let us triage — we would rather hear about a non-issue than miss a real
one.
