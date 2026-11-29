//! Instagram Reels through the Instagram API with Instagram Login
//! (graph.instagram.com, Graph API v27.0).
//!
//! Two routes deliver a Reel's bytes ([`InstagramRoute`]):
//! - `Rupload` (default): a resumable container, then the file to
//!   rupload.facebook.com with `Authorization: OAuth`. Meta documents this only
//!   for Facebook Login for Business; with an Instagram Login token it is
//!   UNTESTED LIVE and may be refused.
//! - `VideoUrl`: the documented Instagram Login route. Meta fetches the file
//!   from a public HTTPS URL that a [`VideoHost`] serves. No host exists yet, so
//!   this route refuses a publish before anything is sent ("needs a hosting URL").
use super::transport::{Headers, Transport, endpoint, json_headers};
use super::{Account, AccountKind, Draft, Media, Result, Secret, check_instagram_size};
use std::io::{Read, Seek};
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

/// How the approved file reaches Instagram.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstagramRoute {
    /// Resumable upload to rupload.facebook.com. Untested live with Instagram Login.
    Rupload,
    /// Meta fetches a public `video_url` served by a [`VideoHost`].
    VideoUrl,
}

/// The route this copy uses: `RW_INSTAGRAM_ROUTE=video_url` selects the
/// documented URL route; anything else, the direct upload.
pub fn instagram_route() -> InstagramRoute {
    match std::env::var("RW_INSTAGRAM_ROUTE").as_deref() {
        Ok("video_url") => InstagramRoute::VideoUrl,
        _ => InstagramRoute::Rupload,
    }
}

/// Whether a public video host is available for the `VideoUrl` route.
pub fn instagram_video_host_present() -> bool {
    false
}

/// Whether this copy can deliver a Reel on its selected route.
pub fn instagram_publishing_ready() -> bool {
    instagram_route() == InstagramRoute::Rupload || instagram_video_host_present()
}

/// Said wherever the `VideoUrl` route is refused for want of the host.
pub const NEEDS_VIDEO_HOST: &str = "Instagram publishing through a video URL needs a hosting URL, which this copy of Reelwright does not have yet. Nothing was sent";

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

/// A resumable Reel container. Returns its id and the rupload address.
pub(crate) fn create_resumable(http: &dyn Transport, t: &Secret, d: &Draft) -> Result<(String, Url)> {
    let body = json!({"media_type":"REELS","upload_type":"resumable",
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
    let v = r.json()?;
    let container = instagram_id(&v["id"]).context("missing Instagram container id")?;
    let expected = format!("/ig-api-upload/v27.0/{container}");
    let uri = match v["uri"].as_str() {
        Some(raw) => endpoint(raw, "rupload.facebook.com", "/ig-api-upload/")?,
        None => Url::parse(&format!("https://rupload.facebook.com{expected}"))?,
    };
    ensure!(
        uri.path().trim_end_matches('/').ends_with(&format!("/{container}")) && uri.query().is_none(),
        "refused untrusted upload endpoint"
    );
    Ok((container, uri))
}

/// The whole approved file in one request, from byte 0.
pub(crate) fn upload(http: &dyn Transport, t: &Secret, uri: &Url, m: &mut Media) -> Result<()> {
    check_instagram_size(m.bytes)?;
    let mut bytes = Vec::with_capacity(m.bytes as usize);
    m.file.rewind()?;
    m.file.read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 == m.bytes, "video changed since review");
    let headers = Headers::from([
        ("offset".into(), "0".into()),
        ("file_size".into(), m.bytes.to_string()),
    ]);
    let r = http.send_oauth(Method::POST, uri, t, headers, bytes)?;
    ensure!(
        (200..300).contains(&r.status) && r.json()?["success"] == json!(true),
        "Instagram did not accept the upload (HTTP {})",
        r.status
    );
    Ok(())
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

/// Refuse when Instagram says the account's moving 24-hour API posting quota is
/// used up (`content_publishing_limit`). Meta's pages give 100 and 50 posts; the
/// endpoint's own `quota_total` decides. An unreadable answer does not block.
pub(crate) fn check_quota(http: &dyn Transport, t: &Secret, d: &Draft) -> Result<()> {
    let Ok(r) = http.send(
        Method::GET,
        &graph(&format!("{}/content_publishing_limit?fields=quota_usage,config", d.account))?,
        Some(t),
        Headers::new(),
        vec![],
    ) else {
        return Ok(());
    };
    let v = r.json().unwrap_or_default();
    let row = &v["data"][0];
    if let (Some(used), Some(total)) = (row["quota_usage"].as_u64(), row["config"]["quota_total"].as_u64()) {
        ensure!(
            used < total,
            "Instagram's limit of {total} API posts in 24 hours is used up for this account. Try again later. Nothing was sent"
        );
    }
    Ok(())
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
