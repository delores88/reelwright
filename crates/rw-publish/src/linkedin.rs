use super::transport::{Headers, Transport, endpoint, json_headers};
use super::{Account, Draft, Media, Post, Result, Secret, Visibility, identifier};
use anyhow::{Context, ensure};
use reqwest::Method;
use serde_json::json;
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
pub(crate) fn ready(http: &dyn Transport, t: &Secret, video: &str, d: &Draft) -> Result<bool> {
    ensure!(
        video.strip_prefix("urn:li:video:").is_some_and(identifier),
        "invalid video URN"
    );
    let mut url = Url::parse("https://api.linkedin.com/rest/videos/")?;
    // LinkedIn REST path keys are percent encoded URNs.
    url.set_path(&format!("/rest/videos/{}", video.replace(':', "%3A")));
    let r = http.send(Method::GET, &url, Some(t), headers(), vec![])?;
    r.success()?;
    let body = r.json()?;
    ensure!(
        body["id"] == video && body["owner"] == format!("urn:li:person:{}", d.account),
        "processed video owner or identifier differs from review"
    );
    match body["status"].as_str() {
        Some("AVAILABLE") => Ok(true),
        Some("PROCESSING" | "WAITING_UPLOAD") => Ok(false),
        _ => anyhow::bail!("LinkedIn video processing unavailable"),
    }
}
pub(crate) fn post(http: &dyn Transport, t: &Secret, video: &str, d: &Draft) -> Result<Post> {
    let visibility = match d.visibility {
        Visibility::Public => "PUBLIC",
        Visibility::Connections => "CONNECTIONS",
        _ => anyhow::bail!("unsupported LinkedIn visibility"),
    };
    let body = json!({"author":format!("urn:li:person:{}",d.account),"commentary":d.caption,"visibility":visibility,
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
    ensure!(
        ["urn:li:share:", "urn:li:ugcPost:"].iter().any(|p| id
            .strip_prefix(p)
            .is_some_and(|n| !n.is_empty()
                && n.len() < 32
                && n.bytes().all(|c| c.is_ascii_digit()))),
        "missing confirmed LinkedIn post id"
    );
    Ok(Post {
        id: id.into(),
        url: format!("https://www.linkedin.com/feed/update/{id}/"),
        processing: false,
    })
}
