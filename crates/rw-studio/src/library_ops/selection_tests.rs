use super::*;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

/// A batch nobody stops.
static NEVER: AtomicBool = AtomicBool::new(false);

fn film(path: &Path, marker: &str) -> Result<()> {
    fs::create_dir_all(path)?;
    fs::write(path.join("brief.md"), marker)?;
    Ok(())
}

#[test]
fn path_only_archive_refuses_a_replaced_row() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("Library");
    let old = root.join("Selection");
    film(&old, "original")?;
    let id = windows_mutations::folder_id(&old)?;
    fs::rename(&old, root.join("Renamed by user"))?;
    film(&old, "replacement")?;
    assert_ne!(id, windows_mutations::folder_id(&old)?);
    let mut index = Library::open(&root, &temp.path().join("index"))?;
    let result = apply_indexed(
        &mut index,
        &root,
        old.to_str().unwrap(),
        None,
        Edit::Archive(true),
    );
    assert!(
        result.is_err() && !old.join("film.json").exists(),
        "path-only archive changed the replacement film"
    );
    Ok(())
}

#[test]
fn stale_second_confirmation_keeps_first_film_and_index_unchanged() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("Library");
    let a = root.join("First");
    let b = root.join("Second");
    film(&a, "first")?;
    film(&b, "second")?;
    let first = RecycleConfirmation {
        selection_id: windows_mutations::folder_id(&a)?,
        path: a.clone(),
        name: "First".to_owned(),
    };
    let second = RecycleConfirmation {
        selection_id: windows_mutations::folder_id(&b)?,
        path: b.clone(),
        name: "Second".to_owned(),
    };
    let mut index = Library::open(&root, &temp.path().join("index"))?;
    index.rebuild()?;
    drop(index);
    fs::rename(&b, root.join("Relocated"))?;
    film(&b, "replacement")?;
    let mut index = Library::open(&root, &temp.path().join("index"))?;
    let selected = [first, second];
    let result = recycle_batch::execute(&mut index, &selected, &NEVER, |index, row| {
        apply_row(index, &root, row, Edit::Recycle)
    });
    assert!(
        result.is_err() && a.is_dir(),
        "the first disposable film entered the Bin before the stale second confirmation was checked"
    );
    let error = result.err().unwrap();
    assert_eq!(error.phase, RecycleBatchPhase::Preflight);
    assert!(error.completed.is_empty());
    assert_eq!(
        error.failed_selection_id.as_deref(),
        Some(selected[1].selection_id.as_str())
    );
    assert_eq!(windows_mutations::folder_id(&a)?, selected[0].selection_id);
    assert_eq!(fs::read_dir(&a)?.count(), 1);
    assert_eq!(fs::read_to_string(a.join("brief.md"))?, "first");
    assert_eq!(fs::read_to_string(b.join("brief.md"))?, "replacement");
    assert!(index.details(&selected[0].selection_id).is_ok());
    println!(
        "Preflight refused stale item 2; first film retained the same ID, only marker file and index row."
    );
    Ok(())
}

fn confirmation(path: &Path) -> Result<RecycleConfirmation> {
    Ok(RecycleConfirmation {
        selection_id: windows_mutations::folder_id(path)?,
        path: path.to_owned(),
        name: path.file_name().unwrap().to_string_lossy().into_owned(),
    })
}

#[test]
fn batch_checks_all_confirmations_before_recycling_a_valid_pair() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("Library");
    let first = root.join("First");
    let second = root.join("Second");
    film(&first, "first")?;
    film(&second, "second")?;
    let a = confirmation(&first)?;
    let b = confirmation(&second)?;
    let mut index = Library::open(&root, &temp.path().join("settings"))?;
    #[allow(clippy::result_large_err)]
    let mut batch = |items: &[RecycleConfirmation]| {
        recycle_batch::execute(&mut index, items, &NEVER, |index, row| {
            apply_row(index, &root, row, Edit::Recycle)
        })
    };
    let mut renamed = b.clone();
    renamed.name = "Other".into();
    for items in [[a.clone(), renamed], [a.clone(), a.clone()]] {
        let error = batch(&items).err().unwrap();
        assert_eq!(error.phase, RecycleBatchPhase::Preflight);
        assert!(error.completed.is_empty() && first.is_dir() && second.is_dir());
        assert_eq!(fs::read_dir(&first)?.count(), 1);
    }
    let busy = fs::File::create_new(second.join(".rw-stage.lock"))?;
    busy.try_lock()?;
    let both = [a, b];
    let error = batch(&both).err().unwrap();
    assert_eq!(error.phase, RecycleBatchPhase::Preflight);
    assert!(error.completed.is_empty());
    assert!(first.is_dir() && second.is_dir() && !first.join(".rw-stage.lock").exists());
    drop(busy);
    let changes = batch(&both).map_err(|e| anyhow::anyhow!("{e:?}"))?;
    assert_eq!(changes.len(), 2);
    assert_eq!(changes[0].source_id, both[0].selection_id);
    assert_eq!(changes[1].source_id, both[1].selection_id);
    assert!(!first.exists() && !second.exists());
    assert!(changes.iter().all(|change| change.film.is_none()));
    println!(
        "Duplicate, altered displayed name and locked second film refused at preflight, then both valid films entered the Bin."
    );
    Ok(())
}

#[test]
fn batch_reports_only_completed_films_after_a_late_path_change() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("Library");
    let a = root.join("First");
    let b = root.join("Second");
    film(&a, "first")?;
    film(&b, "second")?;
    let confirmations = [confirmation(&a)?, confirmation(&b)?];
    let mut index = Library::open(&root, &temp.path().join("settings"))?;
    let moved = root.join("Moved externally");
    let failure = recycle_batch::execute(&mut index, &confirmations, &NEVER, |index, row| {
        let change = apply_row(index, &root, row, Edit::Recycle)?;
        fs::rename(&b, &moved)?;
        film(&b, "replacement")?;
        Ok(change)
    })
    .err()
    .context("late change was accepted")?;
    assert_eq!(failure.phase, RecycleBatchPhase::Apply);
    assert_eq!(
        failure.completed,
        vec![confirmations[0].selection_id.clone()]
    );
    assert_eq!(
        failure.failed_selection_id.as_deref(),
        Some(confirmations[1].selection_id.as_str())
    );
    assert!(!a.exists());
    assert_eq!(fs::read_to_string(b.join("brief.md"))?, "replacement");
    assert_eq!(
        windows_mutations::folder_id(&moved)?,
        confirmations[1].selection_id
    );
    println!(
        "Late replacement: one acknowledged Bin move, second ID refused; original and replacement preserved."
    );
    Ok(())
}

#[test]
fn post_write_registration_refuses_an_unrelated_folder_at_the_expected_destination() -> Result<()> {
    let scratch = tempfile::tempdir()?;
    let root = scratch.path().join("Library");
    fs::create_dir(&root)?;
    let external = scratch.path().join("External");
    film(&external, "original")?;
    let id = windows_mutations::folder_id(&external)?;
    let state = scratch.path().join("state");
    let replacement = scratch.path().join("Replacement");
    film(&replacement, "replacement")?;
    let mut index = Library::open(&root, &state)?;
    index.add_folder(&external)?;
    index.touch(&id)?;
    let before = fs::read(state.join("library.json"))?;
    let e = index
        .record_folder_change(&id, Some(&replacement))
        .unwrap_err();
    assert!(e.to_string().contains("changed before its registration"));
    assert_eq!(before, fs::read(state.join("library.json"))?);
    println!(
        "The post-write check refused an unexpected destination identity and preserved external registration and recency bytes."
    );
    Ok(())
}

#[test]
fn nested_registered_film_and_scanned_parent_are_refused_before_any_dispatch() -> Result<()> {
    let scratch = tempfile::tempdir()?;
    let root = scratch.path().join("Library");
    let outer = root.join("Outer");
    let inner = outer.join("Inner");
    film(&outer, "outer")?;
    film(&inner, "inner")?;
    let mut index = Library::open(&root, &scratch.path().join("index"))?;
    index.add_folder(&inner)?;
    let a = confirmation(&outer)?;
    let b = confirmation(&inner)?;
    let outer_row = index.details(&a.selection_id)?;
    let inner_row = index.details(&b.selection_id)?;
    // The native scanner keeps the DOS spelling; registration stores the verbatim spelling.
    assert!(
        !inner_row.path.starts_with(&outer_row.path),
        "fixture paths unexpectedly used equivalent spelling: {:?} {:?}",
        outer_row.path,
        inner_row.path
    );
    let mut dispatched = 0;
    for batch in [[a.clone(), b.clone()], [b.clone(), a.clone()]] {
        let error = recycle_batch::execute(&mut index, &batch, &NEVER, |_, _| {
            dispatched += 1;
            anyhow::bail!("test intercepted dispatch; nesting should refuse in preflight")
        })
        .err()
        .context("nested selection accepted")?;
        assert_eq!(error.phase, RecycleBatchPhase::Preflight);
        assert!(error.completed.is_empty());
        assert_eq!(
            error.failed_selection_id.as_deref(),
            Some(b.selection_id.as_str())
        );
    }
    assert_eq!(dispatched, 0);
    assert_eq!(fs::read_to_string(outer.join("brief.md"))?, "outer");
    assert_eq!(fs::read_to_string(inner.join("brief.md"))?, "inner");
    println!(
        "DOS-scanned outer film plus verbatim-path registered inner film refused before dispatch in both orders."
    );
    Ok(())
}

#[test]
fn copy_readback_requires_the_identity_returned_by_native_publication() -> Result<()> {
    let scratch = tempfile::tempdir()?;
    let root = scratch.path().join("Library");
    let source = root.join("Source");
    film(&source, "copy fixture")?;
    let mut index = Library::open(&root, &scratch.path().join("state"))?;
    index.pin_for_folder_updates()?;
    let published = operations::apply_indexed(
        &source,
        &windows_mutations::folder_id(&source)?,
        FilmAction::Duplicate {
            project: root.clone(),
            name: "New copy".into(),
            short: false,
        },
        &mut index,
    )?
    .unwrap();
    let kept = root.join("User moved the new copy");
    fs::rename(&published.path, &kept)?;
    film(&published.path, "unrelated replacement")?;
    index.rebuild()?;
    assert_eq!(windows_mutations::folder_id(&kept)?, published.id);
    assert!(published.indexed(&index).is_err());
    Ok(())
}

const NAMES: [&str; 4] = ["First", "Second", "Third", "Fourth"];

/// Four films in a scratch Library, and the confirmations the app would send for them.
fn four_films(root: &Path) -> Result<(Vec<PathBuf>, Vec<RecycleConfirmation>)> {
    let paths: Vec<PathBuf> = NAMES.iter().map(|n| root.join(n)).collect();
    for (path, name) in paths.iter().zip(NAMES) {
        film(path, &name.to_lowercase())?;
    }
    let confirmations = paths.iter().map(|p| confirmation(p)).collect::<Result<Vec<_>>>()?;
    Ok((paths, confirmations))
}

/// Every film the stopped batch did not name as gone is where it was: the same folder, only
/// its own file in it, and still in the Library's index. The ones it named are gone.
fn only_completed_went(
    index: &Library,
    paths: &[PathBuf],
    confirmations: &[RecycleConfirmation],
    completed: &[String],
) -> Result<()> {
    for ((path, c), name) in paths.iter().zip(confirmations).zip(NAMES) {
        if completed.contains(&c.selection_id) {
            assert!(!path.exists(), "{name} is named as gone but is still in the Library");
            continue;
        }
        assert_eq!(windows_mutations::folder_id(path)?, c.selection_id, "{name} is not the same folder");
        assert_eq!(fs::read_dir(path)?.count(), 1, "{name} gained or lost files");
        assert_eq!(fs::read_to_string(path.join("brief.md"))?, name.to_lowercase());
        assert!(index.details(&c.selection_id).is_ok(), "{name} left the Library's index");
    }
    Ok(())
}

/// pp-recycle-stop (0.8.1): Keep it, pressed while a Delete-film batch runs, sets the stop the
/// batch checks before each film. Set before the batch reaches its first film, nothing moves;
/// set while the first film is being moved, that film finishes and the three after it stay.
#[test]
fn a_stop_between_films_keeps_every_film_not_yet_moved() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("Library");
    let (paths, confirmations) = four_films(&root)?;
    let mut index = Library::open(&root, &temp.path().join("settings"))?;

    let stop = AtomicBool::new(true);
    let mut dispatched = 0;
    let failure = recycle_batch::execute(&mut index, &confirmations, &stop, |_, _| {
        dispatched += 1;
        anyhow::bail!("a film was sent after the stop")
    })
    .err()
    .context("a batch stopped before it began went ahead")?;
    assert_eq!(failure.phase, RecycleBatchPhase::Stopped);
    assert!(failure.completed.is_empty() && failure.failed_selection_id.is_none());
    assert_eq!(dispatched, 0);
    only_completed_went(&index, &paths, &confirmations, &[])?;

    let stop = AtomicBool::new(false);
    let mut moved = 0;
    let failure = recycle_batch::execute(&mut index, &confirmations, &stop, |index, row| {
        moved += 1;
        // Keep it, pressed while this film is on its way to the Recycle Bin.
        stop.store(true, Ordering::SeqCst);
        apply_row(index, &root, row, Edit::Recycle)
    })
    .err()
    .context("the batch moved every film though it was stopped")?;
    assert_eq!(failure.phase, RecycleBatchPhase::Stopped);
    assert_eq!(failure.completed, vec![confirmations[0].selection_id.clone()]);
    assert!(failure.failed_selection_id.is_none());
    assert_eq!(moved, 1);
    only_completed_went(&index, &paths, &confirmations, &failure.completed)?;
    println!(
        "Stopped before the first film: none moved. Stopped during the first: it went to the Recycle Bin; Second, Third and Fourth stayed, same folders, same files, still indexed."
    );
    Ok(())
}

/// The stop comes from another thread, as the app's Keep it does (library_recycle_cancel runs
/// while the batch's worker moves films): the batch ends after the film being moved, names
/// exactly the films that went, in order, and leaves every other one where it was.
#[test]
fn a_stop_from_another_thread_ends_the_batch_after_the_film_being_moved() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("Library");
    let (paths, confirmations) = four_films(&root)?;
    let mut index = Library::open(&root, &temp.path().join("settings"))?;
    let stop = AtomicBool::new(false);
    let first = paths[0].clone();
    let failure = std::thread::scope(|s| {
        s.spawn(|| {
            // Keep it, pressed once the first film has left its folder.
            let until = Instant::now() + Duration::from_secs(60);
            while first.exists() && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(1));
            }
            stop.store(true, Ordering::SeqCst);
        });
        recycle_batch::execute(&mut index, &confirmations, &stop, |index, row| {
            apply_row(index, &root, row, Edit::Recycle)
        })
        .err()
    })
    .context("the batch moved every film though it was stopped")?;
    assert_eq!(failure.phase, RecycleBatchPhase::Stopped);
    let gone = failure.completed.len();
    assert!((1..4).contains(&gone), "{gone} of 4 films went");
    let first_ones: Vec<String> = confirmations[..gone].iter().map(|c| c.selection_id.clone()).collect();
    assert_eq!(failure.completed, first_ones);
    only_completed_went(&index, &paths, &confirmations, &failure.completed)?;
    println!(
        "Stopped from another thread: {gone} of 4 went to the Recycle Bin, the other {} stayed whole and indexed.",
        4 - gone
    );
    Ok(())
}
