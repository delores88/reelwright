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
