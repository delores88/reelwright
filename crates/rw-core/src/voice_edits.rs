//! User-selected narration inputs. Only the native film edit entry point calls these.
use crate::{
    dirs::disk,
    project::{self, Project, digest},
    review::{NarrationInputs, narration_inputs},
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    path::Path,
};

mod line_take;
pub use line_take::{additional_take, TakeSynthesis};

#[derive(Default)]
pub(crate) struct Pins {
    directory: Option<disk::ProjectDir>,
    files: Vec<File>,
    narration: Option<NarrationInputs>,
}

pub(crate) fn supported(command: &str) -> bool {
    matches!(command, "take_pick" | "select_pronunciation_dictionary")
}

fn stem(identity: &Value) -> Result<String> {
    // Match Narrator::take_stored's ordinary serde_json serialization exactly.
    let hash = project::hash_reader(serde_json::to_vec(identity)?.as_slice())?;
    Ok(format!("take-{}", &hash[..16]))
}

const MAX_SIDECAR_BYTES: u64 = 4 * 1024 * 1024;

fn valid_take_name(name: &str) -> bool {
    name.strip_prefix("take-").is_some_and(|hex| {
        hex.len() == 16
            && hex
                .bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
    })
}

struct ReadBudget {
    remaining: u64,
    truncated: bool,
}

impl ReadBudget {
    fn charge(&mut self, file: &File) -> Result<()> {
        let size = file.metadata()?.len();
        let Some(left) = self.remaining.checked_sub(size) else {
            self.truncated = true;
            anyhow::bail!("take discovery byte limit");
        };
        self.remaining = left;
        Ok(())
    }
}

fn sidecar(dir: &Path, name: &str, budget: &mut ReadBudget) -> Result<(File, Value)> {
    let path = dir.join(name).with_extension("json");
    let file = disk::project_regular(&path, false, false, false)
        .context("selected take is not stored for the current voice and sentence")?;
    ensure!(
        file.metadata()?.len() <= MAX_SIDECAR_BYTES,
        "invalid take sidecar size"
    );
    budget.charge(&file)?;
    let side: Value = serde_json::from_reader(&file).context("invalid take sidecar")?;
    Ok((file, side))
}

fn picks(p: &Project) -> Result<&[Value]> {
    p.state
        .stages
        .get("voice")
        .filter(|stage| stage.status == "done")
        .and_then(|stage| stage.report["picks"].as_array())
        .map(Vec::as_slice)
        .context("make the narration before choosing a take")
}

fn matching_pick<'a>(
    picks: &'a [Value],
    scene: &str,
    ordinal: usize,
    written: &str,
) -> Result<&'a Value> {
    picks
        .iter()
        .find(|r| {
            r["scene"] == scene
                && r["sentence"].as_u64() == Some(ordinal as u64 + 1)
                && r["text"] == written
        })
        .context("no reviewed take for this written sentence")
}

fn reviewed_take(
    dir: &Path,
    narration: &NarrationInputs,
    pick: &Value,
    written: &str,
    budget: &mut ReadBudget,
) -> Result<(String, File, Value)> {
    let spoken = narration.dictionary.as_ref().map_or_else(
        || written.to_owned(),
        |dict| rw_pronounce::dict::apply(written, dict).text,
    );
    let recorded = pick["spoken_text"].as_str().unwrap_or(written);
    ensure!(
        recorded == spoken,
        "the spoken sentence changed; make the narration before choosing a take"
    );
    // A moved film uses its pinned directory. Only take the native leaf from the receipt.
    let reported = Path::new(pick["take"].as_str().context("missing reviewed take")?);
    let original = reported
        .file_stem()
        .and_then(|s| s.to_str())
        .context("invalid reviewed take name")?;
    ensure!(
        reported.extension().is_some_and(|s| s == "wav") && valid_take_name(original),
        "invalid reviewed take name"
    );
    let (file, reviewed) = sidecar(dir, original, budget)?;
    let identity = &reviewed["identity"];
    ensure!(
        stem(identity)? == original
            && identity["narrator"].is_object()
            && identity["prepared"].is_array()
            && identity["text"] == spoken
            && identity["seed"].is_u64()
            && identity["seed"] == pick["take_seed"],
        "reviewed take does not match the current sentence and voice"
    );
    Ok((original.to_owned(), file, reviewed))
}

fn verified_audio(dir: &Path, name: &str, side: &Value, budget: &mut ReadBudget) -> Result<File> {
    let path = dir.join(name).with_extension("wav");
    let file = disk::project_regular(&path, false, false, false)
        .context("selected take audio is missing or unsafe")?;
    budget.charge(&file)?;
    let sha = project::hash_reader(&file)?;
    ensure!(
        side["wav_sha256"] == sha,
        "selected take audio checksum changed"
    );
    Ok(file)
}

fn check_take(
    p: &Project,
    scene: &str,
    ordinal: usize,
    written: &str,
    seed: u64,
    pins: &mut Pins,
) -> Result<()> {
    let pick = matching_pick(picks(p)?, scene, ordinal, written)?;
    let narration = narration_inputs(p)?;
    let directory = p.root.sub(Path::new("voice/takes"), false)?;
    let dir = directory.path();
    let mut budget = ReadBudget {
        remaining: u64::MAX,
        truncated: false,
    };
    let (original, file, reviewed) = reviewed_take(dir, &narration, pick, written, &mut budget)?;
    pins.files.push(file);
    pins.narration = Some(narration);
    let mut identity = reviewed["identity"].clone();
    identity["seed"] = seed.into();
    let name = stem(&identity)?;
    let selected = if name == original {
        reviewed
    } else {
        let (file, side) = sidecar(dir, &name, &mut budget)?;
        pins.files.push(file);
        side
    };
    ensure!(
        selected["identity"] == identity,
        "take belongs to a different narrator or spoken sentence"
    );
    let file = verified_audio(dir, &name, &selected, &mut budget)?;
    pins.files.push(file);
    pins.directory = Some(directory);
    Ok(())
}

pub(crate) struct CandidatePage {
    pub seeds: Vec<Vec<u64>>,
    pub selected: Vec<Option<u64>>,
    pub truncated: bool,
}

const MAX_TAKES_PER_SENTENCE: usize = 20;
const MAX_DIRECTORY_ENTRIES: usize = 2048;

fn family(identity: &Value) -> Result<String> {
    let mut same_voice_and_text = identity.clone();
    ensure!(same_voice_and_text.is_object(), "invalid take identity");
    same_voice_and_text["seed"] = 0u64.into();
    // Preserve the narrator's native serialization just as stem() and take_pick do.
    project::hash_reader(serde_json::to_vec(&same_voice_and_text)?.as_slice())
}

impl CandidatePage {
    fn include(&mut self, line: usize, seed: u64, preferred: Option<u64>) {
        let seeds = &mut self.seeds[line];
        if preferred == Some(seed) {
            self.selected[line] = Some(seed);
        }
        if seeds.contains(&seed) {
            return;
        }
        if seeds.len() == MAX_TAKES_PER_SENTENCE {
            self.truncated = true;
            if preferred != Some(seed) {
                return;
            }
            seeds.pop(); // Keep the verified selection visible even on a full page.
        }
        seeds.push(seed);
    }
}

/// Discovery uses the same receipt, spoken text, native identity, and WAV checks as take_pick.
/// Cap metadata, hashing, directory traversal, and the returned candidates per line.
pub(crate) fn candidate_seeds(
    p: &Project,
    scene: &str,
    offset: usize,
    lines: &[Value],
    explicit: &[Option<u64>],
) -> CandidatePage {
    let mut page = CandidatePage {
        seeds: vec![Vec::new(); lines.len()],
        selected: vec![None; lines.len()],
        truncated: false,
    };
    let Ok(picks) = picks(p) else {
        return page;
    };
    let Ok(directory) = p.root.sub(Path::new("voice/takes"), false) else {
        return page;
    };
    let Ok(narration) = narration_inputs(p) else {
        return page;
    };
    let dir = directory.path();
    let mut metadata = ReadBudget {
        remaining: 16 * 1024 * 1024,
        truncated: false,
    };
    let mut audio = ReadBudget {
        remaining: 64 * 1024 * 1024,
        truncated: false,
    };
    let mut families: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    let mut priority = BTreeSet::new();
    let mut standard = BTreeSet::new();
    let mut preferred = vec![None; lines.len()];
    for (i, line) in lines.iter().enumerate() {
        let Some(written) = line.as_str() else {
            continue;
        };
        let Ok(pick) = matching_pick(picks, scene, offset + i, written) else {
            continue;
        };
        let Ok((name, _file, reviewed)) =
            reviewed_take(dir, &narration, pick, written, &mut metadata)
        else {
            continue;
        };
        let mut identity = reviewed["identity"].clone();
        let Ok(key) = family(&identity) else { continue };
        preferred[i] = explicit[i].or_else(|| identity["seed"].as_u64());
        let family_lines = families.entry(key).or_default();
        if family_lines.is_empty() {
            // rw-voice film takes use 7 + 100*k unless a specific seed was requested.
            // Verify those exact filenames even when an old film has thousands of other takes.
            for attempt in 0..MAX_TAKES_PER_SENTENCE {
                identity["seed"] = (7 + 100 * attempt as u64).into();
                if let Ok(name) = stem(&identity) {
                    standard.insert(name);
                }
            }
        }
        family_lines.push(i);
        priority.insert(name);
        if let Some(seed) = explicit[i] {
            identity["seed"] = seed.into();
            if let Ok(name) = stem(&identity) {
                priority.insert(name);
            }
        }
    }
    if !families.is_empty() {
        let mut check = |name: &str| -> Result<()> {
            let (_pinned, side) = sidecar(dir, name, &mut metadata)?;
            let identity = &side["identity"];
            let seed = identity["seed"].as_u64().context("missing seed")?;
            let Some(lines) = families.get(&family(identity)?) else {
                return Ok(());
            };
            ensure!(stem(identity)? == name, "invalid take name");
            let _wav = verified_audio(dir, name, &side, &mut audio)?;
            for &i in lines {
                page.include(i, seed, preferred[i]);
            }
            Ok(())
        };
        for name in &priority {
            let _ = check(name);
        }
        for name in standard.difference(&priority) {
            let _ = check(name);
        }
        let mut overflow = false;
        if let Ok(entries) = fs::read_dir(dir) {
            for (i, entry) in entries.enumerate() {
                if i == MAX_DIRECTORY_ENTRIES {
                    overflow = true;
                    break;
                }
                let Ok(entry) = entry else {
                    overflow = true;
                    continue;
                };
                let leaf = entry.file_name();
                let Some(name) = leaf.to_str().and_then(|s| s.strip_suffix(".json")) else {
                    continue;
                };
                if valid_take_name(name) && !priority.contains(name) && !standard.contains(name) {
                    let _ = check(name);
                }
            }
        } else {
            overflow = true;
        }
        page.truncated |= overflow;
    }
    page.truncated |= metadata.truncated || audio.truncated;
    for seeds in &mut page.seeds {
        seeds.sort_unstable();
    }
    page
}

// Store only the wrapper in history. Imported flags and unknown metadata survive
// undo without copying the full per-film map of sentence choices into each entry.
fn metadata(setting: Option<&Value>) -> Result<Value> {
    if let Some(setting) = setting {
        let mut fields = setting
            .as_object()
            .context("invalid narration setting")?
            .clone();
        fields
            .remove("value")
            .context("missing narration setting value")?;
        Ok(Value::Object(fields))
    } else {
        Ok(Value::Null)
    }
}

/// Preserve unrelated lines, including picks owned by another edit or imported
/// by an older film. Only the affected selection is recorded in the history.
fn change_pick(takes: &mut Value, scene: &str, sentence: &str, choice: &Value) -> Result<()> {
    ensure!(
        takes.is_object() && (takes[scene].is_object() || takes[scene].is_null()),
        "invalid take selections"
    );
    if !choice.is_null() {
        takes[scene][sentence] = choice.clone();
    } else if let Some(lines) = takes[scene].as_object_mut() {
        lines.remove(sentence);
        if lines.is_empty() {
            takes.as_object_mut().unwrap().remove(scene);
        }
    }
    Ok(())
}

struct Selection {
    previous: Value,
    choice: Value,
    setting_value: Option<Value>,
    inverse: Value,
}

fn pick(
    p: &Project,
    script: &Value,
    args: &Value,
    prior: Option<&Value>,
    pins: &mut Pins,
) -> Result<Selection> {
    let scene_id = args["scene_id"].as_str().context("scene_id is required")?;
    let sentence_id = args["sentence_id"]
        .as_str()
        .context("sentence_id is required")?;
    let scene = script["scenes"]
        .as_array()
        .and_then(|s| s.iter().find(|s| s["id"] == scene_id))
        .context("unknown scene_id")?;
    let i = scene["sentence_ids"]
        .as_array()
        .and_then(|ids| ids.iter().position(|id| id == sentence_id))
        .context("unknown sentence_id")?;
    let line = &scene["narration"][i];
    let revision = digest(line)?;
    ensure!(
        args["written_sha256"] == revision,
        "written sentence revision changed; reopen its takes"
    );
    let seed = args.get("seed").context("seed is required")?;
    let mut takes = p
        .state
        .settings
        .get("voice_takes")
        .map(|v| v["value"].clone())
        .unwrap_or_else(|| json!({}));
    let previous = takes[scene_id][sentence_id].clone();
    let mut inverse = args.clone();
    inverse["seed"] = previous["seed"].clone();
    let choice = if seed.is_null() {
        Value::Null
    } else {
        let seed = seed
            .as_u64()
            .context("take seed must be an unsigned integer or null")?;
        // On undo an imported pin for an earlier spelling remains dormant. It
        // cannot become a take for the currently displayed written revision.
        let restored = prior.map(|e| &e["previous"]);
        if let Some(stale) = restored.filter(|v| v["written_sha256"] != revision) {
            ensure!(
                stale["seed"] == seed && stale["written_sha256"].is_string(),
                "invalid prior take"
            );
            stale.clone()
        } else {
            check_take(
                p,
                scene_id,
                i,
                line.as_str().context("invalid sentence")?,
                seed,
                pins,
            )?;
            json!({"seed":seed,"written_sha256":revision})
        }
    };
    change_pick(&mut takes, scene_id, sentence_id, &choice)?;
    let value = (!takes.as_object().unwrap().is_empty()).then_some(takes);
    Ok(Selection {
        previous,
        choice,
        setting_value: value,
        inverse,
    })
}

fn dictionary(original: Option<&Value>, args: &Value) -> Result<Selection> {
    let path = args
        .get("path")
        .context("explicit dictionary path or null is required")?;
    let previous = original.map(|s| s["value"].clone()).unwrap_or(Value::Null);
    let mut inverse = args.clone();
    inverse["path"] = previous.clone();
    Ok(Selection {
        previous,
        choice: path.clone(),
        setting_value: (!path.is_null()).then(|| path.clone()),
        inverse,
    })
}

pub(crate) fn apply(
    p: &mut Project,
    script: &Value,
    command: &str,
    args: &Value,
    prior: Option<&Value>,
    by_director: bool,
    pins: &mut Pins,
) -> Result<Option<Value>> {
    let selecting_take = command == "take_pick";
    let fields = args
        .as_object()
        .context("narration edit needs user arguments")?;
    ensure!(
        fields.get("actor").is_none_or(|v| v == "user"),
        "only a user can select narration inputs"
    );
    ensure!(
        fields.keys().all(|k| k == "actor"
            || if selecting_take {
                matches!(
                    k.as_str(),
                    "scene_id" | "sentence_id" | "written_sha256" | "seed"
                )
            } else {
                k == "path"
            }),
        "unknown narration edit argument"
    );
    let key = if selecting_take {
        "voice_takes"
    } else {
        "pronunciation_dictionary"
    };
    let original = p.state.settings.get(key).cloned();
    let previous_metadata = metadata(original.as_ref())?;
    let Selection {
        previous,
        choice,
        setting_value,
        inverse,
    } = if selecting_take {
        pick(p, script, args, prior, pins)?
    } else {
        dictionary(original.as_ref(), args)?
    };
    if let Some(entry) = prior {
        ensure!(
            entry["command"] == command
                && entry.get("choice") == Some(&previous)
                && entry.get("previous") == Some(&choice)
                && entry.get("metadata_after") == Some(&previous_metadata),
            "narration selection changed since this history entry"
        );
    }
    if previous == choice {
        if !selecting_take && !choice.is_null() {
            pins.narration = Some(narration_inputs(p)?);
        }
        return Ok(None);
    }
    let mut next_metadata = if let Some(entry) = prior {
        entry
            .get("metadata_before")
            .context("missing narration edit provenance")?
            .clone()
    } else if setting_value.is_some() || by_director {
        let mut fields = previous_metadata.as_object().cloned().unwrap_or_default();
        let pinned = !by_director || previous_metadata["pinned"] == true;
        fields.insert(
            "source".into(),
            json!(if by_director { "director" } else { "user" }),
        );
        fields.insert("pinned".into(), json!(pinned));
        Value::Object(fields)
    } else {
        Value::Null
    };
    if setting_value.is_some() && next_metadata.is_null() {
        // Another line may have acquired a choice since this one was edited.
        next_metadata = previous_metadata.clone();
    }
    if let Some(fields) = next_metadata.as_object() {
        let mut setting = Value::Object(fields.clone());
        setting["value"] = setting_value.unwrap_or_else(|| {
            if selecting_take {
                json!({})
            } else {
                Value::Null
            }
        });
        p.state.settings.insert(key.to_owned(), setting);
    } else {
        ensure!(
            next_metadata.is_null() && setting_value.is_none(),
            "invalid narration edit provenance"
        );
        p.state.settings.remove(key);
    }
    if !selecting_take {
        // Make and history use the same local drive, reparse, file and schema checks.
        // Keep the user's chosen file pinned through history publication.
        match narration_inputs(p) {
            Ok(inputs) => pins.narration = Some(inputs),
            Err(e) => {
                if let Some(s) = original {
                    p.state.settings.insert(key.to_owned(), s);
                } else {
                    p.state.settings.remove(key);
                }
                return Err(e);
            }
        }
    }
    Ok(Some(json!({"command":command,"args":args,"actor":"user",
        "inverse":{"command":command,"args":inverse},"previous":previous,"choice":choice,
        "metadata_before":previous_metadata,"metadata_after":next_metadata})))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(dir: &Path, spoken: &str, narrator: &str, seed: u64) -> Result<std::path::PathBuf> {
        let identity =
            json!({"text":spoken,"prepared":[spoken],"narrator":{"engine":narrator},"seed":seed});
        let name = stem(&identity)?;
        let wav = dir.join(name).with_extension("wav");
        let bytes=b"RIFF\x26\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x80\xbb\0\0\0\x77\x01\0\x02\0\x10\0data\x02\0\0\0\0\0";
        fs::write(&wav, bytes)?;
        project::write(
            &wav.with_extension("json"),
            &json!({"identity":identity,"wav_sha256":project::hash_reader(bytes.as_slice())?}),
        )?;
        Ok(wav)
    }

    #[test]
    fn candidates_require_current_receipt_and_verified_local_audio() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut p = Project::open(tmp.path())?;
        let takes = tmp.path().join("voice/takes");
        fs::create_dir_all(&takes)?;
        let line = "The lamp shines.";
        let lines = [json!(line)];
        let original = store(&takes, line, "A", 7)?;
        store(&takes, line, "A", 31234)?;
        store(&takes, line, "B", 107)?;
        store(&takes, "The fan spins.", "A", 207)?;
        let wrong_audio = store(&takes, line, "A", 307)?;
        fs::write(&wrong_audio, b"different samples")?;
        let missing = store(&takes, line, "A", 407)?;
        fs::remove_file(missing)?;
        assert_eq!(
            candidate_seeds(&p, "s01", 0, &lines, &[None]).seeds,
            [Vec::<u64>::new()]
        );
        p.state.stages.insert("voice".into(),project::Stage{
            status:"done".into(),report:json!({"picks":[
                {"scene":"s01","sentence":1,"text":line,"take_seed":7,"take":original.file_name().unwrap().to_str().unwrap()}
            ]}),..Default::default()
        });
        for (choice, expected) in [
            (None, Some(7)),
            (Some(31234), Some(31234)),
            (Some(307), None),
        ] {
            let page = candidate_seeds(&p, "s01", 0, &lines, &[choice]);
            assert_eq!(page.seeds, [vec![7, 31234]]);
            assert_eq!(page.selected, [expected]);
            assert!(!page.truncated);
        }
        for (scene, offset, lines) in [
            ("s01", 0, [json!("The lamp dims.")]),
            ("s01", 1, lines.clone()),
            ("s02", 0, lines.clone()),
        ] {
            let page = candidate_seeds(&p, scene, offset, &lines, &[Some(7)]);
            assert!(page.seeds[0].is_empty());
            assert_eq!(page.selected, [None]);
        }
        for s in 2000..2025 {
            store(&takes, line, "A", s)?;
        }
        let page = candidate_seeds(&p, "s01", 0, &lines, &[Some(31234)]);
        assert!(page.truncated);
        assert_eq!(page.seeds[0].len(), MAX_TAKES_PER_SENTENCE);
        assert!(page.seeds[0].contains(&31234));
        assert_eq!(page.selected, [Some(31234)]);
        Ok(())
    }
}
