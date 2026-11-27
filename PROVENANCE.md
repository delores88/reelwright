# Provenance

Reelwright's first-party code is licensed under the PolyForm Shield License 1.0.0 (the root `LICENSE`; Required Notice: Copyright (c) 2026 Ben Van Dorn / DeloresAI). It was MIT through 0.1.0; Ben chose PolyForm Shield for 0.1.1. The pieces below that came from Ben's own MIT-licensed apps (RTX Bridge, CodaClauda) keep their source notices here. This file records every piece that was copied or adapted from somewhere else: the source file, the commit, what was copied and what changed. Add a row before a copied piece is committed.

## RTX Bridge → `crates/rw-bridge` and the Machines screen

**Source:** RTX Bridge (formerly DGXBridge), repository `delores88/nvidialink`, MIT, copyright Ben Van Dorn / DeloresAI. It is Ben's own app, reused at his direction on 2026-11-24 (`docs/ARCHITECTURE.md` D15).

**Commit:** `dbc1e2ca769ef75f443ca3c72d7ff56de48e3667`, the released 0.6.4 source. It was read from the worktree at `C:/Users/Benny/.codex/worktrees/dgxbridge-multidevice/NVIDIALink`, read-only. Nothing in that worktree was changed.

The first pass of this work read the Desktop checkout, which sits at `5df7750` (0.4.0). Every piece below was then checked against `dbc1e2c`: the classification code, `parse_ssh_g`, `run_process` and their tests are byte-for-byte the same in both commits (compared with `diff`), and the trust flow, generated profile, file copy and Add a device wizard were redone from `dbc1e2c`, where they first exist.

Source files at `dbc1e2c`, with their SHA-256:

| File | SHA-256 |
|---|---|
| `crates/sparkdev/src/transport.rs` | `58686414bbb1eb7cea97947e1f40e254121916243a1892f6e0bbab4a0b72405b` |
| `crates/sparkdev/src/enroll.rs` | `aeeebdfca7d3b3e2b57ba064c32c5029bc75a984f63cd03ff6fec84a674b5ea1` |
| `crates/sparkdev/src/nodes.rs` | `95ccee7746fc203eccc8f507aa476bcf63d081c71489c762a38fa791c5e0115c` |
| `crates/sparkdev/src/state.rs` | `a57114af681c1f9bc667a78b16514315eaab17008abfdb70899fc98f092d96e9` |
| `crates/sparkdev/src/discover.rs` | `563467fb7caff47a3f293eb83e7f058931ee4355ad52e5b3b202a3e02f4e951b` |
| `ui/index.html` | `debae7c95d5929a394d4977f63c772f5d4c508e6d62b01fd1a358d76c13bce7b` |
| `ui/app.js` | `9d4889e3f0dbd3e37af5270d4fdbe1eaae2ec11df9f2b75a5596262d8aa502d2` |
| `docs/DESIGN.md` (design reference only) | `abf2f159845da256574057ea0293773f47166e3b1b65e762a84e29f118f333ed` |

### Copied pieces

"Copied" means the logic is unchanged. "Adapted" means the listed changes were made. Each region is also marked in the destination file with a `COPIED` or `ADAPTED` comment.

| Destination | Source (lines at `dbc1e2c`) | What | Status and changes |
|---|---|---|---|
| `rw-bridge/src/ssh.rs` | `transport.rs` 759–947 | `Phase`, `Failure`, the five marker tables, `openssh_own`, `lost`, `classify`, `authenticated`, `before_auth` | **Copied.** `authenticated` and `before_auth` are public. `Failure::status` (job-board wording) was not carried over. |
| `rw-bridge/src/ssh.rs` | `transport.rs` 948–968, 1082–1125 | `quiet`, `Finished`, `Ran`, `STDERR_GRACE`, `run_process` | **Copied.** Returns `std::io::Result` instead of `AppError`. |
| `rw-bridge/src/ssh.rs` | `transport.rs` 475–514, 529–560 | `AliasRoute`, `parse_ssh_g`, `alias_lookup_command`, `alias_route` | **Adapted.** `parse_ssh_g` also returns the alias's user, port and key-file references. Reelwright reads an owner's alias once, when a helper is added, and copies those references into its own profile; RTX Bridge dialed through the alias. The lookup takes only the target. |
| `rw-bridge/src/ssh.rs` | `transport.rs` 515–528, 1257–1316, 1323–1409 | `pin_file`, `Transport::dial_command`, the option list of `file_copy_command` | **Adapted.** Same pinned options. The `-F` profile and the pin file are always Reelwright's own. Address, user, port and key reference come from the generated profile. The remote command is a `&'static str`. scp gets `-s` (SFTP mode). |
| `rw-bridge/src/ssh.rs` tests | `transport.rs` 3648 onwards, 3032 onwards | `classify_reads_drops_and_unreachability_only_from_openssh_itself`, `ssh_g_parser_reads_hostname_and_detects_proxied_or_bound_routes` | **Copied**, without the `Failure::status` assertions. |
| `rw-bridge/src/ssh.rs` tests | `transport.rs` 2840, 3159 | `assert_pinned`, `every_ssh_dial_keeps_the_strict_pin` | **Adapted** to the profile-based dial. RTX Bridge forbade `UserKnownHostsFile` there; Reelwright requires its own. |
| `rw-bridge/src/trust.rs` | `enroll.rs` 57–79 | `resolve` (names to IPv4) | **Copied**, with Reelwright's messages. |
| `rw-bridge/src/trust.rs` | `enroll.rs` 117–137 | `device_dir` | **Adapted** as `helper_dir`: same "must be a real folder, never a link" rule, under `helpers/<id>`. |
| `rw-bridge/src/trust.rs` | `enroll.rs` 186–214 | `IdentityProbeFile`, `scanned_ed25519` | **Copied.** |
| `rw-bridge/src/trust.rs` | `enroll.rs` 216–229 | `identity_command` | **Adapted.** Same options (`-F NUL`, authentication off, `accept-new` only into a throwaway file, `GlobalKnownHostsFile=NUL`, ed25519 only). Uses the Windows-supplied `ssh.exe` and the login name `reelwright-identity-check`. **Differs from RTX Bridge:** it passes `-N` and no remote command (RTX Bridge sends `exit`), and is cut off after 12 s. |
| `rw-bridge/src/trust.rs` | `enroll.rs` 231–261 | `identity_error`, `keyscan_with` | **Adapted** as `identity_error`, `observe_with`: same three bounded causes, as Reelwright error cards. |
| `rw-bridge/src/trust.rs` | `enroll.rs` 280–285 | `fingerprint` | **Copied.** |
| `rw-bridge/src/trust.rs` | `enroll.rs` 295–302, 502–508 | `with_confirmed_host`, the re-check in `trust` | **Adapted.** An empty confirmation is refused too. There is no password, so it guards saving trust and the first sign-in. |
| `rw-bridge/src/trust.rs` | `enroll.rs` 304–322 | `profile_text`, `write_profile` | **Adapted.** Alias `reelwright-<id>`. The key is the owner's own, by reference, and the line is omitted when none is named. Adds `ForwardAgent no`. |
| `rw-bridge/src/trust.rs` tests | `enroll.rs` 834–980 | six tests | **Copied or adapted** as marked beside each test. |
| `rw-bridge/src/profile.rs` | `enroll.rs` 41–55, 102–115 | `validate_host`, `validate_user` | **Copied** as `validate_address`, `validate_user`, with Reelwright's messages. |
| `rw-bridge/src/profile.rs` | `state.rs` 293–309 | `validate_host` (plain-identifier rule) | **Copied** as `validate_plain`, used only for the alias an owner types. |
| `rw-bridge/src/profile.rs` | `nodes.rs` 79–95 | `validate_id` | **Adapted**: Reelwright's reserved words. |
| `rw-bridge/src/profile.rs` | `state.rs` 79–111, 497–515 | `with_config_lock`, `update_config`, `atomic_bytes` | **Adapted**: one lock file, read, change, validate, write a temporary file and rename it. Reads are bounded as in `nodes.rs`. |
| `rw-bridge/src/explain.rs` | `discover.rs` 345–383 | the order and markers that split a rejection | **Adapted** as `rejection`. All wording is new. |
| `rw-bridge/src/probe.rs` | `enroll.rs` 403–471 | `probe` | **Followed, not copied**: sign-in, system and GPU are separate checks. The WSL part was dropped; the shell check is new. |
| `rw-bridge/src/transfer.rs` | `transport.rs` 1323–1409 | `file_copy_command` | **Adapted**: plain names only, a working folder plus a bare file name on the local side, the pinned options. Remote paths are relative SFTP paths under the worker folder. RTX Bridge switches copies off for its Windows-WSL endpoints; Reelwright's worker is a native Windows program. |
| `rw-bridge/src/protocol.rs` | `transport.rs` 1336–1342 | the `plain` name rule | **Copied** as `plain_name`. |
| `app/src/screens/Machines.tsx`, `AddHelper.tsx` | `ui/index.html` 84, 172–208; `ui/app.js` 189–268 | the Devices list and the Add a device wizard (choose, verify the fingerprint, confirm) | **Adapted**, rewritten in SolidJS. No password step. The third step tests the sign-in, detects the GPU and installs the worker. All visual design is new; no CSS, artwork or connection visual was copied. |

### Design rules taken from RTX Bridge without copying code

- One fixed remote command; everything that varies travels on stdin (`docs/DESIGN.md`, "Remote helper command is fixed, never built from user argv"). Reelwright: `remote.rs`, `protocol.rs`.
- A request id recorded before sending, and a server that returns the original job for an identical repeat and refuses a different payload under a used id (`docs/DESIGN.md`, "Wire contract"). Reelwright: `Bridge::open_ledger`, `rw-worker/src/jobs.rs`.
- A failure before sign-in may be retried once; after sign-in nothing is re-run and the result is reported as unknown (`transport.rs`, `SESSION_UNSAFE`). Reelwright: `ssh::exchange`, `job.rs`, `explain::result_unknown`.
- The uploaded program's SHA-256 is checked on the helper before it is run (`docs/LINK.md`). Reelwright: `worker::install_on` and the `WORKER_PROMOTE` step in `remote.rs`, which are new code.
- Names are resolved to an address before trust, and one computer is one device (`enroll.rs` `resolve`, `refuse_duplicate`). Reelwright adds an allowed-ranges policy on the resolved address (`net.rs`, new code).

### Not carried over

Docker and runtimes, the scheduler, relays and the iroh link, phone pairing, the per-device key that RTX Bridge generates and its one-time password sign-in, Find my Spark and multi-address rediscovery, learned LAN routes, the WSL endpoint, the job board and the updater.

## Slot-lock pattern → `crates/rw-bridge/src/slots.rs`

**Source:** `anton_run.py` from Ben's earlier explainer tooling (Ben's own script, October 2026; not under version control, so there is no commit).

**What was taken:** the idea only: a slot is an entry on this computer's disk, a heartbeat every 30 seconds keeps it fresh, and a slot untouched for 5 minutes is stale and can be taken. **What changed:** rewritten in Rust; slots are per helper and per GPU; each slot reserves VRAM and admission checks a budget against a live `nvidia-smi` reading. No code was copied.

## Third-party

`crates/rw-bridge`, `crates/rw-worker` and `app/src-tauri` use only crates.io dependencies under their own licenses (see `Cargo.lock`). `app/` uses npm packages only at build time (`app/package-lock.json`). The app icons in `app/src-tauri/icons/` are copies from Reelwright's own brand package: `icon.ico` is `brand/final/icon.ico`, `32x32.png` is `brand/final/small/tile-32.png`, `128x128@2x.png` is `brand/final/tile-256.png` and `128x128.png` is that file scaled to 128. The rail mark `app/src/assets/reel-bloom-48.png` is `brand/final/small/tile-48.png`. The color values in `app/src/theme.css` are those of `brand/final/tokens.css` (each token names its source). All as the brand package stood on 2026-11-24; copy again if it changes.
