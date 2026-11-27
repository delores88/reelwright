use crate::{
    Cancellation, Progress,
    disk::{Dir, regular},
    manifest::{Payload, allowed_url},
};
use anyhow::{Context, Result, bail, ensure};
use reqwest::{Client, ClientBuilder, StatusCode, Url, header};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    time::Duration,
};

pub(crate) type Notify<'a> = &'a (dyn Fn(Progress) + Sync);

pub(crate) fn client(file: &Payload, builder: ClientBuilder) -> Result<Client> {
    let mut hosts: HashSet<String> = file
        .redirect_hosts
        .iter()
        .map(|s| s.to_ascii_lowercase())
        .collect();
    for raw in &file.urls {
        let url = Url::parse(raw)?;
        hosts.insert(url.host_str().context("missing URL host")?.to_owned());
    }
    Ok(builder
        .https_only(true)
        .connect_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(3600))
        .redirect(reqwest::redirect::Policy::custom(move |attempt| {
            if attempt.previous().len() >= 8
                || !allowed_url(attempt.url())
                || !attempt.url().host_str().is_some_and(|h| hosts.contains(h))
            {
                attempt.error("undeclared redirect host or protocol")
            } else {
                attempt.follow()
            }
        }))
        .build()?)
}

pub(crate) fn digest(reader: &mut impl Read) -> Result<String> {
    let mut hasher = Sha256::new();
    std::io::copy(reader, &mut hasher)?;
    Ok(hex::encode(hasher.finalize()))
}

pub(crate) fn valid_for(file: &mut File, payload: &Payload, stop: &Cancellation) -> Result<bool> {
    stop.check()?;
    if file.metadata()?.len() != payload.size_bytes {
        return Ok(false);
    }
    file.rewind()?;
    let matches = digest(&mut stop.reader(&mut *file))? == payload.sha256;
    file.rewind()?;
    Ok(matches)
}

pub(crate) fn acquire(
    cache: &Dir,
    component: &str,
    payload: &Payload,
    builder: ClientBuilder,
    notify: Notify<'_>,
    stop: &Cancellation,
) -> Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let client = client(payload, builder)?;
        stop.run_until_cancelled(receive(cache, component, payload, &client, notify, stop))
            .await
    })
}

async fn receive(
    cache: &Dir,
    component: &str,
    payload: &Payload,
    client: &Client,
    notify: Notify<'_>,
    stop: &Cancellation,
) -> Result<()> {
    let mut file = regular(
        &cache.path().join(format!("{}.part", payload.sha256)),
        true,
        false,
        false,
    )?;
    notify(Progress::stage(component, "check_cache"));
    if valid_for(&mut file, payload, stop)? {
        notify(Progress::download(
            component,
            payload,
            0,
            payload.size_bytes,
            None,
        ));
        return Ok(());
    }
    if file.metadata()?.len() >= payload.size_bytes {
        file.set_len(0)?;
    }
    let mut failures = Vec::new();
    for (mirror, url) in payload.urls.iter().enumerate() {
        let requested = Url::parse(url)?;
        let host = requested.host_str().context("missing source host")?;
        if file.metadata()?.len() == payload.size_bytes {
            if valid_for(&mut file, payload, stop)? {
                file.sync_all()?;
                return Ok(());
            }
            file.set_len(0)?;
        }
        let mut offset = file.metadata()?.len();
        loop {
            stop.check()?;
            notify(Progress::download(
                component,
                payload,
                mirror,
                offset,
                Some(("request", host)),
            ));
            let result = transfer(
                &mut file, component, payload, client, url, mirror, offset, notify, stop,
            )
            .await;
            if let Err(error) = result {
                failures.push(format!("source {}: {error:#}", mirror + 1));
                break;
            }
            if valid_for(&mut file, payload, stop)? {
                file.sync_all()?;
                return Ok(());
            }
            failures.push(format!("source {}: SHA-256 mismatch", mirror + 1));
            file.set_len(0)?;
            if offset == 0 {
                break;
            }
            // The old prefix might have been damaged on disk or by another mirror.
            offset = 0;
        }
    }
    bail!("no verified source: {}", failures.join(" | "))
}

pub(crate) fn request(client: &Client, url: &str, offset: u64) -> reqwest::RequestBuilder {
    let mut req = client.get(url).header(header::ACCEPT_ENCODING, "identity");
    if offset > 0 {
        req = req.header(header::RANGE, format!("bytes={offset}-"));
    }
    req
}

async fn transfer(
    file: &mut File,
    component: &str,
    payload: &Payload,
    client: &Client,
    url: &str,
    mirror: usize,
    mut offset: u64,
    notify: Notify<'_>,
    stop: &Cancellation,
) -> Result<()> {
    let req = request(client, url, offset);
    let mut res = req
        .send()
        .await
        .map_err(reqwest::Error::without_url)
        .context("request failed")?;
    let host = res
        .url()
        .host_str()
        .context("missing response host")?
        .to_owned();
    let serving = Some(("response", host.as_str()));
    // On a range request a 200 response restarts at zero. Even a failed
    // HTTP response identifies its final host, but contributes no new bytes.
    let start = if res.status() == StatusCode::OK {
        0
    } else {
        offset
    };
    notify(Progress::download(
        component, payload, mirror, start, serving,
    ));
    match res.status() {
        StatusCode::OK => {
            file.set_len(0)?;
            offset = 0;
        }
        StatusCode::PARTIAL_CONTENT if offset > 0 => {
            let expected = format!(
                "bytes {}-{}/{}",
                offset,
                payload.size_bytes - 1,
                payload.size_bytes
            );
            ensure!(
                res.headers()
                    .get(header::CONTENT_RANGE)
                    .and_then(|v| v.to_str().ok())
                    == Some(&expected),
                "invalid Content-Range"
            );
        }
        status => bail!("HTTP {status}"),
    }
    let total = payload.size_bytes;
    ensure!(
        res.content_length().is_none_or(|n| n == total - offset),
        "invalid Content-Length"
    );
    ensure!(
        res.headers()
            .get(header::CONTENT_ENCODING)
            .is_none_or(|v| v == "identity"),
        "encoded response"
    );
    file.seek(SeekFrom::Start(offset))?;
    let mut received = offset;
    while let Some(chunk) = res.chunk().await.map_err(reqwest::Error::without_url)? {
        stop.check()?;
        ensure!(
            chunk.len() as u64 <= total - received,
            "download exceeds signed size"
        );
        file.write_all(&chunk)?;
        received += chunk.len() as u64;
        notify(Progress::download(
            component, payload, mirror, received, serving,
        ));
    }
    ensure!(
        received == total,
        "truncated response at {received}/{total}"
    );
    Ok(())
}
