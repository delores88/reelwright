# Provider supervision provenance

The retained MIT notice is in LICENSE-CODACLAUDA. The source is delores88/codaclauda at commit `58712b2ef87878282bce9b2cc24079ec42667fad`.

- `src/windows_job.rs` copies the handle, pipe, quoting and OwnedProcess portions of `crates/coord-core/src/adapters.rs`. The CREATE_SUSPENDED launch, explicit handle list and kill-on-close Windows Job contain only this invocation's process tree.
- `src/session.rs` adapts the subscription environment filter and restricted Claude argument construction from that file. It also adapts the bounded newline reader and RPC initialization from `crates/coord-core/src/live_codex.rs`.
- Reelwright creates a new private stdio app-server and ephemeral thread for each stage. It has its own protocol state machine, script schema and project file transaction.
