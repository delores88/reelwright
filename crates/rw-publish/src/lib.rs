//! Local session planning and a separate native user-click boundary for publishing.
//! Only host code links the credential and dispatch paths. The executable has no
//! command for approval, OAuth, network transfer or credential access.
pub use anyhow::Result;
use anyhow::{Context, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    path::{Path, PathBuf},
};
use uuid::Uuid;
mod types;
pub use types::*;
#[cfg(feature = "fixtures")]
pub mod fixtures;
mod intent;
pub use intent::ObservedDelivery;
mod project;
use project::Media;
pub use project::manual_export;
mod grants;
mod vault;
use vault::Secret;
use vault::{Vault, WindowsVault, grant_key};
pub use vault::{linkedin_registration_present, youtube_registration_present};
/// Setup-time secrets from the Socials view's setup chats (rw_studio::socials).
pub use vault::{build_registration_target, remove_setup_target, setup_secret_target, store_build_registration, store_setup_secret};
mod transport;
use transport::{Http, Transport};
#[allow(dead_code)]
#[path = "../../rw-components/src/disk.rs"]
mod disk;
mod linkedin;
pub use linkedin::linkedin_post_url;
pub mod oauth;
mod youtube;

/// Stays within the native click handler. No constructor, serde input, CLI flag,
/// or session RPC imports a serialized review ticket.
pub struct Review {
    id: String,
    project: PathBuf,
    draft: Draft,
    account: Account,
    card: Value,
    fingerprint: String,
    account_terms: String,
}
impl Review {
    /// Safe for correlating a displayed card with its durable status. An ID
    /// alone never approves an intent or starts an upload.
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn card(&self) -> &Value {
        &self.card
    }
}

pub struct Host {
    db: Connection,
    root: disk::Dir,
    #[cfg(feature = "fixtures")]
    fixture_base: Option<PathBuf>,
    vault: Box<dyn Vault>,
    http: Box<dyn Transport>,
}
fn now() -> i64 {
    time::OffsetDateTime::now_utc().unix_timestamp()
}
fn stamp(n: i64) -> Result<String> {
    Ok(time::OffsetDateTime::from_unix_timestamp(n)?
        .format(&time::format_description::well_known::Rfc3339)?)
}
fn digest(v: &Value) -> Result<String> {
    Ok(hex::encode(Sha256::digest(serde_json::to_vec(v)?)))
}
fn account_key(a: &Account) -> Result<String> {
    digest(&json!([a.platform, a.id]))
}

impl Host {
    pub fn open() -> Result<Self> {
        let base =
            PathBuf::from(std::env::var_os("LOCALAPPDATA").context("local app data unavailable")?)
                .join("Reelwright")
                .join("Publishing");
        Self::with(&base, Box::new(WindowsVault), Box::new(Http::new()?))
    }
    fn with(base: &Path, vault: Box<dyn Vault>, http: Box<dyn Transport>) -> Result<Self> {
        let root = disk::Dir::root(base, true)?.for_publish()?;
        let db = Connection::open(root.path().join("intents.sqlite"))?;
        db.execute_batch("PRAGMA synchronous=FULL;
            CREATE TABLE IF NOT EXISTS accounts(key TEXT PRIMARY KEY, metadata TEXT NOT NULL, client_id TEXT);
            CREATE TABLE IF NOT EXISTS intents(
              id TEXT PRIMARY KEY, binding TEXT NOT NULL UNIQUE, account TEXT NOT NULL,
              project TEXT NOT NULL, draft TEXT NOT NULL, media_sha TEXT NOT NULL,
              approved_at INTEGER NOT NULL, status TEXT NOT NULL, receipt TEXT);
            CREATE TABLE IF NOT EXISTS intent_urls(id TEXT PRIMARY KEY, account TEXT NOT NULL);
            DROP INDEX IF EXISTS one_active;
            CREATE UNIQUE INDEX IF NOT EXISTS one_unresolved ON intents(account) WHERE status NOT IN ('published','closed_absent','closed_present');")?;
        grants::initialize(&db)?;
        let host = Self {
            db,
            root,
            #[cfg(feature = "fixtures")]
            fixture_base: None,
            vault,
            http,
        };
        host.retry_grant_cleanup()?;
        host.retry_url_cleanup()?;
        Ok(host)
    }
    pub fn accounts(&self) -> Result<Vec<Account>> {
        let mut stmt = self
            .db
            .prepare("SELECT metadata FROM accounts ORDER BY key")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        rows.map(|r| Ok(serde_json::from_str(&r?)?)).collect()
    }
    #[cfg(test)]
    fn save_connection(&self, account: &Account) -> Result<()> {
        self.db.execute("INSERT INTO accounts(key,metadata) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET metadata=excluded.metadata",
            params![account_key(account)?,serde_json::to_string(account)?])?;
        Ok(())
    }
    fn check_connection(&self, account: &Account) -> Result<()> {
        let raw: Option<String> = self
            .db
            .query_row(
                "SELECT metadata FROM accounts WHERE key=?1",
                [account_key(account)?],
                |r| r.get(0),
            )
            .optional()?;
        ensure!(
            raw.map(|s| serde_json::from_str::<Account>(&s))
                .transpose()?
                .as_ref()
                == Some(account),
            "connected account changed or disconnected; review again"
        );
        Ok(())
    }
    /// Receives confirmed account metadata from the host's connection registry.
    /// No credential/network read or upload is performed while preparing this card.
    pub fn review(&self, project: &Path, draft: Draft, account: &Account) -> Result<Review> {
        #[cfg(feature = "fixtures")]
        self.check_fixture_project(project)?;
        ensure!(
            draft.account == account.id && draft.platform == account.platform,
            "destination and connected account differ"
        );
        draft.validate()?;
        let media = Media::open(project, &draft.video)?;
        if draft.platform == Platform::Linkedin {
            check_linkedin_size(media.bytes)?;
            ensure!(draft.video == format!("linkedin-{}.mp4", media.sha256),
                "prepare the LinkedIn version of this film before review");
        }
        // Keep the validated directory chain pinned during normalization.
        let project = media.root.path().canonicalize()?;
        let card = json!({"destination":account,"request":draft,"media_sha256":media.sha256,"bytes":media.bytes,
            "route":account.api_availability(now()),"price_usd_micros":account.price_usd_micros});
        let fingerprint = digest(&json!([project, draft, card["media_sha256"]]))?;
        let account_terms = self.approved_terms(account)?;
        Ok(Review {
            id: Uuid::new_v4().to_string(),
            project,
            draft,
            account: account.clone(),
            card,
            fingerprint,
            account_terms,
        })
    }
    /// Native callback for the explicit Publish click on this exact review.
    pub fn on_publish_click(&self, ticket: &Review, current: &Account) -> Result<Value> {
        #[cfg(feature = "fixtures")]
        self.check_fixture_project(&ticket.project)?;
        let _lock = self.lock(current)?;
        self.check_connection(current)?;
        current.require_upload_access(now())?;
        ensure!(
            ticket.account_terms == self.approved_terms(current)?,
            "account, grant, price or API availability changed; review again"
        );
        let mut media = Media::open(&ticket.project, &ticket.draft.video)?;
        ensure!(
            ticket.card["media_sha256"] == media.sha256 && ticket.card["bytes"] == media.bytes,
            "video changed since review"
        );
        self.allow_new_review(ticket, current)?;
        let token = self.token(current)?;
        match current.platform {
            Platform::Youtube => youtube::verify_account(self.http.as_ref(), &token, current)?,
            Platform::Linkedin => linkedin::verify_account(self.http.as_ref(), &token, current)?,
            _ => anyhow::bail!("no approved API route"),
        }
        // A process can stop after the request reaches the provider. Reserve the
        // intent durably before any initialization, media transfer, or post.
        let approved_at = now();
        self.reserve(ticket, &media, approved_at)?;
        let post = match current.platform {
            Platform::Youtube => {
                let location =
                    match youtube::init(self.http.as_ref(), &token, &ticket.draft, media.bytes) {
                        Ok(location) => location,
                        Err(e) => {
                            self.transition(&ticket.id, &["preparing"], "closed_absent", None)?;
                            return Err(e);
                        }
                    };
                self.vault.put(
                    &ticket.id,
                    &Secret::from_native_oauth(location.to_string())?,
                )?;
                self.transition(&ticket.id, &["preparing"], "resumable", None)?;
                youtube::transfer(
                    self.http.as_ref(),
                    &token,
                    &location,
                    &mut media,
                    &ticket.draft,
                    false,
                )?
            }
            Platform::Linkedin => {
                let video =
                    match linkedin::upload(self.http.as_ref(), &token, &ticket.draft, &mut media) {
                        Ok(video) => video,
                        Err(e) => {
                            self.transition(&ticket.id, &["preparing"], "closed_absent", None)?;
                            return Err(e);
                        }
                    };
                self.transition(
                    &ticket.id,
                    &["preparing"],
                    "linkedin_processing",
                    Some(&json!({"video":video})),
                )?;
                return self.finish_linkedin(
                    &ticket.id,
                    &ticket.draft,
                    &media.root,
                    &media.sha256,
                    approved_at,
                    &video,
                    &token,
                    current,
                );
            }
            _ => unreachable!(),
        };
        self.finish(
            &ticket.id,
            &ticket.draft,
            &media.root,
            &media.sha256,
            post,
            approved_at,
        )
    }
    /// Native recovery from the exact protected approval and its current delivery phase.
    pub fn recover(&self, id: &str, account: &Account) -> Result<Value> {
        self.recover_sealed(id, account)
    }
    /// Every intent for this account, newest first. Each row also names the
    /// approved title and the film folder, so an unresolved delivery can be
    /// shown and settled after a restart without the original review card.
    pub fn history(&self, account: &Account) -> Result<Vec<Value>> {
        let mut stmt=self.db.prepare("SELECT id,status,approved_at,receipt,draft,project FROM intents WHERE account=?1 ORDER BY approved_at DESC")?;
        let rows = stmt.query_map([account_key(account)?], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
            ))
        })?;
        rows.map(|r| {
            let (id, status, at, receipt, draft, project) = r?;
            let draft = serde_json::from_str::<Value>(&draft).unwrap_or(Value::Null);
            Ok(json!({"id":id,"status":status,"approved_at":stamp(at)?,"receipt_source":"stored_history",
                "receipt":receipt.map(|s|serde_json::from_str::<Value>(&s)).transpose()?,
                "platform":draft["platform"],"title":draft["title"],"film":project}))
        })
        .collect()
    }
    fn lock(&self, account: &Account) -> Result<File> {
        self.lock_key(&account_key(account)?)
    }
    fn lock_key(&self, key: &str) -> Result<File> {
        ensure!(
            key.len() == 64
                && key
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
            "invalid account key"
        );
        let f = disk::regular(
            &self.root.path().join(format!("{key}.lock")),
            true,
            false,
            true,
        )?;
        f.try_lock()
            .context("another publish is active for this account")?;
        Ok(f)
    }
    fn finish_linkedin(
        &self,
        id: &str,
        d: &Draft,
        root: &disk::Dir,
        sha: &str,
        approved: i64,
        video: &str,
        token: &Secret,
        account: &Account,
    ) -> Result<Value> {
        // A long transfer can outlast the original preflight. Keep the approved
        // video in linkedin_processing until the member reconnects.
        account.require_upload_access(now())?;
        match linkedin::status(self.http.as_ref(), token, video, d)? {
            linkedin::VideoStatus::Pending => {
                return Ok(json!({"status":"processing","intent_id":id,"platform":"linkedin"}));
            }
            linkedin::VideoStatus::ProcessingFailed => {
                self.transition(id, &["linkedin_processing"], "closed_absent", None)?;
                anyhow::bail!("LinkedIn could not process this video.");
            }
            linkedin::VideoStatus::Available => {}
        }
        self.transition(id, &["linkedin_processing"], "unknown", None)?;
        let post = linkedin::post(self.http.as_ref(), token, video, d)?;
        self.finish(id, d, root, sha, post, approved)
    }
    fn finish(
        &self,
        id: &str,
        d: &Draft,
        root: &disk::Dir,
        sha: &str,
        post: Post,
        approved: i64,
    ) -> Result<Value> {
        let status = if post.processing {
            "processing"
        } else {
            "published"
        };
        let mut receipt = json!({"status":status,"intent_id":id,"platform":d.platform,"account":d.account,"post_id":post.id,"url":post.url,
            "visibility":d.visibility,"video_sha256":sha,"approved_at":stamp(approved)?});
        if !post.processing {
            receipt["published_at"] = json!(stamp(now())?);
        }
        self.transition(
            id,
            &["resumable", "processing", "unknown"],
            status,
            Some(&receipt),
        )?;
        if !post.processing {
            project::receipt(root, id, &receipt)?;
        }
        Ok(receipt)
    }
}
struct Post {
    id: String,
    url: String,
    processing: bool,
}
#[cfg(test)]
mod tests;
