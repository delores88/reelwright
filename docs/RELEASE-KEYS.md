# Trusting the Reelwright component catalog

**First release: there is no signing key, and nothing for the owner to do.** The component manager's release build carries the SHA-256 of the catalog it ships with and accepts no other bytes. No key is generated, held, backed up or used, and no signature file ships.

## How the first release trusts the catalog

The catalog `components/vendor.windows-x64.json` names every first-launch download: its HTTPS sources, exact sizes and SHA-256 digests, unpack rules, generation and minimum app version. Whoever can change those bytes chooses what Reelwright downloads and unpacks, so the bytes must be authenticated before they are read.

- **The pin.** A release build of `rw-components` made without `RW_COMPONENT_PUBLIC_KEY_HEX` hashes the catalog at build time (`crates/rw-components/build.rs`) and compiles the digest in. `Component::open` then accepts only bytes with that SHA-256 (trust `"pinned"`), and checks the format, generation, components, HTTPS sources and minimum app version exactly as it does for a signed catalog. A changed catalog is refused with "this copy of Reelwright accepts only the download catalog it was built with". There is no `signingKeyId` in the listing; `catalogSha256` is the pin.
- **Why that is as strong as a signature here.** The catalog changes only with an app release. The manager and the catalog both ship inside the installer (`bin\rw-components.exe`, `bin\components\vendor.windows-x64.json`). The Marketplace admits the installer by its SHA-256 and the release lists it in `SHA256SUMS`. So the installer's hash covers the manager, the manager covers the pin, and the pin covers every source and payload hash in the catalog. There is no key to lose, leak or rotate.
- **What it does not do.** A catalog cannot change without a new installer. That is the one case a publisher key would serve ("Later" below).
- **No signature argument.** The manager's SIGNATURE argument is `-` for none. The Studio passes `-` when no signature file sits beside the catalog (`crates/rw-studio/src/engine_setup.rs`), and `rw-blender` carries `-` through its catalog snapshot. A pinned build ignores any signature it is given. A build with a key, and every development build, refuses `-`.
- **Development builds are unchanged.** Debug builds still verify the development signatures (`components/vendor.windows-x64.dev.sig`, trust `"development"`). Those keys are not trusted by any release.

### Building and proving it

Build with `RW_COMPONENT_PUBLIC_KEY_HEX` unset. `tools/release/build.ps1` builds `rw-components` like every other engine program.

```powershell
Remove-Item Env:RW_COMPONENT_PUBLIC_KEY_HEX -ErrorAction SilentlyContinue
. tools/release/build-guard.ps1   # under the build guard RW_BUILD_GUARD names, or directly without one
Invoke-Guarded cargo build --locked --release --manifest-path crates/rw-components/Cargo.toml
& <target>\release\rw-components.exe --app-version 0.0.1-beta.1 list components\vendor.windows-x64.json -
```

`tools/release/package.ps1` runs `tools/release/check_catalog_pin.py` on the staged build. It requires that the staged `rw-components.exe` accepts the staged catalog with `-` and the app's own version, that `list` reports trust `"pinned"` and the staged bytes' SHA-256, and that a copy with one byte changed (still valid JSON) is refused for the pin's reason. It writes `_stage\catalog-check.json`. `gen_release.mjs` refuses to build the package without that record. It also checks the record against the build provenance and writes the pinned SHA-256 into `payload.cdx.json` (`reelwright:component-catalog`) and `TODO-LEAD.txt`. `components/` is a shipping input, so the provenance checks refuse a dirty or changed catalog.

Measured on 2026-11-25 (branch `claude/pinned-catalog`, release build with no key): the pin is `258b2d980bd9556df5930835e5e247072fb1ac088556c065821292e4b247655b` (generation 3). `plan ... -` exited 0. `list ... -` reported trust `pinned` with no `signingKeyId`. A copy with its last byte changed was refused (exit 1), and a caller older than `0.0.1-beta.1` was refused.

### Changing the catalog

Edit `components/vendor.windows-x64.json`, advance its `generation`, commit and rebuild. The pin follows the committed bytes automatically. Any byte change counts, reformatting and line endings included (`components/.gitattributes` keeps the file LF). An installed older app refuses the new catalog by design. The new catalog reaches users in the new installer.

## The installer is not Authenticode-signed

The first release's Windows installer is not code-signed, and that is disclosed in the listing and the release notes. The Marketplace does not require a signature. Its catalog field reads `os-signature: not-required`, and PhaseForge 0.19.6 to 0.25.0 and DGX Bridge 0.6.2 were admitted unsigned. A browser-downloaded unsigned installer may show the SmartScreen "Windows protected your PC" prompt; the user chooses "More info", then "Run anyway". That prompt is general Windows behaviour and has not been measured for Reelwright. A certificate costs money and needs time to build a reputation, so the first release does without one.

## Later, optional: a publisher signing key

A key is worth having only if catalogs must change without a new installer, for example when a download mirror moves between app releases. Until then, do not create one. If it is ever needed, the Ed25519 verifier is still in `rw-components`: a build with `RW_COMPONENT_PUBLIC_KEY_HEX` set verifies a detached signature over the exact catalog bytes and behaves as it did before the pin (trust `"production"`). Make a new key for Reelwright. Never reuse PhaseForge's, which belongs to one purpose, sits unencrypted, was made by an agent and is being retired.

### Lessons from PhaseForge to apply first

These come from the PhaseForge chat's answer of 2026-11-25.

- **Pin a list of keys, not one.** Embed a second public key whose private half is an offline backup, so a lost or leaked key does not strand installed apps. Today's verifier takes exactly one key, so change that before the first key ships.
- **Bind each signature to its purpose.** Sign a fixed prefix such as `reelwright/component-catalog/v1` followed by the exact bytes, or require a fixed purpose field inside the catalog. Today's verifier signs the bare bytes, so change that before first use as well.
- **Choose expiry on purpose.** For a first-launch catalog, use the generation (an older catalog is already refused) and the minimum app version (already enforced), with no hard expiry date. Do not add fields that nothing enforces.
- **No agent ever touches the private file.** The owner generates and holds it. An agent never generates, reads, copies or derives from it. Claude's permission classifier refused even loading PhaseForge's seed to derive its public key. Wrap the ceremony in one owner-run script, as PhaseForge did. It refuses a non-interactive session, checks input hashes against a receipt, compares the derived public key with the pinned one and prints only true or false. It writes to a new folder, never overwrites, and verifies with the public key only.
- **The Marketplace secret scan rejects key-like literals.** It runs gitleaks on the GitHub source archive; PhaseForge 0.20.0 was rejected over one constant whose name ended in `_KEY`. Keep public keys in hex files or byte arrays, never in constants named like keys. Generate test private keys at test time, and run `python -I tools/release/secret_scan.py .` on the frozen source before publishing.
- **Keep the signing folder outside every sync root.** The Reelwright repo is inside OneDrive, so the signing folder must live somewhere else.

### The ceremony, when it is needed

1. The owner creates the key pair on a trusted workstation, in a private local folder outside source control and all sync roots, with a passphrase kept in their password manager and an encrypted offline recovery copy. Keep both out of terminals shared with agents, build jobs, chat and the board.

   ```powershell
   openssl genpkey -algorithm ED25519 -aes-256-cbc -out component-private.pem
   if ($LASTEXITCODE) { throw 'Key generation failed' }
   openssl pkey -in component-private.pem -pubout -out component-public.pem
   if ($LASTEXITCODE) { throw 'Public export failed' }
   python -c "from pathlib import Path; from cryptography.hazmat.primitives import serialization as s; from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PublicKey; k=s.load_pem_public_key(Path('component-public.pem').read_bytes()); assert isinstance(k,Ed25519PublicKey); Path('component-public.hex').write_bytes(k.public_bytes(s.Encoding.Raw,s.PublicFormat.Raw).hex().encode('ascii'))"
   if ($LASTEXITCODE) { throw 'Raw public export failed' }
   Get-FileHash -Algorithm SHA256 component-public.hex
   ```

   Record the SHA-256 of the 64-character public hex file in the release record. The builder receives only the public material and confirms its fingerprint with the owner independently.

2. Build the verifier with the public key. The build script rejects malformed hex and both development keys. A key change means rebuilding every shipped binary that embeds the verifier.

   ```powershell
   $env:RW_COMPONENT_PUBLIC_KEY_HEX = (Get-Content -Raw -LiteralPath $PublisherPublicHexPath).Trim()
   . tools/release/build-guard.ps1   # under the build guard RW_BUILD_GUARD names, or directly without one
   Invoke-Guarded cargo build --locked --release --manifest-path crates/rw-components/Cargo.toml
   if ($LASTEXITCODE) { throw 'Release verifier build failed' }
   ```

3. The owner signs the reviewed catalog bytes in their signing folder, after confirming the catalog's SHA-256 against the release record.

   ```powershell
   openssl pkeyutl -sign -rawin -inkey component-private.pem -in catalog.json -out catalog.signature.bin
   if ($LASTEXITCODE) { throw 'Signing failed' }
   openssl pkeyutl -verify -rawin -pubin -inkey component-public.pem -in catalog.json -sigfile catalog.signature.bin
   if ($LASTEXITCODE) { throw 'Independent signature verification failed' }
   python -c "from pathlib import Path; b=Path('catalog.signature.bin').read_bytes(); assert len(b)==64; Path('catalog.sig').write_bytes(b.hex().encode('ascii'))"
   if ($LASTEXITCODE) { throw 'Signature encoding failed' }
   ```

4. Ship the signature. Put the 128-character hex signature at `components/vendor.windows-x64.sig` and add it back to the `resources` in `tools/release/engine-programs.json`. The Studio passes it when present, and `check_catalog_pin.py` then expects trust `"production"` and a signature-rejected change. Check it offline with the built release executable:

   ```powershell
   & $ReleaseVerifier --app-version $AppVersion plan components\vendor.windows-x64.json components\vendor.windows-x64.sig
   if ($LASTEXITCODE) { throw 'Release verifier rejected the catalog' }
   ```

Any reformatting, newline conversion or change of encoding means signing the new bytes again. If the private key is lost or suspected compromised, stop signing with it. The owner must then authorize a new trust anchor and a rebuilt verifier before a replacement catalog is used.

[OpenSSL key generation](https://docs.openssl.org/3.0/man1/openssl-genpkey/) · [OpenSSL Ed25519 signing and verification](https://docs.openssl.org/3.0/man1/openssl-pkeyutl/)
