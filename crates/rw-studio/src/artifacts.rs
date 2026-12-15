//! Expose the project artifact inventory and show a selected, admitted file in Explorer.
use crate::{Result, StudioError, library, pin};
pub use rw_core::creative_artifacts::{Artifact, TextPreview, list, set_flags, text_preview};
use std::{
    fs::File,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
};

/// The file Explorer is asked to select, held as it was checked: `relative` as the interface
/// names it from the film's folder ("out/timeline-1.mp4", forward slashes), the film's own plain
/// file and not a link out of it. The handles keep it and its folders in place until they drop.
struct Checked {
    path: PathBuf,
    _held: (pin::HeldDir, File, pin::HeldDir, File),
}

fn checked(project: &Path, relative: &str) -> anyhow::Result<Checked> {
    use anyhow::{Context, ensure};
    use studio_library::windows_ops::id_for_handle;
    let root = pin::plain_dir(project)?;
    let input = rw_core::creative_artifacts::open_artifact(root.path(), relative)?;
    let path = pin::final_path(&input)?;
    ensure!(
        path == root.path().join(relative),
        "The selected file moved."
    );
    let parent = pin::plain_dir(path.parent().context("Missing artifact folder.")?)?;
    let (selected, _) = pin::plain_file(&path, true)?;
    ensure!(
        parent.path().starts_with(root.path())
            && id_for_handle(&input)? == id_for_handle(&selected)?,
        "The selected file changed."
    );
    Ok(Checked {
        path,
        _held: (root, input, parent, selected),
    })
}

/// What Explorer is started with to open the file's folder with the file selected: the path as
/// Windows shows it (`C:\...`, no `\\?\` in front), in quotes so a name with spaces or commas stays whole.
fn select_arg(path: &Path) -> String {
    format!("/select,\"{}\"", library::display(path))
}

pub fn reveal(project: &Path, relative: &str) -> Result<()> {
    let show = || -> anyhow::Result<()> {
        let file = checked(project, relative)?;
        let windows = std::env::var_os("SystemRoot")
            .map(PathBuf::from)
            .unwrap_or_else(|| r"C:\Windows".into());
        Command::new(windows.join("explorer.exe"))
            .raw_arg(select_arg(&file.path))
            .spawn()?;
        Ok(())
    };
    show().map_err(|e| {
        StudioError::new(
            "artifact",
            "The artifact could not be shown in Explorer",
            e.to_string(),
            "Refresh the film's files and select the artifact again.",
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// A film's folder on the real disk with two exports, as Export video and the chat leave them.
    fn film() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let film = dir.path().join("Shelf Reset Basics");
        fs::create_dir_all(film.join("out")).unwrap();
        fs::create_dir_all(film.join("exports")).unwrap();
        fs::write(film.join("out").join("timeline-1.mp4"), b"video").unwrap();
        fs::write(film.join("exports").join("Review cut, v2.mp4"), b"video").unwrap();
        (dir, film)
    }

    /// Show in folder (0.9.2: the Edit note and the Library's Exports rows) sends the film's
    /// folder and the file from it with forward slashes. The check takes that file on a real
    /// disk, and Explorer gets its whole Windows path, quoted.
    #[test]
    fn show_in_folder_takes_an_export_named_with_forward_slashes() {
        let (_dir, film) = film();
        for (relative, tail) in [
            ("out/timeline-1.mp4", r"\Shelf Reset Basics\out\timeline-1.mp4"),
            ("exports/Review cut, v2.mp4", r"\Shelf Reset Basics\exports\Review cut, v2.mp4"),
        ] {
            let file = checked(&film, relative).unwrap_or_else(|e| panic!("{relative}: {e:#}"));
            assert_eq!(
                fs::canonicalize(film.join(relative)).unwrap(),
                file.path,
                "{relative}"
            );
            let arg = select_arg(&file.path);
            let shown = arg
                .strip_prefix("/select,\"")
                .and_then(|s| s.strip_suffix('"'))
                .unwrap_or_else(|| panic!("{arg}"));
            assert!(shown.ends_with(tail), "{arg}");
            assert!(!shown.contains('/') && !shown.starts_with(r"\\"), "{arg}");
            assert_eq!(shown.as_bytes().get(1), Some(&b':'), "{arg}");
            assert!(Path::new(shown).is_file(), "{arg}");
        }
    }

    /// A file that is gone, one outside the film, and a hidden folder are refused, so the
    /// interface opens the film's folder instead (shell/actions.ts revealFile).
    #[test]
    fn show_in_folder_refuses_what_is_not_the_films_file() {
        let (dir, film) = film();
        fs::write(dir.path().join("other.mp4"), b"video").unwrap();
        fs::create_dir_all(film.join(".git")).unwrap();
        fs::write(film.join(".git").join("x.mp4"), b"video").unwrap();
        for relative in [
            "out/gone.mp4",
            "../other.mp4",
            ".git/x.mp4",
            r"out\timeline-1.mp4",
            "",
        ] {
            assert!(checked(&film, relative).is_err(), "{relative:?} was taken");
        }
        let err = reveal(&film, "out/gone.mp4").unwrap_err();
        assert_eq!(err.kind, "artifact");
    }
}
