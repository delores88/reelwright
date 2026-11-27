use super::*;
use crate::{
    AccountKind, Platform, Vault,
    transport::{Headers, Reply, Transport},
};
use std::{
    collections::BTreeMap,
    path::Path,
    sync::{Arc, Mutex},
};

#[derive(Default)]
struct Memory {
    entries: BTreeMap<String, String>,
    fail_put: Option<usize>,
    fail_remove: Option<usize>,
}
#[derive(Clone, Default)]
struct FakeVault(Arc<Mutex<Memory>>);

fn before(failure: &mut Option<usize>) -> Result<()> {
    if let Some(n) = failure {
        if *n == 1 {
            *failure = None;
            anyhow::bail!("injected fake vault interruption")
        }
        *n -= 1;
    }
    Ok(())
}

impl Vault for FakeVault {
    fn get(&self, k: &str) -> Result<Option<Secret>> {
        self.0
            .lock()
            .unwrap()
            .entries
            .get(k)
            .cloned()
            .map(Secret::from_native_oauth)
            .transpose()
    }
    fn put(&self, k: &str, v: &Secret) -> Result<()> {
        let mut mem = self.0.lock().unwrap();
        before(&mut mem.fail_put)?;
        mem.entries.insert(k.into(), v.0.to_string());
        Ok(())
    }
    fn remove(&self, k: &str) -> Result<()> {
        let mut mem = self.0.lock().unwrap();
        before(&mut mem.fail_remove)?;
        mem.entries.remove(k);
        Ok(())
    }
}

struct DenyTransport;
impl Transport for DenyTransport {
    fn send(
        &self,
        _: reqwest::Method,
        _: &url::Url,
        _: Option<&Secret>,
        _: Headers,
        _: Vec<u8>,
    ) -> Result<Reply> {
        panic!("grant storage or recovery called a transport")
    }
}

fn secret(s: &str) -> Secret {
    Secret::from_native_oauth(s.into()).unwrap()
}

fn open(path: &Path, vault: &FakeVault) -> Result<Host> {
    Host::with(path, Box::new(vault.clone()), Box::new(DenyTransport))
}

struct FilmHost {
    state: tempfile::TempDir,
    vault: FakeVault,
    account: Account,
}
impl FilmHost {
    fn legacy() -> Result<Self> {
        let state = tempfile::tempdir()?;
        let db = Connection::open(state.path().join("intents.sqlite"))?;
        let account = Account {
            platform: Platform::Youtube,
            id: "fixture_owner".into(),
            display: "Original".into(),
            kind: AccountKind::Channel,
            application_approved: true,
            scopes: vec![],
            grant_expires_unix: 0,
            price_usd_micros: None,
        };
        db.execute_batch(
            "CREATE TABLE accounts(key TEXT PRIMARY KEY, metadata TEXT NOT NULL, client_id TEXT)",
        )?;
        db.execute(
            "INSERT INTO accounts VALUES(?1,?2,'old-client')",
            params![account_key(&account)?, serde_json::to_string(&account)?],
        )?;
        let vault = FakeVault::default();
        for (kind, value) in [
            ("access", "fixture-old-access"),
            ("refresh", "fixture-old-refresh"),
        ] {
            vault.put(
                &grant_key(account.platform, &account.id, kind)?,
                &secret(value),
            )?;
        }
        Ok(Self {
            state,
            vault,
            account,
        })
    }
    fn open(&self) -> Result<Host> {
        open(self.state.path(), &self.vault)
    }
}

fn count(host: &Host) -> Result<u32> {
    Ok(host
        .db
        .query_row("SELECT COUNT(*) FROM grant_cleanup", [], |r| r.get(0))?)
}
fn assert_pair(
    host: &Host,
    account: &Account,
    client: &str,
    access: &str,
    refresh: &str,
) -> Result<()> {
    assert_eq!(host.accounts()?, [account.clone()]);
    assert!(
        host.token(account)?.0.as_str() == access,
        "unexpected active access slot"
    );
    let (actual_client, token) = host.refresh_grant(account)?;
    assert!(
        actual_client == client && token.0.as_str() == refresh,
        "mismatched refresh grant/client"
    );
    Ok(())
}

#[test]
fn rejected_and_interrupted_reconnect_preserve_the_entire_legacy_pair() -> Result<()> {
    let f = FilmHost::legacy()?;
    let mut account = f.account.clone();
    account.display = "Reconnected".into();
    for failure in ["first vault put", "second vault put", "pointer transaction"] {
        let host = f.open()?;
        match failure {
            "first vault put" => f.vault.0.lock().unwrap().fail_put = Some(1),
            "second vault put" => f.vault.0.lock().unwrap().fail_put = Some(2),
            _ => host.db.execute_batch("CREATE TRIGGER fail_pointer BEFORE INSERT ON grant_heads BEGIN SELECT RAISE(ABORT, 'injected pointer interruption'); END")?,
        }
        let lock = host.lock(&account)?;
        let error = host
            .replace_grant(
                &account,
                "new-client",
                &secret("fixture-new-access"),
                Some(&secret("fixture-new-refresh")),
            )
            .unwrap_err();
        assert!(error.to_string().contains("injected"));
        drop(lock);
        assert_eq!(count(&host)?, 1);
        assert_pair(
            &host,
            &f.account,
            "old-client",
            "fixture-old-access",
            "fixture-old-refresh",
        )?;
        let reopened = f.open()?;
        assert_pair(
            &reopened,
            &f.account,
            "old-client",
            "fixture-old-access",
            "fixture-old-refresh",
        )?;
        assert_eq!(count(&reopened)?, 0);
        assert_eq!(f.vault.0.lock().unwrap().entries.len(), 2);
    }
    Ok(())
}

#[test]
fn committed_pointer_survives_partial_cleanup_and_disconnect() -> Result<()> {
    let f = FilmHost::legacy()?;
    let mut account = f.account.clone();
    account.display = "Reconnected".into();
    let host = f.open()?;
    f.vault.0.lock().unwrap().fail_remove = Some(2);
    let lock = host.lock(&account)?;
    host.replace_grant(
        &account,
        "new-client",
        &secret("fixture-new-access"),
        Some(&secret("fixture-new-refresh")),
    )?;
    drop(lock);
    assert_eq!(count(&host)?, 1);
    assert_eq!(f.vault.0.lock().unwrap().entries.len(), 3);
    assert_pair(
        &host,
        &account,
        "new-client",
        "fixture-new-access",
        "fixture-new-refresh",
    )?;
    let reopened = f.open()?;
    assert_eq!(count(&reopened)?, 0);
    assert_eq!(f.vault.0.lock().unwrap().entries.len(), 2);
    assert_pair(
        &reopened,
        &account,
        "new-client",
        "fixture-new-access",
        "fixture-new-refresh",
    )?;
    f.vault.0.lock().unwrap().fail_remove = Some(2);
    assert!(reopened.disconnect(&account).is_err());
    assert!(reopened.accounts()?.is_empty());
    assert!(reopened.token(&account).is_err());
    assert_eq!(count(&reopened)?, 1);
    assert_eq!(f.vault.0.lock().unwrap().entries.len(), 1);
    let next = f.open()?;
    assert_eq!(count(&next)?, 0);
    assert!(f.vault.0.lock().unwrap().entries.is_empty());
    assert!(next.accounts()?.is_empty());
    next.disconnect(&account)?;
    Ok(())
}

#[test]
fn omitted_refresh_belongs_only_to_the_same_client() -> Result<()> {
    let f = FilmHost::legacy()?;
    let host = f.open()?;
    let lock = host.lock(&f.account)?;
    host.replace_grant(
        &f.account,
        "old-client",
        &secret("fixture-same-access"),
        None,
    )?;
    assert_pair(
        &host,
        &f.account,
        "old-client",
        "fixture-same-access",
        "fixture-old-refresh",
    )?;
    host.replace_grant(
        &f.account,
        "different-client",
        &secret("fixture-different-access"),
        None,
    )?;
    drop(lock);
    assert_eq!(f.vault.0.lock().unwrap().entries.len(), 1);
    assert!(host.token(&f.account)?.0.as_str() == "fixture-different-access");
    assert!(host.refresh_youtube(&f.account).is_err());
    Ok(())
}

#[test]
fn recovery_never_deletes_another_hosts_live_candidate() -> Result<()> {
    let f = FilmHost::legacy()?;
    let host = f.open()?;
    let lock = host.lock(&f.account)?;
    let revision = Uuid::new_v4().to_string();
    enqueue(&host.db, &f.account, &revision)?;
    let key = slot(&f.account, &revision, "access")?;
    f.vault.put(&key, &secret("fixture-candidate"))?;
    let concurrent = f.open()?;
    assert_eq!(count(&concurrent)?, 1);
    assert!(f.vault.get(&key)?.is_some());
    // Simulate the first process going away before its pointer commit.
    drop(lock);
    let recovered = f.open()?;
    assert_eq!(count(&recovered)?, 0);
    assert!(f.vault.get(&key)?.is_none());
    assert_pair(
        &recovered,
        &f.account,
        "old-client",
        "fixture-old-access",
        "fixture-old-refresh",
    )?;
    Ok(())
}

#[test]
fn interrupted_pre_migration_first_connection_cannot_supply_a_refresh_token() -> Result<()> {
    let f = FilmHost::legacy()?;
    let host = f.open()?;
    host.db.execute("DELETE FROM accounts", [])?;
    let _lock = host.lock(&f.account)?;
    assert!(host.token(&f.account).is_err());
    host.replace_grant(
        &f.account,
        "old-client",
        &secret("fixture-fresh-access"),
        None,
    )?;
    assert!(host.token(&f.account)?.0.as_str() == "fixture-fresh-access");
    assert!(host.refresh_grant(&f.account).is_err());
    assert_eq!(f.vault.0.lock().unwrap().entries.len(), 1);
    assert_eq!(count(&host)?, 0);
    Ok(())
}
