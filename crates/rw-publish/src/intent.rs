use super::*;
use serde::{Deserialize, Serialize};

/// What the user observed after inspecting the official destination. Only the
/// native host exposes this callback. It makes no provider request.
pub enum ObservedDelivery {
    Present,
    Absent,
}

struct Intent {
    id: String,
    binding: String,
    account: String,
    project: String,
    draft: String,
    sha: String,
    approved: i64,
    status: String,
    receipt: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Seal {
    approval: String,
    bytes: u64,
    state: String,
    terms: String,
}

impl Intent {
    fn read(db: &Connection, id: &str) -> Result<Self> {
        ensure!(
            Uuid::parse_str(id)
                .context("invalid intent ID")?
                .to_string()
                == id,
            "noncanonical intent ID"
        );
        Ok(db.query_row("SELECT id,binding,account,project,draft,media_sha,approved_at,status,receipt FROM intents WHERE id=?1", [id], |r| Ok(Self {
            id:r.get(0)?, binding:r.get(1)?, account:r.get(2)?, project:r.get(3)?, draft:r.get(4)?,
            sha:r.get(5)?, approved:r.get(6)?, status:r.get(7)?, receipt:r.get(8)?
        }))?)
    }
    fn approval(&self, bytes: u64, terms: &str) -> Result<String> {
        digest(&json!([
            2,
            self.id,
            self.account,
            self.project,
            self.draft,
            self.sha,
            self.approved,
            bytes,
            terms
        ]))
    }
    fn state(&self) -> Result<String> {
        digest(&json!([self.binding, self.status, self.receipt]))
    }
    fn key(&self) -> String {
        format!("intent-{}", self.id)
    }
    fn seal(&self, vault: &dyn Vault, bytes: u64, terms: &str) -> Result<()> {
        let record = Seal {
            approval: self.approval(bytes, terms)?,
            bytes,
            state: self.state()?,
            terms: terms.to_owned(),
        };
        vault.put(
            &self.key(),
            &Secret::from_native_oauth(serde_json::to_string(&record)?)?,
        )
    }
    fn verified(&self, vault: &dyn Vault) -> Result<Seal> {
        let raw = vault
            .get(&self.key())?
            .context("original native approval unavailable; inspect the official destination")?;
        let record: Seal = serde_json::from_str(&raw.0)?;
        ensure!(
            record.approval == self.approval(record.bytes, &record.terms)?
                && record.state == self.state()?,
            "native approval record differs; inspect the official destination"
        );
        Ok(record)
    }

    fn media(&self, draft: &Draft, bytes: u64) -> Result<Media> {
        let media = Media::open(Path::new(&self.project), &draft.video)?;
        ensure!(
            media.sha256 == self.sha && media.bytes == bytes,
            "approved video changed"
        );
        Ok(media)
    }
}

impl Host {
    pub(super) fn approved_terms(&self, account: &Account) -> Result<String> {
        let key = account_key(account)?;
        let client: Option<String> = self
            .db
            .query_row("SELECT client_id FROM accounts WHERE key=?1", [key], |r| {
                r.get(0)
            })
            .optional()?
            .flatten();
        let mut scopes = account.scopes.clone();
        scopes.sort();
        scopes.dedup();
        // Expiry advances on ordinary refresh. All card and grant terms which
        // authorize the destination remain bound to the original click.
        let terms = json!([
            account.platform,
            account.id,
            account.display,
            account.kind,
            account.application_approved,
            account.price_usd_micros,
            scopes,
            client
        ]);
        #[cfg(feature = "fixtures")]
        if let Some(base) = &self.fixture_base {
            return digest(&json!(["rw-publish-fixture",base,terms]));
        }
        digest(&terms)
    }

    pub(super) fn reserve(&self, ticket: &Review, media: &Media, approved: i64) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        tx.execute("INSERT INTO intents(id,binding,account,project,draft,media_sha,approved_at,status,receipt) VALUES (?1,?2,?3,?4,?5,?6,?7,'preparing',NULL)",
            params![ticket.id,ticket.fingerprint,account_key(&ticket.account)?,ticket.project.to_str().context("non-Unicode project path")?,serde_json::to_string(&ticket.draft)?,media.sha256,approved])?;
        if ticket.account.platform == Platform::Youtube {
            tx.execute(
                "INSERT INTO intent_urls(id,account) VALUES(?1,?2)",
                params![ticket.id, account_key(&ticket.account)?],
            )?;
        }
        Intent::read(&tx, &ticket.id)?.seal(
            self.vault.as_ref(),
            media.bytes,
            &ticket.account_terms,
        )?;
        Ok(tx.commit()?)
    }

    pub(super) fn transition(
        &self,
        id: &str,
        from: &[&str],
        to: &str,
        receipt: Option<&Value>,
    ) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        let row = Intent::read(&tx, id)?;
        let seal = row.verified(self.vault.as_ref())?;
        ensure!(
            from.contains(&row.status.as_str()),
            "delivery phase changed; check official destination"
        );
        let binding = if to == "closed_absent" {
            format!("retired-{id}")
        } else {
            row.binding
        };
        tx.execute(
            "UPDATE intents SET status=?1,receipt=?2,binding=?3 WHERE id=?4",
            params![
                to,
                receipt.map(serde_json::to_string).transpose()?,
                binding,
                id
            ],
        )?;
        // A crash between these stores fails closed. A subsequent recovery may
        // never replay an older dispatchable SQLite snapshot.
        Intent::read(&tx, id)?.seal(self.vault.as_ref(), seal.bytes, &seal.terms)?;
        tx.commit()?;
        if matches!(to, "closed_absent" | "processing" | "published") {
            let _ = self.clear_transfer_url(id, &row.account);
        }
        Ok(())
    }

    // Called with the account lock. The journal contains only the planned
    // native key, never the private resumable URL. Re-read the protected state
    // before removing the key, including after a host restart.
    fn clear_transfer_url(&self, id: &str, account: &str) -> Result<()> {
        let queued: bool = self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM intent_urls WHERE id=?1 AND account=?2)",
            params![id, account],
            |r| r.get(0),
        )?;
        if !queued {
            return Ok(());
        }
        let row = Intent::read(&self.db, id)?;
        row.verified(self.vault.as_ref())?;
        let draft: Draft = serde_json::from_str(&row.draft)?;
        ensure!(
            row.account == account
                && draft.platform == Platform::Youtube
                && digest(&json!([draft.platform, draft.account]))? == account,
            "transfer cleanup account differs"
        );
        ensure!(
            matches!(
                row.status.as_str(),
                "preparing" | "processing" | "published" | "closed_absent" | "closed_present"
            ),
            "active transfer still owns its URL"
        );
        self.vault.remove(id)?;
        self.db.execute(
            "DELETE FROM intent_urls WHERE id=?1 AND account=?2",
            params![id, account],
        )?;
        Ok(())
    }

    pub(super) fn retry_url_cleanup(&self) -> Result<()> {
        let mut stmt = self.db.prepare("SELECT u.id,u.account FROM intent_urls u JOIN intents i ON i.id=u.id AND i.account=u.account
            WHERE i.status IN ('preparing','processing','published','closed_absent','closed_present')")?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (id, account) in rows {
            if let Ok(_lock) = self.lock_key(&account) {
                let _ = self.clear_transfer_url(&id, &account);
            }
        }
        Ok(())
    }

    pub(super) fn allow_new_review(&self, ticket: &Review, current: &Account) -> Result<()> {
        let account = account_key(current)?;
        let preparing: Option<String> = self
            .db
            .query_row(
                "SELECT id FROM intents WHERE account=?1 AND status='preparing'",
                [&account],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(id) = preparing {
            // The account lock excludes the original caller. No final transfer
            // or post is permitted while this protected phase is current.
            self.transition(&id, &["preparing"], "closed_absent", None)?;
        }
        ensure!(self.db.query_row("SELECT COUNT(*) FROM intents WHERE id=?1 OR binding=?2 OR (account=?3 AND status NOT IN ('published','closed_absent','closed_present'))",
            params![ticket.id,ticket.fingerprint,account],|r|r.get::<_,i64>(0))?==0,"intent already dispatched or account has unresolved delivery");
        Ok(())
    }

    pub fn reconcile_after_destination_check(
        &self,
        id: &str,
        account: &Account,
        observed: ObservedDelivery,
    ) -> Result<()> {
        let _lock = self.lock(account)?;
        let tx = self.db.unchecked_transaction()?;
        let row = Intent::read(&tx, id)?;
        ensure!(
            row.account == account_key(account)?,
            "intent belongs to a different destination"
        );
        ensure!(
            !matches!(
                row.status.as_str(),
                "published" | "closed_present" | "closed_absent"
            ),
            "delivery already resolved"
        );
        // This callback can retire a legacy or interrupted approval; it never
        // makes it dispatchable. Keep its original binding for deduplication
        // when the user observed a post at the destination.
        let present = matches!(observed, ObservedDelivery::Present);
        let binding = if present {
            row.binding.clone()
        } else {
            format!("retired-{id}")
        };
        tx.execute(
            "UPDATE intents SET status=?1,binding=?2,receipt=NULL WHERE id=?3",
            params![
                if present {
                    "closed_present"
                } else {
                    "closed_absent"
                },
                binding,
                id
            ],
        )?;
        // Preserve the original protected terms when readable. A legacy or
        // interrupted row can only receive a new non-dispatchable closure.
        let seal = row.verified(self.vault.as_ref()).ok();
        let closed = Intent::read(&tx, id)?;
        closed.seal(
            self.vault.as_ref(),
            seal.as_ref().map_or(0, |s| s.bytes),
            seal.as_ref()
                .map_or("human-reconciliation", |s| s.terms.as_str()),
        )?;
        if account.platform == Platform::Youtube {
            tx.execute(
                "INSERT OR IGNORE INTO intent_urls(id,account) VALUES(?1,?2)",
                params![id, row.account],
            )?;
        }
        tx.commit()?;
        let _ = self.clear_transfer_url(id, &row.account);
        Ok(())
    }

    pub(super) fn recover_sealed(&self, id: &str, account: &Account) -> Result<Value> {
        let _lock = self.lock(account)?;
        let row = Intent::read(&self.db, id)?;
        ensure!(
            row.account == account_key(account)?,
            "no approved intent for this account"
        );
        let seal = row.verified(self.vault.as_ref())?;
        #[cfg(feature = "fixtures")]
        self.check_fixture_project(Path::new(&row.project))?;
        let draft: Draft = serde_json::from_str(&row.draft)?;
        ensure!(
            draft.platform == account.platform
                && draft.account == account.id
                && digest(&json!([row.project, draft, row.sha]))? == row.binding,
            "review binding differs"
        );
        let receipt = row
            .receipt
            .as_deref()
            .map(serde_json::from_str::<Value>)
            .transpose()?;
        if row.status == "published" {
            let value = receipt.context("missing receipt")?;
            let path = project::local_path(Path::new(&row.project))?;
            let _ = self.clear_transfer_url(id, &row.account);
            project::receipt(&disk::Dir::root(&path, false)?, id, &value)?;
            return Ok(value);
        }
        ensure!(
            matches!(
                row.status.as_str(),
                "resumable" | "linkedin_processing" | "instagram_upload" | "instagram_processing"
                    | "processing"
            ),
            "delivery unresolved; inspect the official destination"
        );
        self.check_connection(account)?;
        account.require_upload_access(now())?;
        ensure!(
            seal.terms == self.approved_terms(account)?,
            "account or approved grant terms changed; review destination"
        );
        let token = self.token(account)?;
        match (row.status.as_str(), account.platform) {
            ("linkedin_processing", Platform::Linkedin) => {
                let media = row.media(&draft, seal.bytes)?;
                let value = receipt.context("missing approved video")?;
                let video = value["video"]
                    .as_str()
                    .context("missing approved video URN")?;
                linkedin::verify_account(self.http.as_ref(), &token, account)?;
                self.finish_linkedin(
                    id,
                    &draft,
                    &media.root,
                    &row.sha,
                    row.approved,
                    video,
                    &token,
                    account,
                )
            }
            ("instagram_upload" | "instagram_processing", Platform::Instagram) => {
                let media = row.media(&draft, seal.bytes)?;
                let value = receipt.context("missing approved container")?;
                let container = value["container"]
                    .as_str()
                    .context("missing approved container id")?;
                instagram::verify_account(self.http.as_ref(), &token, account)?;
                self.finish_instagram(
                    id,
                    &draft,
                    &media.root,
                    &row.sha,
                    row.approved,
                    container,
                    &token,
                    account,
                )
            }
            ("processing", Platform::Youtube) => {
                let value = receipt.context("missing transfer receipt")?;
                let path = project::local_path(Path::new(&row.project))?;
                let root = disk::Dir::root(&path, false)?;
                let post = youtube::processing(
                    self.http.as_ref(),
                    &token,
                    value["post_id"].as_str().context("missing confirmed id")?,
                    &draft,
                )?;
                self.finish(id, &draft, &root, &row.sha, post, row.approved)
            }
            ("resumable", Platform::Youtube) => {
                let mut media = row.media(&draft, seal.bytes)?;
                let location = self
                    .vault
                    .get(id)?
                    .context("original transfer unavailable; inspect the official destination")?;
                let url = youtube::upload_url(&location.0)?;
                youtube::verify_account(self.http.as_ref(), &token, account)?;
                let post =
                    youtube::transfer(self.http.as_ref(), &token, &url, &mut media, &draft, true)?;
                self.finish(id, &draft, &media.root, &row.sha, post, row.approved)
            }
            _ => anyhow::bail!("delivery route differs"),
        }
    }
}
