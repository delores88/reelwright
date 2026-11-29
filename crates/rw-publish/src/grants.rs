//! Versioned native grant pairs. Existing account rows without a revision still
//! resolve to their original fixed vault keys until a successful replacement.
use crate::{Account, Host, Result, Secret, account_key, grant_key};
use anyhow::{Context, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use uuid::Uuid;

const LEGACY: &str = "legacy";

pub(super) fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS grant_heads(account TEXT PRIMARY KEY, revision TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS grant_cleanup(
            account TEXT NOT NULL, revision TEXT NOT NULL, metadata TEXT NOT NULL,
            PRIMARY KEY(account, revision));
    ",
    )?;
    Ok(())
}

fn slot(account: &Account, revision: &str, kind: &str) -> Result<String> {
    let key = grant_key(account.platform, &account.id, kind)?;
    if revision == LEGACY {
        return Ok(key);
    }
    let id = Uuid::parse_str(revision).context("invalid stored grant revision")?;
    ensure!(revision == id.to_string(), "invalid stored grant revision");
    Ok(format!("{key}-{id}"))
}

struct Grant {
    client: Option<String>,
    revision: String,
}

fn enqueue(db: &Connection, account: &Account, revision: &str) -> Result<()> {
    db.execute(
        "INSERT OR IGNORE INTO grant_cleanup(account,revision,metadata) VALUES(?1,?2,?3)",
        params![
            account_key(account)?,
            revision,
            serde_json::to_string(account)?
        ],
    )?;
    Ok(())
}

impl Host {
    fn grant(&self, account: &Account) -> Result<Option<Grant>> {
        Ok(self
            .db
            .query_row(
                "SELECT a.client_id, COALESCE(g.revision, ?2) FROM accounts a
             LEFT JOIN grant_heads g ON g.account=a.key WHERE a.key=?1",
                params![account_key(account)?, LEGACY],
                |r| {
                    Ok(Grant {
                        client: r.get(0)?,
                        revision: r.get(1)?,
                    })
                },
            )
            .optional()?)
    }

    pub(super) fn token(&self, account: &Account) -> Result<Secret> {
        let grant = self.grant(account)?.context("sign in required")?;
        self.vault
            .get(&slot(account, &grant.revision, "access")?)?
            .context("sign in required")
    }

    /// The public client the active grant was issued to.
    pub(super) fn grant_client(&self, account: &Account) -> Result<String> {
        self.grant(account)?
            .and_then(|g| g.client)
            .context("reconnect to renew this grant")
    }

    pub(super) fn refresh_grant(&self, account: &Account) -> Result<(String, Secret)> {
        let grant = self
            .grant(account)?
            .context("reconnect to renew this grant")?;
        let client = grant.client.context("reconnect to renew this grant")?;
        let refresh = self
            .vault
            .get(&slot(account, &grant.revision, "refresh")?)?
            .context("reconnect to renew this grant")?;
        Ok((client, refresh))
    }

    // Caller holds the account's cross-process operation lock through staging,
    // SQLite commit, and cleanup. No inactive key can serve a live request.
    pub(super) fn replace_grant(
        &self,
        account: &Account,
        client: &str,
        access: &Secret,
        refresh: Option<&Secret>,
    ) -> Result<()> {
        let key = account_key(account)?;
        let prior = self.grant(account)?;
        let retained = match (&prior, refresh) {
            (Some(old), None)
                if account.platform != crate::Platform::Linkedin && old.client.as_deref() == Some(client) => {
                self.vault.get(&slot(account, &old.revision, "refresh")?)?
            }
            _ => None,
        };
        let revision = Uuid::new_v4().to_string();
        // This durable row exists before either external write. If the host is
        // killed, the next opener can identify even a half-written candidate.
        enqueue(&self.db, account, &revision)?;
        self.vault
            .put(&slot(account, &revision, "access")?, access)?;
        if let Some(refresh) = refresh.or(retained.as_ref()) {
            self.vault
                .put(&slot(account, &revision, "refresh")?, refresh)?;
        }
        let tx = self.db.unchecked_transaction()?;
        tx.execute("INSERT INTO accounts(key,metadata,client_id) VALUES(?1,?2,?3)
                    ON CONFLICT(key) DO UPDATE SET metadata=excluded.metadata,client_id=excluded.client_id",
            params![key, serde_json::to_string(account)?, client])?;
        tx.execute(
            "INSERT INTO grant_heads(account,revision) VALUES(?1,?2)
                    ON CONFLICT(account) DO UPDATE SET revision=excluded.revision",
            params![key, revision],
        )?;
        tx.execute(
            "DELETE FROM grant_cleanup WHERE account=?1 AND revision=?2",
            params![key, revision],
        )?;
        // Old releases wrote their two fixed slots before registering an
        // account. A completed first connection can retire those orphan slots
        // too, without reading or carrying a grant from an unknown client.
        enqueue(
            &tx,
            account,
            prior.as_ref().map_or(LEGACY, |old| old.revision.as_str()),
        )?;
        tx.commit()?;
        // The new pair is already live. Cleanup failures retain their durable
        // rows for a retry and must not turn a successful reconnect into failure.
        let _ = self.remove_inactive_grants(account);
        Ok(())
    }

    /// Every connected account's live sign-in values, read from the vault, so
    /// the host can redact them should one ever show in an AI's output. Never
    /// logged or returned to an agent; unreadable slots are skipped.
    pub fn grant_values_for_redaction(&self) -> Vec<zeroize::Zeroizing<String>> {
        let mut out = Vec::new();
        for account in self.accounts().unwrap_or_default() {
            let Ok(Some(grant)) = self.grant(&account) else { continue };
            for kind in ["access", "refresh"] {
                if let Ok(Some(secret)) = slot(&account, &grant.revision, kind).and_then(|k| self.vault.get(&k)) {
                    out.push(secret.0);
                }
            }
        }
        out
    }

    pub(super) fn disconnect_grant(&self, account: &Account) -> Result<()> {
        if let Some(old) = self.grant(account)? {
            self.check_connection(account)?;
            let key = account_key(account)?;
            let tx = self.db.unchecked_transaction()?;
            enqueue(&tx, account, &old.revision)?;
            tx.execute("DELETE FROM grant_heads WHERE account=?1", [&key])?;
            tx.execute("DELETE FROM accounts WHERE key=?1", [&key])?;
            tx.commit()?;
        }
        self.remove_inactive_grants(account)
            .context("account disconnected; native grant cleanup awaits retry")
    }

    fn remove_inactive_grants(&self, account: &Account) -> Result<()> {
        let key = account_key(account)?;
        let active = self.grant(account)?.map(|g| g.revision);
        let mut stmt = self
            .db
            .prepare("SELECT revision FROM grant_cleanup WHERE account=?1")?;
        let revisions = stmt
            .query_map([&key], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for revision in revisions {
            if active.as_deref() == Some(&revision) {
                continue;
            }
            for kind in ["access", "refresh"] {
                self.vault.remove(&slot(account, &revision, kind)?)?;
            }
            self.db.execute(
                "DELETE FROM grant_cleanup WHERE account=?1 AND revision=?2",
                params![key, revision],
            )?;
        }
        Ok(())
    }

    pub(super) fn retry_grant_cleanup(&self) -> Result<()> {
        let mut stmt = self
            .db
            .prepare("SELECT account, MIN(metadata) FROM grant_cleanup GROUP BY account")?;
        let accounts = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        // A different process can be staging this exact revision. Take the same
        // lock and re-read its active pointer before removing any vault entry.
        for (key, raw) in accounts {
            let Ok(account) = serde_json::from_str::<Account>(&raw) else {
                continue;
            };
            if account_key(&account)? == key
                && let Ok(_lock) = self.lock(&account)
            {
                let _ = self.remove_inactive_grants(&account);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
