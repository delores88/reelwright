# Reelwright in the DeloresAI Marketplace: release checklist

**Source:** the Marketplace Codex chat's answer of 2026-11-24, saved in full at `docs/inbox/codex-marketplace-2026-11-24.md`. It quoted the Marketplace source at commit `79dc5df` (in the Marketplace checkout). It is guidance, not an admission. Only the owner can ask that chat to admit, publish or change anything.

**The authoritative rule** is the runtime validator `packages/contracts/src/index.ts` (`manifestSchema`, line 344) in that source, not the exported JSON schema. Manifest objects are strict: unknown fields are rejected.

## What the answers mean for our design

| Question | Answer |
|---|---|
| May the app download the voice model, Blender and ffmpeg at first launch? | **Yes, the contract allows it,** if each one is declared. It is not pre-approval of the components |
| Are those downloads scanned by the Marketplace? | **No.** The scan covers the source and the installer only. We must never describe the downloads as Marketplace-scanned |
| Must the installer be signed? | **No.** "Unsigned, disclosed" is accepted. The first release ships unsigned; SmartScreen may prompt on a browser download (docs/RELEASE-KEYS.md) |
| Must the repo be public? | **No.** A private repo needs explicit distribution authorization in the manifest and access for the Marketplace's GitHub App |
| Will requiring an RTX card block installs? | **Yes, if declared as the baseline.** Declare the 2D baseline (`gpu: null`) and explain the 3D requirement in the description |

## Listing text, disclosures and the network audit
`docs/LISTING.md` holds the one-line summary, the description, the reviewer steps for the AI feature, every checklist disclosure (accounts and fees, local versus helper versus publishing data flows, file access, credentials, background activity, downloads, updates, privacy) and the host-by-host network audit. The manifest's listing fields quote it word for word. The `permissions.domains` list comes from `tools/release/component-inventory.json` (`domains`), which `gen_release.mjs` copies into the manifest, so change a host there and in LISTING.md section 5 together. Its "Ship gates" section lists what the installer must contain for the text to be true; on `main` at ff7aab1 it does not yet (engine programs, first-launch download and the Accounts screen are not wired).

## Release assets (one GitHub Release on delores88/reelwright)
- [ ] **`deloresai.manifest.json`**: exactly one, non-empty, at most 128,000 bytes.
- [ ] **The Windows x64 NSIS installer**, with a name that states the version, architecture and package family. The name must match the manifest's artifact entry exactly.
- [ ] **A SHA-256 list** of the final bytes (after any signing).
- [ ] **A payload SBOM** covering what actually ships, including native components. A source-only SBOM isn't enough.
- [ ] **Third-party notices and licenses** for everything shipped.
- [ ] **Release notes:** capabilities, permission and data changes, known issues, migration and rollback.
- [ ] **Committed lockfiles:** `Cargo.lock` and `package-lock.json` at their dependency roots.

## Manifest fields to fill (see the inbox file for the full list)
- [ ] **Identity:** `schemaVersion: 1`, `appId`, `name`, `slug`, `publisherId`; `repository { id, url }` with the real GitHub repo id; `release { id, tag, version, channel, sourceCommit }`.
- [ ] **Listing:** `summary`, `description`, `category: "creative"`.
- [ ] **Free:** `free { price: 0, trial: false, paidUnlocks: false, mandatoryDeveloperCredits: false }`.
- [ ] **Intelligence:** `intelligence`, `execution` (hybrid: local engine plus the user's Claude or Codex), `offline`, and `integrations` for Claude and Codex with cost disclosure.
- [ ] **Privacy:** `privacy { dataLeavesDevice, retention, telemetry }`.
- [ ] **Permissions:** `permissions { filesystem, credentials, domains, elevation, backgroundServices }`. `domains` lists every host the app contacts, including download mirrors and CDN redirect hosts, with no wildcards.
- [ ] **Voice model:** one `models` entry with name, exact immutable source, license (MIT), sha256, `unsafeDeserialization: false` and `remoteCode: false`. The weights are safetensors.
- [ ] **Downloads:** one `executableDownloads` entry for each of Blender and ffmpeg, with exact URL, sha256 and purpose. Mirrors are declared too.
- [ ] **Updates and rollback:** `updater { mode, coordination }` and `rollback { dataCompatible, backupRequired, notes }`.
- [ ] **Artifact:** `artifacts[0]`: `os: "windows"`, `architectures: ["x64"]`, `format: "nsis"`, the real installer `assetId` and `filename`, `installationAdapter: "windows-nsis"`, and `requirements { minimumOs, memoryGb, diskMb, gpu: null, runtimes }`.
  - `minimumOs` is a dotted version number we have actually tested.
  - `diskMb` must cover the installer **plus** the 3–4 GB of components and unpack space.
- [ ] **Private repo:** `sourceVisibility: "private"` and `distributionAuthorization { freeUse: true, marketplaceDistribution: true }`.
- [ ] **Artwork:**
  - `iconUrl`: square PNG or WebP, at least 512×512.
  - `thumbnailUrl`: 16:9, at least 1280×720, at a different URL from the icon.
  - At least one real app screenshot with alt text.
  - Images must be reachable by customers; a private repo's raw URLs are not.

## Scans the release must pass
- **Secrets (Gitleaks):** any exposed secret blocks, with no waivers.
- **Dependencies (Syft + Grype):** any high or critical vulnerability blocks, even with no fix available. Both the Cargo and npm ecosystems must be covered.
- **Malware (ClamAV):** on the installer and its contents.
- An incomplete scan (tool failure, stale database, missing coverage) counts as incomplete, never as clean.

## What we build because of this
1. **A component inventory file** in the repo: exact versions, URLs and mirrors, hashes, download and installed sizes, licenses, and how the catalog is trusted (first release: its SHA-256 is compiled into the component manager, no signing key; docs/RELEASE-KEYS.md). The Marketplace chat offered to pre-check it with the draft manifest, read-only.
2. **Setup screens that state the truth:** the installer is small, first-run setup downloads 3–4 GB, and first run needs the internet.
3. **CI checks that mirror the scans** (Gitleaks, Syft and Grype at the Marketplace's pinned versions), so a release never fails admission on something we could have caught.

## The package pipeline (tools/release)
**One command rebuilds everything** from whatever app is on the current checkout:

```
powershell -File tools/release/package.ps1 [-Out <new folder>] [-SkipBuild] [-DryRun]
```

For 0.5.9, set `RW_LINKEDIN_CLIENT_ID_FILE` to an absolute path outside the source checkout on the build host. The file contains only the approved public LinkedIn client ID. The build clears any inherited `RW_LINKEDIN_CLIENT_ID`, checks the file's ID against the SHA-256 pin in `tools/release/oauth-clients.json`, and verifies the staged desktop executable contains that ID. The release input records the boolean `linkedinClientConfigured`. A `-SkipBuild` run uses the registration already embedded in the staged executable. Changing it requires a fresh build.

Socials enables member sign-in on a PC with the matching registration in Windows Credential Manager. The private value stays on that PC. Other PCs offer guided export. Version 0.5.8 shipped with the public ID unset after LinkedIn declined OpenID permission for native PKCE.

It runs the secret-pattern scan, builds `rw-worker` and the Tauri NSIS installer under the build guard, proves the staged component manager accepts exactly the staged catalog (`check_catalog_pin.py`), then generates the release folder: the installer under its one Marketplace name (`Reelwright_<version>_x64-setup.exe`, Tauri's own name and the only one the in-app updater accepts), `deloresai.manifest.json`, `payload.cdx.json` (CycloneDX payload SBOM), `THIRD-PARTY-NOTICES.txt`, `RELEASE-NOTES.md`, `SHA256SUMS` and `TODO-LEAD.txt` (every value nobody has established). It uploads and publishes nothing. It also rewrites `tools/release/release-input.json` and `tools/release/licenses/`, which `rw-release dry-run` reads from the committed tree, so commit them.

| File | Role |
|---|---|
| `manifest.template.json` | The hand-edited manifest. A `TODO(lead): ...` string is an unestablished value; the Marketplace validator rejects it on purpose |
| `component-inventory.json` | Pinned first-launch components (voice model, Blender, ffmpeg), hosts, hashes, sizes, what is not yet pinned |
| `gen_release.mjs` | Builds the manifest, SBOM, notices, notes and hashes from the built installer, `Cargo.lock` and `app/package-lock.json` |
| `check_catalog_pin.py` | Proves the staged `rw-components.exe` accepts the staged catalog with no signature (trust `pinned`, the staged SHA-256) and refuses a one-byte change; `gen_release.mjs` requires its `catalog-check.json`. No signing key is involved (docs/RELEASE-KEYS.md) |
| `secret_scan.py` | Local approximation of Gitleaks `generic-api-key` (identifier with key/token/secret/auth/api/password/credential assigned a 10+ character string with a digit). Rename such constants `*_STORAGE_NAME`, `*_ENTRY` or `*_PREF` |
| `src/` | `rw-release dry-run`: the 18 checks that mirror the Marketplace's own |

The installer is not byte-reproducible (the NSIS output differs run to run), so hash the installer you will actually upload. The SBOM lists what is linked into the installer's programs; first-launch downloads are in `component-inventory.json` and the manifest, never described as Marketplace-scanned.

### Payload evidence and release identity (added with the release2 work)
- **Rust:** `build.ps1` builds `rw-worker` and the Tauri app through `cargo auditable` (install once with `cargo install cargo-auditable --locked`; Tauri's `--runner` is `tools/release/auditable-runner.cmd`). Syft then lists every linked crate from the executables (`cargo-auditable-binary-cataloger`).
- **npm:** the interface is bundled into the executable, and a directory scan never runs Syft's installed-package cataloger, so the only npm evidence Syft can read is a lock file. `stage_npm.mjs` ships the production-pruned `package-lock.json` (plus each package's `package.json` and license files) as `third-party/npm/` in the installer; `gen_release.mjs` checks it equals this checkout's pruned lock, and the dry run accepts `javascript-lock-cataloger` only for that one path.
- **Socials guides.** The installer places the first-party `kb/socials` files beside the app. The generator compares the installed file list and SHA-256 hashes with the release checkout and records each guide in the payload SBOM.
- **Notices:** `gen_release.mjs` expands the real installer, runs Syft with the Marketplace config and writes one notice row per Syft identity (including `file:NAME` rows for the installer programs and NSIS plugins). A row whose license text is missing is written as `PLACEHOLDER:` and fails the dry run's notices check.
- **One build provenance:** `build.ps1` records `build-provenance.json` (commit, SHA-256 of installer, both programs, `package-lock.json` and every `dist/` file). `gen_release.mjs` fails unless HEAD's shipping inputs (`app`, `crates`, `Cargo.toml`, `Cargo.lock`) equal that commit's, are committed and clean, and the staged bytes match the record.
- **Version:** release identity comes from `tauri.conf.json`: `x.y.z` is `stable`, `x.y.z-beta.N` is `beta` with GitHub `prerelease=true`; other labels are refused. `RW_RELEASE_VERSION=0.0.1-beta.1` overrides it for tests only.
- **Not covered locally:** ClamAV malware scanning. The Marketplace runs it at admission; `package.ps1`, `TODO-LEAD.txt` and `dry-run.json` (`notCovered`) all say so, and a local pass is never admission-equivalent.

### Status after release3 (2026-11-24) and the ship-day checklist
Local dry run: **12 of 18**. Open: the GitHub release, tag and asset (with the installer-bytes check and the `release.id` and `assetId` fields that depend on it), and the Grype database with the two Grype scans (207 MB, not downloaded). ClamAV is not covered locally. Details are in `spikes/s6-release/RESULT.md`. The listing screenshot is `tools/release/listing-media/screenshot-1.png`; it, the icon and the thumbnail are not uploaded anywhere yet.

**What the owner says, and to whom**
1. In the chat doing the release (the lead's): **"ship it"**. That covers merging the release branch, building the final package, creating the GitHub release and uploading the release assets to delores88/reelwright. In the same message they say whether the 207 MB Grype database download is approved; nothing downloads it otherwise.
2. In the **codex-marketplace** chat: **"deploy the Reelwright listing media"**. That puts `icon.png`, `thumbnail.png` and `screenshot-1.png` from `tools/release/listing-media/` at https://deloresai.com/media/reelwright/. Only that chat can do it, and only the owner can ask it. Admission is also that chat's, on the owner's word.

**Order of steps (after the owner says "ship it")**
1. Merge the release branch to main. Confirm the version in `app/src-tauri/tauri.conf.json` is the one to ship (`0.1.0` gives tag `v0.1.0`, stable, prerelease=false; the updater offers only stable releases, so every later release must be stable too).
2. Run `tools/release/package.ps1` on the merged main (guarded, clean tree). Commit the rewritten `tools/release/release-input.json` and `tools/release/licenses/`. That commit is the release commit: no later change to `app`, `crates`, `Cargo.toml` or `Cargo.lock`.
3. With the owner's approval, download the Grype database (`grype db update`, 207 MB). Within 72 hours run the dry run again: delete the old `dry-run` subfolder, then `package.ps1 -SkipBuild -DryRun -Out <same folder>`. Expect 15 of 18. A high or critical vulnerability blocks the release, even with no fix available.
4. Push main and the release tag at the exact release commit. Create the GitHub release as a draft using `gh release create <tag> --draft --verify-tag --notes-file <package>/RELEASE-NOTES.md`. For a stable version leave prerelease off. Upload the package's `Reelwright_<version>_x64-setup.exe` first and keep those installer bytes for the remaining checks.
5. From the tagged checkout, run `rw-release dry-run REPO MARKETPLACE_CHECKOUT NEW_OUTPUT_DIR LOCAL_NSIS_INSTALLER PACKAGE_RELEASE-NOTES.md` while authenticated to GitHub with push access. Supply the original package's notes alongside its SBOM, notices and checksum list. The dry run verifies the remote tag and installer against the local files. After all checks pass, `NEW_OUTPUT_DIR/release/` contains the six files for GitHub, including the manifest with the real IDs and checksums of all five distribution files.
6. Upload the five sidecars from `NEW_OUTPUT_DIR/release/` to the same draft: `deloresai.manifest.json`, `SHA256SUMS`, `payload.cdx.json`, `THIRD-PARTY-NOTICES.txt` and `RELEASE-NOTES.md`. Compare the draft's six uploaded names, byte sizes and SHA-256 digests with the final folder, then publish.
7. The owner tells codex-marketplace to deploy the listing media. Check that the icon, thumbnail and screenshot URLs resolve publicly.
8. The owner asks codex-marketplace to admit the release. ClamAV runs there, so a failure at that point is the first malware result anyone has.

## Ship day without Codex (2026-11-25, researched from the Marketplace source and earlier releases)
The Codex Marketplace chat used to do steps 7-8. How they actually work, with sources:
- **Listing media:** files on the Azure App Service site. Each file goes to `public/media/reelwright/` and `dist/web/media/reelwright/`. The earlier "added files only" route: get the deploy credential with `az webapp deployment list-publishing-credentials -g DeloresAI -n DeloresAI`, then HTTP PUT each file to `https://deloresai.scm.azurewebsites.net/api/vfs/site/wwwroot/<path>` with `If-None-Match: *` (example: TuningSpork 0.1.13, `marketplace-prerequisites/.local/release-0311/final-media/publish.mjs`). The site lists files at startup, so a new file may need one app restart before it is served. Only `https://deloresai.com/media/...` png/jpg/webp URLs are accepted. Uses the existing Azure CLI sign-in on the laptop (`~/.azure`); if it has expired, the owner runs `az login`. Needs the owner's OK: it changes the public site.
- **A first release is not discovered automatically.** The release webhook and the hourly check only look at apps that already exist. Reelwright's app record is created by one publisher submission, which the owner does in a browser:
  1. GitHub → Settings → Applications → Installed GitHub Apps → the DeloresAI app → Configure → Repository access → add `reelwright` → Save. The publisher page's "Authorize repositories" opens the same thing.
  2. deloresai.com/publisher → sign in → Connect/Reconnect GitHub if asked → New submission → paste or select the v0.1.0 release and its `deloresai.manifest.json` → Validate manifest → Save draft → Saved drafts → Submit for checks.
  3. Watch Release decisions. ClamAV and the other scans run there.
  After this first submission, automatic discovery is on, and later releases (0.1.1 onward) are picked up when they are published on GitHub.
- **Order of release assets:** create the GitHub release as a **draft**, upload the installer and every other asset including `deloresai.manifest.json` (from the dry run, which can read the draft's release and asset ids), then **publish**. Publishing before the manifest is attached makes later releases raise a "manifest missing" notice.
- **What Claude does:** package, dry run, the draft release and its assets, publishing, the media upload, checking that the URLs resolve, and watching the submission result. **What the owner does:** the GitHub App repository access and the publisher submission (both in their browser, with their sign-in), plus OKs for the Grype database (207 MB), publishing the release and changing the public site.

