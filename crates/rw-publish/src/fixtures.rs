//! Offline publishing fixtures for native Rust hosts. Enable the `fixtures` feature.
use crate::{
    Account, Host, Result, Secret, Transport, Vault, account_key, identifier, project,
    transport::{Headers, Reply},
};
use anyhow::{Context, bail, ensure};
use reqwest::Method;
use serde_json::Value;
use std::{
    collections::{BTreeMap, VecDeque},
    path::Path,
    sync::{Arc, Mutex},
};
use url::Url;

/// Secrets are kept in memory. Clones share the synthetic vault across host restarts.
#[derive(Clone, Default)]
pub struct MemoryVault {
    values: Arc<Mutex<BTreeMap<String, Secret>>>,
    accounts: Vec<Account>,
}

impl MemoryVault {
    /// Register synthetic metadata when this vault is passed to `Host::with_fixture`.
    /// Clone the vault before adding accounts to reopen later without reseeding.
    pub fn with_account(mut self, account: Account) -> Result<Self> {
        ensure!(identifier(&account.id), "invalid fixture account id");
        ensure!(
            !self
                .accounts
                .iter()
                .any(|prior| prior.platform == account.platform && prior.id == account.id),
            "duplicate fixture account"
        );
        self.accounts.push(account);
        Ok(self)
    }
}

impl Vault for MemoryVault {
    fn get(&self, key: &str) -> Result<Option<Secret>> {
        let values = self
            .values
            .lock()
            .map_err(|_| anyhow::anyhow!("fixture vault unavailable"))?;
        Ok(values.get(key).map(|v| Secret(v.0.clone())))
    }
    fn put(&self, key: &str, value: &Secret) -> Result<()> {
        self.values
            .lock()
            .map_err(|_| anyhow::anyhow!("fixture vault unavailable"))?
            .insert(key.to_owned(), Secret(value.0.clone()));
        Ok(())
    }
    fn remove(&self, key: &str) -> Result<()> {
        self.values
            .lock()
            .map_err(|_| anyhow::anyhow!("fixture vault unavailable"))?
            .remove(key);
        Ok(())
    }
}

/// One exact method and URL and its synthetic outcome. Never sent to the network.
pub struct Step {
    method: Method,
    url: Url,
    response: Option<Reply>,
}

impl Step {
    pub fn reply(
        method: &str,
        url: &str,
        status: u16,
        headers: &[(&str, &str)],
        body: Value,
    ) -> Result<Self> {
        ensure!(
            (100..=599).contains(&status),
            "invalid fixture response status"
        );
        let mut parsed = Headers::new();
        for &(name, value) in headers {
            let name = name.to_ascii_lowercase();
            ensure!(
                matches!(name.as_str(), "location" | "range" | "etag" | "x-restli-id"),
                "unsupported fixture response header"
            );
            ensure!(
                parsed.insert(name, value.to_owned()).is_none(),
                "duplicate fixture response header"
            );
        }
        let body = serde_json::to_vec(&body)?;
        ensure!(
            body.len() <= 262144,
            "fixture response exceeds transport limit"
        );
        let mut step = Self::interrupted(method, url)?;
        step.response = Some(Reply {
            status,
            headers: parsed,
            body,
        });
        Ok(step)
    }

    /// Match the request and return an explicit transport error to the native adapter.
    pub fn interrupted(method: &str, url: &str) -> Result<Self> {
        let url = Url::parse(url).map_err(|_| anyhow::anyhow!("invalid fixture URL"))?;
        ensure!(
            url.scheme() == "https"
                && url.has_host()
                && url.username().is_empty()
                && url.password().is_none()
                && url.fragment().is_none(),
            "invalid fixture HTTPS URL"
        );
        let method = Method::from_bytes(method.as_bytes())
            .map_err(|_| anyhow::anyhow!("invalid fixture method"))?;
        Ok(Self {
            method,
            url,
            response: None,
        })
    }
}

#[derive(Default)]
struct Script {
    steps: VecDeque<Step>,
    calls: usize,
    mismatch: bool,
}

/// A finite sequence of responses with count-only observations.
/// An unexpected request permanently fails the script. Outgoing request values are discarded.
#[derive(Clone, Default)]
pub struct ScriptedTransport(Arc<Mutex<Script>>);

impl ScriptedTransport {
    pub fn new(steps: impl IntoIterator<Item = Step>) -> Self {
        Self(Arc::new(Mutex::new(Script {
            steps: steps.into_iter().collect(),
            ..Default::default()
        })))
    }
    pub fn calls(&self) -> Result<usize> {
        Ok(self
            .0
            .lock()
            .map_err(|_| anyhow::anyhow!("fixture script unavailable"))?
            .calls)
    }
    pub fn verify_complete(&self) -> Result<()> {
        let s = self
            .0
            .lock()
            .map_err(|_| anyhow::anyhow!("fixture script unavailable"))?;
        ensure!(!s.mismatch, "unexpected fixture request");
        ensure!(
            s.steps.is_empty(),
            "{} fixture response(s) unused",
            s.steps.len()
        );
        Ok(())
    }
}

impl Transport for ScriptedTransport {
    fn send(
        &self,
        method: Method,
        url: &Url,
        _token: Option<&Secret>,
        _headers: Headers,
        _body: Vec<u8>,
    ) -> Result<Reply> {
        let mut script = self
            .0
            .lock()
            .map_err(|_| anyhow::anyhow!("fixture script unavailable"))?;
        script.calls += 1;
        ensure!(!script.mismatch, "unexpected fixture request");
        if !script
            .steps
            .front()
            .is_some_and(|s| s.method == method && s.url == *url)
        {
            script.mismatch = true;
            bail!("unexpected fixture request");
        }
        script
            .steps
            .pop_front()
            .and_then(|s| s.response)
            .context("scripted transport interrupted")
    }
}

impl Host {
    pub(super) fn check_fixture_project(&self, path: &Path) -> Result<()> {
        if let Some(base) = &self.fixture_base {
            let pinned = crate::disk::Dir::root(&project::local_path(path)?, false)?;
            let canonical = pinned.path().canonicalize()?;
            let first = canonical
                .strip_prefix(base)
                .ok()
                .and_then(|p| p.components().next());
            ensure!(
                matches!(first,Some(std::path::Component::Normal(part)) if !part.eq_ignore_ascii_case("rw-publish-fixture")),
                "choose a disposable film inside this fixture's scratch directory"
            );
        }
        Ok(())
    }
    /// Open an isolated SQLite registry inside the supplied local scratch directory.
    /// Only the given in-memory vault and scripted transport can service this host.
    pub fn with_fixture(
        base: &Path,
        transport: ScriptedTransport,
        mut vault: MemoryVault,
    ) -> Result<Self> {
        let base = project::local_path(base)?.join("rw-publish-fixture");
        let accounts = std::mem::take(&mut vault.accounts);
        let mut host = Self::with(&base, Box::new(vault), Box::new(transport))?;
        host.fixture_base = Some(
            host.root
                .path()
                .canonicalize()?
                .parent()
                .context("missing fixture root")?
                .to_owned(),
        );
        // Lock the requested accounts in key order and reject conflicting metadata
        // before installing any grants in this fixture registry.
        let accounts = accounts
            .into_iter()
            .map(|a| Ok((account_key(&a)?, a)))
            .collect::<Result<BTreeMap<_, _>>>()?;
        let _locks = accounts
            .values()
            .map(|a| host.lock(a))
            .collect::<Result<Vec<_>>>()?;
        for prior in host.accounts()? {
            if let Some(new) = accounts.get(&account_key(&prior)?) {
                ensure!(*new == prior, "conflicting fixture account");
            }
        }
        for account in accounts.into_values() {
            host.replace_grant(
                &account,
                "rw-publish-fixture",
                &Secret::from_native_oauth("fixture-bearer".into())?,
                None,
            )?;
        }
        Ok(host)
    }
}
