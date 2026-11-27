//! Openverse indexes metadata. The origin's current record controls acquisition.
use super::{Asset, MAX_AUDIO, Metadata, OPENVERSE_NOTICE, label, link, store};
use crate::project::Project;
use anyhow::{Context, Result, ensure};
use reqwest::{
    StatusCode, Url,
    blocking::{Client, Response},
    redirect::Policy,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{io::Read, time::Duration};

const API: &str = "https://api.openverse.org/v1/audio/";
const COMMONS_API: &str = "https://commons.wikimedia.org/w/api.php";
const MAX_JSON: u64 = 1024 * 1024;

fn client() -> Result<Client> {
    Ok(Client::builder()
        .user_agent("Reelwright/0.2 (https://github.com/delores88/reelwright)")
        .https_only(true)
        .redirect(Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(90))
        .build()?)
}

fn fetch(client: &Client, url: Url) -> Result<Response> {
    let response = client
        .get(url)
        .send()
        .context("music provider unavailable")?;
    if response.status() == StatusCode::TOO_MANY_REQUESTS {
        let retry = response
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("as instructed by the provider");
        anyhow::bail!("music provider rate limit reached (Retry-After: {retry})");
    }
    ensure!(
        response.status().is_success(),
        "music provider returned {}",
        response.status()
    );
    Ok(response)
}

fn json_response(client: &Client, url: Url) -> Result<Value> {
    let mut bytes = Vec::new();
    fetch(client, url)?
        .take(MAX_JSON + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= MAX_JSON,
        "music provider metadata exceeds size limit"
    );
    Ok(serde_json::from_slice(&bytes)?)
}

fn https(value: &str, host: &str) -> Result<Url> {
    let url = link(value)?;
    ensure!(
        url.scheme() == "https" && url.host_str() == Some(host) && url.port().is_none(),
        "unexpected music host"
    );
    Ok(url)
}

fn source_page(value: &str) -> Result<(Url, String)> {
    let url = https(value, "commons.wikimedia.org")?;
    ensure!(url.path() == "/w/index.php", "unsupported Commons item URL");
    let id = url
        .query_pairs()
        .find(|(k, _)| k == "curid")
        .context("missing Commons page ID")?
        .1
        .into_owned();
    ensure!(
        !id.is_empty() && id.len() <= 16 && id.bytes().all(|c| c.is_ascii_digit()),
        "invalid Commons page ID"
    );
    Ok((
        Url::parse(&format!(
            "https://commons.wikimedia.org/w/index.php?curid={id}"
        ))?,
        id,
    ))
}

fn media_url(value: &str) -> Result<Url> {
    let url = https(value, "upload.wikimedia.org")?;
    ensure!(
        url.path().starts_with("/wikipedia/commons/"),
        "unexpected Commons media path"
    );
    Ok(url)
}

// Keep jurisdiction and version. Localized deed links may differ for the same license.
fn license_key(value: &str) -> Result<String> {
    let url = link(value)?;
    ensure!(
        url.host_str() == Some("creativecommons.org") && url.port().is_none(),
        "unexpected license issuer"
    );
    let key: Vec<_> = url
        .path_segments()
        .context("invalid license URL")?
        .filter(|s| !s.is_empty())
        .take_while(|s| *s != "deed" && !s.starts_with("deed."))
        .collect();
    match key.as_slice() {
        ["publicdomain", "zero", "1.0"] => {}
        ["licenses", "by", version, ..]
            if ["1.0", "2.0", "2.5", "3.0", "4.0"].contains(version) && key.len() <= 4 => {}
        _ => anyhow::bail!("license must permit commercial synchronization without share-alike"),
    }
    Ok(format!("https://creativecommons.org/{}/", key.join("/")))
}

#[derive(Serialize, Deserialize)]
struct Candidate {
    id: String,
    title: String,
    artist: String,
    source_url: String,
    preview_url: String,
    license: String,
    license_url: String,
    duration_ms: Option<u64>,
}

fn identifier(id: &str) -> Result<&str> {
    ensure!(
        id.len() == 36
            && id
                .bytes()
                .enumerate()
                .all(|(i, b)| if [8, 13, 18, 23].contains(&i) {
                    b == b'-'
                } else {
                    b.is_ascii_hexdigit()
                }),
        "expected an Openverse audio UUID"
    );
    Ok(id)
}

impl Candidate {
    fn read(row: &Value) -> Result<Self> {
        let field = |name: &str| {
            row[name]
                .as_str()
                .with_context(|| format!("missing {name} in music result"))
        };
        ensure!(
            field("source")? == "wikimedia_audio" && row["category"] != "pronunciation",
            "unsupported music source or category"
        );
        let license_url = license_key(field("license_url")?)?;
        let license = match field("license")? {
            "cc0" if license_url.contains("/zero/1.0/") => "CC0 1.0".into(),
            "by" if license_url.contains("/licenses/by/") => {
                let version = label(field("license_version")?, 3)?;
                ensure!(
                    license_url.contains(&format!("/by/{version}/")),
                    "inconsistent CC BY version"
                );
                format!("CC BY {version}")
            }
            _ => anyhow::bail!("unsupported music license"),
        };
        let media = media_url(field("url")?)?;
        ensure!(
            media
                .path()
                .rsplit('.')
                .next()
                .is_some_and(|e| ["ogg", "opus", "oga", "mp3", "wav", "flac", "m4a"]
                    .contains(&e.to_ascii_lowercase().as_str())),
            "unsupported music file"
        );
        Ok(Self {
            id: identifier(field("id")?)?.to_owned(),
            title: label(field("title")?, 512)?.to_owned(),
            artist: label(field("creator")?, 1024)?.to_owned(),
            license_url,
            license,
            source_url: source_page(field("foreign_landing_url")?)?.0.into(),
            preview_url: media.into(),
            duration_ms: row["duration"].as_u64(),
        })
    }

    fn confirm_source(&self, client: &Client) -> Result<(Metadata, Url)> {
        let (_, page) = source_page(&self.source_url)?;
        let url = Url::parse_with_params(
            COMMONS_API,
            &[
                ("action", "query"),
                ("format", "json"),
                ("pageids", page.as_str()),
                ("prop", "imageinfo"),
                ("iiprop", "url|extmetadata|mime|size"),
                ("iiextmetadatalanguage", "en"),
                ("iiextmetadatafilter", "LicenseUrl|Restrictions|Attribution"),
            ],
        )?;
        let response = json_response(client, url)?;
        let info = &response["query"]["pages"][&page]["imageinfo"][0];
        let origin = media_url(
            info["url"]
                .as_str()
                .context("recording unavailable from Commons")?,
        )?;
        let preview = media_url(&self.preview_url)?;
        ensure!(
            origin.path() == preview.path(),
            "source recording changed; inspect the source page"
        );
        let source = https(
            info["descriptionurl"]
                .as_str()
                .context("missing source page")?,
            "commons.wikimedia.org",
        )?;
        let metadata = &info["extmetadata"];
        let current = license_key(
            metadata["LicenseUrl"]["value"]
                .as_str()
                .context("source does not confirm the license")?,
        )?;
        ensure!(
            current == self.license_url,
            "source and search license differ; inspect the source page"
        );
        let mime = info["mime"].as_str().unwrap_or_default();
        ensure!(
            (mime.starts_with("audio/") || mime == "application/ogg")
                && info["size"].as_u64().is_some_and(|size| size <= MAX_AUDIO),
            "unsupported audio or recording exceeds 256 MiB"
        );
        ensure!(
            ["Restrictions", "Attribution"]
                .iter()
                .all(|key| metadata[key]["value"]
                    .as_str()
                    .unwrap_or_default()
                    .trim()
                    .is_empty()),
            "source specifies additional conditions or a custom credit; import manually with its attribution"
        );
        Ok((
            Metadata {
                provider: "openverse",
                title: self.title.clone(),
                artist: self.artist.clone(),
                source_url: Some(source.into()),
                license: self.license.clone(),
                license_url: Some(current),
                content_id_note: None,
            },
            origin,
        ))
    }
}

pub(super) fn search(query: &str, limit: u8) -> Result<Value> {
    let query = label(query, 200)?;
    ensure!((1..=20).contains(&limit), "choose 1 to 20 results");
    let url = Url::parse_with_params(
        API,
        &[
            ("q", query),
            ("source", "wikimedia_audio"),
            ("license", "by,cc0"),
            ("excluded_categories", "pronunciation"),
            ("page_size", &limit.to_string()),
        ],
    )?;
    let response = json_response(&client()?, url)?;
    let rows = response["results"]
        .as_array()
        .context("invalid Openverse search response")?;
    let results: Vec<_> = rows
        .iter()
        .filter_map(|r| Candidate::read(r).ok())
        .take(limit.into())
        .collect();
    Ok(
        json!({"ok":true,"provider":"openverse","provider_notice":OPENVERSE_NOTICE,"results":results}),
    )
}

pub(super) fn get(project: &mut Project, id: &str) -> Result<Asset> {
    let client = client()?;
    let url = Url::parse(&format!("{API}{}/", identifier(id)?))?;
    let item = Candidate::read(&json_response(&client, url)?)?;
    ensure!(
        item.id.eq_ignore_ascii_case(id),
        "provider returned a different recording"
    );
    let (metadata, url) = item.confirm_source(&client)?;
    let response = fetch(&client, url)?;
    ensure!(
        response.content_length().is_none_or(|len| len <= MAX_AUDIO),
        "recording exceeds 256 MiB"
    );
    store(project, metadata, response)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepted_results_preserve_the_actual_license_and_source() -> Result<()> {
        let mut row = json!({
            "id":"35a35338-4b6e-487c-972c-aef680d358ef","title":"Recording","creator":"Ensemble",
            "source":"wikimedia_audio","license":"by","license_version":"2.0",
            "license_url":"https://creativecommons.org/licenses/by/2.0/fr/deed.en/",
            "foreign_landing_url":"https://commons.wikimedia.org/w/index.php?curid=1",
            "url":"https://upload.wikimedia.org/wikipedia/commons/a/ab/Recording.ogg"
        });
        assert_eq!(
            Candidate::read(&row)?.license_url,
            "https://creativecommons.org/licenses/by/2.0/fr/"
        );
        row["license_url"] = json!("https://creativecommons.org/licenses/by-nc/2.0/");
        assert!(Candidate::read(&row).is_err());
        row["license_url"] = json!("https://creativecommons.org/licenses/by/2.0/");
        row["url"] = json!("https://127.0.0.1/Recording.ogg");
        assert!(Candidate::read(&row).is_err());
        Ok(())
    }
}
