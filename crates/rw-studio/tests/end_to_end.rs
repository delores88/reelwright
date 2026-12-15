//! One real run per piece (spikes/COMMON.md): a Library built on disk and read
//! back, a film opened from it, and the provider list read through its native adapter.
//! The negative checks are the ones safety depends on: no request reaches
//! outside the Library.

use rw_studio::{film, library, library::Status, providers};
use std::{fs, path::PathBuf};

fn scratch(name: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    std::env::temp_dir().join(format!("rw-studio-{name}-{}-{nanos}", std::process::id()))
}

#[test]
fn library_on_disk() {
    let base = scratch("library");
    let root = base.join("Reelwright");

    // An empty Library: the root is created, and nothing is listed.
    let empty = library::scan(&root).unwrap();
    assert!(empty.created && root.is_dir());
    assert!(empty.projects.is_empty() && empty.films.is_empty());

    // A project with one film, and a film made with no project named: since 0.9.2 it goes into a
    // project named after it.
    let project = library::new_project(&root, "Retail", Some("c3")).unwrap();
    assert_eq!((project.id.as_str(), project.color.as_deref()), ("Retail", Some("c3")));
    let made = library::new_film(&root, Some("Retail"), "Shelf Reset Basics").unwrap();
    assert_eq!(made.status, Status::Writing);
    library::new_film(&root, None, "Loose film").unwrap();

    // Give the Retail film a script, a timeline, a finished film and a recording.
    let dir = root.join("Retail").join("Shelf Reset Basics");
    fs::write(
        dir.join("script.json"),
        r#"{"title":"Shelf Reset Basics","scenes":[
            {"id":"s01","template":"title","params":{"eyebrow":"TODAY","title":"One order. Every loaf."},"narration":["A customer walks in.","Three loaves on the list."]},
            {"id":"s02","template":"bars","params":{"heading":"Lines filled"},"narration":["Count the lines."]}]}"#,
    )
    .unwrap();
    fs::create_dir_all(dir.join("voice")).unwrap();
    fs::write(dir.join("voice/timeline.json"), r#"{"scenes":[{"id":"s01","start":0.0,"end":6.5},{"id":"s02","start":6.5,"end":9.25}],"duration":9.25}"#).unwrap();
    fs::create_dir_all(dir.join("out")).unwrap();
    fs::write(dir.join("out/film.mp4"), vec![0u8; 1000]).unwrap();
    fs::create_dir_all(dir.join("recordings")).unwrap();
    fs::write(dir.join("recordings/skew.wav"), vec![0u8; 500]).unwrap();

    let lib = library::scan(&root).unwrap();
    assert!(!lib.created);
    assert_eq!(lib.projects.len(), 2);
    assert_eq!(lib.films.len(), 2);
    let retail = lib.films.iter().find(|f| f.id == "Retail/Shelf Reset Basics").unwrap();
    assert_eq!((retail.status, retail.scenes, retail.seconds, retail.project.as_deref()), (Status::Made, 2, Some(9.25), Some("Retail")));
    let loose = lib.films.iter().find(|f| f.id == "Loose film/Loose film").unwrap();
    assert_eq!((loose.status, loose.project.as_deref()), (Status::Writing, Some("Loose film")));

    let details = library::details(&root, "Retail/Shelf Reset Basics").unwrap();
    assert_eq!(details.cuts.len(), 1);
    assert_eq!(details.recordings[0].name, "skew");
    assert_eq!((details.size.renders, details.size.recordings), (1000, 500));

    let view = film::open(&root, &retail.path).unwrap();
    let recent = library::library_recents(&root).unwrap();
    assert_eq!(recent.len(), 1);
    assert_eq!(recent[0].path.canonicalize().unwrap(), std::path::Path::new(&retail.path).canonicalize().unwrap());
    assert_eq!(view.title.as_deref(), Some("Shelf Reset Basics"));
    assert_eq!(view.scenes.len(), 2);
    assert_eq!(view.scenes[0].name, "One order. Every loaf.");
    assert_eq!(view.scenes[1].name, "Lines filled");
    assert_eq!((view.scenes[1].start, view.scenes[1].end), (Some(6.5), Some(9.25)));

    // Nothing outside the Library is reachable, and names stay plain names.
    assert_eq!(library::details(&root, "..").unwrap_err().kind, "refused");
    assert_eq!(library::details(&root, "Retail/../..").unwrap_err().kind, "refused");
    assert_eq!(library::details(&root, &base.display().to_string()).unwrap_err().kind, "refused");
    assert_eq!(film::open(&root, "").unwrap_err().kind, "refused");
    assert_eq!(library::new_film(&root, Some("Retail"), "..\\evil").unwrap_err().kind, "refused");
    assert_eq!(library::new_film(&root, Some(".."), "evil").unwrap_err().kind, "refused");
    assert_eq!(library::new_film(&root, None, "CON").unwrap_err().kind, "refused");
    assert!(!base.join("evil").exists());

    fs::remove_dir_all(&base).unwrap();
}

#[test]
fn native_picker_when_requested() {
    let Some(profile) = std::env::var_os("RW_TEST_SIGNED_IN_MODELS") else { return };
    let list = providers::list(&PathBuf::from(profile));
    for p in &list {
        assert!(p.signed_in && !p.models.is_empty(), "missing {} catalog: {}", p.id, p.source);
        println!("{} {} signed-in models", p.name, p.models.len());
    }
    println!("picker_json={}", serde_json::to_string(&list).unwrap());
}

/// Finding 5, the integration point the interface owns: the selection_id the
/// scan returns is what Delete's first step takes. The confirmation names the
/// film the Library found at that path; a folder replaced after the scan, a
/// different film's identity and the old path-only call are all refused.
/// (No film is recycled here; the confirmed step is library_ops' native test.)
#[test]
fn delete_starts_from_the_scanned_identity() {
    let base = scratch("delete");
    let root = base.join("Reelwright");
    library::new_project(&root, "Retail", None).unwrap();
    library::new_film_with_brief(&root, Some("Retail"), "Shelf", Some("A short film.")).unwrap();
    library::new_film_with_brief(&root, Some("Retail"), "Counter", Some("Another film.")).unwrap();
    let scanned = library::scan(&root).unwrap();
    let shelf = scanned.films.iter().find(|f| f.name == "Shelf").unwrap().clone();
    let counter = scanned.films.iter().find(|f| f.name == "Counter").unwrap().clone();
    assert!(scanned.restore_conflicts.is_empty());

    let asked = library::library_prepare_recycle(&root, &shelf.selection_id, std::path::Path::new(&shelf.path)).unwrap();
    assert_eq!((asked.name.as_str(), asked.selection_id.as_str()), ("Shelf", shelf.selection_id.to_ascii_lowercase().as_str()));
    assert!(library::library_recycle(&root, &shelf.path).is_err(), "the path-only call refuses by design");
    assert!(library::library_prepare_recycle(&root, &counter.selection_id, std::path::Path::new(&shelf.path)).is_err(), "another film's identity at this path");

    // The folder is replaced by another one with the same name after the scan.
    let dir = root.join("Retail").join("Shelf");
    fs::rename(&dir, root.join("Retail").join("Shelf (kept)")).unwrap();
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("brief.md"), "Someone else's film.").unwrap();
    let replaced = library::library_prepare_recycle(&root, &shelf.selection_id, std::path::Path::new(&shelf.path)).unwrap_err();
    assert!(replaced.detail.contains("changed"), "{replaced:?}");
    fs::remove_dir_all(&dir).unwrap();
    fs::rename(root.join("Retail").join("Shelf (kept)"), &dir).unwrap();
    assert!(library::library_prepare_recycle(&root, &shelf.selection_id, std::path::Path::new(&shelf.path)).is_ok(), "the original again");
    let _ = fs::remove_dir_all(base);
}

/// 0.9.2 Review: a film's review is in its own film.json, so a new scan (a restart) reads it back
/// into the Library, with the film's shape and, for a Short, the film it was made from (the
/// source's selection_id, so "Review with its shorts" can find the source and its Shorts).
#[test]
fn a_review_is_read_back_by_the_next_scan() {
    let base = scratch("review");
    let root = base.join("Reelwright");
    library::new_project(&root, "Interview", None).unwrap();
    library::new_film_with_brief(&root, Some("Interview"), "Long cut", Some("The interview.")).unwrap();
    library::new_film_with_brief(&root, Some("Interview"), "Extended cut", Some("All of it.")).unwrap();
    let first = library::scan(&root).unwrap();
    let long = first.films.iter().find(|f| f.name == "Long cut").unwrap().clone();
    assert_eq!((long.aspect_ratio.as_str(), long.approval.as_deref(), long.short_of.as_deref()), ("16:9", None, None));
    library::library_make_short(&root, &long.path, Some("Interview"), "Short one").unwrap();
    let short_dir = root.join("Interview").join("Short one");
    // A 4:5 Short: the shape is the film's own (rw film format writes it; here by hand).
    let mut meta: serde_json::Value = serde_json::from_slice(&fs::read(short_dir.join("film.json")).unwrap()).unwrap();
    meta["aspect_ratio"] = "4:5".into();
    fs::write(short_dir.join("film.json"), serde_json::to_vec(&meta).unwrap()).unwrap();

    // A review is not an edit: the Library's "last edited" for each film, and so its order, stays as it was
    // (0.9.2 review: each Approve moved the film to the top of the last-edited order).
    let before = library::scan(&root).unwrap();
    let edited = |lib: &library::Library, name: &str| lib.films.iter().find(|f| f.name == name).unwrap().edited_ms;
    let order = |lib: &library::Library| lib.films.iter().map(|f| f.name.clone()).collect::<Vec<_>>();
    std::thread::sleep(std::time::Duration::from_millis(1200));
    let reviewed_after = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;

    rw_studio::film02::set_approval(std::path::Path::new(&long.path), "approved", "").unwrap();
    rw_studio::film02::set_approval(&short_dir, "changes", "Start on the laugh").unwrap();

    let again = library::scan(&root).unwrap();
    for name in ["Long cut", "Extended cut", "Short one"] {
        assert_eq!(edited(&again, name), edited(&before, name), "{name}'s last edited moved with a review");
    }
    assert_eq!(order(&again), order(&before), "reviewing reordered the Library");
    let find = |name: &str| again.films.iter().find(|f| f.name == name).unwrap().clone();
    let (long, extended, short) = (find("Long cut"), find("Extended cut"), find("Short one"));
    // When each was reviewed: a preview made after that is one the review didn't see.
    assert!(long.approval_ms.is_some_and(|ms| ms >= reviewed_after), "Long cut's review has no time: {:?}", long.approval_ms);
    assert!(short.approval_ms.is_some_and(|ms| ms >= reviewed_after));
    assert_eq!(extended.approval_ms, None);
    assert_eq!((long.approval.as_deref(), long.approval_note.as_deref()), (Some("approved"), None));
    assert_eq!((extended.approval.as_deref(), extended.short_of.as_deref()), (None, None));
    assert_eq!((short.approval.as_deref(), short.approval_note.as_deref()), (Some("changes"), Some("Start on the laugh")));
    assert_eq!(short.aspect_ratio, "4:5");
    assert_eq!(short.short_of.as_deref().map(str::to_ascii_lowercase), Some(long.selection_id.to_ascii_lowercase()), "a Short names its film");
    let _ = fs::remove_dir_all(base);
}
