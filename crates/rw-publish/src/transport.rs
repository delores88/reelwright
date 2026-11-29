use crate::{Result, Secret};
use anyhow::{Context, ensure};
use reqwest::{Method, blocking::Client, redirect::Policy};
use serde_json::Value;
use std::{collections::BTreeMap, io::Read, time::Duration};
use url::Url;

pub(crate) type Headers = BTreeMap<String, String>;
pub(crate) struct Reply {
    pub status: u16,
    pub headers: Headers,
    pub body: Vec<u8>,
}
impl Reply {
    pub fn json(&self) -> Result<Value> {
        serde_json::from_slice(&self.body).context("invalid official API response")
    }
    pub fn header(&self, name: &str) -> Result<&str> {
        self.headers
            .get(name)
            .map(String::as_str)
            .context("missing official API response header")
    }
    pub fn success(&self) -> Result<()> {
        ensure!(
            (200..300).contains(&self.status),
            "official API returned HTTP {}",
            self.status
        );
        Ok(())
    }
}
pub(crate) trait Transport: Send {
    fn send(
        &self,
        method: Method,
        url: &Url,
        token: Option<&Secret>,
        headers: Headers,
        body: Vec<u8>,
    ) -> Result<Reply>;
    /// A request authorized as `Authorization: OAuth <token>` (Meta's rupload
    /// host). Fakes see the header; the real client marks it sensitive.
    fn send_oauth(
        &self,
        method: Method,
        url: &Url,
        token: &Secret,
        mut headers: Headers,
        body: Vec<u8>,
    ) -> Result<Reply> {
        headers.insert("authorization".into(), format!("OAuth {}", token.0.as_str()));
        self.send(method, url, None, headers, body)
    }
}
pub(crate) struct Http(Client);
impl Http {
    pub fn new() -> Result<Self> {
        Ok(Self(
            Client::builder()
                .https_only(true)
                .redirect(Policy::none())
                .no_proxy()
                .retry(reqwest::retry::never())
                .timeout(Duration::from_secs(120))
                .build()?,
        ))
    }
}
impl Transport for Http {
    fn send(
        &self,
        method: Method,
        url: &Url,
        token: Option<&Secret>,
        headers: Headers,
        body: Vec<u8>,
    ) -> Result<Reply> {
        let mut request = self.0.request(method, url.clone());
        if let Some(token) = token {
            request = request.bearer_auth(token.0.as_str());
        }
        for (k, v) in headers {
            request = request.header(k, v);
        }
        self.finish(request.body(body))
    }
    fn send_oauth(
        &self,
        method: Method,
        url: &Url,
        token: &Secret,
        headers: Headers,
        body: Vec<u8>,
    ) -> Result<Reply> {
        let mut value = reqwest::header::HeaderValue::from_str(&format!("OAuth {}", token.0.as_str()))
            .map_err(|_| anyhow::anyhow!("invalid stored credential"))?;
        value.set_sensitive(true);
        // One request carries the whole Reel (at most 300 MB): allow about 256 KB/s.
        let seconds = 120 + body.len() as u64 / 250_000;
        let mut request = self
            .0
            .request(method, url.clone())
            .timeout(Duration::from_secs(seconds))
            .header(reqwest::header::AUTHORIZATION, value);
        for (k, v) in headers {
            request = request.header(k, v);
        }
        self.finish(request.body(body))
    }
}
impl Http {
    fn finish(&self, request: reqwest::blocking::RequestBuilder) -> Result<Reply> {
        let response = request.send().map_err(|_| {
            anyhow::anyhow!("official API transport unavailable; delivery may be unknown")
        })?;
        let status = response.status().as_u16();
        let mut headers = Headers::new();
        for key in ["location", "range", "etag", "x-restli-id"] {
            if let Some(value) = response.headers().get(key) {
                headers.insert(
                    key.into(),
                    value.to_str().context("invalid response header")?.into(),
                );
            }
        }
        let mut bytes = Vec::new();
        response
            .take(262145)
            .read_to_end(&mut bytes)
            .map_err(|_| anyhow::anyhow!("official API response interrupted"))?;
        ensure!(bytes.len() <= 262144, "official API response too large");
        Ok(Reply {
            status,
            headers,
            body: bytes,
        })
    }
}
pub(crate) fn endpoint(raw: &str, host: &str, path: &str) -> Result<Url> {
    let url = Url::parse(raw).map_err(|_| anyhow::anyhow!("invalid official upload endpoint"))?;
    ensure!(
        url.scheme() == "https"
            && url.host_str() == Some(host)
            && url.port().is_none()
            && url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none()
            && url.path().starts_with(path),
        "refused untrusted upload endpoint"
    );
    Ok(url)
}
pub(crate) fn json_headers() -> Headers {
    Headers::from([("content-type".into(), "application/json".into())])
}
