use super::*;

#[test]
fn initialization_and_interrupted_preparation_release_for_a_fresh_click() -> Result<()> {
    let mut f = Fixture::new(Platform::Youtube)?;
    let first = f.host.review(&f.film, f.draft.clone(), &f.account)?;
    let media = Media::open(&f.film, &f.draft.video)?;
    f.host.reserve(&first, &media, now())?;
    drop(media);
    f.reopen()?;
    assert!(f.host.recover(first.id(), &f.account).is_err());
    let second = f.host.review(&f.film, f.draft.clone(), &f.account)?;
    f.identity();
    f.wire.step(Method::POST, UP, true, 403, &[], json!({}));
    assert!(f.host.on_publish_click(&second, &f.account).is_err());
    assert!(
        f.host
            .history(&f.account)?
            .iter()
            .all(|v| v["status"] == "closed_absent")
    );
    assert!(f.host.on_publish_click(&second, &f.account).is_err());
    let third = f.host.review(&f.film, f.draft.clone(), &f.account)?;
    f.identity();
    f.wire.step(Method::POST, UP, true, 403, &[], json!({}));
    assert!(f.host.on_publish_click(&third, &f.account).is_err());
    assert!(f.wire.queue.lock().unwrap().is_empty());
    assert_eq!(f.wire.calls.lock().unwrap().len(), 4);
    Ok(())
}

#[test]
fn legacy_unknown_is_local_only_until_user_checks_destination() -> Result<()> {
    let f = Fixture::new(Platform::Linkedin)?;
    let ticket = f.host.review(&f.film, f.draft.clone(), &f.account)?;
    let media = Media::open(&f.film, &f.draft.video)?;
    f.host.reserve(&ticket, &media, now())?;
    drop(media);
    f.host.db.execute(
        "UPDATE intents SET status='unknown' WHERE id=?1",
        [ticket.id()],
    )?;
    f.vault.remove(&format!("intent-{}", ticket.id()))?;
    assert!(f.host.recover(ticket.id(), &f.account).is_err());
    let mut other = f.account.clone();
    other.id = "other".into();
    assert!(
        f.host
            .reconcile_after_destination_check(ticket.id(), &other, ObservedDelivery::Absent)
            .is_err()
    );
    f.host
        .reconcile_after_destination_check(ticket.id(), &f.account, ObservedDelivery::Absent)?;
    assert!(f.host.recover(ticket.id(), &f.account).is_err());
    let fresh = f.host.review(&f.film, f.draft.clone(), &f.account)?;
    f.host.allow_new_review(&fresh, &f.account)?;
    assert!(f.wire.calls.lock().unwrap().is_empty());
    Ok(())
}

#[test]
fn original_account_terms_survive_phase_changes_and_ordinary_refresh() -> Result<()> {
    let mut f = Fixture::new(Platform::Linkedin)?;
    let account_key = account_key(&f.account)?;
    f.host.db.execute(
        "UPDATE accounts SET client_id='client-a' WHERE key=?1",
        [&account_key],
    )?;
    let ticket = f.host.review(&f.film, f.draft.clone(), &f.account)?;
    let media = Media::open(&f.film, &f.draft.video)?;
    f.host.reserve(&ticket, &media, now())?;
    f.host.transition(
        ticket.id(),
        &["preparing"],
        "linkedin_processing",
        Some(&json!({"video":"urn:li:video:local"})),
    )?;
    drop(media);
    let original = f.account.clone();
    for change in ["quote", "scope", "client"] {
        let mut current = original.clone();
        match change {
            "quote" => current.price_usd_micros = Some(15000),
            "scope" => current.scopes.push("other".into()),
            _ => {
                f.host.db.execute(
                    "UPDATE accounts SET client_id='client-b' WHERE key=?1",
                    [&account_key],
                )?;
            }
        }
        f.host.save_connection(&current)?;
        let err = f.host.recover(ticket.id(), &current).unwrap_err();
        assert!(
            err.to_string().contains("approved grant terms changed"),
            "{err}"
        );
    }
    assert!(f.wire.calls.lock().unwrap().is_empty());
    f.host.db.execute(
        "UPDATE accounts SET client_id='client-a' WHERE key=?1",
        [&account_key],
    )?;
    f.account.grant_expires_unix += 3600;
    f.account.scopes.reverse();
    f.host.save_connection(&f.account)?;
    f.identity();
    f.wire.step(
        Method::GET,
        "/rest/videos",
        true,
        200,
        &[],
        json!({"results":{"urn:li:video:local":{
            "id":"urn:li:video:local","owner":"urn:li:person:fixture_owner","status":"PROCESSING"
        }}}),
    );
    assert_eq!(
        f.host.recover(ticket.id(), &f.account)?["status"],
        "processing"
    );
    Ok(())
}

#[test]
fn completed_transfer_urls_are_retired_after_a_restart() -> Result<()> {
    for phase in ["preparing", "published", "reconciled"] {
        let mut f = Fixture::new(Platform::Youtube)?;
        let ticket = f.host.review(&f.film, f.draft.clone(), &f.account)?;
        let media = Media::open(&f.film, &f.draft.video)?;
        f.host.reserve(&ticket, &media, now())?;
        drop(media);
        let id = ticket.id();
        let other = Uuid::new_v4().to_string();
        for key in [id, &other] {
            f.vault.put(
                key,
                &Secret::from_native_oauth("private-fixture-session".into())?,
            )?;
        }
        *f.vault.1.lock().unwrap() = Some(id.into());
        match phase {
            "published" => {
                f.host.transition(id, &["preparing"], "resumable", None)?;
                f.host.transition(
                    id,
                    &["resumable"],
                    "published",
                    Some(&json!({"post_id":"fixture_video"})),
                )?;
            }
            "reconciled" => {
                f.host.reconcile_after_destination_check(
                    id,
                    &f.account,
                    ObservedDelivery::Present,
                )?;
            }
            _ => {
                // The original host still owns a preparing turn. A second host
                // must not retire its URL, even if its native vault is writable.
                let lock = f.host.lock(&f.account)?;
                *f.vault.1.lock().unwrap() = None;
                f.reopen()?;
                assert!(f.vault.get(id)?.is_some());
                drop(lock);
                *f.vault.1.lock().unwrap() = Some(id.into());
            }
        }
        f.reopen()?;
        assert!(f.vault.get(id)?.is_some());
        *f.vault.1.lock().unwrap() = None;
        f.reopen()?;
        assert!(f.vault.get(id)?.is_none());
        assert!(f.vault.get(&other)?.is_some());
        assert_eq!(
            f.host
                .db
                .query_row("SELECT COUNT(*) FROM intent_urls", [], |r| r
                    .get::<_, i64>(0))?,
            0
        );
        f.reopen()?;
        assert!(f.wire.calls.lock().unwrap().is_empty());
    }
    Ok(())
}

#[test]
fn unsealed_published_receipt_remains_historical_only() -> Result<()> {
    let f = Fixture::new(Platform::Youtube)?;
    let id = Uuid::new_v4().to_string();
    let raw = json!({"status":"published","post_id":"historical_fixture"});
    f.host.db.execute(
        "INSERT INTO intents(id,binding,account,project,draft,media_sha,approved_at,status,receipt)
      VALUES(?1,'legacy',?2,?3,?4,'legacy',1,'published',?5)",
        params![
            id,
            account_key(&f.account)?,
            f.film.to_str(),
            serde_json::to_string(&f.draft)?,
            serde_json::to_string(&raw)?
        ],
    )?;
    let history = f.host.history(&f.account)?;
    assert_eq!(history[0]["receipt_source"], "stored_history");
    assert_eq!(history[0]["receipt"], raw);
    assert!(f.host.recover(&id, &f.account).is_err());
    assert!(!f.film.join("publishing/receipts").exists());
    assert!(f.wire.calls.lock().unwrap().is_empty());
    Ok(())
}
