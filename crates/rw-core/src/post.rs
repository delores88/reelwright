//! Assemble reviewable post drafts. Published media, account selection and posting stay with rw-publish.
use crate::{
    mix,
    project::{self, Project},
    review,
};
use anyhow::{Context, Result};
use rw_agents::film::post::{self, Contract, Field, Selection};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::{Read, Seek},
};

#[derive(Clone, Copy)]
enum LengthUnit {
    Bytes,
    Characters,
    Utf16,
    XEstimate,
}

struct BodyLimit {
    max: Option<usize>,
    unit: LengthUnit,
}

impl BodyLimit {
    fn for_platform(platform: &str) -> Self {
        let (max, unit) = match platform {
            // YouTube Data API videos.snippet.description; LinkedIn UGC shareCommentary.
            "youtube" => (Some(5000), LengthUnit::Bytes),
            "linkedin" => (Some(3000), LengthUnit::Characters),
            // Instagram IG User /media caption; TikTok Direct Post post_info.title.
            "instagram" => (Some(2200), LengthUnit::Characters),
            "tiktok" => (Some(2200), LengthUnit::Utf16),
            "x" => (Some(280), LengthUnit::XEstimate),
            // Vimeo API, Edit a video: the description holds at most 5,000 characters.
            "vimeo" => (Some(5000), LengthUnit::Characters),
            // Meta's Page Video Reels reference gives no numeric maximum for description.
            _ => (None, LengthUnit::Characters),
        };
        Self { max, unit }
    }

    fn unit(&self) -> &'static str {
        match self.unit {
            LengthUnit::Bytes => "UTF-8 bytes",
            LengthUnit::Characters => "characters",
            LengthUnit::Utf16 => "UTF-16 units",
            LengthUnit::XEstimate => "estimated weighted characters",
        }
    }

    fn used(&self, text: &str) -> usize {
        match self.unit {
            LengthUnit::Bytes => text.len(),
            LengthUnit::Characters => text.chars().count(),
            LengthUnit::Utf16 => text.encode_utf16().count(),
            LengthUnit::XEstimate => {
                // The credit formatter emits space-delimited URLs. The X composer also
                // recognizes bare domains, joins emoji sequences and normalizes Unicode.
                text.split_inclusive(char::is_whitespace)
                    .map(|piece| {
                        let word = piece.trim_end();
                        let space = piece[word.len()..].chars().count();
                        let weight = if word.starts_with("https://") || word.starts_with("http://")
                        {
                            23
                        } else {
                            word.chars()
                                .map(|c| match c as u32 {
                                    0..=0x10ff
                                    | 0x2000..=0x200d
                                    | 0x2010..=0x201f
                                    | 0x2032..=0x2037 => 1,
                                    _ => 2,
                                })
                                .sum()
                        };
                        weight + space
                    })
                    .sum()
            }
        }
    }

    fn available_copy(&self, credits: &str) -> Option<Value> {
        let max = self.max?;
        let separator = if credits.is_empty() { 0 } else { 2 };
        Some(json!({
            "remaining_after_credits":max.saturating_sub(self.used(credits) + separator),
            "unit":self.unit()
        }))
    }

    fn measurement(&self, used: usize) -> Value {
        json!({
            "max": self.max,
            "unit": self.unit(),
            "used": used,
            "remaining": self.max.map(|max| max.saturating_sub(used)),
            "over_by": self.max.map(|max| used.saturating_sub(max)),
            "estimated": matches!(self.unit, LengthUnit::XEstimate)
        })
    }

    fn warning(&self, used: usize, credits: &str) -> Option<String> {
        let max = self.max?;
        if used <= max {
            return None;
        }
        let credit_length = self.used(credits);
        let mut message = if credit_length > max {
            format!(
                "Music credits alone use {credit_length} {} against a limit of {}. Review the attribution terms or change the soundtrack before posting.",
                self.unit(),
                max
            )
        } else {
            format!(
                "The assembled post uses {used} {} against a limit of {}. Shorten the copy, hashtags or chapters while retaining track credits.",
                self.unit(),
                max
            )
        };
        if matches!(self.unit, LengthUnit::XEstimate) {
            message.push_str(" Confirm the count in the X composer.");
        }
        Some(message)
    }
}

pub fn draft(p: &Project, request: &str) -> Result<Value> {
    let fields: Selection =
        serde_json::from_str(request).context("expected a map of destinations to field arrays")?;
    Contract::check_selection(&fields)?;
    let _directories = p.outputs()?;
    let (mut pin, script_sha) = project::pin_hashed(&p.dir.join("script.json"))?;
    pin.rewind()?;
    let mut text = String::new();
    pin.read_to_string(&mut text)?;
    let script: Value = serde_json::from_str(text.trim_start_matches('\u{feff}'))?;
    project::validate(&script)?;
    let mix = mix::Prepared::current(p)?;
    let credit_text = mix.credits.join("\n");
    let mut pins = review::Pins::default();
    let wants_chapters = fields.values().any(|s| s.contains(&Field::Chapters));
    let mut timeline = Value::Null;
    let mut cut_revision = None;
    if wants_chapters
        || mix.has_custom_mix()
        || p.state
            .stages
            .get("join")
            .is_some_and(|s| s.status == "done")
    {
        let (revision, cut) = review::snapshot(p, "cut", &mut pins)?;
        let sound = &cut["soundtrack"];
        timeline = if mix.has_custom_mix() {
            &sound["narration"]["timeline"]
        } else {
            &sound["timeline"]
        }
        .clone();
        cut_revision = Some(revision);
    }
    let mut plan = BTreeMap::new();
    let mut captions = BTreeMap::new();
    let mut chapters = BTreeMap::new();
    let mut warnings: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut budgets = BTreeMap::new();
    for (platform, selected) in &fields {
        if let Some(budget) = BodyLimit::for_platform(platform).available_copy(&credit_text) {
            budgets.insert(platform.clone(), budget);
        }
        if selected.contains(&Field::Chapters) {
            let markers = chapter_markers(platform, &timeline)?;
            if markers.is_empty() {
                warnings
                    .entry(platform.clone())
                    .or_default()
                    .push("The cut has too few eligible chapter boundaries.".into());
            }
            chapters.insert(
                platform.clone(),
                markers.iter().map(|(time, _)| *time).collect(),
            );
            plan.insert(platform.clone(), markers);
        }
        if selected.contains(&Field::Captions) {
            let extension = if platform == "vimeo" { "vtt" } else { "srt" };
            captions.insert(
                platform.clone(),
                crate::captions::verified_export(p, extension)?,
            );
        }
    }
    let contract = Contract {
        fields,
        chapter_times: chapters,
    };
    let has_copy = contract
        .fields
        .values()
        .any(|s| s.iter().any(|&f| f != Field::Captions));
    let mut reply = if has_copy {
        post::generate(
            &p.dir,
            &script,
            &contract,
            &json!({"chapters_by_destination":plan, "post_budgets":budgets}),
        )?
    } else {
        json!({"destinations":contract.fields.keys().map(|k|(k.clone(),json!({}))).collect::<BTreeMap<_,_>>()})
    };
    for platform in contract.fields.keys() {
        let row = &mut reply["destinations"][platform];
        if let Some(caption) = captions.remove(platform) {
            row["captions"] = caption;
        }
        if let Some(times) = contract.chapter_times.get(platform) {
            let labels = row["chapters"]
                .as_array()
                .context("writer omitted chapter labels")?;
            row["chapters"] = json!(
                times
                    .iter()
                    .zip(labels)
                    .map(|(time, label)| json!({"seconds":time,"label":label}))
                    .collect::<Vec<_>>()
            );
        }
        let mut body = Vec::new();
        if let Some(description) = row["description"].as_str() {
            body.push(description.to_owned());
        }
        if let Some(chapters) = row["chapters"].as_array().filter(|a| !a.is_empty()) {
            body.push(
                chapters
                    .iter()
                    .map(|chapter| {
                        let seconds = chapter["seconds"].as_u64().unwrap();
                        format!(
                            "{}:{:02} {}",
                            seconds / 60,
                            seconds % 60,
                            chapter["label"].as_str().unwrap()
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n"),
            );
        }
        if let Some(tags) = row["hashtags"].as_array() {
            body.push(
                tags.iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(" "),
            );
        }
        if !credit_text.is_empty() {
            body.push(credit_text.clone());
        }
        let body = body.join("\n\n");
        let limit = BodyLimit::for_platform(platform);
        let used = limit.used(&body);
        if let Some(warning) = limit.warning(used, &credit_text) {
            warnings.entry(platform.clone()).or_default().push(warning);
        }
        row["limits"] = json!({"post_text": limit.measurement(used)});
        row["post_text"] = json!(body);
        row["credits"] = json!(mix.credits);
    }
    reply["ok"] = json!(true);
    reply["script_sha256"] = json!(script_sha);
    reply["cut_revision"] = json!(cut_revision);
    reply["warnings"] = json!(warnings);
    Ok(reply)
}

fn chapter_markers(platform: &str, timeline: &Value) -> Result<Vec<(u32, String)>> {
    let scenes = timeline["scenes"]
        .as_array()
        .context("missing rendered timeline")?;
    let duration = timeline["duration"]
        .as_f64()
        .context("missing film duration")?;
    let mut markers = Vec::new();
    let mut last = None;
    for scene in scenes {
        let start = scene["start"]
            .as_f64()
            .filter(|t| t.is_finite() && *t >= 0. && *t < duration)
            .context("invalid scene start")?
            .floor() as u32;
        let id = scene["id"].as_str().context("missing scene id")?;
        // YouTube's manual chapters need 00:00, three markers and ten seconds per chapter.
        let gap = if platform == "youtube" { 10 } else { 1 };
        if last.is_none_or(|t| start >= t + gap)
            && (platform != "youtube" || duration - f64::from(start) >= 10.)
        {
            markers.push((start, id.to_owned()));
            last = Some(start);
        }
    }
    if platform == "youtube" && (markers.len() < 3 || markers[0].0 != 0) {
        markers.clear();
    }
    Ok(markers)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assembled_post_limits_reserve_and_preserve_credit_space() {
        let youtube = BodyLimit::for_platform("youtube");
        let credit = "é".repeat(2500);
        assert_eq!(
            youtube.available_copy(&credit).unwrap()["remaining_after_credits"],
            0
        );
        assert!(youtube.warning(youtube.used(&credit), &credit).is_none());
        let combined = format!("Film\n\n{credit}");
        assert!(
            youtube
                .warning(youtube.used(&combined), &credit)
                .unwrap()
                .contains("5006 UTF-8 bytes")
        );
        let oversized = format!("{credit}!");
        assert!(
            youtube
                .warning(youtube.used(&oversized), &oversized)
                .unwrap()
                .contains("credits alone")
        );
        let x = BodyLimit::for_platform("x");
        assert_eq!(x.used("猫 https://example.com/a/long/track"), 26);
        assert!(
            x.warning(x.used(&"猫".repeat(141)), "")
                .unwrap()
                .contains("X composer")
        );
    }

    #[test]
    fn each_destination_reports_the_assembled_body_in_its_own_unit() {
        let sample = "😊";
        for (platform, max, weight, unit) in [
            ("youtube", 5000, 4, "UTF-8 bytes"),
            ("linkedin", 3000, 1, "characters"),
            ("instagram", 2200, 1, "characters"),
            ("tiktok", 2200, 2, "UTF-16 units"),
            ("x", 280, 2, "estimated weighted characters"),
            ("vimeo", 5000, 1, "characters"),
        ] {
            let limit = BodyLimit::for_platform(platform);
            let body = format!("{}{}", "a".repeat(max), sample);
            let used = limit.used(&body);
            assert_eq!(
                limit.measurement(used),
                json!({"max":max, "used":max+weight, "remaining":0, "over_by":weight,
                    "estimated":platform == "x", "unit":unit})
            );
            assert!(limit.warning(used, "").is_some());
            assert!(limit.warning(max, "").is_none());
            assert_eq!(limit.measurement(0)["remaining"], max);
        }
        let facebook = BodyLimit::for_platform("facebook");
        assert_eq!(
            facebook.measurement(facebook.used(sample)),
            json!({"max":null, "used":1, "remaining":null, "over_by":null,
                "estimated":false, "unit":"characters"})
        );
        assert!(facebook.available_copy(sample).is_none());
        assert!(facebook.warning(100_000, "").is_none());
    }
}
