//! Instagram Reels through the Instagram API with Instagram Login
//! (graph.instagram.com, Graph API v27.0).
//!
//! Meta documents one way for this login type to deliver a Reel's bytes: a
//! container whose `video_url` Meta fetches from a public HTTPS address. The
//! resumable upload to rupload.facebook.com is documented only for apps using
//! Facebook Login for Business. Publishing therefore needs a [`VideoHost`] that
//! serves the approved file at a short-lived public URL. No such host exists
//! yet, so the native host refuses an Instagram publish before anything is sent.
use super::transport::{Headers, Transport, json_headers};
use super::{Account, AccountKind, Draft, Media, Result, Secret};
use crate::oauth::instagram_id;
use anyhow::{Context, ensure};
use reqwest::Method;
use serde_json::json;
use url::Url;

const GRAPH: &str = "https://graph.instagram.com/v27.0";

/// Serves an approved file at a public HTTPS URL that Meta can fetch, for as
/// short a time as the container needs. Not implemented in this release.
pub(crate) trait VideoHost: Send {
    fn stage(&self, media: &mut Media) -> Result<Url>;
    /// Stop serving the file. Called once the container finished or failed.
    fn withdraw(&self, sha256: &str) -> Result<()>;
}

/// Whether this copy can publish Instagram Reels: it needs a public video host.
pub fn instagram_video_host_present() -> bool {
    false
}

/// Said wherever an Instagram publish is refused for want of the host.
pub const NEEDS_VIDEO_HOST: &str = "Instagram publishing needs a public video host, which this copy of Reelwright does not have yet. Nothing was sent";

pub(crate) struct Me {
    pub id: String,
    pub username: String,
    pub kind: AccountKind,
}

fn graph(path: &str) -> Result<Url> {
    Ok(Url::parse(&format!("{GRAPH}/{path}"))?)
}

/// The signed-in professional account: `user_id` is the ID used for publishing.
pub(crate) fn me(http: &dyn Transport, t: &Secret) -> Result<Me> {
    let r = http.send(
        Method::GET,
        &graph("me?fields=user_id,username,account_type")?,
        Some(t),
        Headers::new(),
        vec![],
    )?;
    ensure!(
        r.status != 401,
        "Instagram no longer accepts this sign-in. Reconnect Instagram in Tools > Accounts before posting"
    );
    r.success()?;
    let v = r.json()?;
    let id = instagram_id(&v["user_id"]).context("missing Instagram account id")?;
    let username = v["username"]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 64 && !s.chars().any(char::is_control))
        .unwrap_or(&id)
        .to_owned();
    let kind = match v["account_type"].as_str() {
        Some("BUSINESS") => AccountKind::Business,
        Some("PERSONAL") => anyhow::bail!(
            "This Instagram account is personal. Switch it to a professional (Creator or Business) account, then connect again"
        ),
        // Instagram Login admits professional accounts only.
        _ => AccountKind::Creator,
    };
    Ok(Me { id, username, kind })
}

pub(crate) fn verify_account(http: &dyn Transport, t: &Secret, a: &Account) -> Result<()> {
    ensure!(
        me(http, t)?.id == a.id,
        "authorized Instagram account differs from reviewed destination"
    );
    Ok(())
}

/// A Reel container from a public video URL, captioned and shared to the feed.
pub(crate) fn create_container(
    http: &dyn Transport,
    t: &Secret,
    d: &Draft,
    video_url: &Url,
) -> Result<String> {
    ensure!(video_url.scheme() == "https", "refused non-HTTPS video URL");
    let body = json!({"media_type":"REELS","video_url":video_url.as_str(),
        "caption":d.caption,"share_to_feed":true});
    let r = http.send(
        Method::POST,
        &graph(&format!("{}/media", d.account))?,
        Some(t),
        json_headers(),
        serde_json::to_vec(&body)?,
    )?;
    ensure!(
        (200..300).contains(&r.status),
        "Instagram refused the Reel (HTTP {})",
        r.status
    );
    instagram_id(&r.json()?["id"]).context("missing Instagram container id")
}

pub(crate) enum ContainerStatus {
    InProgress,
    Finished,
    Failed(&'static str),
}

pub(crate) fn status(http: &dyn Transport, t: &Secret, container: &str) -> Result<ContainerStatus> {
    ensure!(instagram_id(&json!(container)).is_some(), "invalid container id");
    let r = http.send(
        Method::GET,
        &graph(&format!("{container}?fields=status_code,status"))?,
        Some(t),
        Headers::new(),
        vec![],
    )?;
    r.success()?;
    match r.json()?["status_code"].as_str() {
        Some("FINISHED") => Ok(ContainerStatus::Finished),
        Some("IN_PROGRESS") => Ok(ContainerStatus::InProgress),
        Some("ERROR") => Ok(ContainerStatus::Failed("ERROR")),
        Some("EXPIRED") => Ok(ContainerStatus::Failed("EXPIRED")),
        Some("PUBLISHED") => anyhow::bail!("Instagram reports this Reel already published; look at Instagram"),
        _ => anyhow::bail!("Instagram video processing status unavailable"),
    }
}

/// Publish a finished container. A lost reply leaves the post unknown.
pub(crate) fn publish(http: &dyn Transport, t: &Secret, d: &Draft, container: &str) -> Result<String> {
    let r = http.send(
        Method::POST,
        &graph(&format!("{}/media_publish", d.account))?,
        Some(t),
        json_headers(),
        serde_json::to_vec(&json!({"creation_id":container}))?,
    )?;
    ensure!(
        (200..300).contains(&r.status),
        "Instagram publish returned HTTP {}; check Instagram before trying again",
        r.status
    );
    instagram_id(&r.json()?["id"]).context("missing confirmed Instagram media id")
}

pub(crate) fn permalink(http: &dyn Transport, t: &Secret, media: &str) -> Result<String> {
    let r = http.send(
        Method::GET,
        &graph(&format!("{media}?fields=permalink"))?,
        Some(t),
        Headers::new(),
        vec![],
    )?;
    r.success()?;
    r.json()?["permalink"]
        .as_str()
        .and_then(instagram_post_url)
        .context("missing Instagram permalink")
}

/// A post link on Instagram's own site, as its permalink field returns it.
pub fn instagram_post_url(raw: &str) -> Option<String> {
    let url = Url::parse(raw).ok()?;
    (url.scheme() == "https"
        && url.host_str() == Some("www.instagram.com")
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && ["/reel/", "/reels/", "/p/"].iter().any(|p| url.path().starts_with(p))
        && url.path().len() < 128)
        .then(|| url.to_string())
}
