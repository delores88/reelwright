//! Accounts and publishing (docs/PUBLISHING.md, app/design/BRIEF.md item 8)
//! over `crates/rw-publish`: the user connects an account on the platform's
//! own sign-in page in the system browser; a review card per destination
//! shows exactly what will post; the user's Publish click on that card is the
//! approval, bound to the reviewed file; an upload whose outcome is uncertain
//! is settled by the user's look at the destination (reconcile). Platforms
//! without an approved API route get a guided manual export.
//!
//! The session never sees a token: tokens live in Windows Credential Manager
//! and only `rw_publish::Host` reads them. The review ticket
//! (`rw_publish::Review`) never leaves this process; the interface holds only
//! its id.

use crate::StudioError;
use rw_publish::{Account, Draft, ObservedDelivery};
pub use rw_publish::{Platform, Visibility, YoutubeChoices};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    path::Path,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

fn plain(error: &anyhow::Error) -> String {
    let first = error.to_string().lines().next().unwrap_or("").trim().to_owned();
    if first.is_empty() { "The platform's answer could not be read.".into() } else { format!("{}{}.", first[..1].to_uppercase(), first[1..].trim_end_matches('.')) }
}
fn refused(title: &str, error: &anyhow::Error) -> StudioError {
    StudioError::new("publish", title, plain(error), "Nothing was posted. Check the card and try again.")
}

/* ------------------------------------------------------------ platforms */

/// The registered public OAuth client of each API platform, compiled into a
/// release build (`RW_YOUTUBE_CLIENT_ID`, `RW_LINKEDIN_CLIENT_ID` at build
/// time). Private registration material is obtained separately at runtime.
pub fn client_id(platform: Platform) -> Option<&'static str> {
    match platform {
        Platform::Youtube => option_env!("RW_YOUTUBE_CLIENT_ID"),
        Platform::Linkedin => option_env!("RW_LINKEDIN_CLIENT_ID"),
        Platform::Instagram => option_env!("RW_INSTAGRAM_CLIENT_ID"),
        _ => None,
    }
    .filter(|c| !c.is_empty())
}

/// The Instagram app this copy signs in with: the compiled public app ID, or in
/// a development build the UserName of the local registration in Credential
/// Manager (`Reelwright/build/instagram-client-secret`). Never the secret.
pub fn instagram_app_id() -> Option<String> {
    client_id(Platform::Instagram).map(str::to_owned).or_else(rw_publish::instagram_registered_app_id)
}

/// The public client to start a sign-in with, compiled or (Instagram) local.
fn sign_in_client(platform: Platform) -> Option<String> {
    match platform {
        Platform::Instagram => instagram_app_id(),
        _ => client_id(platform).map(str::to_owned),
    }
}

/// Google can issue new access after its short-lived token expires. Instagram
/// can renew its long-lived token only while it is still valid.
fn renewal_due(a: &Account, now: i64) -> bool {
    let remaining = a.grant_expires_unix.saturating_sub(now);
    match a.platform {
        Platform::Youtube => remaining <= 0,
        Platform::Instagram => (1..=30 * 86_400).contains(&remaining),
        _ => false,
    }
}

/// Whether this copy can complete Google's desktop sign-in: a public client id
/// is compiled in and the matching desktop registration is present (the private
/// build's Credential Manager slot or embedded resource; rw-publish answers with
/// a bool only and never reads the value out).
pub fn youtube_registration_present() -> bool {
    client_id(Platform::Youtube).is_some_and(rw_publish::youtube_registration_present)
}

/// One platform as the Accounts screen lists it.
#[derive(Debug, Clone, Serialize)]
pub struct PlatformRow {
    pub platform: Platform,
    pub name: &'static str,
    /// "api": uploads through the official API after the user's Publish click;
    /// "manual": a guided export, the user posts on the platform's own page.
    pub route: &'static str,
    /// For "api": whether this copy of Reelwright has a registered sign-in.
    pub registered: bool,
    pub note: &'static str,
    /// The platform's own upload page, opened only by the user's click.
    pub composer: &'static str,
}

pub fn platforms() -> Vec<PlatformRow> {
    let row = |platform: Platform, name, route, note| {
        let registered = match platform {
            Platform::Instagram => instagram_app_id().is_some_and(|id| rw_publish::instagram_registration_present(&id)),
            _ => client_id(platform).is_some_and(|id| {
                platform != Platform::Linkedin || rw_publish::linkedin_registration_present(id)
            }),
        };
        PlatformRow { platform, name, route, registered, note, composer: platform.composer() }
    };
    let instagram = if instagram_app_id().is_some() {
        row(Platform::Instagram, "Instagram", "api", "Reels through Instagram's official API, for Creator and Business accounts. Personal accounts are posted by hand.")
    } else {
        row(Platform::Instagram, "Instagram", "manual", "Export, then post in Instagram. Personal accounts are always posted by hand.")
    };
    vec![
        row(Platform::Youtube, "YouTube", "api", "Uploads through YouTube's official API. You choose who can see it, and whether it is made for kids, on each card."),
        row(Platform::Linkedin, "LinkedIn", "api", "Member posts through LinkedIn's official API. Company pages are not available yet."),
        row(Platform::Tiktok, "TikTok", "manual", "Export, then post in TikTok Studio. TikTok keeps posts from unreviewed apps private."),
        instagram,
        row(Platform::Facebook, "Facebook Pages", "manual", "Export, then post from Meta Business Suite."),
        row(Platform::X, "X", "manual", "Export, then post on X. X charges per post through its API, so Reelwright does not post there."),
        row(Platform::Vimeo, "Vimeo", "manual", "Export, then upload on Vimeo."),
    ]
}

/// A connected account as the Accounts screen shows it (no secret in it).
#[derive(Debug, Clone, Serialize)]
pub struct AccountView {
    pub platform: Platform,
    pub id: String,
    pub display: String,
    pub kind: String,
    /// rw-publish's availability ("available", "sign_in_required", ...).
    pub availability: &'static str,
    /// The same, in plain words.
    pub health: String,
    pub expires_unix: i64,
}
fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}
fn account_view(a: &Account) -> AccountView {
    let now = now();
    let mut availability = a.api_availability(now);
    // The video_url route needs a hosting URL; see rw_publish::NEEDS_VIDEO_HOST.
    if a.platform == Platform::Instagram && availability == "available" && !rw_publish::instagram_publishing_ready() {
        availability = "video_host_required";
    }
    let remaining = a.grant_expires_unix.saturating_sub(now);
    let days = remaining / 86_400;
    AccountView {
        platform: a.platform,
        id: a.id.clone(),
        display: a.display.clone(),
        kind: serde_json::to_value(a.kind).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default(),
        availability,
        health: match availability {
            "reconnect_required" if remaining <= 0 => "Sign-in expired. Reconnect before posting.".into(),
            "reconnect_required" => "Sign-in expires soon. Reconnect before posting.".into(),
            "available" if a.platform == Platform::Linkedin && remaining <= 7 * 86_400 =>
                "Sign-in expires within a week. Reconnect soon.".into(),
            "available" if a.platform == Platform::Linkedin => "Signed in".into(),
            "video_host_required" => "Signed in. Posting through a video URL needs a hosting URL, which is not set up yet.".into(),
            "available" if days >= 1 => format!("Signed in · renews in {days} days"),
            "available" => "Signed in".into(),
            "sign_in_required" => "Needs you: sign in again".into(),
            "application_access_required" => "Waiting for the platform to approve Reelwright".into(),
            other => other.replace('_', " "),
        },
        expires_unix: a.grant_expires_unix,
    }
}

/* ------------------------------------------------------------ the request on a card */

/// What the user filled in for one destination.
#[derive(Debug, Clone, Deserialize)]
pub struct Request {
    pub platform: Platform,
    /// The connected account's id (API routes); ignored for an export.
    #[serde(default)]
    pub account: Option<String>,
    /// The film's file in `out\`, by name ("film.mp4").
    pub video: String,
    pub title: String,
    pub caption: String,
    pub visibility: Visibility,
    /// YouTube's three required choices, always the user's own.
    #[serde(default)]
    pub youtube: Option<YoutubeChoices>,
}
impl Request {
    fn draft(&self, account: &str) -> Draft {
        Draft {
            platform: self.platform,
            account: account.to_owned(),
            video: self.video.clone(),
            title: self.title.clone(),
            caption: self.caption.clone(),
            visibility: self.visibility,
            youtube: self.youtube.clone(),
        }
    }
}

/// A review card: exactly what the Publish click will post, and where.
#[derive(Debug, Clone, Serialize)]
pub struct Card {
    /// The review ticket's id (also the intent id once published).
    pub review_id: String,
    pub platform: Platform,
    pub account: AccountView,
    pub video: String,
    pub bytes: u64,
    pub sha256: String,
    pub title: String,
    pub caption: String,
    pub visibility: Visibility,
    pub youtube: Option<YoutubeChoices>,
    /// How it will post, in plain words.
    pub route: String,
    pub price_usd_micros: Option<u64>,
}

/// What a Publish click (or a recovery) ended in.
#[derive(Debug, Clone, Serialize)]
pub struct Outcome {
    pub intent_id: String,
    /// "published", "processing", "unknown" (the platform may have it: look
    /// and say), "not_sent" (refused before anything left this computer) or
    /// "not_posted" (the platform refused it).
    pub status: String,
    pub url: Option<String>,
    pub post_id: Option<String>,
    /// What happened, in plain words.
    pub said: String,
    /// The receipt rw-publish wrote, when there is one.
    pub receipt: Option<Value>,
}

/* ------------------------------------------------------------ the host */

/// What the desk needs from `rw_publish::Host`. The app uses the real host;
/// tests use a scripted one (rw-publish keeps its own fixture transports
/// private; see the request in spikes/ui-slice4).
pub trait Backend {
    fn accounts(&self) -> anyhow::Result<Vec<Account>>;
    /// Prepare the ticket and its card; keep the ticket under its id.
    fn review(&mut self, film: &Path, draft: Draft, account: &Account) -> anyhow::Result<(String, Value)>;
    /// The user's Publish click on the kept ticket `id`, with the account as connected now.
    fn click(&mut self, id: &str, current: &Account) -> anyhow::Result<Value>;
    fn recover(&self, id: &str, account: &Account) -> anyhow::Result<Value>;
    fn reconcile(&self, id: &str, account: &Account, present: bool) -> anyhow::Result<()>;
    fn history(&self, account: &Account) -> anyhow::Result<Vec<Value>>;
    fn connect(&mut self, auth: rw_publish::oauth::Authorization, callback: &url::Url) -> anyhow::Result<Account>;
    fn disconnect(&self, account: &Account) -> anyhow::Result<()>;
    /// Renew a supported provider's access in place.
    fn refresh(&self, account: &Account) -> anyhow::Result<Account> {
        Ok(account.clone())
    }
    /// The connected accounts' sign-in values, for redaction only (setup chats).
    fn grant_values(&self) -> Vec<zeroize::Zeroizing<String>> {
        Vec::new()
    }
}

/// The real host: tokens in Windows Credential Manager, intents in
/// `%LOCALAPPDATA%\Reelwright\Publishing`.
pub struct Native {
    host: rw_publish::Host,
    tickets: HashMap<String, rw_publish::Review>,
}
impl Native {
    pub fn open() -> anyhow::Result<Self> {
        Ok(Self { host: rw_publish::Host::open()?, tickets: HashMap::new() })
    }
}
impl Backend for Native {
    fn accounts(&self) -> anyhow::Result<Vec<Account>> {
        self.host.accounts()
    }
    fn review(&mut self, film: &Path, draft: Draft, account: &Account) -> anyhow::Result<(String, Value)> {
        let ticket = self.host.review(film, draft, account)?;
        let id = ticket.id().to_owned();
        let card = ticket.card().clone();
        self.tickets.insert(id.clone(), ticket);
        Ok((id, card))
    }
    fn click(&mut self, id: &str, current: &Account) -> anyhow::Result<Value> {
        // One click per ticket: a second click needs a fresh review.
        let ticket = self.tickets.remove(id).ok_or_else(|| anyhow::anyhow!("this card was already used or has expired; review again"))?;
        self.host.on_publish_click(&ticket, current)
    }
    fn recover(&self, id: &str, account: &Account) -> anyhow::Result<Value> {
        self.host.recover(id, account)
    }
    fn reconcile(&self, id: &str, account: &Account, present: bool) -> anyhow::Result<()> {
        self.host.reconcile_after_destination_check(id, account, if present { ObservedDelivery::Present } else { ObservedDelivery::Absent })
    }
    fn history(&self, account: &Account) -> anyhow::Result<Vec<Value>> {
        self.host.history(account)
    }
    fn connect(&mut self, auth: rw_publish::oauth::Authorization, callback: &url::Url) -> anyhow::Result<Account> {
        self.host.finish_connect(auth, callback, true)
    }
    fn disconnect(&self, account: &Account) -> anyhow::Result<()> {
        self.host.disconnect(account)
    }
    fn refresh(&self, account: &Account) -> anyhow::Result<Account> {
        match account.platform {
            Platform::Youtube => self.host.refresh_youtube(account),
            Platform::Instagram => self.host.refresh_instagram(account),
            _ => anyhow::bail!("This platform requires a new sign-in"),
        }
    }
    fn grant_values(&self) -> Vec<zeroize::Zeroizing<String>> {
        self.host.grant_values_for_redaction()
    }
}

/// Work for the desk's thread, which owns the host.
type Job = Box<dyn FnOnce(Result<&mut dyn Backend, StudioError>) + Send>;
/// Makes the backend, on the desk's own thread.
pub type Opener = Box<dyn FnOnce() -> anyhow::Result<Box<dyn Backend>> + Send>;

/// The app's publishing desk. `rw_publish::Host` is not `Send` (its vault and
/// transport are plain trait objects), so one thread opens it on first use
/// and owns it; every call runs there, one at a time.
pub struct Desk {
    jobs: Mutex<Option<std::sync::mpsc::Sender<Job>>>,
    open: Mutex<Option<Opener>>,
}
impl Default for Desk {
    fn default() -> Self {
        Self::with(Box::new(|| Ok(Box::new(Native::open()?) as Box<dyn Backend>)))
    }
}

const UNAVAILABLE: &str = "Publishing is unavailable";

impl Desk {
    /// A desk over the backend `open` makes (tests use a scripted one).
    pub fn with(open: Opener) -> Self {
        Self { jobs: Mutex::new(None), open: Mutex::new(Some(open)) }
    }
    fn host<T: Send + 'static>(&self, work: impl FnOnce(&mut dyn Backend) -> Result<T, StudioError> + Send + 'static) -> Result<T, StudioError> {
        let gone = || StudioError::new("publish", UNAVAILABLE, "Its worker stopped.", "Restart Reelwright.");
        let sender = {
            let mut jobs = self.jobs.lock().map_err(|_| gone())?;
            if jobs.is_none() {
                let open = self.open.lock().map_err(|_| gone())?.take().ok_or_else(gone)?;
                let (tx, rx) = std::sync::mpsc::channel::<Job>();
                std::thread::Builder::new()
                    .name("publish-desk".into())
                    .spawn(move || {
                        let mut backend = open().map_err(|e| StudioError::new("publish", UNAVAILABLE, format!("Reelwright's publishing records could not be opened: {}", plain(&e)), "Restart Reelwright and try again."));
                        for job in rx {
                            match backend.as_mut() {
                                Ok(b) => job(Ok(b.as_mut())),
                                Err(e) => job(Err(e.clone())),
                            }
                        }
                    })
                    .map_err(|_| gone())?;
                *jobs = Some(tx);
            }
            jobs.as_ref().cloned().ok_or_else(gone)?
        };
        let (reply, answer) = std::sync::mpsc::channel();
        sender.send(Box::new(move |b| { let _ = reply.send(b.and_then(work)); })).map_err(|_| gone())?;
        answer.recv().map_err(|_| gone())?
    }
    /// Refresh due accounts before reporting their availability. On failure
    /// the original expiry still applies, so expired access stays unavailable.
    fn connected(backend: &dyn Backend) -> anyhow::Result<Vec<Account>> {
        let now = now();
        Ok(backend
            .accounts()?
            .into_iter()
            .map(|a| if renewal_due(&a, now) { backend.refresh(&a).unwrap_or(a) } else { a })
            .collect())
    }
    fn account(backend: &dyn Backend, platform: Platform, id: Option<&str>) -> Result<Account, StudioError> {
        let accounts = Self::connected(backend).map_err(|e| refused(UNAVAILABLE, &e))?;
        accounts
            .into_iter()
            .find(|a| a.platform == platform && id.is_none_or(|id| a.id == id))
            .ok_or_else(|| StudioError::new("publish", "That account is not connected", "Reelwright has no connected account for this destination.", "Connect it in Socials, then review again."))
    }

    /// The connected accounts' sign-in values, so a setup chat can redact them
    /// (docs/SOCIAL-SETUP.md §7). Never shown, logged or given to an agent.
    pub fn grant_values(&self) -> Vec<zeroize::Zeroizing<String>> {
        self.host(|b| Ok(b.grant_values())).unwrap_or_default()
    }

    pub fn accounts(&self) -> Result<Vec<AccountView>, StudioError> {
        self.host(|b| Ok(Self::connected(b).map_err(|e| refused(UNAVAILABLE, &e))?.iter().map(account_view).collect()))
    }

    /// Make the review card for one destination. Nothing is sent.
    pub fn review(&self, film: &Path, request: &Request) -> Result<Card, StudioError> {
        let (film, request) = (film.to_path_buf(), request.clone());
        self.host(move |b| {
            let account = Self::account(b, request.platform, request.account.as_deref())?;
            let draft = request.draft(&account.id);
            let (id, card) = b.review(&film, draft, &account).map_err(|e| StudioError::new("publish", "This card cannot be made", plain(&e), "Fix what it says, then review again. Nothing was sent."))?;
            let route = match account_view(&account).availability {
                "available" if request.platform == Platform::Instagram && rw_publish::instagram_route() == rw_publish::InstagramRoute::Rupload =>
                    format!("Uploads straight to Instagram's API as {}, after you press Publish. This direct upload is not yet confirmed by Meta for this kind of sign-in, so Instagram may refuse it.", account.display),
                "available" => format!("Uploads through {}'s official API as {}, after you press Publish.", name(request.platform), account.display),
                "reconnect_required" => format!("Reconnect {} in Socials, then review again.", name(request.platform)),
                "video_host_required" => format!("Cannot upload yet: {}.", rw_publish::NEEDS_VIDEO_HOST),
                other => format!("Cannot upload yet: {}.", other.replace('_', " ")),
            };
            Ok(Card {
                review_id: id,
                platform: request.platform,
                account: account_view(&account),
                video: request.video.clone(),
                bytes: card["bytes"].as_u64().unwrap_or(0),
                sha256: card["media_sha256"].as_str().unwrap_or("").to_owned(),
                title: request.title.clone(),
                caption: request.caption.clone(),
                visibility: request.visibility,
                youtube: request.youtube.clone(),
                route,
                price_usd_micros: account.price_usd_micros,
            })
        })
    }

    /// The user's Publish click on the card `review_id`. The file must still
    /// be the one reviewed, and the account still the one connected.
    pub fn publish(&self, review_id: &str, platform: Platform, account_id: &str) -> Result<Outcome, StudioError> {
        let (review_id, account_id) = (review_id.to_owned(), account_id.to_owned());
        self.host(move |b| {
            let current = Self::account(b, platform, Some(&account_id))?;
            match b.click(&review_id, &current) {
                Ok(receipt) => Ok(outcome(&review_id, &receipt)),
                Err(error) => Ok(settle(b, &review_id, &current, &error)),
            }
        })
    }

    /// Try to finish an upload that stopped part way (YouTube resumes; LinkedIn checks processing).
    pub fn recover(&self, intent: &str, platform: Platform, account_id: &str) -> Result<Outcome, StudioError> {
        let (intent, account_id) = (intent.to_owned(), account_id.to_owned());
        self.host(move |b| {
            let account = Self::account(b, platform, Some(&account_id))?;
            match b.recover(&intent, &account) {
                Ok(receipt) => Ok(outcome(&intent, &receipt)),
                Err(error) => Ok(settle(b, &intent, &account, &error)),
            }
        })
    }

    /// Read the publishing records again for one upload: after they could not
    /// be read, this says whether it ever started and where it stands.
    pub fn status(&self, intent: &str, platform: Platform, account_id: &str) -> Result<Outcome, StudioError> {
        let (intent, account_id) = (intent.to_owned(), account_id.to_owned());
        self.host(move |b| {
            let account = Self::account(b, platform, Some(&account_id))?;
            let rows = b.history(&account).map_err(|e| {
                StudioError::new("publish", "The publishing records still cannot be read", plain(&e), "Nothing more is sent until they can be read. Restart Reelwright, or look at the destination and say what you see.")
            })?;
            Ok(recorded(&intent, platform, rows.into_iter().find(|r| r["id"] == intent.as_str())))
        })
    }

    /// Uploads the publishing records still hold open, for every connected
    /// account: their end was not confirmed, or the platform was still
    /// processing them. Read from the records alone, so they can be settled
    /// after a restart; each one blocks a new upload to its account until then.
    pub fn pending(&self) -> Result<Vec<Pending>, StudioError> {
        self.host(|b| {
            let accounts = b.accounts().map_err(|e| refused(UNAVAILABLE, &e))?;
            let mut out = Vec::new();
            for account in &accounts {
                let rows = b.history(account).map_err(|e| {
                    StudioError::new("publish", "Reelwright's publishing records could not be read", plain(&e), "Restart Reelwright. Until they can be read, nothing new is sent to this account.")
                })?;
                for row in rows {
                    let Some(phase) = row["status"].as_str().filter(|s| !RESOLVED.contains(s)).map(str::to_owned) else { continue };
                    let intent = row["id"].as_str().unwrap_or("").to_owned();
                    let film = row["film"].as_str().map(|f| crate::library::display(Path::new(f)));
                    let shown = recorded(&intent, account.platform, Some(row.clone()));
                    out.push(Pending {
                        intent_id: intent,
                        platform: account.platform,
                        account: account_view(account),
                        status: shown.status,
                        phase,
                        approved_at: row["approved_at"].as_str().map(str::to_owned),
                        title: row["title"].as_str().map(str::to_owned),
                        film_name: film.as_deref().and_then(|f| Path::new(f).file_name()).map(|n| n.to_string_lossy().into_owned()),
                        film,
                        said: shown.said,
                    });
                }
            }
            Ok(out)
        })
    }

    /// The user looked at the destination: the post is there, or it is not.
    pub fn reconcile(&self, intent: &str, platform: Platform, account_id: &str, present: bool) -> Result<Outcome, StudioError> {
        let (intent, account_id) = (intent.to_owned(), account_id.to_owned());
        self.host(move |b| {
            let account = Self::account(b, platform, Some(&account_id))?;
            // An upload the records show never started has nothing to settle:
            // say so, rather than record an answer about it.
            if let Ok(rows) = b.history(&account)
                && !rows.iter().any(|r| r["id"] == intent.as_str())
            {
                return Ok(recorded(&intent, platform, None));
            }
            b.reconcile(&intent, &account, present).map_err(|e| StudioError::new("publish", "That could not be recorded", plain(&e), "Try again."))?;
            Ok(Outcome {
                intent_id: intent.clone(),
                status: if present { "published".into() } else { "not_posted".into() },
                url: None,
                post_id: None,
                said: if present {
                    format!("Recorded: you saw the post on {}. It will not be posted again.", name(platform))
                } else {
                    format!("Recorded: the post is not on {}. You can review and publish it again.", name(platform))
                },
                receipt: None,
            })
        })
    }

    /// Start a connection: the platform's own sign-in page opens in the
    /// system browser (`open`), and the reply comes back to a one-use local
    /// address. Waits up to ten minutes, or until `cancel` is set.
    pub fn connect(&self, platform: Platform, open: impl FnOnce(&str) -> Result<(), StudioError>, cancel: &AtomicBool) -> Result<AccountView, StudioError> {
        let Some(client) = sign_in_client(platform) else {
            return Err(StudioError::new(
                "not_registered",
                format!("{}'s sign-in is not set up in this copy of Reelwright", name(platform)),
                format!("Connecting needs Reelwright to be registered with {} first, and that is not done yet. Nothing was opened.", name(platform)),
                "Use Export for now: Reelwright prepares the file and the text, and you post it on the platform's own page.",
            ));
        };
        let client = client.as_str();
        // Instagram's token exchange needs the app secret: today only a local
        // registration holds it (the planned sign-in relay would too).
        if platform == Platform::Instagram && !rw_publish::instagram_registration_present(client) {
            return Err(StudioError::new(
                "not_registered",
                "Instagram's sign-in is not set up in this copy of Reelwright",
                "Connecting Instagram needs this copy's Instagram app registration on this computer, and it is not there. Nothing was opened.",
                "Use Export for now: Reelwright prepares the file and the text, and you post it in Instagram.",
            ));
        }
        let local_linkedin = platform == Platform::Linkedin && rw_publish::linkedin_registration_present(client);
        let bind_port = if local_linkedin {
            rw_publish::oauth::LINKEDIN_LOCAL_PORT
        } else if platform == Platform::Instagram {
            rw_publish::oauth::INSTAGRAM_LOCAL_PORT
        } else {
            0
        };
        let taken = |e: &std::io::Error| {
            if matches!(e.kind(), std::io::ErrorKind::AddrInUse | std::io::ErrorKind::PermissionDenied) {
                StudioError::new(
                    "publish",
                    "The sign-in could not start",
                    format!("Port {bind_port} on this PC, where {}'s sign-in reply comes back, is in use by another program or reserved by Windows. Nothing was opened.", name(platform)),
                    "Close the program using it (or restart the PC), then press Connect again.",
                )
            } else {
                StudioError::io("Opening a local address for the sign-in reply", e)
            }
        };
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, bind_port)).map_err(|e| taken(&e))?;
        let port = listener.local_addr().map_err(|e| StudioError::io("Opening a local address for the sign-in reply", &e))?.port();
        // LinkedIn and Instagram reply to http://localhost:<port>, which the browser may
        // reach on [::1] as well as 127.0.0.1: listen on both, on the same port. A PC
        // without IPv6 has only 127.0.0.1 for localhost; a taken port fails plainly.
        let mut listeners = vec![listener];
        if bind_port != 0 {
            match TcpListener::bind((std::net::Ipv6Addr::LOCALHOST, port)) {
                Ok(v6) => listeners.push(v6),
                Err(e) if matches!(e.kind(), std::io::ErrorKind::AddrInUse | std::io::ErrorKind::PermissionDenied) => return Err(taken(&e)),
                Err(_) => {}
            }
        }
        let auth = if local_linkedin {
            rw_publish::oauth::Authorization::begin_linkedin_local(client)
        } else if platform == Platform::Instagram {
            rw_publish::oauth::Authorization::begin_instagram_local(client)
        } else {
            rw_publish::oauth::Authorization::begin(platform, client, port)
        }.map_err(|e| refused("The sign-in could not start", &e))?;
        open(auth.authorization_url().as_str())?;
        let callback = wait_for_reply(&listeners, &auth, cancel)?;
        self.host(move |b| {
            let account = b.connect(auth, &callback).map_err(|e| StudioError::new("publish", "The account was not connected", plain(&e), "Try Connect again."))?;
            Ok(account_view(&account))
        })
    }

    pub fn disconnect(&self, platform: Platform, account_id: &str) -> Result<(), StudioError> {
        let account_id = account_id.to_owned();
        self.host(move |b| {
            let account = Self::account(b, platform, Some(&account_id))?;
            b.disconnect(&account).map_err(|e| refused("The account could not be disconnected", &e))
        })
    }
}

fn name(p: Platform) -> &'static str {
    platforms().into_iter().find(|r| r.platform == p).map(|r| r.name).unwrap_or("the platform")
}

fn outcome(intent: &str, receipt: &Value) -> Outcome {
    let status = receipt["status"].as_str().unwrap_or("unknown").to_owned();
    let platform = receipt["platform"].as_str().unwrap_or("");
    let said = match status.as_str() {
        "published" => "Posted.".to_owned(),
        "processing" => format!("Uploaded. {} is still processing it; Check again shows when it is up.", match platform { "linkedin" => "LinkedIn", "instagram" => "Instagram", _ => "YouTube" }),
        _ => "The platform's answer was not clear.".to_owned(),
    };
    Outcome {
        intent_id: receipt["intent_id"].as_str().unwrap_or(intent).to_owned(),
        status,
        url: receipt["url"].as_str().map(str::to_owned),
        post_id: receipt["post_id"].as_str().map(str::to_owned),
        said,
        receipt: Some(receipt.clone()),
    }
}

/// The phases rw-publish records as settled; any other leaves the account's
/// next upload waiting.
const RESOLVED: [&str; 3] = ["published", "closed_absent", "closed_present"];

/// An upload the publishing records still hold open, as the Publish dock lists it.
#[derive(Debug, Clone, Serialize)]
pub struct Pending {
    pub intent_id: String,
    pub platform: Platform,
    pub account: AccountView,
    /// As an [`Outcome`] says it: "unknown" (look and say) or "processing" (Check again).
    pub status: String,
    /// rw-publish's own phase ("preparing", "resumable", "linkedin_processing", ...).
    pub phase: String,
    pub approved_at: Option<String>,
    /// The title the user approved.
    pub title: Option<String>,
    /// The film's folder, and its name.
    pub film: Option<String>,
    pub film_name: Option<String>,
    pub said: String,
}

/// What the publishing records say about one upload (`row`: its history row, if any).
fn recorded(intent: &str, platform: Platform, row: Option<Value>) -> Outcome {
    let phase = row.as_ref().and_then(|r| r["status"].as_str()).unwrap_or("").to_owned();
    let receipt = row.as_ref().map(|r| &r["receipt"]);
    let (status, said) = match phase.as_str() {
        "" => ("not_sent", "Reelwright's records show this upload never started: nothing was sent. You can review and publish it again.".to_owned()),
        "closed_absent" => ("not_posted", format!("Recorded: the post is not on {}. You can review and publish it again.", name(platform))),
        "published" | "closed_present" => ("published", "Posted.".to_owned()),
        "processing" | "linkedin_processing" | "instagram_processing" => ("processing", format!("Uploaded. {} was still processing it; Check again shows when it is up.", name(platform))),
        "resumable" => ("unknown", format!("The upload to {} stopped part way. Try to finish it, or look at {} and say what you see; nothing more is sent until you do.", name(platform), name(platform))),
        _ => ("unknown", format!("The upload stopped before {} confirmed it. It may or may not be posted. Look at the destination and say what you see; nothing more is sent until you do.", name(platform))),
    };
    Outcome {
        intent_id: intent.to_owned(),
        status: status.into(),
        url: receipt.and_then(|r| r["url"].as_str()).map(str::to_owned),
        post_id: receipt.and_then(|r| r["post_id"].as_str()).map(str::to_owned),
        said,
        receipt: row,
    }
}

/// After a refused or interrupted click: what the publishing records say
/// about this intent decides whether anything may have posted. When the
/// records cannot be read, nothing is known: the answer is "unknown", never
/// "nothing was sent", and the intent id stays for a later check.
fn settle(b: &dyn Backend, intent: &str, account: &Account, error: &anyhow::Error) -> Outcome {
    let row = match b.history(account) {
        Ok(rows) => rows.into_iter().find(|r| r["id"] == intent),
        Err(read) => {
            return Outcome {
                intent_id: intent.to_owned(),
                status: "unknown".into(),
                url: None,
                post_id: None,
                said: format!(
                    "The upload stopped ({}), and Reelwright could not read its publishing records to tell whether anything was sent ({}). It may or may not be posted. Check the records again, or look at the destination and say what you see; nothing more is sent until you do.",
                    plain(error).trim_end_matches('.'),
                    plain(&read).trim_end_matches('.')
                ),
                receipt: None,
            };
        }
    };
    let status = row.as_ref().and_then(|r| r["status"].as_str()).unwrap_or("");
    let (status, said) = match status {
        "" => ("not_sent", format!("Nothing was sent: {}", plain(error))),
        "closed_absent" => ("not_posted", format!("Nothing was posted: {}", plain(error))),
        "published" | "closed_present" => ("published", "Posted.".to_owned()),
        "linkedin_processing" if account.api_availability(now()) == "reconnect_required" =>
            ("processing", format!("The video is uploaded. {} Use Check again to continue.", plain(error))),
        // Nothing is on Instagram before media_publish, which this phase has not reached.
        "instagram_processing" =>
            ("processing", format!("Instagram has the video but has not finished with it, and nothing is posted yet. {} Use Check again to continue.", plain(error))),
        _ => (
            "unknown",
            format!("The upload stopped before the platform confirmed it ({}). It may or may not be posted. Look at the destination and say what you see; nothing more is sent until you do.", plain(error).trim_end_matches('.')),
        ),
    };
    Outcome { intent_id: intent.to_owned(), status: status.into(), url: None, post_id: None, said, receipt: row }
}

/// The sign-in page's one reply: `GET /?code=..&state=..` on the local port.
fn read_callback(stream: &std::net::TcpStream, expected: &url::Url, state: &str) -> Option<url::Url> {
    let mut lines = BufReader::new(stream.take(24 * 1024)).lines();
    let first = lines.next()?.ok()?;
    let mut request = first.split_whitespace();
    if request.next()? != "GET" { return None; }
    let target = request.next()?;
    if !target.starts_with("/?") { return None; }
    let callback = expected.join(target).ok()?;
    let authority = &expected[url::Position::BeforeHost..url::Position::AfterPort];
    let mut host_matches = false;
    loop {
        let header = lines.next()?.ok()?;
        if header.is_empty() { break; }
        let (name, value) = header.split_once(':')?;
        if name.eq_ignore_ascii_case("Host") {
            if host_matches || !value.trim().eq_ignore_ascii_case(authority) { return None; }
            host_matches = true;
        }
    }
    let matches_state = callback.query_pairs().any(|(k, v)| k == "state" && v == state);
    let has_result = callback.query_pairs().any(|(k, _)| k == "code" || k == "error");
    (host_matches && matches_state && has_result).then_some(callback)
}

/// Wait for the sign-in reply on any of `listeners` (127.0.0.1, and [::1] for a localhost redirect).
fn wait_for_reply(listeners: &[TcpListener], auth: &rw_publish::oauth::Authorization, cancel: &AtomicBool) -> Result<url::Url, StudioError> {
    for listener in listeners {
        listener.set_nonblocking(true).map_err(|e| StudioError::io("Waiting for the sign-in reply", &e))?;
    }
    let deadline = Instant::now() + Duration::from_secs(600);
    let gone = |detail: &str| StudioError::new("publish", "The sign-in did not finish", detail.to_owned(), "Press Connect to try again.");
    let state = auth.authorization_url().query_pairs().find(|(k, _)| k == "state")
        .map(|(_, v)| v.into_owned()).ok_or_else(|| gone("The sign-in request had no state."))?;
    loop {
        if cancel.load(Ordering::Acquire) {
            return Err(gone("It was cancelled here."));
        }
        if Instant::now() > deadline {
            return Err(gone("No reply came back within ten minutes."));
        }
        let mut waited = true;
        for listener in listeners {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    waited = false;
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                    let Some(callback) = read_callback(&stream, auth.callback_url(), &state) else {
                        let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nCache-Control: no-store\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                        continue;
                    };
                    let body = "<!doctype html><meta charset=utf-8><title>Reelwright</title><script>history.replaceState(null,'','/')</script><p>You can close this tab and go back to Reelwright.";
                    let _ = write!(stream, "HTTP/1.1 200 OK\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                    return Ok(callback);
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(StudioError::io("Waiting for the sign-in reply", &e)),
            }
        }
        if waited {
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

/* ------------------------------------------------------------ manual and checks */

/// What a guided manual export made.
#[derive(Debug, Clone, Serialize)]
pub struct Export {
    pub platform: Platform,
    /// The folder with `video.mp4` and `caption.txt`, inside the film.
    pub folder: String,
    pub video_sha256: String,
    /// The platform's own upload page, for the user to open.
    pub composer: String,
}

/// Guided manual export: the film and its text, copied side by side into
/// `<film>\publishing\manual\<id>\`. Nothing leaves the computer.
pub fn export(film: &Path, request: &Request) -> Result<Export, StudioError> {
    let draft = request.draft(request.account.as_deref().filter(|a| !a.is_empty()).unwrap_or("manual"));
    let made = rw_publish::manual_export(film, &draft).map_err(|e| StudioError::new("publish", "The export could not be made", plain(&e), "Fix what it says, then export again."))?;
    Ok(Export {
        platform: request.platform,
        folder: crate::library::display(&film.join(made["directory"].as_str().unwrap_or("publishing/manual").replace('/', "\\"))),
        video_sha256: made["video_sha256"].as_str().unwrap_or("").to_owned(),
        composer: made["official_composer"].as_str().unwrap_or(request.platform.composer()).to_owned(),
    })
}

/// What a destination requires before anything posts (no network).
pub fn requirements(film: &Path, request: &Request) -> Result<Value, StudioError> {
    let draft = request.draft(request.account.as_deref().filter(|a| !a.is_empty()).unwrap_or("manual"));
    rw_publish::preview(film, &draft).map_err(|e| StudioError::new("publish", "This card cannot be made", plain(&e), "Fix what it says, then try again."))
}

/// The platform pages Reelwright may open in the system browser: each
/// platform's own sign-in and upload pages, nothing else.
pub fn may_open(url: &str) -> bool {
    let Ok(u) = url::Url::parse(url) else { return false };
    u.scheme() == "https"
        && u.username().is_empty()
        && matches!(
            u.host_str(),
            Some("accounts.google.com" | "www.linkedin.com" | "studio.youtube.com" | "www.tiktok.com" | "www.instagram.com" | "business.facebook.com" | "x.com" | "vimeo.com")
        )
}

/// Open a platform's own page in the user's default browser, after a click
/// in the app. Refuses any address [`may_open`] does not allow.
pub fn open_in_browser(url: &str) -> Result<(), StudioError> {
    use std::os::windows::process::CommandExt;
    if !may_open(url) {
        return Err(StudioError::refused("Reelwright opens only the platforms' own sign-in and upload pages."));
    }
    let system = std::env::var_os("SystemRoot").map(std::path::PathBuf::from).unwrap_or_else(|| r"C:\Windows".into());
    std::process::Command::new(system.join("System32").join("rundll32.exe"))
        .arg("url.dll,FileProtocolHandler")
        .arg(url)
        .creation_flags(0x0800_0000)
        .spawn()
        .map(|_| ())
        .map_err(|e| StudioError::io("Opening the browser", &e))
}

/// Retry a stored outcome later (the app keeps none; the history is rw-publish's).
pub fn history(desk: &Desk, platform: Platform, account_id: &str) -> Result<Vec<Value>, StudioError> {
    let account_id = account_id.to_owned();
    desk.host(move |b| {
        let account = Desk::account(b, platform, Some(&account_id))?;
        b.history(&account).map_err(|e| refused(UNAVAILABLE, &e))
    })
}

#[doc(hidden)]
pub fn sample_account(platform: Platform, id: &str, display: &str) -> Account {
    let (kind, scopes) = match platform {
        Platform::Youtube => (rw_publish::AccountKind::Channel, vec!["https://www.googleapis.com/auth/youtube.upload".into(), "https://www.googleapis.com/auth/youtube.readonly".into()]),
        _ => (rw_publish::AccountKind::Member, vec!["openid".into(), "profile".into(), "w_member_social".into()]),
    };
    Account { platform, id: id.into(), display: display.into(), kind, application_approved: true, scopes, grant_expires_unix: now() + 30 * 86_400, price_usd_micros: None }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::Arc;

    /// A scripted host: real rw-publish checks of the film (preview), and
    /// outcomes the test chooses. No network, no Credential Manager.
    #[derive(Default)]
    struct Scripted {
        accounts: Vec<Account>,
        renewed: Option<Account>,
        refresh_calls: Arc<Mutex<Vec<String>>>,
        tickets: HashMap<String, (std::path::PathBuf, Draft, String)>,
        next: Arc<Mutex<Vec<anyhow::Result<Value>>>>,
        history: Arc<Mutex<Vec<Value>>>,
        reconciled: Reconciled,
        /// The publishing records cannot be read while this is set.
        broken: Arc<AtomicBool>,
    }
    impl Backend for Scripted {
        fn accounts(&self) -> anyhow::Result<Vec<Account>> {
            Ok(self.accounts.clone())
        }
        fn refresh(&self, account: &Account) -> anyhow::Result<Account> {
            self.refresh_calls.lock().unwrap().push(account.id.clone());
            self.renewed.as_ref().filter(|a| a.id == account.id).cloned().ok_or_else(|| anyhow::anyhow!("renewal refused"))
        }
        fn review(&mut self, film: &Path, draft: Draft, _: &Account) -> anyhow::Result<(String, Value)> {
            let checked = rw_publish::preview(film, &draft)?;
            let id = format!("intent-{}", self.tickets.len() + 1);
            self.tickets.insert(id.clone(), (film.to_path_buf(), draft, checked["sha256"].as_str().unwrap().to_owned()));
            Ok((id, json!({"media_sha256": checked["sha256"], "bytes": checked["video_bytes"]})))
        }
        fn click(&mut self, id: &str, _: &Account) -> anyhow::Result<Value> {
            let (film, draft, sha) = self.tickets.remove(id).ok_or_else(|| anyhow::anyhow!("this card was already used or has expired; review again"))?;
            anyhow::ensure!(rw_publish::preview(&film, &draft)?["sha256"] == sha, "video changed since review");
            self.next.lock().unwrap().remove(0)
        }
        fn recover(&self, _: &str, _: &Account) -> anyhow::Result<Value> {
            self.next.lock().unwrap().remove(0)
        }
        fn reconcile(&self, id: &str, _: &Account, present: bool) -> anyhow::Result<()> {
            self.reconciled.lock().unwrap().push((id.into(), present));
            // As rw-publish closes it: the row is settled and no longer blocks the account.
            for row in self.history.lock().unwrap().iter_mut().filter(|r| r["id"] == id) {
                row["status"] = json!(if present { "closed_present" } else { "closed_absent" });
            }
            Ok(())
        }
        fn history(&self, _: &Account) -> anyhow::Result<Vec<Value>> {
            anyhow::ensure!(!self.broken.load(Ordering::Acquire), "database disk image is malformed");
            Ok(self.history.lock().unwrap().clone())
        }
        fn connect(&mut self, _: rw_publish::oauth::Authorization, _: &url::Url) -> anyhow::Result<Account> {
            anyhow::bail!("not in tests")
        }
        fn disconnect(&self, _: &Account) -> anyhow::Result<()> {
            Ok(())
        }
    }

    fn film() -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let film = dir.path().join("Film");
        std::fs::create_dir_all(film.join("out")).unwrap();
        // The smallest thing rw-publish accepts as an MP4: an ftyp box.
        let mut mp4 = vec![0, 0, 0, 24];
        mp4.extend_from_slice(b"ftypisom\0\0\x02\0isomiso2");
        mp4.extend(std::iter::repeat_n(7u8, 4000));
        std::fs::write(film.join("out").join("film.mp4"), mp4).unwrap();
        (dir, film)
    }
    fn youtube() -> Request {
        Request {
            platform: Platform::Youtube,
            account: Some("UCfixture01".into()),
            video: "film.mp4".into(),
            title: "Shelf Reset Basics".into(),
            caption: "Four minutes on how the morning bake is planned.".into(),
            visibility: Visibility::Unlisted,
            youtube: Some(YoutubeChoices { made_for_kids: false, contains_synthetic_media: true, notify_subscribers: false }),
        }
    }
    /// Each post the desk reconciled, and whether it was there.
    type Reconciled = Arc<Mutex<Vec<(String, bool)>>>;
    fn desk(next: Vec<anyhow::Result<Value>>, history: Vec<Value>) -> (Desk, Reconciled) {
        let (desk, reconciled, _) = desk_over(next, Arc::new(Mutex::new(history)), Arc::new(AtomicBool::new(false)));
        (desk, reconciled)
    }
    /// A desk over records the test keeps: a second desk over the same records is Reelwright after a restart.
    fn desk_over(next: Vec<anyhow::Result<Value>>, history: Arc<Mutex<Vec<Value>>>, broken: Arc<AtomicBool>) -> (Desk, Reconciled, Arc<AtomicBool>) {
        let reconciled = Arc::new(Mutex::new(Vec::new()));
        let (next, seen, flag) = (Arc::new(Mutex::new(next)), Arc::clone(&reconciled), Arc::clone(&broken));
        let open: Opener = Box::new(move || {
            Ok(Box::new(Scripted { accounts: vec![sample_account(Platform::Youtube, "UCfixture01", "Delores Films")], next, history, reconciled: seen, broken: flag, ..Scripted::default() }) as Box<dyn Backend>)
        });
        (Desk::with(open), reconciled, broken)
    }

    #[test]
    fn accounts_renews_expired_youtube_access_and_keeps_a_refused_grant_unavailable() {
        let renewed = sample_account(Platform::Youtube, "UCrenew", "Renewable channel");
        let mut expired = renewed.clone();
        expired.grant_expires_unix = now() - 1;
        let mut refused = sample_account(Platform::Youtube, "UCrefused", "Reconnect channel");
        refused.grant_expires_unix = expired.grant_expires_unix;
        let fresh = sample_account(Platform::Youtube, "UCfresh", "Current channel");
        let calls = Arc::new(Mutex::new(Vec::new()));
        let refresh_calls = calls.clone();
        let desk = Desk::with(Box::new(move || Ok(Box::new(Scripted {
            accounts: vec![expired, refused, fresh],
            renewed: Some(renewed),
            refresh_calls,
            ..Scripted::default()
        }))));
        let rows = desk.accounts().unwrap();
        assert_eq!(rows.iter().map(|a| a.availability).collect::<Vec<_>>(), ["available", "sign_in_required", "available"]);
        assert_eq!(*calls.lock().unwrap(), ["UCrenew", "UCrefused"]);
    }

    /// S10 review (P1): the click failed and the records could not be read.
    /// The upload may have started, so the answer is "unknown" with the
    /// intent kept, never "Nothing was sent"; a later read of the records settles it.
    #[test]
    fn an_unreadable_record_after_a_failed_click_is_unknown_and_keeps_the_intent() {
        let (_d, film) = film();
        let history = Arc::new(Mutex::new(Vec::new()));
        let broken = Arc::new(AtomicBool::new(false));
        let (desk, reconciled, broken) = desk_over(vec![Err(anyhow::anyhow!("connection reset while sending the video"))], Arc::clone(&history), broken);
        let card = desk.review(&film, &youtube()).unwrap();
        broken.store(true, Ordering::Release);
        let o = desk.publish(&card.review_id, Platform::Youtube, "UCfixture01").unwrap();
        assert_eq!((o.status.as_str(), o.intent_id.as_str()), ("unknown", card.review_id.as_str()));
        assert!(o.said.contains("could not read its publishing records") && o.said.contains("may or may not be posted"), "{}", o.said);
        assert!(!o.said.contains("Nothing was sent"), "{}", o.said);
        // Still unreadable: the re-check says so and sends nothing.
        assert_eq!(desk.status(&o.intent_id, Platform::Youtube, "UCfixture01").unwrap_err().title, "The publishing records still cannot be read");
        // Readable again: the records show the transfer started and stopped part way.
        history.lock().unwrap().push(json!({"id":card.review_id,"status":"resumable","approved_at":"2026-11-25T03:00:00Z","receipt":null,"platform":"youtube","title":"Shelf Reset Basics","film":film.display().to_string()}));
        broken.store(false, Ordering::Release);
        let s = desk.status(&o.intent_id, Platform::Youtube, "UCfixture01").unwrap();
        assert_eq!(s.status, "unknown");
        assert!(s.said.contains("stopped part way"), "{}", s.said);
        // An intent the records never held never started: nothing was sent, and nothing is recorded for it.
        let never = desk.status("4b7d9a52-0000-4000-8000-000000000000", Platform::Youtube, "UCfixture01").unwrap();
        assert_eq!(never.status, "not_sent");
        let looked = desk.reconcile("4b7d9a52-0000-4000-8000-000000000000", Platform::Youtube, "UCfixture01", true).unwrap();
        assert_eq!(looked.status, "not_sent");
        assert!(reconciled.lock().unwrap().is_empty(), "no answer is recorded for an upload that never started");
    }

    /// S10 review (P1): after a restart the review cards and outcomes are gone;
    /// the open uploads come back from the publishing records alone, named by
    /// title and film, and can be settled. Settled ones are no longer listed.
    #[test]
    fn open_uploads_are_listed_from_the_records_after_a_restart_and_can_be_settled() {
        let rows = vec![
            json!({"id":"intent-open","status":"resumable","approved_at":"2026-11-25T03:00:00Z","receipt":null,"platform":"youtube","title":"Shelf Reset Basics","film":"C:\\Users\\you\\Videos\\Reelwright\\Retail\\Shelf Reset Basics"}),
            json!({"id":"intent-lost","status":"unknown","approved_at":"2026-11-24T03:00:00Z","receipt":null,"platform":"youtube","title":"Front Desk Tour","film":"C:\\Users\\you\\Videos\\Reelwright\\Retail\\Front Desk Tour"}),
            json!({"id":"intent-done","status":"published","approved_at":"2026-11-23T03:00:00Z","receipt":{"url":"https://youtu.be/x"},"platform":"youtube","title":"Old","film":"C:\\Old"}),
            json!({"id":"intent-closed","status":"closed_absent","approved_at":"2026-11-22T03:00:00Z","receipt":null,"platform":"youtube","title":"Older","film":"C:\\Older"}),
        ];
        let history = Arc::new(Mutex::new(rows));
        // Reelwright restarted: a new desk over the same records, with no card in memory.
        let (desk, reconciled, broken) = desk_over(vec![], Arc::clone(&history), Arc::new(AtomicBool::new(false)));
        let open = desk.pending().unwrap();
        assert_eq!(open.iter().map(|p| p.intent_id.as_str()).collect::<Vec<_>>(), ["intent-open", "intent-lost"]);
        let first = &open[0];
        assert_eq!((first.status.as_str(), first.phase.as_str(), first.title.as_deref(), first.film_name.as_deref()), ("unknown", "resumable", Some("Shelf Reset Basics"), Some("Shelf Reset Basics")));
        assert_eq!(first.account.id, "UCfixture01");
        assert!(open[1].said.contains("may or may not be posted"), "{}", open[1].said);
        let settled = desk.reconcile("intent-lost", Platform::Youtube, "UCfixture01", true).unwrap();
        assert_eq!(settled.status, "published");
        assert_eq!(reconciled.lock().unwrap().as_slice(), [("intent-lost".to_owned(), true)]);
        assert_eq!(desk.pending().unwrap().iter().map(|p| p.intent_id.as_str()).collect::<Vec<_>>(), ["intent-open"]);
        // Unreadable records are an error card, never an empty list.
        broken.store(true, Ordering::Release);
        assert_eq!(desk.pending().unwrap_err().title, "Reelwright's publishing records could not be read");
    }

    #[test]
    fn the_card_shows_the_file_and_the_click_is_bound_to_it() {
        let (_d, film) = film();
        let (desk, _) = desk(vec![Ok(json!({"status":"published","intent_id":"intent-1","platform":"youtube","post_id":"vid123","url":"https://youtu.be/vid123"}))], vec![]);
        let card = desk.review(&film, &youtube()).unwrap();
        assert_eq!((card.bytes, card.sha256.len()), (4024, 64));
        assert!(card.route.contains("official API") && card.route.contains("Delores Films"), "{}", card.route);
        let done = desk.publish(&card.review_id, Platform::Youtube, "UCfixture01").unwrap();
        assert_eq!((done.status.as_str(), done.url.as_deref()), ("published", Some("https://youtu.be/vid123")));
        // The ticket is used up: a second click is refused and nothing is sent.
        let again = desk.publish(&card.review_id, Platform::Youtube, "UCfixture01").unwrap();
        assert_eq!(again.status, "not_sent");
    }

    #[test]
    fn a_changed_file_after_review_is_not_sent() {
        let (_d, film) = film();
        let (desk, _) = desk(vec![], vec![]);
        let card = desk.review(&film, &youtube()).unwrap();
        let mut bytes = std::fs::read(film.join("out/film.mp4")).unwrap();
        bytes.push(1);
        std::fs::write(film.join("out/film.mp4"), bytes).unwrap();
        let o = desk.publish(&card.review_id, Platform::Youtube, "UCfixture01").unwrap();
        assert_eq!(o.status, "not_sent");
        assert!(o.said.contains("Video changed since review"), "{}", o.said);
    }

    #[test]
    fn an_uncertain_upload_waits_for_the_users_look_and_is_reconciled() {
        let (_d, film) = film();
        let history = vec![json!({"id":"intent-1","status":"unknown","approved_at":"2026-11-25T03:00:00Z","receipt":null})];
        let (desk, reconciled) = desk(vec![Err(anyhow::anyhow!("connection reset while creating the post"))], history);
        let card = desk.review(&film, &youtube()).unwrap();
        let o = desk.publish(&card.review_id, Platform::Youtube, "UCfixture01").unwrap();
        assert_eq!(o.status, "unknown");
        assert!(o.said.contains("may or may not be posted"), "{}", o.said);
        let r = desk.reconcile(&o.intent_id, Platform::Youtube, "UCfixture01", false).unwrap();
        assert_eq!(r.status, "not_posted");
        assert_eq!(reconciled.lock().unwrap().as_slice(), [("intent-1".to_owned(), false)]);
    }

    #[test]
    fn an_unconnected_destination_and_an_unregistered_sign_in_are_refused() {
        let (_d, film) = film();
        let (desk, _) = desk(vec![], vec![]);
        let mut linkedin = youtube();
        linkedin.platform = Platform::Linkedin;
        linkedin.youtube = None;
        linkedin.visibility = Visibility::Public;
        assert_eq!(desk.review(&film, &linkedin).unwrap_err().title, "That account is not connected");
        if client_id(Platform::Youtube).is_none() {
            let opened = std::cell::Cell::new(false);
            let err = desk.connect(Platform::Youtube, |_| { opened.set(true); Ok(()) }, &AtomicBool::new(false)).unwrap_err();
            assert_eq!(err.kind, "not_registered");
            assert!(!opened.get(), "no sign-in page opens without a registered client");
        }
        // YouTube's own choices are required on its card.
        let mut bare = youtube();
        bare.youtube = None;
        assert!(desk.review(&film, &bare).is_err());
    }

    #[test]
    fn manual_export_copies_the_film_and_its_text_and_names_the_platforms_page() {
        let (_d, film) = film();
        let mut tiktok = youtube();
        tiktok.platform = Platform::Tiktok;
        tiktok.youtube = None;
        tiktok.visibility = Visibility::Public;
        tiktok.account = None;
        let e = export(&film, &tiktok).unwrap();
        assert_eq!(e.composer, "https://www.tiktok.com/tiktokstudio/upload");
        let folder = std::path::Path::new(&e.folder);
        assert_eq!(std::fs::read(folder.join("video.mp4")).unwrap(), std::fs::read(film.join("out/film.mp4")).unwrap());
        assert!(std::fs::read_to_string(folder.join("caption.txt")).unwrap().starts_with("Shelf Reset Basics\n\n"));
        assert!(may_open(&e.composer));
        assert!(!may_open("https://example.com/upload") && !may_open("http://x.com/"));
        let req = requirements(&film, &tiktok).unwrap();
        assert_eq!(req["delivery"]["mode"], "manual");
    }
}
