use super::transport::{Headers, Transport, endpoint, json_headers};
use super::{Account, Draft, Media, Post, Result, Secret, Visibility, identifier};
use anyhow::{Context, ensure};
use reqwest::Method;
use serde::Deserialize;
use serde_json::json;
use std::collections::BTreeMap;
use std::io::Read;
use url::Url;

fn headers() -> Headers {
    let mut h = json_headers();
    h.insert("linkedin-version".into(), "202611".into());
    h.insert("x-restli-protocol-version".into(), "2.0.0".into());
    h
}
pub(crate) fn verify_account(http: &dyn Transport, t: &Secret, a: &Account) -> Result<()> {
    let url = Url::parse("https://api.linkedin.com/v2/userinfo")?;
    let r = http.send(Method::GET, &url, Some(t), Headers::new(), vec![])?;
    ensure!(r.status != 401, "LinkedIn no longer accepts this sign-in. Reconnect LinkedIn in Tools > Accounts before posting");
    r.success()?;
    ensure!(
        r.json()?["sub"] == a.id,
        "authorized member differs from reviewed destination"
    );
    Ok(())
}
pub(crate) fn upload(http: &dyn Transport, t: &Secret, d: &Draft, m: &mut Media) -> Result<String> {
    let owner = format!("urn:li:person:{}", d.account);
    let init = Url::parse("https://api.linkedin.com/rest/videos?action=initializeUpload")?;
    let r = http.send(
        Method::POST,
        &init,
        Some(t),
        headers(),
        serde_json::to_vec(&json!({"initializeUploadRequest":{
        "owner":owner,"fileSizeBytes":m.bytes,"uploadCaptions":false,"uploadThumbnail":false}}))?,
    )?;
    r.success()?;
    let body = r.json()?;
    let plan = &body["value"];
    let video = plan["video"]
        .as_str()
        .context("missing LinkedIn video URN")?;
    ensure!(
        video.strip_prefix("urn:li:video:").is_some_and(identifier),
        "unexpected LinkedIn video URN"
    );
    let mut parts = vec![];
    let mut cursor = 0;
    for item in plan["uploadInstructions"]
        .as_array()
        .context("missing LinkedIn upload instructions")?
    {
        let start = item["firstByte"].as_u64().context("missing part start")?;
        let end = item["lastByte"].as_u64().context("missing part end")?;
        ensure!(
            start == cursor && end >= start && start < m.bytes && end - start < 16 * 1024 * 1024,
            "invalid LinkedIn video part"
        );
        let next = (end + 1).min(m.bytes);
        let url = endpoint(
            item["uploadUrl"].as_str().context("missing upload URL")?,
            "www.linkedin.com",
            "/dms-uploads/",
        )?;
        parts.push((url, (next - start) as usize));
        cursor = next;
    }
    ensure!(cursor == m.bytes, "incomplete LinkedIn upload instructions");
    let mut tags = vec![];
    for (url, len) in parts {
        let mut bytes = vec![0; len];
        m.file.read_exact(&mut bytes)?;
        // Pre-signed media host requires no OAuth bearer.
        let r = http.send(
            Method::PUT,
            &url,
            None,
            Headers::from([("content-type".into(), "application/octet-stream".into())]),
            bytes,
        )?;
        r.success()?;
        let etag = r.header("etag")?.trim_matches('"');
        ensure!(
            !etag.is_empty() && etag.len() <= 8192,
            "invalid LinkedIn part confirmation"
        );
        tags.push(etag.to_owned());
    }
    let finalize = Url::parse("https://api.linkedin.com/rest/videos?action=finalizeUpload")?;
    let r=http.send(Method::POST,&finalize,Some(t),headers(),serde_json::to_vec(&json!({"finalizeUploadRequest":{
        "video":video,"uploadToken":plan["uploadToken"].as_str().context("missing upload token")?,"uploadedPartIds":tags}}))?)?;
    r.success()?;
    Ok(video.into())
}
pub(crate) enum VideoStatus {
    Pending,
    Available,
    ProcessingFailed,
}
#[derive(Deserialize)]
struct VideoBatch {
    results: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    statuses: BTreeMap<String, u16>,
    #[serde(default)]
    errors: BTreeMap<String, serde_json::Value>,
}
pub(crate) fn status(http: &dyn Transport, t: &Secret, video: &str, d: &Draft) -> Result<VideoStatus> {
    ensure!(
        video.strip_prefix("urn:li:video:").is_some_and(identifier),
        "invalid video URN"
    );
    let mut url = Url::parse("https://api.linkedin.com/rest/videos")?;
    // Rest.li leaves List(...) literal and encodes the validated URN inside it.
    url.set_query(Some(&format!("ids=List({})", video.replace(':', "%3A"))));
    let mut h = headers();
    h.insert("x-restli-method".into(), "BATCH_GET".into());
    let r = http.send(Method::GET, &url, Some(t), h, vec![])?;
    r.success()?;
    let batch: VideoBatch = serde_json::from_slice(&r.body)
        .map_err(|_| anyhow::anyhow!("invalid LinkedIn video status response"))?;
    ensure!(
        !batch.errors.contains_key(video) && batch.statuses.get(video).is_none_or(|status| *status == 200),
        "LinkedIn could not return the status of this video"
    );
    let body = batch.results.get(video).context("LinkedIn returned no status for this video")?;
    ensure!(
        body["id"] == video && body["owner"] == format!("urn:li:person:{}", d.account),
        "processed video owner or identifier differs from review"
    );
    match body["status"].as_str() {
        Some("AVAILABLE") => Ok(VideoStatus::Available),
        Some("PROCESSING" | "WAITING_UPLOAD") => Ok(VideoStatus::Pending),
        Some("PROCESSING_FAILED") => Ok(VideoStatus::ProcessingFailed),
        _ => anyhow::bail!("LinkedIn video processing unavailable"),
    }
}
pub(crate) fn post(http: &dyn Transport, t: &Secret, video: &str, d: &Draft) -> Result<Post> {
    let visibility = match d.visibility {
        Visibility::Public => "PUBLIC",
        Visibility::Connections => "CONNECTIONS",
        _ => anyhow::bail!("unsupported LinkedIn visibility"),
    };
    // The review accepts plain text. LinkedIn interprets commentary in its "little" grammar.
    let mut commentary = String::with_capacity(d.caption.len());
    for ch in d.caption.chars() {
        if r"|{}@[]()<>#\*_~".contains(ch) {
            commentary.push('\\');
        }
        commentary.push(ch);
    }
    let body = json!({"author":format!("urn:li:person:{}",d.account),"commentary":commentary,"visibility":visibility,
        "distribution":{"feedDistribution":"MAIN_FEED","targetEntities":[],"thirdPartyDistributionChannels":[]},
        "content":{"media":{"title":d.title,"id":video}},"lifecycleState":"PUBLISHED","isReshareDisabledByAuthor":false});
    let r = http.send(
        Method::POST,
        &Url::parse("https://api.linkedin.com/rest/posts")?,
        Some(t),
        headers(),
        serde_json::to_vec(&body)?,
    )?;
    ensure!(
        r.status == 201,
        "LinkedIn post returned HTTP {}; check account before retry",
        r.status
    );
    let id = r.header("x-restli-id")?;
    Ok(Post {
        id: id.into(),
        url: linkedin_post_url(id).context("missing confirmed LinkedIn post id")?,
        processing: false,
    })
}

/// Build a member-feed link from the ID that LinkedIn returns on creation.
pub fn linkedin_post_url(id: &str) -> Option<String> {
    let number = id.strip_prefix("urn:li:share:").or_else(|| id.strip_prefix("urn:li:ugcPost:"))?;
    ((1..32).contains(&number.len()) && number.bytes().all(|c| c.is_ascii_digit()))
        .then(|| format!("https://www.linkedin.com/feed/update/{id}/"))
}
