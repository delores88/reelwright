//! Version of the narrator timeline and the motion engine's per-scene SHA-256 receipts.
pub const FILM_PROTOCOL: u32 = 1;
pub const QUERY: &str = "--protocol-version";

pub fn declaration(sidecar: &str) -> serde_json::Value {
    let mut info = serde_json::json!({"ok":true, "sidecar":sidecar, "film_protocol":FILM_PROTOCOL});
    if sidecar == "rw-voice" {
        info["narration_plan"] = serde_json::json!(1);
    }
    if sidecar == "rw-motion" {
        info["captions"] = serde_json::json!(1);
        info["composition"] = serde_json::json!(2);
        info["render_plan"] = serde_json::json!(2);
    }
    info
}
