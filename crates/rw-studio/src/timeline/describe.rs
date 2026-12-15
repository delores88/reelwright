//! One plain line for what changed in the edit between two versions of `edit/timeline.json`
//! (0.9.2): the film's chat history says it under the message that made the change, and as
//! "Timeline changed outside the chat" when another program made it.
use super::{Item, Timeline, TrackKind};
use serde_json::{Map, Value};
use std::collections::{BTreeSet, HashMap};

fn clock(s: f64) -> String {
    let s = s.max(0.0).round() as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// What the item is, in the words the history uses: a picture clip, a sound clip, a title, a picture.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Sort {
    Clip,
    Sound,
    Title,
    Picture,
    Other,
}
impl Sort {
    fn names(self) -> (&'static str, &'static str) {
        match self {
            Sort::Clip => ("clip", "clips"),
            Sort::Sound => ("sound clip", "sound clips"),
            Sort::Title => ("title", "titles"),
            Sort::Picture => ("picture", "pictures"),
            Sort::Other => ("item", "items"),
        }
    }
}

/// Every item by id, with its sort. A sound clip linked to a picture clip is part of that clip
/// (dropping footage makes both), so only sound on its own counts as a sound clip.
fn items(t: &Timeline) -> HashMap<&str, (Sort, &Item)> {
    let video_links: BTreeSet<&str> = t
        .tracks
        .iter()
        .filter(|tr| tr.kind == TrackKind::Video)
        .flat_map(|tr| tr.items.iter())
        .filter_map(|i| match i {
            Item::Clip(c) => c.link.as_deref(),
            _ => None,
        })
        .collect();
    let mut out = HashMap::new();
    for tr in &t.tracks {
        for i in &tr.items {
            let sort = match (i, tr.kind) {
                (Item::Clip(_), TrackKind::Video) => Sort::Clip,
                (Item::Clip(c), TrackKind::Audio) if video_links.contains(c.id.as_str()) => continue,
                (Item::Clip(_), TrackKind::Audio) => Sort::Sound,
                (Item::Title(_), _) => Sort::Title,
                (Item::Image(_), _) => Sort::Picture,
                (Item::Other(_), _) => Sort::Other,
            };
            out.insert(i.id(), (sort, i));
        }
    }
    out
}

fn counts(list: &[Sort]) -> String {
    let mut sorts: Vec<Sort> = list.to_vec();
    sorts.sort();
    sorts.dedup();
    sorts
        .into_iter()
        .map(|s| {
            let (one, many) = s.names();
            plural(list.iter().filter(|x| **x == s).count(), one, many)
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// The dotted paths that differ between two effects objects (`color.lut`, `loudness`), leaving
/// `set_by_hand` out (it's whose a value is, not the value).
fn changed_paths(a: &Map<String, Value>, b: &Map<String, Value>, prefix: &str, out: &mut BTreeSet<String>) {
    let keys: BTreeSet<&String> = a.keys().chain(b.keys()).filter(|k| *k != "set_by_hand").collect();
    for k in keys {
        let path = if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") };
        let empty = Map::new();
        let group = |v: Option<&Value>| match v {
            Some(Value::Object(m)) => Some(m.clone()),
            None | Some(Value::Null) => Some(empty.clone()),
            _ => None,
        };
        match (a.get(k), b.get(k)) {
            (x, y) if prefix.is_empty() && (matches!(x, Some(Value::Object(_))) || matches!(y, Some(Value::Object(_)))) && group(x).is_some() && group(y).is_some() => {
                changed_paths(&group(x).unwrap_or_default(), &group(y).unwrap_or_default(), &path, out)
            }
            (x, y) if x != y => {
                out.insert(path);
            }
            _ => {}
        }
    }
}

/// Where an item sits and how long, and the clip's source range.
fn timing(i: &Item) -> (f64, f64, f64, f64, f64) {
    match i {
        Item::Clip(c) => (c.at, c.duration(), c.src_in, c.out, c.speed),
        _ => (i.at(), i.duration(), 0.0, 0.0, 1.0),
    }
}

fn effects(i: &Item) -> Map<String, Value> {
    match i {
        Item::Clip(c) => c.effects.clone(),
        _ => Map::new(),
    }
}

/// Everything else an item says (a title's text, a clip's source, a picture's place).
fn rest(i: &Item) -> Value {
    let mut v = serde_json::to_value(i).unwrap_or(Value::Null);
    if let Some(o) = v.as_object_mut() {
        for k in ["at", "in", "out", "speed", "duration", "effects", "transition_in", "link"] {
            o.remove(k);
        }
    }
    v
}

/// One line saying what changed from `before` to `after` (None: no edit, or one that can't be read).
pub fn describe(before: Option<&Timeline>, after: Option<&Timeline>) -> String {
    let (Some(b), Some(a)) = (before, after) else {
        return match (before, after) {
            (None, Some(a)) => {
                let all: Vec<Sort> = items(a).values().map(|(s, _)| *s).collect();
                if all.is_empty() { "Started an empty edit".to_owned() } else { format!("Started the edit: {}, {} long", counts(&all), clock(a.duration())) }
            }
            (Some(_), None) => "The edit was deleted or can't be read".to_owned(),
            _ => "No edit".to_owned(),
        };
    };
    let (old, new) = (items(b), items(a));
    let mut added: Vec<Sort> = new.iter().filter(|(id, _)| !old.contains_key(*id)).map(|(_, (s, _))| *s).collect();
    let mut removed: Vec<Sort> = old.iter().filter(|(id, _)| !new.contains_key(*id)).map(|(_, (s, _))| *s).collect();
    added.sort();
    removed.sort();
    let (mut moved, mut changed) = (0, 0);
    let mut looks = BTreeSet::new();
    let mut looked = 0;
    let mut new_titles: Vec<String> = Vec::new();
    for (id, (_, i)) in &new {
        let Some((_, o)) = old.get(id) else {
            if let Item::Title(t) = i
                && !t.text.trim().is_empty()
            {
                new_titles.push(t.text.trim().to_owned());
            }
            continue;
        };
        let (ta, tb) = (timing(o), timing(i));
        let close = |x: f64, y: f64| (x - y).abs() < 1e-4;
        if !(close(ta.0, tb.0) && close(ta.1, tb.1) && close(ta.2, tb.2) && close(ta.3, tb.3) && close(ta.4, tb.4)) {
            moved += 1;
        }
        let mut paths = BTreeSet::new();
        changed_paths(&effects(o), &effects(i), "", &mut paths);
        // A linked sound clip's effects (the Mixer's) belong to the same clip.
        if let (Item::Clip(oc), Item::Clip(nc)) = (o, i)
            && let (Some(ol), Some(nl)) = (oc.link.as_deref(), nc.link.as_deref())
            && ol == nl
            && let (Some(Item::Clip(x)), Some(Item::Clip(y))) = (b.find(ol), a.find(nl))
        {
            changed_paths(&x.effects, &y.effects, "", &mut paths);
        }
        if !paths.is_empty() {
            looked += 1;
            looks.extend(paths);
        }
        if rest(o) != rest(i) {
            changed += 1;
        }
    }
    let mut parts = Vec::new();
    if !added.is_empty() {
        let mut s = format!("{} added", counts(&added));
        if let Some(t) = new_titles.first() {
            let t: String = t.chars().take(40).collect();
            s.push_str(&format!(" (“{t}”{})", if new_titles.len() > 1 { " and more" } else { "" }));
        }
        parts.push(s);
    }
    if !removed.is_empty() {
        parts.push(format!("{} removed", counts(&removed)));
    }
    if moved > 0 {
        parts.push(format!("{} moved or trimmed", plural(moved, "item", "items")));
    }
    if looked > 0 {
        let names: Vec<&str> = looks.iter().map(String::as_str).take(4).collect();
        let more = if looks.len() > 4 { ", ..." } else { "" };
        parts.push(format!("look or sound set on {} ({}{more})", plural(looked, "clip", "clips"), names.join(", ")));
    }
    if changed > 0 {
        parts.push(format!("{} changed", plural(changed, "item", "items")));
    }
    if (b.width, b.height) != (a.width, a.height) {
        parts.push(format!("frame {}x{} → {}x{}", b.width, b.height, a.width, a.height));
    }
    if (b.fps - a.fps).abs() > 1e-6 {
        parts.push(format!("{} → {} fps", b.fps, a.fps));
    }
    let tracks = |t: &Timeline| t.tracks.iter().map(|x| (x.id.clone(), x.name.clone(), x.muted, x.locked)).collect::<Vec<_>>();
    if tracks(b) != tracks(a) {
        parts.push("tracks changed".to_owned());
    }
    if b.markers != a.markers {
        parts.push("markers changed".to_owned());
    }
    if parts.is_empty() {
        return "The edit was written again, the same as before".to_owned();
    }
    let (lb, la) = (b.duration(), a.duration());
    let length = if (lb - la).abs() >= 0.5 { format!("; length {} → {}", clock(lb), clock(la)) } else { format!("; {} long", clock(la)) };
    let mut line = parts.join(", ");
    if let Some(first) = line.get(..1) {
        line = first.to_uppercase() + &line[1..];
    }
    line + &length
}

/// `describe` for two files' bytes (either may be missing or not an edit).
pub fn describe_bytes(before: Option<&[u8]>, after: Option<&[u8]>) -> String {
    let read = |b: Option<&[u8]>| b.and_then(|b| super::parse(b).ok());
    describe(read(before).as_ref(), read(after).as_ref())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::timeline::parse;

    fn edit(v: serde_json::Value) -> Timeline {
        parse(v.to_string().as_bytes()).unwrap()
    }
    fn clip(id: &str, link: &str, at: f64, inp: f64, out: f64) -> Value {
        serde_json::json!({"id": id, "kind": "clip", "source": "assets/a.mp4", "in": inp, "out": out, "at": at, "link": link, "effects": {}})
    }

    #[test]
    fn says_what_a_cut_did_in_one_line() {
        let before = edit(serde_json::json!({"tracks": [
            {"id": "V1", "kind": "video", "items": [clip("v1", "a1", 0.0, 0.0, 1620.0)]},
            {"id": "A1", "kind": "audio", "items": [clip("a1", "v1", 0.0, 0.0, 1620.0)]}]}));
        let mut v2 = clip("v2", "a2", 60.0, 100.0, 160.0);
        v2["effects"] = serde_json::json!({"color": {"lut": "assets/x.cube"}, "log": "slog3_cine"});
        let after = edit(serde_json::json!({"tracks": [
            {"id": "V1", "kind": "video", "items": [clip("v1", "a1", 0.0, 10.0, 70.0), v2]},
            {"id": "A1", "kind": "audio", "items": [clip("a1", "v1", 0.0, 10.0, 70.0), clip("a2", "v2", 60.0, 100.0, 160.0)]},
            {"id": "T1", "kind": "video", "items": [{"id": "t", "kind": "title", "text": "Decision Science", "at": 0.0, "duration": 4.0}]}]}));
        let line = describe(Some(&before), Some(&after));
        assert_eq!(line, "1 clip, 1 title added (“Decision Science”), 1 item moved or trimmed, tracks changed; length 27:00 → 2:00");
        let mut looked = after.clone();
        if let Item::Clip(c) = &mut looked.tracks[0].items[0] {
            c.effects.insert("exposure".into(), serde_json::json!(0.2));
        }
        if let Item::Clip(c) = &mut looked.tracks[1].items[0] {
            c.effects.insert("loudness".into(), serde_json::json!(-16));
        }
        assert_eq!(describe(Some(&after), Some(&looked)), "Look or sound set on 1 clip (exposure, loudness); 2:00 long");
        assert_eq!(describe(None, Some(&before)), "Started the edit: 1 clip, 27:00 long");
        assert_eq!(describe(Some(&before), Some(&before)), "The edit was written again, the same as before");
        assert_eq!(describe_bytes(Some(b"{"), Some(b"[")), "No edit");
    }
}
