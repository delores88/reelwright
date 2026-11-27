//! Human-paced visit to one exact artist page and a separately approved import.
mod progress;
use super::{ImportRights, Project, Source, label, store};
use crate::dirs::disk;
use anyhow::{Context, Result, bail, ensure};
use reqwest::Url;
use rw_agents::session::pixabay::{Action, visit};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    ffi::{OsStr, OsString},
    mem::size_of,
    os::windows::{
        ffi::OsStringExt,
        io::{FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    time::{Duration, SystemTime},
};
use windows_sys::Win32::UI::{
    Controls::Dialogs::{
        CommDlgExtendedError, GetOpenFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR,
        OFN_PATHMUSTEXIST, OPENFILENAMEW,
    },
    Shell::ShellExecuteW,
    WindowsAndMessaging::{
        IDCANCEL, IDNO, IDYES, MB_DEFBUTTON2, MB_ICONQUESTION, MB_SETFOREGROUND, MB_TOPMOST,
        MB_YESNO, MB_YESNOCANCEL, MessageBoxW, SW_SHOWNORMAL,
    },
};
use windows_sys::Win32::{
    Foundation::{ERROR_ALREADY_EXISTS, GetLastError},
    System::Threading::CreateMutexW,
};

// Existence of the named kernel object is the lease. Closing its last
// handle (including on process exit) admits the next foreground visit.
fn one_visit() -> Result<OwnedHandle> {
    let name = wide(r"Local\Reelwright.Pixabay.MusicVisit");
    let raw = unsafe { CreateMutexW(null(), 0, name.as_ptr()) };
    if raw.is_null() {
        return Err(std::io::Error::last_os_error()).context("Start the visible Pixabay visit");
    }
    let exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    let held = unsafe { OwnedHandle::from_raw_handle(raw) };
    ensure!(
        !exists,
        "Finish or cancel the open Pixabay visit before choosing another track."
    );
    Ok(held)
}

#[derive(Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
enum Visit {
    Cancelled,
    Unavailable,
    Downloaded {
        title: String,
        artist: String,
        source_url: String,
        content_id_note: String,
        filename: String,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Candidate {
    title: String,
    artist: String,
    duration_seconds: Option<f64>,
    source_url: String,
}

#[derive(Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
enum Search {
    Shortlist { tracks: Vec<Candidate> },
    Cancelled,
    Unavailable,
}

fn track_page(raw: &str) -> Result<Url> {
    let mut url = Url::parse(label(raw, 2048)?)?;
    let segments: Vec<_> = url.path().trim_matches('/').split('/').collect();
    let slug = match segments.as_slice() {
        ["music", slug] => Some(*slug),
        [lang, "music", slug]
            if lang.len() == 2 && lang.bytes().all(|c| c.is_ascii_lowercase()) =>
        {
            Some(*slug)
        }
        _ => None,
    };
    ensure!(
        url.scheme() == "https"
            && url.port().is_none()
            && url.username().is_empty()
            && url.password().is_none()
            && matches!(url.host_str(), Some("pixabay.com" | "www.pixabay.com"))
            && slug.is_some_and(|s| s
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'%'))
                && s.rsplit_once('-').is_some_and(|(name, id)| !name.is_empty()
                    && !id.is_empty()
                    && id.bytes().all(|b| b.is_ascii_digit()))),
        "Choose an HTTPS Pixabay music track page ending in its numeric track ID."
    );
    url.set_query(None);
    url.set_fragment(None);
    url.set_host(Some("pixabay.com"))?;
    Ok(url)
}

fn id(page: &Url) -> Option<&str> {
    page.path().trim_end_matches('/').rsplit('-').next()
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn question(message: &str, buttons: u32) -> Result<i32> {
    let title = wide("Reelwright · Pixabay");
    let message = wide(message);
    match unsafe {
        MessageBoxW(
            null_mut(),
            message.as_ptr(),
            title.as_ptr(),
            buttons | MB_DEFBUTTON2 | MB_ICONQUESTION | MB_SETFOREGROUND | MB_TOPMOST,
        )
    } {
        answer @ (IDYES | IDNO | IDCANCEL) => Ok(answer),
        _ => bail!("Reelwright could not display the confirmation on your desktop."),
    }
}

fn shortlist(tracks: Vec<Candidate>) -> Result<Vec<(Candidate, Url)>> {
    ensure!(
        tracks.len() <= 5,
        "The search returned more than five tracks."
    );
    let mut ids = HashSet::new();
    tracks
        .into_iter()
        .map(|track| {
            label(&track.title, 512)?;
            label(&track.artist, 1024)?;
            ensure!(
                track
                    .duration_seconds
                    .is_none_or(|s| s.is_finite() && s > 0. && s <= 86400.),
                "The search returned an invalid track duration."
            );
            let page = track_page(&track.source_url)?;
            ensure!(
                ids.insert(id(&page).context("missing track ID")?.to_owned()),
                "The search returned a repeated track."
            );
            Ok((track, page))
        })
        .collect()
}

fn choose_candidate(
    tracks: Vec<(Candidate, Url)>,
    mut ask: impl FnMut(&str) -> Result<i32>,
) -> Result<Option<Url>> {
    ensure!(
        !tracks.is_empty(),
        "No matching Pixabay tracks appeared. Try a different search."
    );
    let total = tracks.len();
    for (index, (track, page)) in tracks.into_iter().enumerate() {
        let duration = track
            .duration_seconds
            .map(|n| {
                let secs = n.round() as u64;
                format!("{}:{:02}", secs / 60, secs % 60)
            })
            .unwrap_or_else(|| "Duration unavailable".into());
        let msg = format!(
            "Track {} of {total}\n\n{} — {}\n{duration}\n{page}\n\nYes: download this track. No: skip it. Cancel: stop.",
            index + 1,
            track.title.trim(),
            track.artist.trim()
        );
        match ask(&msg)? {
            IDYES => return Ok(Some(page)),
            IDNO => continue,
            _ => return Ok(None),
        }
    }
    Ok(None)
}

fn search_page(query: &str) -> Result<Url> {
    let query = label(query, 256)?;
    ensure!(!matches!(query, "." | ".."), "Enter words to search for.");
    let mut url = Url::parse("https://pixabay.com/music/search/")?;
    url.path_segments_mut()
        .unwrap()
        .pop_if_empty()
        .push(query)
        .push("");
    Ok(url)
}

fn open_visible(page: &Url) -> Result<()> {
    let url = wide(page.as_str());
    let result = unsafe {
        ShellExecuteW(
            null_mut(),
            wide("open").as_ptr(),
            url.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        )
    };
    ensure!(
        result as isize > 32,
        "Windows could not open the track in your visible browser."
    );
    Ok(())
}

fn choose_download() -> Result<Option<PathBuf>> {
    let title = wide("Select the audio file just downloaded from Pixabay");
    let filter = wide("Audio files\0*.mp3;*.wav;*.ogg;*.flac;*.m4a\0\0");
    let mut name = vec![0u16; 32768];
    let mut pick = OPENFILENAMEW::default();
    pick.lStructSize = size_of::<OPENFILENAMEW>() as u32;
    pick.lpstrTitle = title.as_ptr();
    pick.lpstrFilter = filter.as_ptr();
    pick.lpstrFile = name.as_mut_ptr();
    pick.nMaxFile = name.len() as u32;
    pick.Flags = OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR;
    // No multiselect and no provider-supplied path. The person selects a
    // file on their own computer after the provider session has ended.
    if unsafe { GetOpenFileNameW(&mut pick) } == 0 {
        ensure!(
            unsafe { CommDlgExtendedError() } == 0,
            "Windows could not show the download file picker."
        );
        return Ok(None);
    }
    let end = name
        .iter()
        .position(|&c| c == 0)
        .context("invalid file picker response")?;
    Ok(Some(OsString::from_wide(&name[..end]).into()))
}

fn dated_during_visit(stamp: SystemTime, start: SystemTime, end: SystemTime) -> bool {
    // A download volume can round file times to two-second intervals. A new
    // file on Windows can therefore predate the precise clock at the click.
    let resolution = Duration::from_secs(2);
    start.duration_since(stamp).unwrap_or_default() <= resolution
        && stamp.duration_since(end).unwrap_or_default() <= resolution
}

pub(super) fn acquire(
    project: &Path,
    session: &str,
    track_url: Option<&str>,
    query: Option<&str>,
) -> Result<Value> {
    let _visit = one_visit()?;
    run(
        project,
        session,
        track_url,
        query,
        question,
        |action, page| {
            let message = match action {
                Action::Shortlist => "Reading the visible Pixabay search results…",
                Action::Download => "Following your chosen track in the visible browser…",
            };
            let progress = progress::Progress::show(message)?;
            open_visible(page)?;
            let result = visit(session, action, page.as_str(), &mut || progress.check());
            match result {
                Err(e) if e.is::<progress::Cancelled>() => Ok(json!({"status":"cancelled"})),
                other => other,
            }
        },
        choose_download,
    )
}

fn run(
    project: &Path,
    session: &str,
    track_url: Option<&str>,
    query: Option<&str>,
    mut ask: impl FnMut(&str, u32) -> Result<i32>,
    mut browse: impl FnMut(Action, &Url) -> Result<Value>,
    mut choose_file: impl FnMut() -> Result<Option<PathBuf>>,
) -> Result<Value> {
    let cancelled = || json!({"ok":true,"cancelled":true});
    let provider = match session {
        "claude" => "Claude Code",
        "codex" => "Codex",
        _ => bail!("Choose Claude Code or Codex."),
    };
    // Validate the film before the visit. Release its writer lock while the
    // person browses, and reopen current film state for the import.
    let root = Project::open(project)?.root;
    let project = root.path();
    let page = match (track_url, query) {
        (Some(url), None) => {
            let page = track_page(url)?;
            if ask(
                &format!(
                    "Open this track in a visible browser and let {provider} use its download control?\n\n{page}\n\nStay with the browser. You will choose the downloaded file and check the credit before it is added to the film."
                ),
                MB_YESNO,
            )? != IDYES
            {
                return Ok(cancelled());
            }
            page
        }
        (None, Some(query)) => {
            let search = search_page(query)?;
            if ask(
                &format!(
                    "Search Pixabay for “{query}” in a visible browser using {provider}? You will choose one track before anything is downloaded."
                ),
                MB_YESNO,
            )? != IDYES
            {
                return Ok(cancelled());
            }
            let result = browse(Action::Shortlist, &search)?;
            let tracks = match serde_json::from_value(result)
                .context("Invalid Pixabay search response.")?
            {
                Search::Cancelled => return Ok(cancelled()),
                Search::Unavailable => bail!(
                    "The visible search could not finish. Check the browser connection and the site's permission."
                ),
                Search::Shortlist { tracks } => shortlist(tracks)?,
            };
            let Some(page) = choose_candidate(tracks, |msg| ask(msg, MB_YESNOCANCEL))? else {
                return Ok(cancelled());
            };
            page
        }
        _ => bail!("Choose either --track-url or --query."),
    };
    let started = SystemTime::now();
    let response = browse(Action::Download, &page)?;
    let (rights, filename) = match serde_json::from_value(response)
        .context("The browser session did not report one complete track.")?
    {
        Visit::Cancelled => return Ok(cancelled()),
        Visit::Unavailable => bail!(
            "{provider} could not complete the track download. Check its visible browser connection and permission to use the Pixabay tab, then try again."
        ),
        Visit::Downloaded {
            title,
            artist,
            source_url,
            content_id_note,
            filename,
        } => {
            ensure!(
                id(&track_page(&source_url)?) == id(&page),
                "The browser reported a different Pixabay track."
            );
            label(&filename, 255)?;
            ensure!(
                !filename.contains(['/', '\\', ':']) && !matches!(filename.as_str(), "." | ".."),
                "Expected a download filename, without a folder."
            );
            (
                ImportRights {
                    provider: Source::Pixabay,
                    title,
                    artist,
                    source_url: Some(page.to_string()),
                    license: None,
                    license_url: None,
                    content_id_note: Some(content_id_note),
                }
                .metadata()?,
                filename,
            )
        }
    };
    let Some(path) = choose_file()? else {
        return Ok(cancelled());
    };
    ensure!(
        path.file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case(OsStr::new(&filename))),
        "The selected filename differs from the download reported by {provider} ({filename})."
    );
    let audio = disk::project_regular(&path, false, false, false)
        .context("Open the selected audio file")?;
    let file = audio.metadata()?;
    ensure!(
        (12..=super::MAX_AUDIO).contains(&file.len()),
        "The downloaded audio is empty or exceeds 256 MiB."
    );
    let selected = SystemTime::now();
    ensure!(
        dated_during_visit(file.created()?, started, selected)
            || dated_during_visit(file.modified()?, started, selected),
        "Choose the new audio downloaded during this visit."
    );
    if ask(
        &format!(
            "Add this downloaded track to {}?\n\n{} — {}\n{}\n{}\n{}\n\nFile: {}",
            project.display(),
            rights.title,
            rights.artist,
            rights.license,
            page,
            rights
                .content_id_note
                .as_deref()
                .unwrap_or("Content ID status unknown"),
            path.display()
        ),
        MB_YESNO,
    )? != IDYES
    {
        return Ok(cancelled());
    }
    let asset = store(&mut Project::open(project)?, rights, audio)?;
    Ok(json!({"ok":true,"asset":asset}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn download_file_times_cover_the_visit_at_filesystem_precision() {
        let start = SystemTime::UNIX_EPOCH + Duration::from_secs(60);
        let end = start + Duration::from_secs(20);
        assert!(dated_during_visit(
            start - Duration::from_millis(9),
            start,
            end
        ));
        assert!(!dated_during_visit(
            start - Duration::from_secs(3),
            start,
            end
        ));
        assert!(!dated_during_visit(
            end + Duration::from_secs(3),
            start,
            end
        ));
    }

    #[test]
    fn attended_search_only_imports_the_selected_audio_after_final_confirmation() -> Result<()> {
        let track_url = "https://pixabay.com/music/quiet-rooms-123/";
        for stop in [
            "before_search",
            "selection",
            "provider",
            "picker",
            "old_file",
            "final",
            "none",
        ] {
            let film = tempfile::tempdir()?;
            let downloads = tempfile::tempdir()?;
            let audio = downloads.path().join("quiet.mp3");
            let mut visits = Vec::new();
            let reply = run(
                film.path(),
                "codex",
                None,
                Some("quiet rooms"),
                |msg, _| {
                    Ok(
                        if msg.starts_with("Search Pixabay") && stop == "before_search" {
                            IDNO
                        } else if msg.starts_with("Track ") && stop == "selection" {
                            IDCANCEL
                        } else if msg.starts_with("Add this downloaded") {
                            assert!(
                                msg.contains("Quiet Rooms")
                                    && msg.contains("J. Smith")
                                    && msg.contains("Pixabay Content License")
                            );
                            if stop == "final" { IDNO } else { IDYES }
                        } else {
                            IDYES
                        },
                    )
                },
                |action, page| {
                    visits.push(page.to_string());
                    match action {
                        Action::Shortlist => Ok(json!({"status":"shortlist","tracks":[{
                            "title":"Quiet Rooms","artist":"J. Smith","duration_seconds":33,"source_url":track_url}]})),
                        Action::Download if stop == "provider" => Ok(json!({"status":"cancelled"})),
                        Action::Download => {
                            assert_eq!(page.as_str(), track_url);
                            // Match a regular browser-created file in the user's Downloads folder.
                            std::fs::write(
                                &audio,
                                b"ID3\x04\x00\x00\x00\x00\x00\x00some-test-audio",
                            )?;
                            if stop == "old_file" {
                                use std::os::windows::fs::FileTimesExt;
                                let old = SystemTime::now() - Duration::from_secs(3600);
                                std::fs::File::options()
                                    .write(true)
                                    .open(&audio)?
                                    .set_times(
                                        std::fs::FileTimes::new()
                                            .set_created(old)
                                            .set_modified(old),
                                    )?;
                            }
                            Ok(
                                json!({"status":"downloaded","title":"Quiet Rooms","artist":"J. Smith","source_url":track_url,
                                "content_id_note":"Content ID status unknown","filename":"quiet.mp3"}),
                            )
                        }
                    }
                },
                || Ok((stop != "picker").then(|| audio.clone())),
            );
            assert_eq!(
                visits.len(),
                match stop {
                    "before_search" => 0,
                    "selection" => 1,
                    _ => 2,
                }
            );
            let project = Project::open(film.path())?;
            if stop == "old_file" {
                assert!(reply.unwrap_err().to_string().contains("new audio"));
                assert!(project.state.music_assets.is_empty());
                continue;
            }
            let reply = reply?;
            if stop == "none" {
                assert_eq!(project.state.music_assets.len(), 1);
                let asset = &project.state.music_assets[reply["asset"]["id"].as_str().unwrap()];
                assert_eq!(asset.source_url.as_deref(), Some(track_url));
                assert_eq!(
                    asset.content_id_note.as_deref(),
                    Some("Content ID status unknown")
                );
                assert_eq!(
                    std::fs::read(film.path().join(&asset.path))?,
                    std::fs::read(&audio)?
                );
            } else {
                assert_eq!(reply["cancelled"], true);
                assert!(project.state.music_assets.is_empty());
                assert!(!film.path().join("music").exists());
            }
        }
        Ok(())
    }

    #[test]
    fn browser_route_is_bound_to_one_https_track() {
        let page =
            track_page("https://www.pixabay.com/music/ambient-calm-123/?utm=x#license").unwrap();
        assert_eq!(page.as_str(), "https://pixabay.com/music/ambient-calm-123/");
        assert_eq!(
            id(&page),
            id(&track_page("https://pixabay.com/de/music/ruhig-123/").unwrap())
        );
        for other in [
            "http://pixabay.com/music/calm-123/",
            "https://pixabay.com.attacker.invalid/music/calm-123/",
            "https://pixabay.com:444/music/calm-123/",
            "https://pixabay.com/music/search/",
            "https://pixabay.com/music/calm-123/next/",
            "https://pixabay.com/sound-effects/calm-123/",
        ] {
            assert!(track_page(other).is_err(), "{other}");
        }
    }

    #[test]
    fn a_shortlist_only_advances_to_a_download_on_the_persons_selection() -> Result<()> {
        let tracks = || {
            vec![
                Candidate {
                    title: "Rain".into(),
                    artist: "A".into(),
                    duration_seconds: None,
                    source_url: "https://pixabay.com/music/rain-1/".into(),
                },
                Candidate {
                    title: "Drums".into(),
                    artist: "B".into(),
                    duration_seconds: Some(75.0),
                    source_url: "https://pixabay.com/music/drums-2/".into(),
                },
            ]
        };
        assert!(choose_candidate(shortlist(tracks())?, |_| Ok(IDCANCEL))?.is_none());
        assert!(choose_candidate(shortlist(tracks())?, |_| Ok(IDNO))?.is_none());
        let pick = choose_candidate(shortlist(tracks())?, |msg| {
            Ok(if msg.contains("1:15") { IDYES } else { IDNO })
        })?
        .unwrap();
        assert_eq!(id(&pick), Some("2"));
        let mut duplicate = tracks();
        duplicate[1].source_url = duplicate[0].source_url.clone();
        assert!(shortlist(duplicate).is_err());
        let search = search_page("quiet jazz/piano?")?;
        assert_eq!(
            search.as_str(),
            "https://pixabay.com/music/search/quiet%20jazz%2Fpiano%3F/"
        );
        Ok(())
    }
}
