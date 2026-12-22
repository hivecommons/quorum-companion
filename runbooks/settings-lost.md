# Runbook: the companion's settings came back empty

Use this when a person reports that the companion looks freshly installed after
a crash or power loss: the hive URL, host name and speech device are empty in
Settings, the toggles are back at their defaults, and the status line under the
token field says **Your settings were lost** instead of **No token saved yet.**

The cause is a `settings.json` that exists but cannot be read or parsed — most
often a crash or power loss while Settings was being saved left the file
truncated. The companion's answer to such a file is the defaults, which is why
everything reads as new; what makes it a loss and not a reset is the token: it
is kept in the OS credential store under an account that is the hive URL, so an
emptied hive URL strands it there — the token still exists but nothing looks it
up. Since the fix for
[#360](https://github.com/hivecommons/quorum-companion/issues/360), saves write
the file atomically (a temporary file renamed over the old one, the pattern the
diagnostics log's compaction already used), so a crash mid-save can no longer
produce a truncated file; this runbook covers the copies that already have one,
and any other unreadable file (permissions, a full disk at save time).

## Detect

- The Settings status line says **Your settings were lost** and names the
  recovery (see Recover, below).
- The diagnostics log has one `config` line for it: component `config`, kind
  `config`, operation `load settings`, error `settings could not be read; the
  defaults are in use: <reason>`. It is recorded once per launch while the
  damaged file is in place, so it tells "configuration lost" from "never
  configured" (a computer never configured has no such line). The log's
  location is in the README, "Diagnostics".
- The damaged file is left exactly as it was found, in the app's settings
  folder:
  - macOS: `~/Library/Application Support/dev.hivecommons.quorum-companion/settings.json`
  - Windows: `%APPDATA%\dev.hivecommons.quorum-companion\settings.json`
  - Linux: `~/.config/dev.hivecommons.quorum-companion/settings.json`

  Nothing rewrites it until the person saves Settings, so it can be inspected
  or copied aside for recovery (the host name and speech device choice, for
  example, may still be readable in the intact part of the file).

## Recover

1. Re-enter the **same hive URL** the person paired before (the same string,
   including how it ended: the account ignores a trailing slash, nothing else).
   The token is still in the credential store under that URL's account, so
   re-entering the URL is enough — the status line changes to **Token saved in
   your system's credential store.** and no new token is needed. Press **Test
   connection** to confirm.
2. Only if the status line still says **No token saved yet.** after re-entering
   the URL is the store entry gone (a different URL than before, or the entry
   was removed): create a new companion token in the hive's dashboard and paste
   it, as on first launch.
3. Re-set the other settings (host name, speech device, toggles) from what the
   person wants; the damaged file's readable part may help. Saving writes a
   fresh, complete `settings.json` (atomically) and replaces the damaged one.

Saving Settings is the whole fix; there is nothing else to clean up, and the
temporary file a save may leave behind on a full disk (`settings.json.tmp` in
the same folder) is overwritten by the next successful save.

## After

- **Test connection** answers **Connected**, and a call captures as before.
- If the same person reports lost settings twice on a fixed build (one that
  saves atomically), the file is being damaged by something outside the app —
  check the folder's permissions and the disk; fix the cause on a branch with a
  test and a `CHANGELOG.md` line, as `CONTRIBUTING.md` asks.
