//! docs/CONTROLS.md against the code (0.9.0; Ben, Dec 8: "any manual selection is something our AI
//! can lookup and set"). Every control the user sets by hand is listed there under the words the
//! docks show; each names a key in a file the app reads back while the film is open, which the
//! film's chat can read and set; what the user sets is kept by a path listed in `set_by_hand`, and
//! the chat's reference (docs/SETTINGS.md) explains each such path. A control added to the docks
//! (a pin, a by-hand path, a Finish setting, a film.json key) without its line here fails.
//!
//! It reads the source as text, so it runs against any version of the code: every finding is
//! listed, not only the first.
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

struct Findings(Vec<String>);
impl Findings {
    fn read(&mut self, rel: &str) -> String {
        std::fs::read_to_string(root().join(rel)).unwrap_or_else(|e| {
            self.0.push(format!("{rel} can't be read ({e})"));
            String::new()
        })
    }
    fn check(&mut self, ok: bool, what: impl FnOnce() -> String) {
        if !ok {
            self.0.push(what());
        }
    }
}

/// The words between backticks.
fn ticks(s: &str) -> Vec<String> {
    s.replace("```", "").split('`').skip(1).step_by(2).map(str::to_owned).collect()
}
/// The first words between double quotes.
fn quoted(s: &str) -> Option<String> {
    s.split('"').nth(1).map(str::to_owned)
}
/// Each `start…"` string in `text`: the words after `start` up to the next double quote.
fn after(text: &str, start: &str) -> Vec<String> {
    text.match_indices(start).filter_map(|(i, _)| text[i + start.len()..].split('"').next().map(str::to_owned)).collect()
}

struct Row {
    line: usize,
    control: String,
    code: String,
    sets: String,
    kept: String,
}

/// The tables' rows (Control | Code | The chat reads and sets | Kept as the user's).
fn rows(doc: &str, f: &mut Findings) -> Vec<Row> {
    let mut out = vec![];
    for (i, l) in doc.lines().enumerate() {
        if !l.starts_with("| ") || l.starts_with("| Control ") {
            continue;
        }
        let c: Vec<&str> = l.trim().trim_matches('|').split(" | ").map(str::trim).collect();
        if c.len() != 4 {
            f.0.push(format!("CONTROLS.md:{}: a row has {} columns, not 4", i + 1, c.len()));
            continue;
        }
        out.push(Row { line: i + 1, control: c[0].into(), code: c[1].into(), sets: c[2].into(), kept: c[3].into() });
    }
    out
}

const TIMELINE: &str = "edit/timeline.json";
const FINISH: &str = "edit/finish/<clip>.json";
const FILM: &str = "film.json";
/// The film's files a control's value can be in.
const FILES: [&str; 8] = [TIMELINE, FINISH, FILM, "state.json", "script.json", "notes.json", "recordings/<id>.json", "shots/<shot>.blend"];

#[test]
fn every_manual_control_is_the_chats_to_set_and_the_users_to_keep() {
    let mut f = Findings(vec![]);
    let doc = f.read("docs/CONTROLS.md");
    let settings_md = f.read("docs/SETTINGS.md");
    let timeline_md = f.read("docs/TIMELINE.md");
    let byhand = f.read("app/src/state/byhand.ts");
    let finish_rs = f.read("crates/rw-studio/src/finish_file.rs");
    let film_rs = f.read("crates/rw-studio/src/film02.rs");
    let documented: BTreeSet<String> = ticks(&settings_md).into_iter().chain(ticks(&timeline_md)).collect();

    // The docks' own lists: each Look, Fix and Mixer control (path, label), and the Edit
    // inspector's fields (state/byhand.ts).
    let spots: Vec<(String, String)> = byhand.lines().filter(|l| l.trim_start().starts_with("at(\"")).filter_map(|l| {
        let p: Vec<&str> = l.split('"').collect();
        (p.len() > 3).then(|| (p[1].to_owned(), p[3].to_owned()))
    }).collect();
    let items: Vec<(String, String)> = byhand.lines().filter(|l| l.trim_start().starts_with("\"item.")).filter_map(|l| {
        let p: Vec<&str> = l.split('"').collect();
        (p.len() > 3).then(|| (p[1].to_owned(), p[3].to_owned()))
    }).collect();
    f.check(!spots.is_empty() && !items.is_empty(), || "state/byhand.ts lists no controls".into());
    // Every pin and by-hand path the docks set (a literal one).
    let mut pins = BTreeSet::new();
    for file in ["app/src/studio/Finish.tsx", "app/src/studio/ProPost.tsx", "app/src/studio/Edit.tsx", "app/src/studio/Docks.tsx"] {
        let text = f.read(file);
        for p in after(&text, "path=\"").into_iter().chain(after(&text, "pin={[c(), \"")).chain(after(&text, "pin={[t(), \"")).chain(after(&text, "pin={[m(), \"")).chain(after(&text, "pin={[it(), \"")) {
            pins.insert(p);
        }
        for (i, _) in text.match_indices("markHand(") {
            let call = &text[i..text[i..].find(";").map_or(text.len(), |j| i + j)];
            pins.extend(after(call, "[\"").into_iter().next());
        }
    }
    // The Finish file's settings, and film.json's own keys.
    let fields: Vec<String> = finish_rs
        .split("pub struct Settings {")
        .nth(1)
        .and_then(|s| s.split("\n}").next())
        .map(|s| s.lines().filter_map(|l| l.trim().strip_prefix("pub ")?.split(':').next().map(str::to_owned)).collect())
        .unwrap_or_default();
    f.check(!fields.is_empty(), || "finish_file.rs has no Settings: a clip in Finish has no file the chat can read and set".into());
    let film_keys: Vec<String> = film_rs.lines().find(|l| l.starts_with("pub const FILM_KEYS")).map(|l| l.split('"').skip(1).step_by(2).map(str::to_owned).collect()).unwrap_or_default();
    f.check(!film_keys.is_empty(), || "film02.rs has no FILM_KEYS: film.json lists nothing set by hand".into());

    let rows = rows(&doc, &mut f);
    let mut finish_keys = BTreeSet::new();
    let mut film_set = BTreeSet::new();
    let mut kept_paths = BTreeSet::new();
    for r in &rows {
        let at = format!("CONTROLS.md:{} ({})", r.line, r.control);
        // Where the control is made: a file of the app.
        let code = ticks(&r.code).into_iter().next().unwrap_or_default();
        let source = if code.is_empty() { String::new() } else { f.read(&code) };
        f.check(!code.is_empty(), || format!("{at}: no code file"));
        // What the chat reads and sets: a file of the film, then keys it has.
        let mut file = None;
        let mut any = false;
        for t in ticks(&r.sets) {
            if FILES.contains(&t.as_str()) {
                file = Some(t);
                any = true;
                continue;
            }
            if t.contains(' ') || t.ends_with(".md") {
                continue;
            }
            match file.as_deref() {
                // A path SETTINGS.md explains, or a key of the edit's format (TIMELINE.md).
                Some(TIMELINE) => f.check(documented.contains(&t) || timeline_md.contains(&format!("\"{t}\"")), || format!("{at}: `{t}` in the edit isn't in SETTINGS.md or TIMELINE.md")),
                Some(FINISH) => {
                    let top = t.split('.').next().unwrap_or_default().to_owned();
                    f.check(fields.contains(&top), || format!("{at}: `{t}` isn't one of the Finish file's settings"));
                    finish_keys.insert(top);
                }
                Some(FILM) => {
                    f.check(film_keys.contains(&t), || format!("{at}: `{t}` isn't one of film.json's keys the app keeps"));
                    film_set.insert(t);
                }
                _ => {}
            }
        }
        f.check(any || r.sets.contains("not the film's"), || format!("{at}: names no file of the film the chat can read and set"));
        // What keeps the user's value: its path in set_by_hand, which the chat's reference explains,
        // set where the row says, next to the words the docks show.
        let Some(path) = ticks(&r.kept).into_iter().next() else { continue };
        kept_paths.insert(path.clone());
        f.check(documented.contains(&path), || format!("{at}: `{path}` isn't explained in SETTINGS.md"));
        let known = spots.iter().any(|(p, _)| *p == path) || items.iter().any(|(p, _)| *p == path) || pins.contains(&path) || film_keys.contains(&path);
        f.check(known, || format!("{at}: `{path}` isn't a path the docks keep as set by hand"));
        if film_keys.contains(&path) {
            continue;
        }
        let Some(label) = quoted(&r.code) else {
            f.0.push(format!("{at}: say in quotes the words the control shows in {code}"));
            continue;
        };
        let lines: Vec<&str> = source.lines().collect();
        let near = lines.iter().enumerate().filter(|(_, l)| l.contains(&label)).any(|(i, _)| lines[i.saturating_sub(10)..(i + 11).min(lines.len())].iter().any(|l| l.contains(&format!("\"{path}\""))));
        f.check(near, || format!("{at}: \"{label}\" in {code} doesn't keep `{path}` as set by hand"));
    }

    // Each of the docks' controls is here, under its own words.
    for (p, label) in &spots {
        f.check(rows.iter().any(|r| ticks(&r.kept).first() == Some(p) && quoted(&r.code).as_deref() == Some(label)), || format!("the docks' \"{label}\" (`{p}`) isn't in CONTROLS.md"));
    }
    for (p, label) in &items {
        f.check(kept_paths.contains(p), || format!("the Edit inspector's \"{label}\" (`{p}`) isn't in CONTROLS.md"));
    }
    for p in &pins {
        f.check(kept_paths.contains(p), || format!("the pin on `{p}` isn't in CONTROLS.md"));
    }
    for k in fields.iter().filter(|k| *k != "set_by_hand") {
        f.check(finish_keys.contains(k), || format!("the Finish file's `{k}` isn't in CONTROLS.md"));
    }
    for k in &film_keys {
        f.check(film_set.contains(k) && kept_paths.contains(k), || format!("film.json's `{k}` isn't in CONTROLS.md, set and kept"));
    }
    assert!(f.0.is_empty(), "{} findings:\n{}", f.0.len(), f.0.join("\n"));
}
