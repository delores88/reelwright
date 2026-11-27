//! Content-bound compositor jobs carried by the existing v3 job ledger and transfer.
use super::{InputFile, Inventory, JobSpec, Receipt, ReceiptState, receipt_owned, safe_file_name};
use serde_json::Value;
use std::collections::BTreeSet;

/// A virtual program, resolved by the worker to its own installed runtime.
/// It cannot name a Windows program on a worker which predates this operation.
pub const PROGRAM: &str = "reelwright:render-plan-v2";
pub const FEATURE: &str = "render_plan_v2";
pub const MAX_PLAN_BYTES: u64 = 8 * 1024 * 1024;

pub fn hash(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

pub fn capability(motion: &str, ffmpeg: &str) -> String {
    format!("{FEATURE}:{motion}:{ffmpeg}")
}

pub fn spec(motion: &str, ffmpeg: &str) -> Option<JobSpec> {
    (hash(motion) && hash(ffmpeg)).then(|| JobSpec {
        program: PROGRAM.into(),
        args: vec![motion.into(), ffmpeg.into()],
        cwd: None,
        env: Default::default(),
        timeout_s: Some(3600),
    })
}

pub fn runtimes(job: &JobSpec) -> Option<(&str, &str)> {
    let [motion, decoder] = job.args.as_slice() else {
        return None;
    };
    (spec(motion, decoder).as_ref() == Some(job)).then_some((motion, decoder))
}

/// Only the named plan and its exact dependencies may enter a scene job.
/// The motion runtime validates the full scene and design schema again.
pub fn inventory(plan: &Value, files: &[InputFile]) -> bool {
    if plan["version"] != 2 || !plan["scene"].is_object() {
        return false;
    }
    let Some(inputs) = plan["inputs"].as_array() else {
        return false;
    };
    let Some(manifest) = files.iter().find(|i| i.name == "plan.json") else {
        return false;
    };
    if manifest.size == 0 || manifest.size > MAX_PLAN_BYTES || inputs.len() + 1 != files.len() {
        return false;
    }
    let mut listed = BTreeSet::new();
    for input in inputs {
        let (Some(name), Some(asset), Some(digest), Some(size)) = (
            input["name"].as_str(),
            input["asset"].as_str(),
            input["sha256"].as_str(),
            input["size"].as_u64(),
        ) else {
            return false;
        };
        if !hash(digest)
            || asset != digest
            || !safe_file_name(name)
            || !name.split_once('.').is_some_and(|(stem, extension)| {
                stem == digest
                    && !extension.is_empty()
                    && extension.bytes().all(|b| b.is_ascii_alphanumeric())
            })
            || !listed.insert(name.to_ascii_lowercase())
            || !files
                .iter()
                .any(|f| f.name == name && f.sha256 == digest && f.size == size)
        {
            return false;
        }
    }
    true
}

pub fn complete(receipt: &Receipt, id: &str, digest: &str, owner: &str) -> bool {
    receipt_owned(receipt, id, digest, owner)
        && receipt.state == ReceiptState::Finished
        && receipt.exit_code == Some(0)
        && !receipt.cancelled
        && !receipt.timed_out
        && receipt.inventory == Inventory::Complete
        && receipt.outputs_skipped == 0
        && receipt.outputs.len() == 2
        && ["receipt.json", "scene.mp4"].iter().all(|name| {
            receipt
                .outputs
                .iter()
                .any(|f| f.name == *name && f.size > 0 && hash(&f.sha256))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn fixed_program_and_declared_file_inventory_agree_on_exact_bytes() {
        let id = "a".repeat(64);
        let mut job = spec(&id, &id).unwrap();
        assert!(runtimes(&job).is_some());
        job.env.insert("PATH".into(), "elsewhere".into());
        assert!(runtimes(&job).is_none());
        let name = format!("{id}.png");
        let plan = json!({"version":2,"scene":{},"inputs":[{"name":name,"asset":id,"sha256":id,"size":48}]});
        let mut files = vec![
            InputFile {
                name: "plan.json".into(),
                sha256: "b".repeat(64),
                size: 123,
            },
            InputFile {
                name,
                sha256: id,
                size: 48,
            },
        ];
        assert!(inventory(&plan, &files));
        files[1].size += 1;
        assert!(!inventory(&plan, &files));
        assert!(!inventory(&plan, &files[..1]));
    }

    #[test]
    fn only_complete_owner_bound_scene_and_receipt_are_eligible_for_fetch() {
        let sha = "f".repeat(64);
        let mut receipt:Receipt=serde_json::from_value(json!({"request_id":"scene-1","digest":sha,
            "owner":"workstation","state":"finished","started_at":10,"exit_code":0,"inventory":"complete",
            "outputs":[{"name":"scene.mp4","size":512,"sha256":sha},{"name":"receipt.json","size":97,"sha256":sha}]
        })).unwrap();
        assert!(complete(&receipt, "scene-1", &sha, "workstation"));
        assert!(!complete(&receipt, "scene-1", &sha, "other"));
        receipt.outputs.pop();
        assert!(!complete(&receipt, "scene-1", &sha, "workstation"));
    }
}
