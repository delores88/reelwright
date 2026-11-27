//! Expose the project artifact inventory and show a selected, admitted file in Explorer.
use crate::{Result, StudioError, library, pin};
pub use rw_core::creative_artifacts::{Artifact, TextPreview, list, set_flags, text_preview};
use std::{
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
};

pub fn reveal(project: &Path, relative: &str) -> Result<()> {
    use anyhow::{Context, ensure};
    use studio_library::windows_ops::id_for_handle;
    let show = || -> anyhow::Result<()> {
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
        let windows = std::env::var_os("SystemRoot")
            .map(PathBuf::from)
            .unwrap_or_else(|| r"C:\Windows".into());
        Command::new(windows.join("explorer.exe"))
            .raw_arg(format!("/select,\"{}\"", library::display(&path)))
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
