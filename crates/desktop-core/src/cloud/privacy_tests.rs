//! The privacy state, the private session toggle, the privacy step of a sync run and the
//! visibility of a new session ([ADR 0089] § 3, [ADR 0090] § Privacy), against the fake server of
//! [`super::fake_server`].
//!
//! [ADR 0089]: ../../../../docs/decisions/0089-d2-owner-decisions-the-picture-crop-step-last-write-wins-the-private-session-toggle-and-no-presence-for-private-runs.md
//! [ADR 0090]: ../../../../docs/decisions/0090-d2-presence-privacy-pictures-and-sgdb-images-on-the-desktop.md

use protocol::{PrivateSession, WireTime};
use tokio::sync::broadcast;

use super::fake_server::FakeServer;
use super::sync::RunOutcome;
use super::sync_tests::{account, connect, run, setup};
use super::{Cloud, OutboxKind, PrivacyState, accounts, rejections};
use crate::Core;
use crate::db::testing::insert_game;
use crate::events::CoreEvent;
use crate::model::Visibility;
use crate::sessions::MANUAL_EARLIEST_START;

/// A core and a service paired with a server that has the social core.
async fn social() -> (Core, Cloud, FakeServer) {
    let (core, cloud, server) = setup().await;
    server.set_social_flags(true, false);
    connect(&cloud, &server).await;
    (core, cloud, server)
}

/// The `privacy-changed` events so far.
fn privacy_events(events: &mut broadcast::Receiver<CoreEvent>) -> Vec<PrivacyState> {
    std::iter::from_fn(|| events.try_recv().ok())
        .filter_map(|event| match event {
            CoreEvent::PrivacyChanged(state) => Some(state),
            _ => None,
        })
        .collect()
}

/// The payloads of the `privacy.update` rows.
async fn privacy_payloads(core: &Core) -> Vec<serde_json::Value> {
    let payloads: Vec<Option<String>> =
        sqlx::query_scalar("SELECT payload FROM sync_outbox WHERE kind = 'privacy.update'")
            .fetch_all(core.pool())
            .await
            .expect("rows");
    payloads
        .into_iter()
        .map(|p| serde_json::from_str(&p.expect("payload")).expect("json"))
        .collect()
}

/// The changes of the `privacy.update` rows (`PrivacyUpdate`).
async fn privacy_rows(core: &Core) -> Vec<serde_json::Value> {
    privacy_payloads(core)
        .await
        .into_iter()
        .map(|p| p["update"].clone())
        .collect()
}

/// The bodies of the server's `PATCH`es, as JSON.
fn patches(server: &FakeServer) -> Vec<serde_json::Value> {
    server.with(|s| {
        s.social
            .privacy_patches
            .iter()
            .map(|p| serde_json::to_value(p).expect("json"))
            .collect()
    })
}

fn on() -> serde_json::Value {
    serde_json::json!({ "private_session": { "mode": "on" } })
}

fn off() -> serde_json::Value {
    serde_json::json!({ "private_session": { "mode": "off" } })
}

/// Moves the account to an address where nothing answers, or back.
async fn set_url(core: &Core, url: &str) {
    let id = account(core).await.id;
    let mut conn = core.pool().acquire().await.expect("acquire");
    accounts::set_server_url(&mut conn, id, url, 0)
        .await
        .expect("url");
}

#[tokio::test]
async fn a_run_reads_the_privacy_settings_and_stores_them() {
    let (core, cloud, server) = social().await;
    let mut events = core.events().subscribe();
    assert_eq!(
        cloud.privacy().await.expect("privacy"),
        PrivacyState {
            available: true,
            ..PrivacyState::default()
        },
        "before the first read: public"
    );

    assert_eq!(
        run(&cloud).await.outcome,
        RunOutcome::Done { errors: false }
    );
    assert_eq!(server.with(|s| s.count("privacy-get")), 1);
    let stored = account(&core).await;
    assert_eq!(stored.privacy_default, Some(Visibility::Public));
    assert_eq!(
        stored.privacy_session,
        Some(accounts::PrivateSessionMode::Off)
    );
    assert!(stored.privacy_read_at.is_some());
    let read = cloud.privacy().await.expect("privacy");
    assert_eq!(
        read,
        PrivacyState {
            available: true,
            default_visibility: Some(Visibility::Public),
            ..PrivacyState::default()
        }
    );
    assert_eq!(privacy_events(&mut events), vec![read], "the first read");

    // Nothing changed: no event.
    run(&cloud).await;
    assert_eq!(server.with(|s| s.count("privacy-get")), 2);
    assert_eq!(privacy_events(&mut events), vec![]);

    // The web UI makes the default private.
    server.with(|s| s.set_privacy(protocol::Visibility::Private, PrivateSession::Off));
    run(&cloud).await;
    let private = cloud.privacy().await.expect("privacy");
    assert!(private.private_now);
    assert!(!private.private_session_on);
    assert_eq!(private.default_visibility, Some(Visibility::Private));
    assert_eq!(privacy_events(&mut events), vec![private]);
}

#[tokio::test]
async fn a_run_without_social_makes_no_privacy_call() {
    let (core, cloud, server) = setup().await;
    connect(&cloud, &server).await;
    let mut events = core.events().subscribe();
    assert_eq!(
        run(&cloud).await.outcome,
        RunOutcome::Done { errors: false }
    );
    assert_eq!(server.with(|s| s.count("privacy-get")), 0);
    assert_eq!(server.with(|s| s.count("privacy-patch")), 0);
    assert_eq!(
        cloud.privacy().await.expect("privacy"),
        PrivacyState::default()
    );
    assert_eq!(privacy_events(&mut events), vec![]);
    let error = cloud
        .set_private_session(true)
        .await
        .expect_err("not available");
    assert_eq!(error.code(), "cloud.not_connected");
    assert_eq!(server.with(|s| s.count("privacy-patch")), 0);

    // The server gains the social core: the state becomes available, and the run reads it.
    server.set_social_flags(true, false);
    run(&cloud).await;
    assert_eq!(server.with(|s| s.count("privacy-get")), 1);
    let state = cloud.privacy().await.expect("privacy");
    assert!(state.available);
    assert_eq!(privacy_events(&mut events), vec![state]);
}

#[tokio::test]
async fn the_web_uis_change_shows_after_a_run_also_a_timed_private_session() {
    let (core, cloud, server) = social().await;
    let until = WireTime::now().unix_ms() + 3_600_000;
    server.with(|s| {
        s.set_privacy(
            protocol::Visibility::Public,
            PrivateSession::Until {
                until: WireTime::from_unix_ms(until).expect("time"),
            },
        );
    });
    run(&cloud).await;
    let state = cloud.privacy().await.expect("privacy");
    assert!(state.private_session_on, "a timed session is checked");
    assert!(state.private_now);
    assert_eq!(state.until, Some(until));
    assert_eq!(
        cloud.visibility_at(until - 1).await.expect("visibility"),
        Visibility::Private
    );
    // The clocks may differ: private until the end plus the margin.
    assert_eq!(
        cloud.visibility_at(until).await.expect("visibility"),
        Visibility::Private,
        "at its end"
    );
    assert_eq!(
        cloud
            .visibility_at(until + accounts::PRIVATE_UNTIL_MARGIN_MS - 1)
            .await
            .expect("visibility"),
        Visibility::Private,
        "within the margin"
    );
    assert_eq!(
        cloud
            .visibility_at(until + accounts::PRIVATE_UNTIL_MARGIN_MS)
            .await
            .expect("visibility"),
        Visibility::Public,
        "after the margin"
    );

    // The web UI ends it.
    server.with(|s| s.set_privacy(protocol::Visibility::Public, PrivateSession::Off));
    run(&cloud).await;
    let state = cloud.privacy().await.expect("privacy");
    assert!(!state.private_session_on && !state.private_now);
    assert_eq!(state.until, None);
    assert_eq!(account(&core).await.privacy_session_until, None);
}

#[tokio::test]
async fn the_toggle_sends_the_change_at_once_and_stores_the_answer() {
    let (core, cloud, server) = social().await;
    let mut events = core.events().subscribe();

    let state = cloud.set_private_session(true).await.expect("on");
    assert_eq!(patches(&server), vec![on()]);
    assert_eq!(
        state,
        PrivacyState {
            available: true,
            private_now: true,
            private_session_on: true,
            default_visibility: Some(Visibility::Public),
            until: None,
            pending: false,
        }
    );
    assert_eq!(cloud.privacy().await.expect("privacy"), state);
    assert!(privacy_rows(&core).await.is_empty());
    assert_eq!(privacy_events(&mut events), vec![state]);

    let state = cloud.set_private_session(false).await.expect("off");
    assert_eq!(patches(&server), vec![on(), off()]);
    assert!(!state.private_session_on && !state.private_now && !state.pending);
    assert_eq!(privacy_events(&mut events), vec![state]);
    // The same again changes nothing: no event.
    cloud.set_private_session(false).await.expect("off again");
    assert_eq!(privacy_events(&mut events), vec![]);
    assert_eq!(server.with(|s| s.count("privacy-get")), 0);
}

#[tokio::test]
async fn the_toggle_offline_waits_in_one_row_and_the_next_run_sends_the_newest() {
    let (core, cloud, server) = social().await;
    run(&cloud).await;
    let read_at = account(&core).await.privacy_read_at;
    let mut events = core.events().subscribe();

    // 503: the change applies locally at once and waits.
    server.with(|s| s.fail("privacy-patch", 503, "busy", None));
    let state = cloud.set_private_session(true).await.expect("on, offline");
    assert!(state.private_session_on && state.private_now && state.pending);
    assert_eq!(state.default_visibility, Some(Visibility::Public), "kept");
    assert_eq!(privacy_rows(&core).await, vec![on()]);
    assert!(patches(&server).is_empty());
    assert!(account(&core).await.privacy_read_at >= read_at);
    assert_eq!(
        privacy_payloads(&core).await[0]["base"],
        "off",
        "the server's mode that the desktop last read"
    );
    assert_eq!(privacy_events(&mut events), vec![state]);
    let status = cloud.status().await.expect("status").expect("account");
    assert_eq!(status.pending_changes, 1, "the row counts as waiting");

    // No answer at all: the newer choice replaces the payload; still one row.
    let url = server.url.clone();
    set_url(&core, "http://127.0.0.1:1").await;
    let state = cloud
        .set_private_session(false)
        .await
        .expect("off, offline");
    assert!(!state.private_session_on && state.pending);
    assert_eq!(privacy_rows(&core).await, vec![off()]);
    assert_eq!(
        privacy_payloads(&core).await[0]["base"],
        "off",
        "a newer toggle keeps the base, not the local state"
    );

    // Another 5xx, and the newest is on again.
    set_url(&core, &url).await;
    server.with(|s| s.fail("privacy-patch", 500, "internal", None));
    cloud.set_private_session(true).await.expect("on, offline");
    assert_eq!(privacy_rows(&core).await, vec![on()]);
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM sync_outbox WHERE entity_id = ?1")
        .bind(account(&core).await.id.as_uuid())
        .fetch_one(core.pool())
        .await
        .expect("count");
    assert_eq!(rows, 1, "one row per account, its entity the account");

    // The next run reads the server's state (the compare-and-set: still the base), sends the
    // newest change, and stores its answer.
    let calls = server.with(|s| s.calls.len());
    assert_eq!(
        run(&cloud).await.outcome,
        RunOutcome::Done { errors: false }
    );
    let run_calls: Vec<&str> = server.with(|s| s.calls[calls..].to_vec());
    let privacy: Vec<&str> = run_calls
        .iter()
        .copied()
        .filter(|c| c.starts_with("privacy"))
        .collect();
    assert_eq!(privacy, ["privacy-get", "privacy-patch"], "{run_calls:?}");
    assert_eq!(patches(&server), vec![on()]);
    assert!(privacy_rows(&core).await.is_empty());
    let state = cloud.privacy().await.expect("privacy");
    assert!(state.private_session_on && !state.pending);
    assert_eq!(
        server.with(|s| s.social.private_session),
        PrivateSession::On
    );

    // The run after it reads again.
    run(&cloud).await;
    assert_eq!(server.with(|s| s.count("privacy-get")), 3);
}

#[tokio::test]
async fn a_waiting_row_is_sent_after_its_check_and_a_failed_one_blocks_the_read() {
    let (core, cloud, server) = social().await;
    run(&cloud).await;
    server.with(|s| s.fail("privacy-patch", 503, "busy", None));
    cloud.set_private_session(true).await.expect("on, offline");
    // The web UI changes the default meanwhile; the private session stays as the desktop read it,
    // so the waiting row still applies.
    server.with(|s| s.set_privacy(protocol::Visibility::Private, PrivateSession::Off));

    // A 500 on the row: it backs off, and the stored state stays the local one.
    server.with(|s| s.fail("privacy-patch", 500, "internal", None));
    let report = run(&cloud).await;
    assert_eq!(report.outcome, RunOutcome::Done { errors: true });
    assert_eq!(server.with(|s| s.count("privacy-get")), 2, "the check");
    let (attempts,): (i64,) =
        sqlx::query_as("SELECT attempts FROM sync_outbox WHERE kind = 'privacy.update'")
            .fetch_one(core.pool())
            .await
            .expect("row");
    assert_eq!(attempts, 1);
    // In its backoff, the row is not sent, and nothing is read.
    run(&cloud).await;
    assert_eq!(server.with(|s| s.count("privacy-patch")), 2);
    assert_eq!(server.with(|s| s.count("privacy-get")), 2);
    assert!(cloud.privacy().await.expect("privacy").private_session_on);
    assert_eq!(
        cloud.privacy().await.expect("privacy").default_visibility,
        Some(Visibility::Public),
        "the local state until the row is sent"
    );

    // Due again: the check, then the PATCH, and its answer (with the web UI's default) is stored.
    sqlx::query("UPDATE sync_outbox SET next_attempt_at = 0")
        .execute(core.pool())
        .await
        .expect("due");
    let calls = server.with(|s| s.calls.len());
    run(&cloud).await;
    let run_calls: Vec<&str> = server.with(|s| s.calls[calls..].to_vec());
    let patch_at = run_calls
        .iter()
        .position(|c| *c == "privacy-patch")
        .expect("patch");
    assert_eq!(
        run_calls[..patch_at],
        ["server-info", "privacy-get"],
        "{run_calls:?}"
    );
    assert_eq!(server.with(|s| s.count("privacy-get")), 3);
    let state = cloud.privacy().await.expect("privacy");
    assert!(state.private_session_on && !state.pending);
    assert_eq!(state.default_visibility, Some(Visibility::Private));
}

#[tokio::test]
async fn a_refused_row_is_a_rejection_and_the_read_restores_the_server_state() {
    let (core, cloud, server) = social().await;
    run(&cloud).await;
    server.with(|s| s.fail("privacy-patch", 503, "busy", None));
    cloud.set_private_session(true).await.expect("on, offline");
    assert!(cloud.privacy().await.expect("privacy").private_session_on);

    server.with(|s| s.fail("privacy-patch", 422, "validation.failed", None));
    let calls = server.with(|s| s.calls.len());
    assert_eq!(
        run(&cloud).await.outcome,
        RunOutcome::Done { errors: false }
    );
    let run_calls: Vec<&str> = server.with(|s| s.calls[calls..].to_vec());
    assert_eq!(
        run_calls[..3],
        ["server-info", "privacy-get", "privacy-patch"],
        "{run_calls:?}"
    );
    assert!(privacy_rows(&core).await.is_empty());
    let id = account(&core).await.id;
    let refused = {
        let mut conn = core.pool().acquire().await.expect("acquire");
        rejections::list(&mut conn, id).await.expect("rejections")
    };
    assert_eq!(refused.len(), 1);
    assert_eq!(refused[0].kind, OutboxKind::PrivacyUpdate);
    assert_eq!(refused[0].entity_id, id.as_uuid());
    assert_eq!(refused[0].code, "validation.failed");
    let state = cloud.privacy().await.expect("privacy");
    assert!(!state.private_session_on && !state.private_now && !state.pending);
}

#[tokio::test]
async fn the_toggle_needs_an_active_account_and_shows_other_errors() {
    let (core, cloud, server) = setup().await;
    assert_eq!(
        cloud
            .set_private_session(true)
            .await
            .expect_err("no account")
            .code(),
        "cloud.no_account"
    );
    server.set_social_flags(true, false);
    connect(&cloud, &server).await;

    // An error answer that is not "cannot be reached": shown, nothing stored, no row.
    server.with(|s| s.fail("privacy-patch", 403, "auth.forbidden", None));
    let error = cloud.set_private_session(true).await.expect_err("refused");
    assert_eq!(error.code(), "cloud.server_error");
    assert!(privacy_rows(&core).await.is_empty());
    assert_eq!(account(&core).await.privacy_session, None);

    let id = account(&core).await.id;
    {
        let mut conn = core.pool().acquire().await.expect("acquire");
        accounts::set_status(&mut conn, id, accounts::AccountStatus::NeedsReauth, 0)
            .await
            .expect("status");
    }
    assert_eq!(
        cloud
            .set_private_session(true)
            .await
            .expect_err("needs reauth")
            .code(),
        "cloud.needs_reauth"
    );
    assert!(!cloud.privacy().await.expect("privacy").available);
}

#[tokio::test]
async fn a_manual_session_added_while_private_is_private() {
    let (core, cloud, server) = social().await;
    let game = insert_game(&core, "Game").await;
    let public = core
        .add_manual_session(game, MANUAL_EARLIEST_START, 60)
        .await
        .expect("public");
    assert_eq!(public.visibility, Visibility::Public);

    server.with(|s| s.fail("privacy-patch", 503, "busy", None));
    cloud.set_private_session(true).await.expect("on, offline");
    let private = core
        .add_manual_session(game, MANUAL_EARLIEST_START + 3_600_000, 60)
        .await
        .expect("private");
    assert_eq!(private.visibility, Visibility::Private);
    assert_eq!(
        core.cloud()
            .visibility_at(crate::db::now())
            .await
            .expect("now"),
        Visibility::Private
    );
}

#[tokio::test]
async fn an_offline_off_does_not_overwrite_a_newer_on_from_the_web_ui() {
    let (core, cloud, server) = social().await;
    // The desktop reads "on" (the web UI), then turns it off while the server cannot be reached.
    server.with(|s| s.set_privacy(protocol::Visibility::Public, PrivateSession::On));
    run(&cloud).await;
    server.with(|s| s.fail("privacy-patch", 503, "busy", None));
    let state = cloud
        .set_private_session(false)
        .await
        .expect("off, offline");
    assert!(!state.private_session_on && state.pending);
    assert_eq!(privacy_payloads(&core).await[0]["base"], "on");

    // The web UI turns it into a timed private session: another mode than the base.
    let until = WireTime::now().unix_ms() + 3_600_000;
    server.with(|s| {
        s.set_privacy(
            protocol::Visibility::Public,
            PrivateSession::Until {
                until: WireTime::from_unix_ms(until).expect("time"),
            },
        );
    });
    // The reconnect drops the row.
    let patches_before = server.with(|s| s.count("privacy-patch"));
    assert_eq!(
        run(&cloud).await.outcome,
        RunOutcome::Done { errors: false }
    );
    assert_eq!(
        server.with(|s| s.count("privacy-patch")),
        patches_before,
        "no PATCH"
    );
    assert!(privacy_rows(&core).await.is_empty(), "the row is gone");
    let refused = {
        let id = account(&core).await.id;
        let mut conn = core.pool().acquire().await.expect("acquire");
        rejections::list(&mut conn, id).await.expect("rejections")
    };
    assert!(refused.is_empty(), "a dropped row is no rejection");
    assert!(matches!(
        server.with(|s| s.social.private_session),
        PrivateSession::Until { .. }
    ));
    let state = cloud.privacy().await.expect("privacy");
    assert!(state.private_session_on && state.private_now && !state.pending);
}

#[tokio::test]
async fn an_offline_off_after_the_web_ui_turned_on_is_dropped() {
    let (core, cloud, server) = social().await;
    run(&cloud).await;
    // Off as read; the user turns it on, then off, offline.
    server.with(|s| {
        s.fail("privacy-patch", 503, "busy", None);
        s.fail("privacy-patch", 503, "busy", None);
    });
    cloud.set_private_session(true).await.expect("on, offline");
    cloud
        .set_private_session(false)
        .await
        .expect("off, offline");
    assert_eq!(privacy_rows(&core).await, vec![off()]);
    // The web UI turns it on meanwhile.
    server.with(|s| s.set_privacy(protocol::Visibility::Public, PrivateSession::On));
    let patches_before = server.with(|s| s.count("privacy-patch"));
    run(&cloud).await;
    assert_eq!(server.with(|s| s.count("privacy-patch")), patches_before);
    assert_eq!(
        server.with(|s| s.social.private_session),
        PrivateSession::On,
        "the server stays on"
    );
    assert!(privacy_rows(&core).await.is_empty());
    let state = cloud.privacy().await.expect("privacy");
    assert!(
        state.private_session_on && !state.pending,
        "the local state shows on"
    );
}

#[tokio::test]
async fn an_offline_toggle_before_the_first_read_is_dropped_at_its_check() {
    let (core, cloud, server) = social().await;
    server.with(|s| s.fail("privacy-patch", 503, "busy", None));
    cloud
        .set_private_session(false)
        .await
        .expect("off, offline");
    assert_eq!(
        privacy_payloads(&core).await[0]["base"],
        serde_json::Value::Null
    );
    server.with(|s| s.set_privacy(protocol::Visibility::Public, PrivateSession::On));
    run(&cloud).await;
    assert_eq!(patches(&server), Vec::<serde_json::Value>::new());
    assert!(cloud.privacy().await.expect("privacy").private_session_on);
}

#[tokio::test]
async fn an_offline_on_before_the_first_read_is_always_sent() {
    let (_core, cloud, server) = social().await;
    server.with(|s| s.fail("privacy-patch", 503, "busy", None));
    cloud.set_private_session(true).await.expect("on, offline");
    server.with(|s| s.set_privacy(protocol::Visibility::Public, PrivateSession::Off));
    run(&cloud).await;
    assert_eq!(
        patches(&server),
        vec![serde_json::json!({ "private_session": { "mode": "on" } })]
    );
    assert!(cloud.privacy().await.expect("privacy").private_session_on);
}

#[tokio::test]
async fn going_public_sets_the_local_boundary_for_sessions_that_started_before() {
    let (core, cloud, server) = social().await;
    run(&cloud).await;
    cloud.set_private_session(true).await.expect("on");
    let started = crate::db::now();
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    // Offline: the local change sets the boundary too.
    server.with(|s| s.fail("privacy-patch", 503, "busy", None));
    cloud
        .set_private_session(false)
        .await
        .expect("off, offline");
    let boundary = account(&core).await.privacy_private_until.expect("set");
    assert!(boundary > started);
    assert_eq!(
        cloud.visibility_at(started).await.expect("visibility"),
        Visibility::Private
    );
    assert_eq!(
        cloud.visibility_at(boundary + 1).await.expect("visibility"),
        Visibility::Public
    );
    assert!(!cloud.privacy().await.expect("privacy").private_now);
}

#[tokio::test]
async fn two_quick_toggles_deliver_their_events_in_order() {
    let (core, cloud, _server) = social().await;
    run(&cloud).await;
    let mut events = core.events().subscribe();
    for _ in 0..5 {
        let (a, b) = tokio::join!(
            cloud.set_private_session(true),
            cloud.set_private_session(false)
        );
        a.expect("on");
        b.expect("off");
        let last = privacy_events(&mut events).pop().expect("an event");
        assert_eq!(last, cloud.privacy().await.expect("privacy"));
    }
}
