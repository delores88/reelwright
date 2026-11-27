//! The MCP service and both provider adapters share the same native tool grants.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const COMMANDS: &[&str] = &[
    "film_state",
    "revise_pending_draft",
    "film_history",
    "search_music",
    "get_music",
    "set_sentence_text",
    "set_scene_params",
    "add_scene",
    "move_scene",
    "remove_scene",
    "take_pick",
    "undo",
    "redo",
    "asset_list",
    "asset_poster",
    "asset_words",
    "asset_index",
    "asset_add",
    "asset_remove",
    "validate_scenes",
    "replace_composition",
    "upgrade_scenes",
    "replace_scene",
    "expand_preset",
    "put_layer",
    "move_layer",
    "remove_layer",
    "get_style",
    "set_style",
    "list_looks",
    "get_look",
    "save_look",
    "apply_look",
    "list_brands",
    "get_brand",
    "save_brand",
    "apply_brand",
    "insert_sting",
    "set_format",
    "set_mix",
    "mix_preview",
    "render_film",
];
pub const WRITER_COMMANDS: &[&str] = &[
    "asset_list",
    "asset_poster",
    "asset_words",
    "validate_scenes",
    "expand_preset",
    "get_style",
    "list_looks",
    "get_look",
    "list_brands",
    "get_brand",
];
pub const MAX_FRAME: usize = 256 * 1024;
pub const MAX_POSTER: usize = 2 * 1024 * 1024;
pub const MAX_DRAFT_EDITS: usize = 64;
pub const MAX_DRAFT_EDIT_PATH_BYTES: usize = 1024;

pub fn draft_command(name: &str) -> bool {
    WRITER_COMMANDS.contains(&name)
        || matches!(
            name,
            "film_state" | "film_history" | "search_music" | "revise_pending_draft"
        )
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Call {
    pub id: String,
    pub command: String,
    pub args: Value,
}
impl Call {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.id.len() == 36 && super::interactive::uuid_like(&self.id),
            "invalid tool invocation"
        );
        validate_args(&self.command, &self.args)?;
        ensure!(
            serde_json::to_vec(self)?.len() <= MAX_FRAME - 2048,
            "tool call exceeds size bound"
        );
        Ok(())
    }
}

pub fn validate_args(command: &str, args: &Value) -> Result<()> {
    let keys: &[&str] = match command {
        "film_state" => &["offset", "limit", "scene_id", "view", "section"],
        "revise_pending_draft" => &["reviewed_draft_revision", "edits"],
        "film_history" => &["offset", "limit"],
        "search_music" => &["query"],
        "get_music" => &["reviewed_revision", "id"],
        "set_sentence_text" => &["reviewed_revision", "scene_id", "sentence_id", "text"],
        "set_scene_params" => &["reviewed_revision", "scene_id", "params"],
        "add_scene" => &["reviewed_revision", "scene", "before_scene_id"],
        "move_scene" => &["reviewed_revision", "scene_id", "before_scene_id"],
        "remove_scene" => &["reviewed_revision", "scene_id"],
        "take_pick" => &[
            "reviewed_revision",
            "scene_id",
            "sentence_id",
            "written_sha256",
            "seed",
        ],
        "undo" | "redo" | "asset_index" | "upgrade_scenes" | "mix_preview" => {
            &["reviewed_revision"]
        }
        "asset_list" => &["offset", "limit"],
        "asset_poster" | "get_look" | "get_brand" => &["id"],
        "asset_words" => &["id", "offset", "limit"],
        "asset_add" => &["reviewed_revision", "attachment_id"],
        "asset_remove" => &["reviewed_revision", "file", "expected_id"],
        "validate_scenes" => &["draft"],
        "replace_composition" => &["reviewed_revision", "script"],
        "replace_scene" => &["reviewed_revision", "scene_id", "scene"],
        "expand_preset" => &["name", "params", "scene_id"],
        "put_layer" => &["reviewed_revision", "scene_id", "layer", "before_layer_id"],
        "move_layer" => &[
            "reviewed_revision",
            "scene_id",
            "layer_id",
            "before_layer_id",
        ],
        "remove_layer" => &["reviewed_revision", "scene_id", "layer_id"],
        "get_style" | "list_looks" | "list_brands" => &[],
        "set_style" => &["reviewed_revision", "style"],
        "save_look" => &["library_revision", "style"],
        "save_brand" => &["library_revision", "brand"],
        "apply_look" | "apply_brand" => &["reviewed_revision", "library_revision", "id"],
        "insert_sting" => &["reviewed_revision", "which", "before_scene_id"],
        "set_format" => &["reviewed_revision", "aspect_ratio"],
        "set_mix" => &["reviewed_revision", "settings"],
        "render_film" => &["reviewed_revision", "captions"],
        _ => anyhow::bail!("command unavailable to this session"),
    };
    let args = args
        .as_object()
        .ok_or_else(|| anyhow::anyhow!("expected tool argument object"))?;
    let optional = |key: &str| {
        matches!(
            key,
            "offset" | "limit" | "before_scene_id" | "before_layer_id"
        ) || key == "scene_id" && matches!(command, "film_state" | "expand_preset")
            || command == "film_state" && matches!(key, "view" | "section")
    };
    ensure!(
        args.keys().all(|k| keys.contains(&k.as_str()))
            && keys.iter().all(|k| optional(k) || args.contains_key(*k)),
        "unexpected or missing tool arguments"
    );
    for revision in [
        "reviewed_revision",
        "library_revision",
        "reviewed_draft_revision",
    ]
    .into_iter()
    .filter(|k| keys.contains(k))
    {
        let digest = args[revision].as_str().unwrap_or_default();
        ensure!(
            digest.len() == 64 && digest.bytes().all(|c| c.is_ascii_hexdigit()),
            "Provide the current {revision} returned by the film or library."
        );
    }
    if command == "revise_pending_draft" {
        validate_draft_edits(&args["edits"])?;
    }
    if command == "film_state" {
        if let Some(view) = args.get("view") {
            ensure!(
                matches!(view.as_str(), Some("published" | "pending")),
                "Choose the published or pending film view."
            );
        }
        if let Some(section) = args.get("section") {
            ensure!(
                args.get("view").and_then(Value::as_str) == Some("pending")
                    && !args.contains_key("scene_id")
                    && matches!(section.as_str(), Some("style" | "brand")),
                "Read a style or brand section with the pending view and no scene_id."
            );
        }
    }
    Ok(())
}

fn validate_draft_edits(value: &Value) -> Result<()> {
    let edits = value
        .as_array()
        .filter(|ops| (1..=MAX_DRAFT_EDITS).contains(&ops.len()))
        .ok_or_else(|| anyhow::anyhow!("Provide between 1 and {MAX_DRAFT_EDITS} draft edits."))?;
    for edit in edits {
        let op = edit["op"].as_str().unwrap_or_default();
        let path = edit["path"].as_str().unwrap_or_default();
        let fields = edit
            .as_object()
            .ok_or_else(|| anyhow::anyhow!("Each draft edit must be an object."))?;
        ensure!(
            matches!(op, "add" | "remove" | "replace")
                && fields
                    .keys()
                    .all(|k| matches!(k.as_str(), "op" | "path" | "value"))
                && fields.contains_key("value") == (op != "remove"),
            "Use add or replace with a value, or remove with only the path."
        );
        ensure!(
            path.starts_with('/')
                && path.len() <= MAX_DRAFT_EDIT_PATH_BYTES
                && path
                    .split('~')
                    .skip(1)
                    .all(|s| matches!(s.as_bytes().first(), Some(b'0' | b'1'))),
            "Provide a JSON Pointer beginning with / and at most {MAX_DRAFT_EDIT_PATH_BYTES} bytes. Escape ~ as ~0 and / in a field name as ~1."
        );
    }
    Ok(())
}

/// Resolved by the host from the current turn. These fields are outside the provider's schema.
#[derive(Default)]
pub struct ToolHost<'a> {
    pub library: Option<&'a std::path::Path>,
    pub attachment: Option<&'a crate::attachments::Attachment>,
    pub poster_output: Option<&'a std::path::Path>,
}
impl ToolHost<'_> {
    pub(crate) fn bind(&self, request: &mut Value) {
        if let Some(v) = self.library {
            request["library"] = serde_json::json!(v);
        }
        if let Some(v) = self.attachment {
            request["attachment"] = serde_json::json!(v);
        }
        if let Some(v) = self.poster_output {
            request["poster_output"] = serde_json::json!(v);
        }
    }
}

pub fn poster_payload(path: &std::path::Path, reply: &Value) -> Result<String> {
    use anyhow::Context;
    use base64::{Engine, engine::general_purpose::STANDARD};
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let len = reply["byte_len"]
        .as_u64()
        .filter(|n| (4..=MAX_POSTER as u64).contains(n))
        .context("Invalid poster size.")?;
    ensure!(
        reply["ok"] == true && reply["mime"] == "image/jpeg",
        "Invalid poster receipt."
    );
    let file = crate::disk::regular(path, false, false, false)?;
    ensure!(file.metadata()?.len() == len, "Poster size changed.");
    let mut bytes = Vec::with_capacity(len as usize);
    file.take(len + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() == len as usize
            && bytes.starts_with(&[0xff, 0xd8])
            && bytes.ends_with(&[0xff, 0xd9])
            && reply["sha256"] == format!("{:x}", Sha256::digest(&bytes)),
        "Poster differs from its receipt."
    );
    Ok(STANDARD.encode(bytes))
}

/// Director sessions can mutate a film. The canonical name alone cannot
/// distinguish a different directory later put back at the same name.
pub fn folder_identity(path: &std::path::Path) -> Result<String> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO,
        FILE_READ_ATTRIBUTES, FileIdInfo, GetFileInformationByHandleEx,
    };
    // Store::open retains the selected directory chain while this is sampled.
    let dir = std::fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(3)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let mut info = std::mem::MaybeUninit::<FILE_ID_INFO>::uninit();
    let read = unsafe {
        GetFileInformationByHandleEx(
            dir.as_raw_handle(),
            FileIdInfo,
            info.as_mut_ptr().cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )
    };
    ensure!(read != 0, "cannot verify the Director film identity");
    let info = unsafe { info.assume_init() };
    Ok(format!(
        "{:016x}-{}",
        info.VolumeSerialNumber,
        hex::encode(info.FileId.Identifier)
    ))
}

/// A pinned pair from the same host-selected native engine installation. The
/// desktop calls the library in-process, so its own exe can be in another folder.
pub(crate) struct Editor {
    exe: std::path::PathBuf,
    _folder: crate::disk::Dir,
    _engine: std::fs::File,
    _coordinator: std::fs::File,
}
impl Editor {
    pub(crate) fn beside_engine(engine: &std::path::Path) -> Result<Self> {
        use anyhow::Context;
        use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
        ensure!(
            engine.is_absolute()
                && engine
                    .file_name()
                    .is_some_and(|n| n.eq_ignore_ascii_case("rw-agent-mcp.exe")),
            "expected installed agent MCP service"
        );
        let dir =
            crate::disk::Dir::root(engine.parent().context("missing engine directory")?, false)?;
        let pin = |p: &std::path::Path| -> Result<std::fs::File> {
            let f = std::fs::OpenOptions::new()
                .read(true)
                .share_mode(1)
                .custom_flags(0x00200000)
                .open(p)?;
            let meta = f.metadata()?;
            ensure!(
                meta.is_file() && meta.file_attributes() & 0x400 == 0,
                "expected regular installed helper"
            );
            Ok(f)
        };
        let exe = dir.path().join("rw.exe");
        Ok(Self {
            _engine: pin(engine)?,
            _coordinator: pin(&exe)?,
            _folder: dir,
            exe,
        })
    }

    pub(crate) fn execute(
        &self,
        film: &std::path::Path,
        request: Value,
        check: &mut dyn FnMut() -> Result<()>,
    ) -> Result<Value> {
        self.run("director-tool", film, request, check)
    }
    pub(crate) fn writer_call_checked(
        &self,
        film: &std::path::Path,
        mut request: Value,
        host: ToolHost<'_>,
        check: &mut dyn FnMut() -> Result<()>,
    ) -> Result<Value> {
        ensure!(
            request["command"]
                .as_str()
                .is_some_and(|c| WRITER_COMMANDS.contains(&c)),
            "Writer tool unavailable."
        );
        host.bind(&mut request);
        self.run("writer-tool", film, request, check)
    }

    fn run(
        &self,
        mode: &str,
        film: &std::path::Path,
        request: Value,
        check: &mut dyn FnMut() -> Result<()>,
    ) -> Result<Value> {
        use anyhow::Context;
        use std::time::{Duration, Instant};
        let cwd = tempfile::tempdir()?;
        let args = [mode.into(), "--project".into(), film.as_os_str().into()];
        let timeout = match request["command"].as_str() {
            Some("asset_index" | "asset_add" | "asset_remove" | "mix_preview" | "render_film") => {
                3600
            }
            Some("get_music") => 60,
            Some(
                "validate_scenes"
                | "save_brand"
                | "apply_brand"
                | "save_look"
                | "apply_look"
                | "replace_composition"
                | "revise_pending_draft",
            ) => 180,
            Some("search_music") => 20,
            _ => 10,
        };
        check()?;
        let mut child = super::Session::spawn(
            &self.exe,
            &args,
            cwd.path(),
            Instant::now() + Duration::from_secs(timeout),
        )?;
        let result = (|| -> Result<Value> {
            ensure!(
                serde_json::to_vec(&request)?.len() <= MAX_FRAME,
                "oversized editor envelope"
            );
            child.message_checked(request, check)?;
            child.close_input();
            let line = child
                .line_checked(check)?
                .context("editor returned no receipt")?;
            ensure!(
                line.len() <= MAX_FRAME - 128 && child.line_checked(check)?.is_none(),
                "invalid editor reply"
            );
            let reply: Value = serde_json::from_slice(&line)?;
            ensure!(reply["ok"].as_bool().is_some(), "invalid editor result");
            if reply["ok"] == false {
                let code = reply["code"].as_str().context("missing refusal code")?;
                let msg = reply["message"]
                    .as_str()
                    .context("missing refusal reason")?;
                ensure!(
                    code.len() <= 80
                        && code.bytes().all(|c| c.is_ascii_lowercase() || c == b'_')
                        && msg.len() <= 2048,
                    "invalid editor refusal"
                );
            }
            Ok(reply)
        })();
        child.finish(result, check)
    }
}

pub(crate) fn installed_editor() -> Result<Editor> {
    let engine = std::env::var_os("RW_AGENT_MCP_EXE")
        .map(std::path::PathBuf::from)
        .unwrap_or(std::env::current_exe()?.with_file_name("rw-agent-mcp.exe"));
    Editor::beside_engine(&engine)
}

pub fn writer(
    project: &std::path::Path,
    provider: &str,
    reviewed: &str,
    name: &str,
    args: &Value,
) -> Result<Value> {
    writer_checked(project, provider, reviewed, name, args, &mut || Ok(()))
}
pub(crate) fn writer_checked(
    project: &std::path::Path,
    provider: &str,
    reviewed: &str,
    name: &str,
    args: &Value,
    check: &mut dyn FnMut() -> Result<()>,
) -> Result<Value> {
    validate_args(name, args)?;
    let request = serde_json::json!({"protocol":1,"provider":provider,"session_id":"writer-validation","turn_id":reviewed,
        "call_id":"validate-candidate","base_revision":reviewed,"command":name,"args":args});
    installed_editor()?.writer_call_checked(project, request, ToolHost::default(), check)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn host_only_paths_and_attachments_are_never_tool_arguments() {
        let revision = "a".repeat(64);
        for (command, args) in [
            (
                "asset_add",
                json!({"reviewed_revision":revision,"attachment_id":"a","attachment":{"file":"another-film"}}),
            ),
            (
                "asset_poster",
                json!({"id":revision,"poster_output":"another-film.jpg"}),
            ),
            ("list_brands", json!({"library":"another-library"})),
            (
                "validate_scenes",
                json!({"draft":{},"base_revision":revision}),
            ),
        ] {
            assert!(validate_args(command, &args).is_err(), "{command}");
        }
        assert!(
            validate_args(
                "asset_add",
                &json!({"reviewed_revision":revision,"attachment_id":"a"})
            )
            .is_ok()
        );
    }

    #[test]
    fn applied_design_requires_both_film_and_library_revisions() {
        let revision = "f".repeat(64);
        for command in ["apply_look", "apply_brand"] {
            assert!(
                validate_args(command, &json!({"id":"night","library_revision":revision})).is_err()
            );
            assert!(
                validate_args(command, &json!({"id":"night","reviewed_revision":revision}))
                    .is_err()
            );
            assert!(
                validate_args(
                    command,
                    &json!({"id":"night","reviewed_revision":revision,"library_revision":"stale"})
                )
                .is_err()
            );
            assert!(
                validate_args(
                    command,
                    &json!({"id":"night","reviewed_revision":revision,"library_revision":revision})
                )
                .is_ok()
            );
        }
    }

    #[test]
    fn pending_draft_reads_and_writes_are_bounded_and_revision_scoped() {
        let valid = json!({"op":"replace","path":"/style/a~1b~0c","value":null});
        let args =
            |edits| serde_json::json!({"reviewed_draft_revision":"a".repeat(64),"edits":edits});
        let edit = |edits| validate_args("revise_pending_draft", &args(edits));
        assert!(edit(vec![valid.clone(); MAX_DRAFT_EDITS]).is_ok());
        assert!(edit(vec![valid.clone(); MAX_DRAFT_EDITS + 1]).is_err());
        assert!(edit(vec![]).is_err());
        for path in [
            "".to_owned(),
            "brand".into(),
            "/bad~2".into(),
            "/bad~".into(),
            format!("/{}", "é".repeat(MAX_DRAFT_EDIT_PATH_BYTES / 2)),
        ] {
            assert!(edit(vec![json!({"op":"remove","path":path})]).is_err());
        }
        assert!(
            validate_args(
                "revise_pending_draft",
                &json!({
            "reviewed_revision":"a".repeat(64),"edits":[valid]})
            )
            .is_err()
        );
        assert!(
            validate_args(
                "film_state",
                &json!({"view":"pending","section":"brand","offset":10,"limit":20})
            )
            .is_ok()
        );
        for page in [
            json!({"view":"published","section":"style"}),
            json!({"section":"brand"}),
            json!({"view":"pending","section":"brand","scene_id":"intro"}),
            json!({"view":"pending","section":"script"}),
        ] {
            assert!(validate_args("film_state", &page).is_err());
        }
    }

    #[test]
    fn stale_or_oversized_poster_receipts_cannot_supply_an_image() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("poster.jpg");
        std::fs::write(&path, [0xff, 0xd8, 0xff, 0xd9])?;
        for size in [4, MAX_POSTER as u64 + 1] {
            assert!(
                poster_payload(
                    &path,
                    &json!({"ok":true,"mime":"image/jpeg","byte_len":size,
                "sha256":"e".repeat(64)})
                )
                .is_err()
            );
        }
        Ok(())
    }
}
