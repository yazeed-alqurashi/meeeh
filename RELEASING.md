# Releasing meeeh

Public releases are built, signed and published by GitHub Actions (`.github/workflows/release.yml`).
Installed copies of meeeh check the latest release, verify its signature and update themselves.

## One-time setup

1. Create the GitHub repository and push this source (personal artwork and keys are excluded by `.gitignore`).
2. Add a repository secret named `MEEEH_SIGNING_KEY` whose value is the contents of `keys/meeeh-signing.key`.
3. Keep a safe offline copy of `keys/meeeh-signing.key`. Without it no further updates can be published to
   installed copies; anyone who has it can publish updates they will accept.

## Publishing an update

1. Change `version` in `Cargo.toml` (for example `0.1.1`) and commit.
2. Tag and push: `git tag v0.1.1` then `git push origin main v0.1.1`.
3. The workflow tests, builds the public `meeeh.exe`, signs `update.json`, attaches the source code zip
   (GPL-3.0), and creates a **draft** release. Drafts are invisible to users and to installed copies.
4. Review the draft (download its `meeeh.exe` and try it), then press **Publish release**. Installed copies
   download it in the background and use it from their next start.

## What users download

Only `meeeh.exe`. Give friends the file from `Distribution\` (`powershell -File tools\make-distribution.ps1
-Repo owner/name`), or the `meeeh.exe` of a published release. It needs nothing else, and updates itself from then on.
License notices are inside the app (Settings > About > Licenses); the source code is on GitHub.

## What a release contains

- `meeeh.exe`: public build, no personal artwork, updates enabled for this repository.
- `update.json` + `update.json.sig`: version, size and SHA-256 of `meeeh.exe`, signed with ECDSA P-256.
- `meeeh-<version>-source.zip`: the corresponding source code. `LICENSE.txt`, `SHA256SUMS.txt`.

## Personal build

`powershell -File tools\build-release.ps1` builds the personal EXE with the private artwork (files kept only on
this PC). It has no update source, so it never replaces itself with a public build.
