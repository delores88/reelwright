mod intent;
use super::*;
use crate::transport::{Headers, Reply};
use reqwest::Method;
use std::{
    collections::{BTreeMap, VecDeque},
    fs,
    sync::{Arc, Mutex},
};
use url::Url;

#[derive(Clone, Default)]
struct FakeVault(
    Arc<Mutex<BTreeMap<String, String>>>,
    Arc<Mutex<Option<String>>>,
);
impl Vault for FakeVault {
    fn linkedin_client_secret(&self, client_id: &str) -> Result<Option<Secret>> {
        if client_id == "fixture-linkedin-client" {
            return Ok(Some(Secret::from_native_oauth("fixture-linkedin-parameter".into())?));
        }
        Ok(None)
    }
    fn instagram_client_secret(&self, app_id: &str) -> Result<Option<Secret>> {
        if app_id == IG_APP {
            return Ok(Some(Secret::from_native_oauth(IG_SECRET.into())?));
        }
        Ok(None)
    }
    fn youtube_client_secret(&self, client_id: &str) -> Result<Option<Secret>> {
        if client_id == "fixture-client" {
            return Ok(Some(Secret::from_native_oauth("fixture-google-parameter".into())?));
        }
        Ok(None)
    }
    fn get(&self, k: &str) -> Result<Option<Secret>> {
        self.0
            .lock()
            .unwrap()
            .get(k)
            .cloned()
            .map(Secret::from_native_oauth)
            .transpose()
    }
    fn put(&self, k: &str, v: &Secret) -> Result<()> {
        self.0.lock().unwrap().insert(k.into(), v.0.to_string());
        Ok(())
    }
    fn remove(&self, k: &str) -> Result<()> {
        ensure!(
            self.1.lock().unwrap().as_deref() != Some(k),
            "fixture vault removal interrupted"
        );
        self.0.lock().unwrap().remove(k);
        Ok(())
    }
}
type Step = (Method, &'static str, bool, Option<Reply>);
#[derive(Clone, Default)]
struct Wire {
    queue: Arc<Mutex<VecDeque<Step>>>,
    calls: Arc<Mutex<Vec<(String, Headers, Vec<u8>)>>>,
}
impl Wire {
    fn step(
        &self,
        method: Method,
        path: &'static str,
        bearer: bool,
        status: u16,
        headers: &[(&str, &str)],
        body: Value,
    ) {
        let r = Reply {
            status,
            headers: headers
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            body: serde_json::to_vec(&body).unwrap(),
        };
        self.queue
            .lock()
            .unwrap()
            .push_back((method, path, bearer, Some(r)));
    }
}
impl Transport for Wire {
    fn send(
        &self,
        method: Method,
        url: &Url,
        t: Option<&Secret>,
        h: Headers,
        bytes: Vec<u8>,
    ) -> Result<Reply> {
        let (verb, path, bearer, result) = self
            .queue
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected outbound operation");
        assert_eq!(verb, method);
        assert_eq!(url.path(), path);
        assert_eq!(bearer, t.is_some());
        if let Some(secret) = t {
            assert_eq!(secret.0.as_str(), "dummy-test-bearer");
        }
        self.calls.lock().unwrap().push((url.to_string(), h, bytes));
        result.context("fixture transport lost reply")
    }
}
struct Fixture {
    _tmp: tempfile::TempDir,
    state: PathBuf,
    film: PathBuf,
    host: Host,
    wire: Wire,
    vault: FakeVault,
    account: Account,
    draft: Draft,
    video: Vec<u8>,
}
impl Fixture {
    fn new(platform: Platform) -> Result<Self> {
        let tmp = tempfile::tempdir()?;
        let film = tmp.path().join("film");
        fs::create_dir_all(film.join("out"))?;
        let mut video = b"\0\0\0\x18ftypisom".to_vec();
        video.extend((0..900).map(|v| (v % 251) as u8));
        let video_name = if platform == Platform::Linkedin {
            video.resize(75_000, 0);
            format!("linkedin-{}.mp4", hex::encode(Sha256::digest(&video)))
        } else if platform == Platform::Instagram {
            format!("instagram-{}.mp4", hex::encode(Sha256::digest(&video)))
        } else {
            "film.mp4".into()
        };
        fs::write(film.join("out").join(&video_name), &video)?;
        let state = tmp.path().join("host");
        let vault = FakeVault::default();
        let wire = Wire::default();
        let host = Host::with(&state, Box::new(vault.clone()), Box::new(wire.clone()))?;
        let (kind, scopes, visibility, youtube) = if platform == Platform::Youtube {
            (
                AccountKind::Channel,
                vec![
                    "https://www.googleapis.com/auth/youtube.upload".into(),
                    "https://www.googleapis.com/auth/youtube.readonly".into(),
                ],
                Visibility::Private,
                Some(YoutubeChoices {
                    made_for_kids: false,
                    contains_synthetic_media: true,
                    notify_subscribers: false,
                }),
            )
        } else if platform == Platform::Instagram {
            (
                AccountKind::Creator,
                oauth::INSTAGRAM.iter().map(|s| s.to_string()).collect(),
                Visibility::Public,
                None,
            )
        } else {
            (
                AccountKind::Member,
                vec!["w_member_social".into(), "openid".into(), "profile".into()],
                Visibility::Connections,
                None,
            )
        };
        let account = Account {
            platform,
            id: if platform == Platform::Instagram { IG_USER.into() } else { "fixture_owner".into() },
            display: "Local fixture".into(),
            kind,
            application_approved: true,
            scopes,
            grant_expires_unix: now() + 3600,
            price_usd_micros: None,
        };
        host.save_connection(&account)?;
        vault.put(
            &grant_key(platform, &account.id, "access")?,
            &Secret::from_native_oauth("dummy-test-bearer".into())?,
        )?;
        let draft = Draft {
            platform,
            account: account.id.clone(),
            video: video_name,
            title: "Lamp".into(),
            caption: "A local film.".into(),
            visibility,
            youtube,
        };
        Ok(Self {
            _tmp: tmp,
            state,
            film,
            host,
            wire,
            vault,
            account,
            draft,
            video,
        })
    }
    fn reopen(&mut self) -> Result<()> {
        self.host = Host::with(
            &self.state,
            Box::new(self.vault.clone()),
            Box::new(self.wire.clone()),
        )?;
        Ok(())
    }
    fn identity(&self) {
        match self.account.platform {
            Platform::Youtube => self.wire.step(
                Method::GET,
                "/youtube/v3/channels",
                true,
                200,
                &[],
                json!({"items":[{"id":self.account.id}]}),
            ),
            Platform::Linkedin => self.wire.step(
                Method::GET,
                "/v2/userinfo",
                true,
                200,
                &[],
                json!({"sub":self.account.id}),
            ),
            Platform::Instagram => self.wire.step(
                Method::GET,
                "/v27.0/me",
                true,
                200,
                &[],
                json!({"user_id":self.account.id,"username":"fixture.studio","account_type":"MEDIA_CREATOR"}),
            ),
            _ => unreachable!(),
        }
    }
}
const UP: &str = "/upload/youtube/v3/videos";
const IG_APP: &str = "100000000000001";
const IG_SECRET: &str = "fixture-instagram-parameter";
const IG_USER: &str = "17800000000000001";
#[test]
fn youtube_click_recovery_and_receipt() -> Result<()> {
    let mut f = Fixture::new(Platform::Youtube)?;
    let ticket = f.host.review(&f.film, f.draft.clone(), &f.account)?;
    assert!(f.wire.calls.lock().unwrap().is_empty());
    println!(
        "review card bound to destination, video SHA, visibility, audience and disclosure; zero requests before click"
    );
    f.identity();
    f.wire.step(
        Method::POST,
        UP,
        true,
        200,
        &[(
            "location",
            "https://www.googleapis.com/upload/youtube/v3/videos?upload_id=dummy-private-session",
        )],
        Value::Null,
    );
    f.wire
        .queue
        .lock()
        .unwrap()
        .push_back((Method::PUT, UP, true, None));
    assert!(f.host.on_publish_click(&ticket, &f.account).is_err());
    {
        let calls = f.wire.calls.lock().unwrap();
        assert_eq!(calls[2].2, f.video);
        assert!(calls[1].0.contains("notifySubscribers=false"));
        let init: Value = serde_json::from_slice(&calls[1].2)?;
        assert_eq!(
            init["status"],
            json!({"privacyStatus":"private","selfDeclaredMadeForKids":false,"containsSyntheticMedia":true})
        );
    }
    assert!(f.host.on_publish_click(&ticket, &f.account).is_err());
    let another = f.host.review(&f.film, f.draft.clone(), &f.account)?;
    assert!(f.host.on_publish_click(&another, &f.account).is_err());
    assert!(!f.film.join("publishing/receipts").exists());
    f.reopen()?;
    // After a restart the records alone name the open delivery (S10 review):
    // its intent, phase, platform, approved title and film folder. A new
    // review of the same film is still refused while it is unresolved.
    let calls_before = f.wire.calls.lock().unwrap().len();
    let open = f.host.history(&f.account)?;
    assert_eq!(open.len(), 1);
    assert_eq!(
        (&open[0]["id"], &open[0]["status"], &open[0]["platform"], &open[0]["title"]),
        (&json!(ticket.id()), &json!("resumable"), &json!("youtube"), &json!("Lamp"))
    );
    assert_eq!(
        Path::new(open[0]["film"].as_str().unwrap()),
        f.film.canonicalize()?.as_path()
    );
    let after_restart = f.host.review(&f.film, f.draft.clone(), &f.account)?;
    assert!(f.host.on_publish_click(&after_restart, &f.account).is_err());
    assert_eq!(f.wire.calls.lock().unwrap().len(), calls_before);
    f.identity();
    f.wire.step(
        Method::PUT,
        UP,
        true,
        308,
        &[("range", "bytes=0-127")],
        Value::Null,
    );
    let resource = json!({"id":"fixture_video","snippet":{"channelId":f.account.id},"status":{"privacyStatus":"private","uploadStatus":"uploaded"}});
    f.wire
        .step(Method::PUT, UP, true, 201, &[], resource.clone());
    assert_eq!(
        f.host.recover(&ticket.id, &f.account)?["status"],
        "processing"
    );
    assert_eq!(f.wire.calls.lock().unwrap()[5].2, f.video[128..]);
    assert_eq!(
        f.wire.calls.lock().unwrap()[4].1["content-range"],
        format!("bytes */{}", f.video.len())
    );
    assert!(!f.film.join("publishing/receipts").exists());
    let mut done = resource;
    fs::rename(
        f.film.join("out/film.mp4"),
        f.film.join("archived-film.mp4"),
    )?;
    done["status"]["uploadStatus"] = json!("processed");
    f.wire.step(
        Method::GET,
        "/youtube/v3/videos",
        true,
        200,
        &[],
        json!({"items":[done]}),
    );
    let receipt = f.host.recover(&ticket.id, &f.account)?;
    println!(
        "Confirmed YouTube processing from the existing remote ID after archiving the local MP4"
    );
    assert_eq!(receipt["status"], "published");
    assert_eq!(receipt["visibility"], "private");
    let path = f
        .film
        .join("publishing/receipts")
        .join(format!("{}.json", ticket.id));
    assert_eq!(serde_json::from_slice::<Value>(&fs::read(&path)?)?, receipt);
    assert_eq!(f.host.recover(&ticket.id, &f.account)?, receipt);
    assert!(f.wire.queue.lock().unwrap().is_empty());
    let history = serde_json::to_string(&f.host.history(&f.account)?)?;
    assert!(!history.contains("dummy-test-bearer") && !history.contains("dummy-private-session"));
    assert!(f.vault.get(&ticket.id)?.is_none());
    println!(
        "YouTube fixture: one initiation, lost chunk reply, reopened SQLite, probed original session, resumed from byte 128, confirmed processing, one Library receipt, zero duplicate dispatches"
    );
    Ok(())
}
#[test]
fn linkedin_refuses_undersized_or_replaced_variants_before_dispatch() -> Result<()> {
    let f = Fixture::new(Platform::Linkedin)?;
    let path = f.film.join("out").join(&f.draft.video);
    let mut replacement = f.video.clone();
    replacement[20] ^= 1;
    fs::write(&path, &replacement)?;
    let reason = f.host.review(&f.film, f.draft.clone(), &f.account).err().unwrap();
    assert!(reason.to_string().contains("has changed"), "{reason}");

    let small = &replacement[..74_999];
    let mut draft = f.draft.clone();
    draft.video = format!("linkedin-{}.mp4", hex::encode(Sha256::digest(small)));
    fs::write(f.film.join("out").join(&draft.video), small)?;
    let reason = f.host.review(&f.film, draft, &f.account).err().unwrap();
    assert!(reason.to_string().contains("Reelwright prepares LinkedIn videos from 75 KB to 500 MB"), "{reason}");
    assert!(check_linkedin_duration(2.999).is_err());
    assert!(check_linkedin_duration(3.0).is_ok());
    assert!(check_linkedin_duration(900.0).is_ok());
    assert!(check_linkedin_duration(900.001).is_err());
    assert!(f.wire.calls.lock().unwrap().is_empty());
    Ok(())
}

#[derive(PartialEq)]
enum LinkedInResult {
    Published,
    LostPostReply,
    ProcessingFailed,
}
fn linkedin_flow(result: LinkedInResult) -> Result<()> {
    let mut f = Fixture::new(Platform::Linkedin)?;
    f.draft.caption = r"Cut (2): @[crew] | {#film} <demo> \ *_~".into();
    let ticket = f.host.review(&f.film, f.draft.clone(), &f.account)?;
    let video = "urn:li:video:local";
    let owner = "urn:li:person:fixture_owner";
    f.identity();
    f.wire.step(Method::POST,"/rest/videos",true,200,&[],json!({"value":{"video":video,"uploadToken":"","uploadInstructions":[
        {"firstByte":0,"lastByte":63,"uploadUrl":"https://www.linkedin.com/dms-uploads/part-one"},
        {"firstByte":64,"lastByte":f.video.len()-1,"uploadUrl":"https://www.linkedin.com/dms-uploads/part-two"}]}}));
    for (url, tag) in [
        ("/dms-uploads/part-one", "part-one"),
        ("/dms-uploads/part-two", "part-two"),
    ] {
        f.wire
            .step(Method::PUT, url, false, 200, &[("etag", tag)], Value::Null);
    }
    f.wire
        .step(Method::POST, "/rest/videos", true, 200, &[], json!({}));
    f.wire.step(
        Method::GET,
        "/rest/videos",
        true,
        200,
        &[],
        json!({"results":{(video):{"id":video,"owner":owner,"status":"PROCESSING"}},"statuses":{},"errors":{}}),
    );
    assert_eq!(
        f.host.on_publish_click(&ticket, &f.account)?["status"],
        "processing"
    );
    assert_eq!(f.wire.calls.lock().unwrap()[2].2, f.video[..64]);
    {
        let calls = f.wire.calls.lock().unwrap();
        let (url, h, _) = calls.last().unwrap();
        assert_eq!(url, "https://api.linkedin.com/rest/videos?ids=List(urn%3Ali%3Avideo%3Alocal)");
        assert_eq!(h["x-restli-method"], "BATCH_GET");
    }
    f.reopen()?;
    let calls_before = f.wire.calls.lock().unwrap().len();
    let (original_draft, original_receipt): (String, String) = f.host.db.query_row(
        "SELECT draft,receipt FROM intents WHERE id=?1",
        [&ticket.id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let mut revised: Value = serde_json::from_str(&original_draft)?;
    revised["caption"] = json!("caption revised after approval");
    f.host.db.execute(
        "UPDATE intents SET draft=?1 WHERE id=?2",
        params![revised.to_string(), ticket.id],
    )?;
    assert!(f.host.recover(&ticket.id, &f.account).is_err());
    f.host.db.execute(
        "UPDATE intents SET draft=?1,receipt=?2 WHERE id=?3",
        params![
            original_draft,
            r#"{"video":"urn:li:video:other"}"#,
            ticket.id
        ],
    )?;
    assert!(f.host.recover(&ticket.id, &f.account).is_err());
    f.host.db.execute(
        "UPDATE intents SET receipt=?1 WHERE id=?2",
        params![original_receipt, ticket.id],
    )?;
    let mut replacement = f.video.clone();
    replacement[20] ^= 1;
    fs::write(f.film.join("out").join(&f.draft.video), replacement)?;
    assert!(f.host.recover(&ticket.id, &f.account).is_err());
    fs::write(f.film.join("out").join(&f.draft.video), &f.video)?;
    assert_eq!(f.wire.calls.lock().unwrap().len(), calls_before);
    if result == LinkedInResult::Published {
        let available = json!({"id":video,"owner":owner,"status":"AVAILABLE"});
        for batch in [
            json!({"results":{},"statuses":{},"errors":{}}),
            json!({"results":{(video):available},"statuses":{(video):403},"errors":{}}),
            json!({"results":{(video):available},"errors":{(video):{"status":404}}}),
            json!({"results":{(video):{"id":video,"owner":"urn:li:person:other","status":"PROCESSING_FAILED"}}}),
        ] {
            f.identity();
            f.wire.step(Method::GET, "/rest/videos", true, 200, &[], batch);
            assert!(f.host.recover(&ticket.id, &f.account).is_err());
            assert_eq!(f.host.history(&f.account)?[0]["status"], "linkedin_processing");
        }
    }
    f.identity();
    let status = if result == LinkedInResult::ProcessingFailed { "PROCESSING_FAILED" } else { "AVAILABLE" };
    f.wire.step(
        Method::GET,
        "/rest/videos",
        true,
        200,
        &[],
        json!({"results":{(video):{"id":video,"owner":owner,"status":status}},"statuses":{(video):200},"errors":{}}),
    );
    if result == LinkedInResult::ProcessingFailed {
        let error = f.host.recover(&ticket.id, &f.account).unwrap_err();
        assert!(error.to_string().contains("LinkedIn could not process this video"));
        f.reopen()?;
        assert_eq!(f.host.history(&f.account)?[0]["status"], "closed_absent");
        assert!(!f.film.join("publishing/receipts").exists());
    } else if result == LinkedInResult::LostPostReply {
        f.wire
            .queue
            .lock()
            .unwrap()
            .push_back((Method::POST, "/rest/posts", true, None));
        assert!(f.host.recover(&ticket.id, &f.account).is_err());
        f.reopen()?;
        assert!(f.host.recover(&ticket.id, &f.account).is_err());
        assert!(f.host.on_publish_click(&ticket, &f.account).is_err());
        assert_eq!(f.host.history(&f.account)?[0]["status"], "unknown");
        let calls_before = f.wire.calls.lock().unwrap().len();
        f.host.db.execute(
            "UPDATE intents SET status='linkedin_processing',receipt=?1 WHERE id=?2",
            params![original_receipt, ticket.id],
        )?;
        assert!(f.host.recover(&ticket.id, &f.account).is_err());
        f.host.db.execute(
            "UPDATE intents SET status='unknown',receipt=NULL WHERE id=?1",
            [&ticket.id],
        )?;
        f.host.reconcile_after_destination_check(
            &ticket.id,
            &f.account,
            ObservedDelivery::Present,
        )?;
        f.reopen()?;
        let retry = f.host.review(&f.film, f.draft.clone(), &f.account)?;
        assert!(f.host.on_publish_click(&retry, &f.account).is_err());
        assert_eq!(f.host.history(&f.account)?[0]["status"], "closed_present");
        assert_eq!(f.wire.calls.lock().unwrap().len(), calls_before);
        assert!(!f.film.join("publishing/receipts").exists());
        println!(
            "LinkedIn lost post response: unknown survived reopen; second dispatch refused; no Library receipt"
        );
    } else {
        f.wire.step(
            Method::POST,
            "/rest/posts",
            true,
            201,
            &[("x-restli-id", "urn:li:share:123")],
            Value::Null,
        );
        let receipt = f.host.recover(&ticket.id, &f.account)?;
        assert_eq!(receipt["post_id"], "urn:li:share:123");
        let calls = f.wire.calls.lock().unwrap();
        let post: Value = serde_json::from_slice(&calls.last().unwrap().2)?;
        assert_eq!(
            post["commentary"],
            r"Cut \(2\): \@\[crew\] \| \{\#film\} \<demo\> \\ \*\_\~"
        );
        assert_eq!(post["visibility"], "CONNECTIONS");
        assert_eq!(post["author"], owner);
        println!(
            "LinkedIn fixture: verified member, two signed media PUTs without a bearer, ordered finalization, wait for AVAILABLE, single post ID confirmed"
        );
    }
    assert!(f.wire.queue.lock().unwrap().is_empty());
    Ok(())
}
#[test]
fn linkedin_member_and_unknown_delivery() -> Result<()> {
    linkedin_flow(LinkedInResult::Published)?;
    linkedin_flow(LinkedInResult::LostPostReply)?;
    linkedin_flow(LinkedInResult::ProcessingFailed)
}
#[test]
fn linkedin_native_grant_uses_returned_lifetime_and_requires_reconnect_before_upload() -> Result<()> {
    let f = Fixture::new(Platform::Linkedin)?;
    let auth = oauth::Authorization::begin(Platform::Linkedin, "fixture-client", 37111)?;
    let state = auth.authorization_url().query_pairs()
        .find(|(key, _)| key == "state").unwrap().1.into_owned();
    let mut callback = Url::parse("http://127.0.0.1:37111/")?;
    callback.query_pairs_mut().append_pair("state", &state).append_pair("code", &Uuid::new_v4().to_string());
    // The native PKCE response only promises these two fields.
    f.wire.step(
        Method::POST, "/oauth/v2/accessToken", false, 200, &[],
        json!({"access_token": "dummy-test-bearer", "expires_in": 600}),
    );
    f.identity();
    let before = now();
    let member = f.host.finish_connect(auth, &callback, true)?;
    assert!((before + 600..=now() + 600).contains(&member.grant_expires_unix));
    assert!(f.host.refresh_grant(&member).is_err());
    assert_eq!(member.api_availability(member.grant_expires_unix - 901), "available");
    for remaining in [900, 1, 0, -1] {
        assert_eq!(member.api_availability(member.grant_expires_unix - remaining), "reconnect_required");
    }
    let ticket = f.host.review(&f.film, f.draft.clone(), &member)?;
    let refused = f.host.on_publish_click(&ticket, &member).unwrap_err();
    assert!(refused.to_string().contains("Reconnect LinkedIn"));
    assert!(f.host.history(&member)?.is_empty());
    assert_eq!(f.wire.calls.lock().unwrap().len(), 2);
    Ok(())
}

#[test]
fn linkedin_local_authorization_binds_the_callback_secret_and_member() -> Result<()> {
    const CLIENT: &str = "fixture-linkedin-client";
    const CALLBACK: &str = "http://localhost:47613/";
    fn start(client: &str) -> Result<(oauth::Authorization, Url)> {
        let auth = oauth::Authorization::begin_linkedin_local(client)?;
        let state = auth.authorization_url().query_pairs()
            .find(|(key, _)| key == "state").unwrap().1.into_owned();
        assert!(!state.is_empty());
        let mut reply = auth.callback_url().clone();
        reply.query_pairs_mut().append_pair("state", &state).append_pair("code", "fixture-code");
        Ok((auth, reply))
    }

    let f = Fixture::new(Platform::Linkedin)?;
    let (auth, mut wrong_host) = start(CLIENT)?;
    wrong_host.set_host(Some("127.0.0.1"))?;
    assert!(f.host.finish_connect(auth, &wrong_host, true).is_err());
    let (auth, mut wrong_state) = start(CLIENT)?;
    wrong_state.set_query(Some("code=fixture-code&state=wrong"));
    assert!(f.host.finish_connect(auth, &wrong_state, true).is_err());
    let (auth, reply) = start("different-registration")?;
    assert!(f.host.finish_connect(auth, &reply, true).is_err());
    assert!(f.wire.calls.lock().unwrap().is_empty());

    let (auth, reply) = start(CLIENT)?;
    f.wire.step(Method::POST, "/oauth/v2/accessToken", false, 401, &[],
        json!({"error":"invalid_client", "error_description":"fixture-private-description"}));
    let declined = f.host.finish_connect(auth, &reply, true).unwrap_err().to_string();
    assert_eq!(declined, "LinkedIn token endpoint returned HTTP 401 (invalid_client)");

    let (auth, reply) = start(CLIENT)?;
    {
        let browser = auth.authorization_url();
        assert_eq!(browser.origin().ascii_serialization(), "https://www.linkedin.com");
        assert_eq!(browser.path(), "/oauth/v2/authorization");
        let query: BTreeMap<_, _> = browser.query_pairs().collect();
        assert_eq!(query.len(), 5);
        assert_eq!(query["redirect_uri"], CALLBACK);
        assert_eq!(query["response_type"], "code");
        assert_eq!(query["scope"], "openid profile w_member_social");
        assert_eq!(query["client_id"], CLIENT);
        assert!(query.contains_key("state"));
    }
    f.wire.step(Method::POST, "/oauth/v2/accessToken", false, 200, &[],
        json!({"access_token":"dummy-test-bearer", "expires_in":3600}));
    f.wire.step(Method::GET, "/v2/userinfo", true, 200, &[],
        json!({"sub":"verified-member", "name":"Fixture Member"}));
    let before = now();
    let member = f.host.finish_connect(auth, &reply, true)?;
    assert_eq!(member.id, "verified-member");
    assert_eq!(member.display, "Fixture Member");
    assert_eq!(member.kind, AccountKind::Member);
    assert!((before + 3600..=now() + 3600).contains(&member.grant_expires_unix));
    let metadata = serde_json::to_string(&f.host.accounts()?)?;
    assert!(metadata.contains("verified-member"));
    assert!(!metadata.contains("fixture-linkedin-parameter") && !metadata.contains("dummy-test-bearer"));

    let calls = f.wire.calls.lock().unwrap();
    assert_eq!(calls.len(), 3);
    assert_eq!(calls[1].0, "https://www.linkedin.com/oauth/v2/accessToken");
    let form: BTreeMap<_, _> = url::form_urlencoded::parse(&calls[1].2).collect();
    assert_eq!(form.len(), 5);
    assert_eq!(form["grant_type"], "authorization_code");
    assert_eq!(form["client_id"], CLIENT);
    assert_eq!(form["redirect_uri"], CALLBACK);
    assert!(form["code"] == "fixture-code" && form["client_secret"] == "fixture-linkedin-parameter");
    assert_eq!(calls[2].0, "https://api.linkedin.com/v2/userinfo");
    assert!(calls[2].2.is_empty());
    Ok(())
}

#[test]
fn google_exchange_diagnostics_do_not_echo_provider_data() -> Result<()> {
    for (response, expected) in [
        (
            json!({"error":"invalid_request","error_description":"client_secret is missing."}),
            "Google token endpoint returned HTTP 400: client_secret is missing",
        ),
        (
            json!({"error":"invalid_grant","error_description":"fixture-private-data"}),
            "Google token endpoint returned HTTP 400: invalid_grant",
        ),
        (
            json!({"error":"fixture-private-data","error_description":"client_secret is missing: fixture-private-data"}),
            "Google token endpoint returned HTTP 400",
        ),
    ] {
        let f = Fixture::new(Platform::Youtube)?;
        let auth = oauth::Authorization::begin(Platform::Youtube, "fixture-client", 37111)?;
        let state = auth
            .authorization_url()
            .query_pairs()
            .find(|(k, _)| k == "state")
            .unwrap()
            .1
            .into_owned();
        let mut callback = Url::parse("http://127.0.0.1:37111/")?;
        callback
            .query_pairs_mut()
            .append_pair("state", &state)
            .append_pair("code", "dummy-callback");
        f.wire
            .step(Method::POST, "/token", false, 400, &[], response);
        let error = f
            .host
            .finish_connect(auth, &callback, true)
            .unwrap_err()
            .to_string();
        assert_eq!(error, expected);
        assert_eq!(f.wire.calls.lock().unwrap().len(), 1);
    }
    Ok(())
}

#[test]
fn native_pkce_binding_and_redacted_account() -> Result<()> {
    let f = Fixture::new(Platform::Youtube)?;
    let auth = oauth::Authorization::begin(Platform::Youtube, "fixture-client", 37111)?;
    let state = auth
        .authorization_url()
        .query_pairs()
        .find(|(k, _)| k == "state")
        .unwrap()
        .1
        .into_owned();
    let challenge = auth
        .authorization_url()
        .query_pairs()
        .find(|(k, _)| k == "code_challenge")
        .unwrap()
        .1
        .into_owned();
    let mut callback = Url::parse("http://127.0.0.1:37111/")?;
    callback
        .query_pairs_mut()
        .append_pair("code", "dummy-callback")
        .append_pair("state", &state);
    f.wire.step(Method::POST,"/token",false,200,&[],json!({"token_type":"Bearer","access_token":"dummy-test-bearer","refresh_token":"dummy-refresh","expires_in":120}));
    f.wire.step(
        Method::GET,
        "/youtube/v3/channels",
        true,
        200,
        &[],
        json!({"items":[{"id":"fixture_owner","snippet":{"title":"Fixture channel"}}]}),
    );
    assert!(!auth.authorization_url().query_pairs().any(|(key, _)| key == "client_secret"));
    let a = f.host.finish_connect(auth, &callback, true)?;
    {
        use base64::Engine;
        let calls = f.wire.calls.lock().unwrap();
        let verifier = url::form_urlencoded::parse(&calls[0].2)
            .find(|(k, _)| k == "code_verifier")
            .unwrap()
            .1;
        assert_eq!(
            base64::engine::general_purpose::URL_SAFE_NO_PAD
                .encode(Sha256::digest(verifier.as_bytes())),
            challenge
        );
    }
    assert_eq!(a.id, "fixture_owner");
    assert!(!serde_json::to_string(&f.host.accounts()?)?.contains("dummy-test-bearer"));
    f.wire.step(
        Method::POST,
        "/token",
        false,
        200,
        &[],
        json!({"token_type":"Bearer","access_token":"dummy-test-bearer","expires_in":600}),
    );
    f.identity();
    let updated = f.host.refresh_youtube(&a)?;
    assert!(updated.grant_expires_unix > a.grant_expires_unix);
    {
        let calls = f.wire.calls.lock().unwrap();
        let mut token_requests = 0;
        for (url, _, body) in calls.iter() {
            let credential = url::form_urlencoded::parse(body).find(|(key, _)| key == "client_secret");
            if url == "https://oauth2.googleapis.com/token" {
                token_requests += 1;
                assert!(credential.is_some_and(|(_, value)| value == "fixture-google-parameter"));
            } else {
                assert!(credential.is_none());
            }
        }
        assert_eq!(token_requests, 2);
    }
    assert!(!serde_json::to_string(&updated)?.contains("fixture-google-parameter"));
    f.host.disconnect(&updated)?;
    assert!(f.host.accounts()?.is_empty());
    assert!(f.vault.0.lock().unwrap().is_empty());
    println!(
        "native PKCE fixture: matched S256 challenge, verified provider identity before fake-vault storage, refreshed, disconnected; account output contained no token"
    );
    Ok(())
}
#[test]
fn protective_refusals_and_export() -> Result<()> {
    let f = Fixture::new(Platform::Youtube)?;
    let t = f.host.review(&f.film, f.draft.clone(), &f.account)?;
    let mut other = f.account.clone();
    other.id = "different".into();
    assert!(f.host.on_publish_click(&t, &other).is_err());
    fs::write(
        f.film.join("out/film.mp4"),
        [f.video.clone(), vec![1]].concat(),
    )?;
    assert!(f.host.on_publish_click(&t, &f.account).is_err());
    fs::write(f.film.join("out/film.mp4"), &f.video)?;
    for path in [
        "../private.mp4",
        "C:/outside.mp4",
        "nested/film.mp4",
        "clip:ads.mp4",
        "CON.mp4",
    ] {
        let mut d = f.draft.clone();
        d.video = path.into();
        assert!(preview(&f.film, &d).is_err());
    }
    let mut no_choices = f.draft.clone();
    no_choices.youtube = None;
    assert!(preview(&f.film, &no_choices).is_err());
    let mut revoked = f.account.clone();
    revoked.application_approved = false;
    f.host.save_connection(&revoked)?;
    assert!(f.host.on_publish_click(&t, &f.account).is_err());
    for url in [
        "https://example.org/upload/youtube/v3/videos?upload_id=x",
        "http://www.googleapis.com/upload/youtube/v3/videos?upload_id=x",
        "https://user@www.googleapis.com/upload/youtube/v3/videos?upload_id=x",
    ] {
        assert!(youtube::upload_url(url).is_err());
    }
    for platform in [
        Platform::X,
        Platform::Tiktok,
        Platform::Instagram,
        Platform::Facebook,
        Platform::Vimeo,
    ] {
        let mut a = f.account.clone();
        a.platform = platform;
        a.kind = AccountKind::Personal;
        a.price_usd_micros = Some(15000);
        let mut d = f.draft.clone();
        d.platform = platform;
        d.youtube = None;
        // Instagram refuses this card earlier: a private caption on an unprepared file.
        let Ok(t) = f.host.review(&f.film, d, &a) else {
            assert_eq!(platform, Platform::Instagram);
            continue;
        };
        assert!(f.host.on_publish_click(&t, &a).is_err());
    }
    assert!(f.wire.calls.lock().unwrap().is_empty());
    let export = manual_export(&f.film, &f.draft)?;
    let dir = f.film.join(export["directory"].as_str().unwrap());
    assert_eq!(fs::read(dir.join("video.mp4"))?, f.video);
    assert_eq!(
        fs::read_to_string(dir.join("caption.txt"))?,
        "Lamp\n\nA local film."
    );
    assert!(!f.film.join("publishing/receipts").exists());
    let auth = oauth::Authorization::begin(Platform::Youtube, "fixture-client", 37111)?;
    assert!(
        auth.authorization_url()
            .as_str()
            .contains("code_challenge_method=S256")
    );
    assert!(
        f.host
            .finish_connect(
                auth,
                &Url::parse("http://127.0.0.1:37111/?code=dummy&state=wrong")?,
                true
            )
            .is_err()
    );
    assert!(f.wire.calls.lock().unwrap().is_empty());
    println!(
        "refused changed media, destination, revoked grant, missing choices, out-of-project files, off-domain upload URI, five unavailable/paid routes and bad OAuth state; zero transport calls. Manual export matched video and caption."
    );
    Ok(())
}

#[test]
fn instagram_token_exchange_sends_the_secret_and_never_reports_it() -> Result<()> {
    const CALLBACK: &str = "http://localhost:47614/";
    fn start() -> Result<(oauth::Authorization, Url)> {
        let auth = oauth::Authorization::begin_instagram_local(IG_APP)?;
        let state = auth.authorization_url().query_pairs()
            .find(|(key, _)| key == "state").unwrap().1.into_owned();
        let mut reply = auth.callback_url().clone();
        reply.query_pairs_mut().append_pair("code", "fixture-code").append_pair("state", &state);
        Ok((auth, reply))
    }
    let f = Fixture::new(Platform::Instagram)?;
    let (auth, _) = start()?;
    {
        let browser = auth.authorization_url();
        assert_eq!(browser.origin().ascii_serialization(), "https://www.instagram.com");
        assert_eq!(browser.path(), "/oauth/authorize");
        let query: BTreeMap<_, _> = browser.query_pairs().collect();
        assert_eq!(query.len(), 5);
        assert_eq!(query["client_id"], IG_APP);
        assert_eq!(query["redirect_uri"], CALLBACK);
        assert_eq!(query["response_type"], "code");
        assert_eq!(query["scope"], "instagram_business_basic,instagram_business_content_publish");
        assert!(!query["state"].is_empty());
    }

    // Provider errors are reduced to the status and a known type: the secret,
    // even when echoed back in the provider's message, never appears.
    let (auth, reply) = start()?;
    f.wire.step(Method::POST, "/oauth/access_token", false, 400, &[],
        json!({"error_type":"OAuthException","code":400,"error_message":format!("bad client_secret {IG_SECRET}")}));
    let error = format!("{:#}", f.host.finish_connect(auth, &reply, true).unwrap_err());
    assert_eq!(error, "Instagram token exchange returned HTTP 400 (OAuthException)");
    let (auth, reply) = start()?;
    f.wire.step(Method::POST, "/oauth/access_token", false, 200, &[],
        json!({"data":[{"access_token":"fixture-short-lived","user_id":IG_USER,"permissions":"instagram_business_basic"}]}));
    f.wire.step(Method::GET, "/access_token", false, 400, &[],
        json!({"error":{"type":"OAuthException","message":format!("client_secret={IG_SECRET}")}}));
    let error = format!("{:#}", f.host.finish_connect(auth, &reply, true).unwrap_err());
    assert_eq!(error, "Instagram long-lived token exchange returned HTTP 400 (OAuthException)");
    f.wire.calls.lock().unwrap().clear();

    let (auth, reply) = start()?;
    f.wire.step(Method::POST, "/oauth/access_token", false, 200, &[],
        json!({"data":[{"access_token":"fixture-short-lived","user_id":IG_USER,
            "permissions":"instagram_business_basic,instagram_business_content_publish"}]}));
    f.wire.step(Method::GET, "/access_token", false, 200, &[],
        json!({"access_token":"dummy-test-bearer","token_type":"bearer","expires_in":5_183_944}));
    f.identity();
    let before = now();
    let account = f.host.finish_connect(auth, &reply, true)?;
    assert_eq!((account.id.as_str(), account.display.as_str()), (IG_USER, "fixture.studio"));
    assert_eq!(account.kind, AccountKind::Creator);
    assert!((before + 5_183_944..=now() + 5_183_944).contains(&account.grant_expires_unix));
    assert_eq!(account.api_availability(now()), "available");
    {
        let calls = f.wire.calls.lock().unwrap();
        assert_eq!(calls.len(), 3);
        assert_eq!(calls[0].0, "https://api.instagram.com/oauth/access_token");
        let form: BTreeMap<_, _> = url::form_urlencoded::parse(&calls[0].2).collect();
        assert_eq!(form.len(), 5);
        assert_eq!(form["client_id"], IG_APP);
        assert_eq!(form["client_secret"], IG_SECRET);
        assert_eq!(form["grant_type"], "authorization_code");
        assert_eq!(form["redirect_uri"], CALLBACK);
        assert_eq!(form["code"], "fixture-code");
        let exchange = Url::parse(&calls[1].0)?;
        assert_eq!(exchange.host_str(), Some("graph.instagram.com"));
        let query: BTreeMap<_, _> = exchange.query_pairs().collect();
        assert_eq!(query["grant_type"], "ig_exchange_token");
        assert_eq!(query["client_secret"], IG_SECRET);
        assert_eq!(query["access_token"], "fixture-short-lived");
        assert_eq!(calls[2].0, "https://graph.instagram.com/v27.0/me?fields=user_id,username,account_type");
    }
    let stored = serde_json::to_string(&f.host.accounts()?)?;
    assert!(!stored.contains(IG_SECRET) && !stored.contains("dummy-test-bearer") && !stored.contains("fixture-short-lived"));

    // Renewal sends the long-lived token only, never the app secret.
    f.wire.step(Method::GET, "/refresh_access_token", false, 200, &[],
        json!({"access_token":"dummy-test-bearer","token_type":"bearer","expires_in":5_184_000}));
    f.identity();
    let renewed = f.host.refresh_instagram(&account)?;
    assert!(renewed.grant_expires_unix > account.grant_expires_unix);
    let calls = f.wire.calls.lock().unwrap();
    let refresh = Url::parse(&calls[3].0)?;
    let query: BTreeMap<_, _> = refresh.query_pairs().collect();
    assert_eq!((query.len(), &*query["grant_type"]), (2, "ig_refresh_token"));
    assert!(!calls[3].0.contains(IG_SECRET));
    Ok(())
}
#[derive(Clone, Default)]
struct FakeVideoHost(Arc<Mutex<Vec<String>>>);
impl instagram::VideoHost for FakeVideoHost {
    fn stage(&self, media: &mut Media) -> Result<Url> {
        Ok(Url::parse(&format!("https://media.example.invalid/{}.mp4", media.sha256))?)
    }
    fn withdraw(&self, sha256: &str) -> Result<()> {
        self.0.lock().unwrap().push(sha256.into());
        Ok(())
    }
}
const IG_MEDIA: &str = "/v27.0/17800000000000001/media";
const IG_PUBLISH: &str = "/v27.0/17800000000000001/media_publish";
const IG_QUOTA: &str = "/v27.0/17800000000000001/content_publishing_limit";
const IG_UPLOAD: &str = "/ig-api-upload/v27.0/9001";
impl Fixture {
    /// Identity, then the account's posting quota, as every Instagram click reads them.
    fn instagram_preflight(&self) {
        self.identity();
        self.wire.step(Method::GET, IG_QUOTA, true, 200, &[],
            json!({"data":[{"quota_usage":3,"config":{"quota_total":100,"quota_duration":86400}}]}));
    }
}

#[test]
fn instagram_container_upload_status_and_publish() -> Result<()> {
    let mut f = Fixture::new(Platform::Instagram)?;
    f.draft.caption = "A local film. #reelwright".into();
    // The video_url route without a hosting URL refuses before any request or record.
    f.host.set_instagram_route(InstagramRoute::VideoUrl);
    let ticket = f.host.review(&f.film, f.draft.clone(), &f.account)?;
    let refused = f.host.on_publish_click(&ticket, &f.account).unwrap_err();
    assert!(refused.to_string().contains("needs a hosting URL"), "{refused}");
    assert!(f.wire.calls.lock().unwrap().is_empty() && f.host.history(&f.account)?.is_empty());

    // Default route: resumable container, the file to rupload, status, publish, permalink.
    f.host.set_instagram_route(InstagramRoute::Rupload);
    let ticket = f.host.review(&f.film, f.draft.clone(), &f.account)?;
    f.instagram_preflight();
    f.wire.step(Method::POST, IG_MEDIA, true, 200, &[],
        json!({"id":"9001","uri":"https://rupload.facebook.com/ig-api-upload/v27.0/9001"}));
    f.wire.step(Method::POST, IG_UPLOAD, false, 200, &[], json!({"success":true,"message":"Upload successful."}));
    for _ in 0..INSTAGRAM_POLLS {
        f.wire.step(Method::GET, "/v27.0/9001", true, 200, &[], json!({"status_code":"IN_PROGRESS"}));
    }
    assert_eq!(f.host.on_publish_click(&ticket, &f.account)?["status"], "processing");
    assert_eq!(f.host.history(&f.account)?[0]["status"], "instagram_processing");
    {
        let calls = f.wire.calls.lock().unwrap();
        let container: Value = serde_json::from_slice(&calls[2].2)?;
        assert_eq!(container, json!({"media_type":"REELS","upload_type":"resumable",
            "caption":"A local film. #reelwright","share_to_feed":true}));
        let (url, headers, body) = &calls[3];
        assert_eq!(url, "https://rupload.facebook.com/ig-api-upload/v27.0/9001");
        assert_eq!(headers["authorization"], "OAuth dummy-test-bearer");
        assert_eq!(headers["offset"], "0");
        assert_eq!(headers["file_size"], f.video.len().to_string());
        assert_eq!(body, &f.video);
        assert_eq!(calls[4].0, "https://graph.instagram.com/v27.0/9001?fields=status_code,status");
    }
    // A second click, or a new card after a restart, is refused while it processes.
    let calls_before = f.wire.calls.lock().unwrap().len();
    assert!(f.host.on_publish_click(&ticket, &f.account).is_err());
    f.reopen()?;
    let again = f.host.review(&f.film, f.draft.clone(), &f.account)?;
    assert!(f.host.on_publish_click(&again, &f.account).is_err());
    assert_eq!(f.wire.calls.lock().unwrap().len(), calls_before);

    // Check again: the same container finishes and is published once.
    f.identity();
    f.wire.step(Method::GET, "/v27.0/9001", true, 200, &[], json!({"status_code":"FINISHED"}));
    f.wire.step(Method::POST, IG_PUBLISH, true, 200, &[], json!({"id":"9100"}));
    f.wire.step(Method::GET, "/v27.0/9100", true, 200, &[], json!({"permalink":"https://www.instagram.com/reel/Fixture1/"}));
    let receipt = f.host.recover(&ticket.id, &f.account)?;
    assert_eq!((&receipt["status"], &receipt["post_id"]), (&json!("published"), &json!("9100")));
    assert_eq!(receipt["url"], "https://www.instagram.com/reel/Fixture1/");
    {
        let calls = f.wire.calls.lock().unwrap();
        let n = calls.len();
        assert_eq!(serde_json::from_slice::<Value>(&calls[n - 2].2)?, json!({"creation_id":"9001"}));
        assert_eq!(calls[n - 1].0, "https://graph.instagram.com/v27.0/9100?fields=permalink");
    }
    let path = f.film.join("publishing/receipts").join(format!("{}.json", ticket.id));
    assert_eq!(serde_json::from_slice::<Value>(&fs::read(&path)?)?, receipt);
    assert!(f.wire.queue.lock().unwrap().is_empty());

    // The video_url route, with a host: Meta fetches the served file; ERROR closes it unposted.
    let served = FakeVideoHost::default();
    f.host.set_video_host(Box::new(served.clone()));
    // The same film and text already posted: a different caption makes a new card.
    f.draft.caption = "A second cut.".into();
    let hosted = f.host.review(&f.film, f.draft.clone(), &f.account)?;
    f.instagram_preflight();
    f.wire.step(Method::POST, IG_MEDIA, true, 200, &[], json!({"id":"9003"}));
    f.wire.step(Method::GET, "/v27.0/9003", true, 200, &[], json!({"status_code":"ERROR"}));
    let failed = f.host.on_publish_click(&hosted, &f.account).unwrap_err();
    assert!(failed.to_string().contains("could not process this video (ERROR)"), "{failed}");
    let sha = hex::encode(Sha256::digest(&f.video));
    let calls = f.wire.calls.lock().unwrap();
    let body: Value = serde_json::from_slice(&calls[calls.len() - 2].2)?;
    assert_eq!(body["video_url"], format!("https://media.example.invalid/{sha}.mp4"));
    assert_eq!(served.0.lock().unwrap().as_slice(), [sha]);
    let rows = f.host.history(&f.account)?;
    assert_eq!(rows.iter().find(|r| r["id"] == hosted.id()).unwrap()["status"], "closed_absent");
    assert!(instagram_post_url("https://www.instagram.com.example/reel/x/").is_none());
    Ok(())
}

#[test]
fn instagram_upload_drop_is_unknown_and_never_sent_again() -> Result<()> {
    let mut f = Fixture::new(Platform::Instagram)?;
    let ticket = f.host.review(&f.film, f.draft.clone(), &f.account)?;
    f.instagram_preflight();
    f.wire.step(Method::POST, IG_MEDIA, true, 200, &[], json!({"id":"9001"}));
    // The connection drops while the video is sent: it may or may not have arrived.
    f.wire.queue.lock().unwrap().push_back((Method::POST, IG_UPLOAD, false, None));
    assert!(f.host.on_publish_click(&ticket, &f.account).is_err());
    assert_eq!(f.host.history(&f.account)?[0]["status"], "instagram_upload");
    f.reopen()?;
    let calls_before = f.wire.calls.lock().unwrap().len();
    assert!(f.host.on_publish_click(&ticket, &f.account).is_err());
    let retry = f.host.review(&f.film, f.draft.clone(), &f.account)?;
    assert!(f.host.on_publish_click(&retry, &f.account).is_err());
    assert_eq!(f.wire.calls.lock().unwrap().len(), calls_before);

    // Finishing reads the container instead of sending the file again. It
    // arrived; the publish reply is then lost, and the post is unknown.
    f.identity();
    f.wire.step(Method::GET, "/v27.0/9001", true, 200, &[], json!({"status_code":"FINISHED"}));
    f.wire.queue.lock().unwrap().push_back((Method::POST, IG_PUBLISH, true, None));
    assert!(f.host.recover(&ticket.id, &f.account).is_err());
    assert!(f.wire.calls.lock().unwrap().iter().filter(|c| c.0.contains("rupload")).count() == 1);
    assert_eq!(f.host.history(&f.account)?[0]["status"], "unknown");
    f.reopen()?;
    let calls_before = f.wire.calls.lock().unwrap().len();
    assert!(f.host.recover(&ticket.id, &f.account).is_err());
    assert!(f.host.on_publish_click(&ticket, &f.account).is_err());
    assert_eq!(f.wire.calls.lock().unwrap().len(), calls_before);
    // Only the user's look settles it; a post they saw is never sent again.
    f.host.reconcile_after_destination_check(&ticket.id, &f.account, ObservedDelivery::Present)?;
    let after = f.host.review(&f.film, f.draft.clone(), &f.account)?;
    assert!(f.host.on_publish_click(&after, &f.account).is_err());
    assert_eq!(f.host.history(&f.account)?[0]["status"], "closed_present");
    assert_eq!(f.wire.calls.lock().unwrap().len(), calls_before);
    assert!(!f.film.join("publishing/receipts").exists());
    Ok(())
}
