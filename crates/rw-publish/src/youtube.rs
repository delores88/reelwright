use super::transport::{Headers, Reply, Transport, endpoint, json_headers};
use super::{Account, Draft, Media, Post, Result, Secret, identifier};
use anyhow::{Context, ensure};
use reqwest::Method;
use serde_json::{Value, json};
use std::io::{Read, Seek, SeekFrom};
use url::Url;

const HOST: &str = "www.googleapis.com";
const UPLOAD: &str = "/upload/youtube/v3/videos";
const CHUNK: u64 = 8 * 1024 * 1024;
pub(crate) fn upload_url(raw: &str) -> Result<Url> {
    let url = endpoint(raw, HOST, UPLOAD)?;
    ensure!(
        url.path() == UPLOAD
            && url
                .query_pairs()
                .any(|(k, v)| k == "upload_id" && !v.is_empty()),
        "invalid YouTube resumable session"
    );
    Ok(url)
}
pub(crate) fn verify_account(http: &dyn Transport, token: &Secret, a: &Account) -> Result<()> {
    let url = Url::parse("https://www.googleapis.com/youtube/v3/channels?part=id&mine=true")?;
    let r = http.send(Method::GET, &url, Some(token), Headers::new(), vec![])?;
    r.success()?;
    let body = r.json()?;
    let rows = body["items"]
        .as_array()
        .context("missing authorized channel")?;
    ensure!(
        rows.len() == 1 && rows[0]["id"] == a.id && body["nextPageToken"].is_null(),
        "authorized channel differs from reviewed destination"
    );
    Ok(())
}
pub(crate) fn init(http: &dyn Transport, token: &Secret, d: &Draft, bytes: u64) -> Result<Url> {
    let options = d
        .youtube
        .as_ref()
        .context("missing explicit YouTube choices")?;
    let mut url = Url::parse("https://www.googleapis.com/upload/youtube/v3/videos")?;
    url.query_pairs_mut()
        .append_pair("uploadType", "resumable")
        .append_pair("part", "snippet,status")
        .append_pair(
            "notifySubscribers",
            if options.notify_subscribers {
                "true"
            } else {
                "false"
            },
        );
    let body = json!({"snippet":{"title":d.title,"description":d.caption},"status":{"privacyStatus":d.visibility,
        "selfDeclaredMadeForKids":options.made_for_kids,"containsSyntheticMedia":options.contains_synthetic_media}});
    let mut headers = json_headers();
    headers.insert("x-upload-content-type".into(), "video/mp4".into());
    headers.insert("x-upload-content-length".into(), bytes.to_string());
    let r = http.send(
        Method::POST,
        &url,
        Some(token),
        headers,
        serde_json::to_vec(&body)?,
    )?;
    ensure!(
        r.status == 200,
        "YouTube initialization returned HTTP {}",
        r.status
    );
    upload_url(r.header("location")?)
}
fn next_offset(r: &Reply, total: u64) -> Result<u64> {
    match r.headers.get("range") {
        None => Ok(0),
        Some(range) => {
            let last: u64 = range
                .strip_prefix("bytes=0-")
                .context("invalid resumable range")?
                .parse()?;
            ensure!(last < total, "acknowledged range exceeds approved video");
            Ok(last + 1)
        }
    }
}
fn post(body: &Value, d: &Draft) -> Result<Post> {
    let id = body["id"]
        .as_str()
        .filter(|s| identifier(s))
        .context("missing confirmed YouTube video id")?;
    ensure!(
        body["snippet"]["channelId"] == d.account
            && body["status"]["privacyStatus"] == serde_json::to_value(d.visibility)?,
        "confirmed YouTube destination or visibility differs from review"
    );
    let state = body["status"]["uploadStatus"]
        .as_str()
        .context("YouTube upload status unavailable")?;
    ensure!(
        matches!(state, "uploaded" | "processed"),
        "YouTube has not accepted this video"
    );
    Ok(Post {
        id: id.into(),
        url: format!("https://www.youtube.com/watch?v={id}"),
        processing: state == "uploaded",
    })
}
pub(crate) fn processing(http: &dyn Transport, t: &Secret, id: &str, d: &Draft) -> Result<Post> {
    ensure!(identifier(id), "invalid YouTube video id");
    let mut url = Url::parse("https://www.googleapis.com/youtube/v3/videos")?;
    url.query_pairs_mut()
        .append_pair("part", "snippet,status")
        .append_pair("id", id);
    let r = http.send(Method::GET, &url, Some(t), Headers::new(), vec![])?;
    r.success()?;
    let body = r.json()?;
    let item = &body["items"][0];
    ensure!(item["id"] == id, "confirmed video unavailable");
    post(item, d)
}
pub(crate) fn transfer(
    http: &dyn Transport,
    token: &Secret,
    url: &Url,
    m: &mut Media,
    d: &Draft,
    resume: bool,
) -> Result<Post> {
    let mut offset = 0;
    if resume {
        let headers = Headers::from([
            ("content-range".into(), format!("bytes */{}", m.bytes)),
            ("content-length".into(), "0".into()),
        ]);
        let r = http.send(Method::PUT, url, Some(token), headers, vec![])?;
        if matches!(r.status, 200 | 201) {
            return post(&r.json()?, d);
        }
        ensure!(
            r.status == 308,
            "original upload session unavailable (HTTP {}); check destination",
            r.status
        );
        offset = next_offset(&r, m.bytes)?;
    }
    while offset < m.bytes {
        m.file.seek(SeekFrom::Start(offset))?;
        let next = offset + (m.bytes - offset).min(CHUNK);
        let mut bytes = vec![0; (next - offset) as usize];
        m.file.read_exact(&mut bytes)?;
        let headers = Headers::from([
            ("content-type".into(), "video/mp4".into()),
            (
                "content-range".into(),
                format!("bytes {offset}-{}/{}", next - 1, m.bytes),
            ),
        ]);
        let r = http.send(Method::PUT, url, Some(token), headers, bytes)?;
        if matches!(r.status, 200 | 201) {
            ensure!(next == m.bytes, "premature upload completion");
            return post(&r.json()?, d);
        }
        ensure!(
            r.status == 308,
            "transfer interrupted (HTTP {}); recover original intent",
            r.status
        );
        let confirmed = next_offset(&r, m.bytes)?;
        ensure!(
            confirmed > offset && confirmed <= next,
            "invalid or stalled resumable acknowledgment"
        );
        offset = confirmed;
    }
    anyhow::bail!("awaiting official upload completion; recover original intent")
}
