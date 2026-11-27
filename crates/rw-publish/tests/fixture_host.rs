#[test]
fn native_app_state_accepts_the_host() {
    fn send<T: Send>() {}
    send::<rw_publish::Host>();
    send::<std::sync::Mutex<rw_publish::Host>>();
}

#[cfg(feature = "fixtures")]
mod offline {
    use anyhow::Result;
    use rw_publish::{
        Account, AccountKind, Draft, Host, Platform, Visibility, YoutubeChoices,
        fixtures::{MemoryVault, ScriptedTransport, Step},
    };
    use serde_json::{Value, json};
    use std::{fs, path::Path};

    const IDENTITY: &str = "https://www.googleapis.com/youtube/v3/channels?part=id&mine=true";
    const INIT: &str = "https://www.googleapis.com/upload/youtube/v3/videos?uploadType=resumable&part=snippet%2Cstatus&notifySubscribers=false";
    const SESSION: &str =
        "https://www.googleapis.com/upload/youtube/v3/videos?upload_id=private_fixture_session";
    const OWNER: &str = "fixture_owner";

    fn account() -> Account {
        Account {
            platform: Platform::Youtube,
            id: OWNER.into(),
            display: "Imaginary channel".into(),
            kind: AccountKind::Channel,
            application_approved: true,
            scopes: vec![
                "https://www.googleapis.com/auth/youtube.readonly".into(),
                "https://www.googleapis.com/auth/youtube.upload".into(),
            ],
            grant_expires_unix: i64::MAX,
            price_usd_micros: None,
        }
    }

    fn draft() -> Draft {
        Draft {
            platform: Platform::Youtube,
            account: OWNER.into(),
            video: "film.mp4".into(),
            title: "Local film".into(),
            caption: "Synthetic rehearsal".into(),
            visibility: Visibility::Private,
            youtube: Some(YoutubeChoices {
                made_for_kids: false,
                contains_synthetic_media: true,
                notify_subscribers: false,
            }),
        }
    }

    fn media(base: &Path) -> Result<()> {
        fs::create_dir_all(base.join("out"))?;
        let mut file = b"\0\0\0\x18ftypisom".to_vec();
        file.extend(b"fixture media bytes");
        fs::write(base.join("out/film.mp4"), file)?;
        Ok(())
    }

    fn identity() -> Result<Step> {
        Step::reply("GET", IDENTITY, 200, &[], json!({"items":[{"id":OWNER}]}))
    }
    fn visible(host: &Host, wire: &ScriptedTransport, film: &Path) -> Result<Value> {
        let acct = account();
        let ticket = host.review(film, draft(), &acct)?;
        assert_eq!(wire.calls()?, 0);
        assert!(wire.verify_complete().is_err());
        let reply = host.on_publish_click(&ticket, &acct)?;
        assert_eq!(reply["status"], "published");
        assert_eq!(reply["post_id"], "fictional_post");
        assert!(host.on_publish_click(&ticket, &acct).is_err());
        assert_eq!(wire.calls()?, 3);
        wire.verify_complete()?;
        let history = host.history(&acct)?;
        assert_eq!(history.len(), 1);
        let public = serde_json::to_string(&(ticket.card(), reply.clone(), history))?;
        for private in [
            "fixture-bearer",
            "private_fixture_session",
            "fixture media bytes",
        ] {
            assert!(!public.contains(private));
        }
        Ok(reply)
    }

    #[test]
    fn app_state_moves_to_worker_and_dispatches_only_the_reviewed_click() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let film = tmp.path().join("film");
        media(&film)?;
        let wire = ScriptedTransport::new([
            identity()?,
            Step::reply("POST", INIT, 200, &[("location", SESSION)], Value::Null)?,
            Step::reply(
                "PUT",
                SESSION,
                201,
                &[],
                json!({"id":"fictional_post","snippet":{"channelId":OWNER},
            "status":{"privacyStatus":"private","uploadStatus":"processed"}}),
            )?,
        ]);
        let vault = MemoryVault::default();
        let host = Host::with_fixture(
            tmp.path(),
            wire.clone(),
            vault.clone().with_account(account())?,
        )?;
        assert_eq!(host.accounts()?, vec![account()]);
        let reply = std::thread::scope(|scope| {
            scope
                .spawn(move || visible(&host, &wire, &film))
                .join()
                .unwrap()
        })?;
        let root = tmp.path().join("film/publishing/receipts");
        let receipt: Value = serde_json::from_slice(&fs::read(
            root.join(format!("{}.json", reply["intent_id"].as_str().unwrap())),
        )?)?;
        assert_eq!(receipt["post_id"], "fictional_post");
        assert_eq!(receipt["visibility"], "private");
        let empty = ScriptedTransport::new([]);
        let host = Host::with_fixture(tmp.path(), empty.clone(), vault)?;
        assert_eq!(host.history(&account())?.len(), 1);
        empty.verify_complete()?;
        println!(
            "native fixture: host moved to worker, review 0 requests, click 3 scripted requests, post fictional_post, duplicate 0 additional, history reopened, checked private receipt"
        );
        Ok(())
    }

    #[test]
    fn rejected_scripts_and_foreign_tickets_never_fall_back_to_another_transport() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let inner = tmp.path().join("inner");
        let film = inner.join("film");
        media(&film)?;
        let wrong = ScriptedTransport::new([Step::reply("POST", IDENTITY, 200, &[], Value::Null)?]);
        let host = Host::with_fixture(
            &inner,
            wrong.clone(),
            MemoryVault::default().with_account(account())?,
        )?;
        let ticket = host.review(&film, draft(), &account())?;
        let outside = tempfile::tempdir()?;
        media(outside.path())?;
        assert!(host.review(outside.path(), draft(), &account()).is_err());
        let interrupted = ScriptedTransport::new([Step::interrupted("GET", IDENTITY)?]);
        let other = Host::with_fixture(
            tmp.path(),
            interrupted.clone(),
            MemoryVault::default().with_account(account())?,
        )?;
        assert!(other.on_publish_click(&ticket, &account()).is_err());
        assert_eq!(interrupted.calls()?, 0);
        assert!(host.on_publish_click(&ticket, &account()).is_err());
        assert_eq!(wrong.calls()?, 1);
        assert!(wrong.verify_complete().is_err());
        assert!(host.history(&account())?.is_empty());
        let own = other.review(&film, draft(), &account())?;
        assert!(other.on_publish_click(&own, &account()).is_err());
        interrupted.verify_complete()?;
        let missing = ScriptedTransport::new([
            identity()?,
            Step::reply("POST", INIT, 200, &[("location", SESSION)], Value::Null)?,
        ]);
        let host = Host::with_fixture(
            &inner,
            missing.clone(),
            MemoryVault::default().with_account(account())?,
        )?;
        assert!(host.on_publish_click(&ticket, &account()).is_err());
        assert!(missing.verify_complete().is_err());
        assert_eq!(missing.calls()?, 3);
        assert_eq!(host.history(&account())?[0]["status"], "resumable");
        assert!(host.on_publish_click(&ticket, &account()).is_err());
        assert_eq!(missing.calls()?, 3);
        assert!(!film.join("publishing/receipts").exists());
        println!(
            "native refusals: foreign ticket used 0 requests; wrong method and simulated transport interruption refused; missing PUT reply left resumable intent, second click used 0 additional requests; outside scratch refused; 0 receipts"
        );
        Ok(())
    }
}
