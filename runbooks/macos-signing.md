# Runbook: signing macOS releases with the stable self-signed identity

The project has no Apple Developer ID, so every macOS release is either
**ad-hoc signed** (the default) or signed with **one self-signed code-signing
certificate** kept as repository secrets. Why the second one matters is in
[docs/design.md](../docs/design.md#signing-and-permissions): macOS ties the
Microphone and Screen & System Audio Recording grants to the app's designated
requirement, which for an ad-hoc signature changes with every build, so an
update may ask for both permissions again. A certificate gives a requirement
that stays the same across builds as long as the **same certificate** signs
them.

Neither option is notarized: Gatekeeper still asks for **Open Anyway** once per
install. An Apple Developer ID with notarization would remove that step; it
needs a paid membership and is the stated direction once adoption justifies
the fee (decided on #153; see "Signing and permissions" in
[docs/design.md](../docs/design.md)). This runbook covers the identity
itself; the whole release procedure, with this identity as one of its gates,
is [release-cut.md](release-cut.md).

## Rules

- **Never commit the `.p12` or its password**, and never paste them in an
  issue, PR or log. They live only in the repository secrets and in one backup
  the owners control (for example a password manager).
- **Keep the same certificate for as long as possible.** The designated
  requirement pins the certificate's hash (`certificate leaf = H"..."`), so a
  new or renewed certificate changes it and every installed copy asks for
  both permissions again once, exactly like an ad-hoc update. Losing the
  `.p12` has the same effect.
- **Set all three secrets or none.** The release workflow fails a tag build
  that has only some of them, so a partial setup cannot silently ship ad-hoc.

## Create the certificate (owner, once)

On a Mac:

1. Open **Keychain Access**, then **Keychain Access, Certificate Assistant,
   Create a Certificate…**.
2. Name: `Hive Commons Companion` (any name works; it becomes
   `MACOS_SIGNING_IDENTITY`). Identity Type: **Self Signed Root**.
   Certificate Type: **Code Signing**.
3. Tick **Let me override defaults** and set the validity period to a long one
   (for example 3650 days), so the certificate does not have to be replaced and
   grants are not lost. Accept the other defaults.
4. In **My Certificates**, select the certificate together with its private key,
   then **File, Export Items…** as `.p12` with a strong password.

## Add the secrets (owner, once)

The certificate's common name must match exactly what you typed in step 2.

```sh
base64 -i companion-signing.p12 | gh secret set MACOS_SIGNING_P12 --repo hivecommons/quorum-companion
gh secret set MACOS_SIGNING_P12_PASSWORD --repo hivecommons/quorum-companion   # prompts for the value
gh secret set MACOS_SIGNING_IDENTITY --repo hivecommons/quorum-companion --body "Hive Commons Companion"
gh secret list --repo hivecommons/quorum-companion
```

Then store the `.p12` and its password in the owners' backup and delete the
local copy.

## Verify

The macOS job runs on a tag push, on a manual dry run of the release
workflow (Actions, release, Run workflow) and on its weekly scheduled dry run
from `main`, so the identity can be checked with
a dry run as soon as the secrets are added; the first tag after that is the
first time it ships in a release.

1. In the run of `release` (tag or dry run), the macOS job's **Stable signing
   identity (optional)** step prints `signing with the stable self-signed
   identity`.
2. Its **Verify the signature and its designated requirement** step prints a
   `designated =>` line with `certificate leaf = H"..."` and
   `macOS signature: stable`. With the secrets set, this step fails the job (and
   nothing is published) if the requirement is still an ad-hoc `cdhash`.
3. The release notes say "signed with the project's stable self-signed
   certificate" instead of "ad-hoc signed".
4. On a Mac, after installing it:

   ```sh
   codesign -d -r- "/Applications/Quorum Companion.app"
   ```

   shows the same `certificate leaf` requirement.

The first release signed this way still asks for both permissions once on Macs
that had an ad-hoc build, because the requirement changed. From the next release
on, an update keeps them.

## If the identity step fails

- `only N of ... are set`: add the missing secret, or remove all three to go
  back to ad-hoc, then push a new patch tag (never move a published tag; see
  [release-rollback.md](release-rollback.md)). The failed tag published nothing.
- `the stable identity was not applied`, or the build step cannot find the
  identity: check that `MACOS_SIGNING_IDENTITY` is the certificate's exact
  common name and that `MACOS_SIGNING_P12` is the base64 of a `.p12` holding
  both the certificate and its private key.

## Replace the certificate

Only when it expired, leaked or was lost. Create a new one as above, overwrite
the three secrets, and say in the next release's notes that macOS will ask
again once for Screen & System Audio Recording and Microphone.
