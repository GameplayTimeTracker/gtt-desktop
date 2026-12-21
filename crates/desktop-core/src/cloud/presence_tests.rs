//! The presence task ([ADR 0089] § 4, [ADR 0090] § Presence), against the fake server of
//! [`super::fake_server`], with a short heartbeat on the real clock.
//!
//! [ADR 0089]: ../../../../docs/decisions/0089-d2-owner-decisions-the-picture-crop-step-last-write-wins-the-private-session-toggle-and-no-presence-for-private-runs.md
//! [ADR 0090]: ../../../../docs/decisions/0090-d2-presence-privacy-pictures-and-sgdb-images-on-the-desktop.md

use std::sync::Arc;
use std::time::Duration;

use protocol::{PrivateSession, WireTime};

use super::accounts::{self, SessionSync};
use super::fake_server::{FakeServer, PresenceCall};
use super::outbox::Jitter;
use super::presence::PresenceTiming;
use super::service::Timing;
use super::sync_tests::{account, connect, run, timing};
use super::{Cloud, OutboxKind, mapping};
use crate::Core;
use crate::db::testing::insert_game;
use crate::events::{EventBus, GamesChanged};
use crate::ids::{GameId, SessionId};
use crate::model::Visibility;
use crate::sessions::{RecoveredSession, Recovery, Session};

/// The heartbeat of the tests.
const BEAT: Duration = Duration::from_millis(300);

struct Middle;

impl Jitter for Middle {
    fn unit(&self) -> f64 {
        0.5
    }
}

fn beat_timing() -> PresenceTiming {
    PresenceTiming {
        heartbeat: BEAT,
        ..PresenceTiming::default()
    }
}

/// A core, a service with the short heartbeat, and a server; `games` are created before the
/// pairing, so that its first run maps them. With `social`, the run also reads the privacy
/// settings.
async fn setup(social: bool, games: usize) -> (Core, Cloud, FakeServer, Vec<GameId>) {
    setup_with(social, games, beat_timing(), None).await
}

/// [`setup`] with other presence timing, and the service on its own event bus.
async fn setup_with(
    social: bool,
    games: usize,
    presence: PresenceTiming,
    events: Option<EventBus>,
) -> (Core, Cloud, FakeServer, Vec<GameId>) {
    let core = Core::open_temporary().await.expect("core");
    let cloud = Cloud::with_jitter(
        core.pool().clone(),
        core.local_user_id(),
        events.unwrap_or_else(|| core.events().clone()),
        core.secrets().clone(),
        Timing {
            presence,
            ..timing()
        },
        Arc::new(Middle),
        core.backups().data_folder().to_path_buf(),
    );
    let server = FakeServer::start().await;
    let mut ids = Vec::new();
    for n in 0..games {
        let id = insert_game(&core, &format!("Game {n}")).await;
        sqlx::query("UPDATE game SET sgdb_id = ?2 WHERE id = ?1")
            .bind(id)
            .bind(i64::try_from(n).expect("n") + 100)
            .execute(core.pool())
            .await
            .expect("sgdb");
        ids.push(id);
    }
    server.set_social_flags(social, false);
    connect(&cloud, &server).await;
    run(&cloud).await;
    (core, cloud, server, ids)
}

/// Starts a tracked session of `game` a minute ago, with the visibility of the privacy state at
/// its start (as the tracker writes it), and emits `session-started`.
async fn start(core: &Core, cloud: &Cloud, game: GameId) -> Session {
    start_at(core, cloud, game, crate::db::now() - 60_000).await
}

/// [`start`] with its start time.
async fn start_at(core: &Core, cloud: &Cloud, game: GameId, started_at: i64) -> Session {
    let visibility = cloud.visibility_at(started_at).await.expect("visibility");
    let session = core
        .sessions()
        .start_tracked(
            SessionId::generate(),
            game,
            started_at,
            started_at,
            visibility,
        )
        .await
        .expect("start");
    cloud.events().emit(session.started_event());
    session
}

/// Ends the session and emits `session-ended`.
async fn end(core: &Core, cloud: &Cloud, session: &Session) {
    let closed = core
        .sessions()
        .close(session.id, crate::db::now())
        .await
        .expect("close");
    cloud.events().emit(closed.ended_event().expect("ended"));
}

/// `game_session.presence_sent` of the session.
async fn presence_sent(core: &Core, session: &Session) -> bool {
    sqlx::query_scalar("SELECT presence_sent FROM game_session WHERE id = ?1")
        .bind(session.id)
        .fetch_one(core.pool())
        .await
        .expect("presence_sent")
}

/// Waits until `check` holds for the database, at most 5 s.
async fn until_db<F: Future<Output = bool>>(what: &str, mut check: impl FnMut() -> F) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !check().await {
        assert!(tokio::time::Instant::now() < deadline, "timed out: {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn calls(server: &FakeServer, game: GameId) -> Vec<PresenceCall> {
    server.with(|s| s.presence_calls_for(game.as_uuid()))
}

fn methods(server: &FakeServer, game: GameId) -> Vec<&'static str> {
    calls(server, game).iter().map(|c| c.method).collect()
}

fn total(server: &FakeServer) -> usize {
    server.with(|s| s.social.presence_calls.len())
}

/// Waits until `check` holds, at most 5 s.
async fn until(what: &str, mut check: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !check() {
        assert!(tokio::time::Instant::now() < deadline, "timed out: {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn a_public_run_sends_a_put_at_start_heartbeats_and_a_delete_at_the_end() {
    let (core, cloud, server, games) = setup(true, 1).await;
    let game = games[0];
    cloud.start_presence();
    let session = start(&core, &cloud, game).await;
    until("a PUT and a heartbeat", || calls(&server, game).len() >= 2).await;
    let expected = WireTime::from_unix_ms(session.started_at).expect("time");
    for call in calls(&server, game) {
        let body = call.body.expect("a body");
        assert_eq!(body.started_at, expected);
        assert_eq!(body.visibility, protocol::Visibility::Public);
    }
    assert!(methods(&server, game).iter().all(|m| *m == "PUT"));
    assert!(server.with(|s| s.social.presence_live.contains_key(&game.as_uuid())));

    end(&core, &cloud, &session).await;
    until("the DELETE", || {
        methods(&server, game).last() == Some(&"DELETE")
    })
    .await;
    let before = calls(&server, game).len();
    tokio::time::sleep(BEAT * 3).await;
    assert_eq!(calls(&server, game).len(), before, "nothing after the end");
    assert_eq!(
        methods(&server, game)
            .iter()
            .filter(|m| **m == "DELETE")
            .count(),
        1
    );
    assert!(server.with(|s| s.social.presence_live.is_empty()));
    cloud.stop_presence().await;
    assert_eq!(calls(&server, game).len(), before, "nothing at shutdown");
}

#[tokio::test]
async fn a_run_that_starts_in_a_private_session_sends_nothing_ever() {
    let (core, cloud, server, games) = setup(true, 1).await;
    let game = games[0];
    cloud.start_presence();
    cloud.set_private_session(true).await.expect("private");
    let session = start(&core, &cloud, game).await;
    assert_eq!(session.visibility, Visibility::Private);
    tokio::time::sleep(BEAT * 2).await;
    // The private session ends while the game runs: the run stays silent.
    cloud.set_private_session(false).await.expect("public");
    tokio::time::sleep(BEAT * 3).await;
    end(&core, &cloud, &session).await;
    cloud.stop_presence().await;
    assert_eq!(calls(&server, game), vec![]);
}

#[tokio::test]
async fn a_private_default_visibility_sends_nothing() {
    let (core, cloud, server, games) = setup(true, 1).await;
    let game = games[0];
    server.with(|s| s.set_privacy(protocol::Visibility::Private, PrivateSession::Off));
    run(&cloud).await;
    cloud.start_presence();
    let session = start(&core, &cloud, game).await;
    assert_eq!(session.visibility, Visibility::Private);
    tokio::time::sleep(BEAT * 3).await;
    end(&core, &cloud, &session).await;
    cloud.stop_presence().await;
    assert_eq!(calls(&server, game), vec![]);
}

#[tokio::test]
async fn turning_private_mid_run_sends_one_delete_and_nothing_more() {
    let (core, cloud, server, games) = setup(true, 1).await;
    let game = games[0];
    cloud.start_presence();
    let session = start(&core, &cloud, game).await;
    until("the first PUT", || !calls(&server, game).is_empty()).await;
    cloud.set_private_session(true).await.expect("private");
    until("the DELETE", || {
        methods(&server, game).last() == Some(&"DELETE")
    })
    .await;
    // Public again: the run stays silent, also at its end and at shutdown.
    cloud.set_private_session(false).await.expect("public");
    tokio::time::sleep(BEAT * 3).await;
    end(&core, &cloud, &session).await;
    cloud.stop_presence().await;
    let methods = methods(&server, game);
    assert_eq!(methods.last(), Some(&"DELETE"));
    assert_eq!(methods.iter().filter(|m| **m == "DELETE").count(), 1);
    assert!(methods[..methods.len() - 1].iter().all(|m| *m == "PUT"));
}

#[tokio::test]
async fn an_ack_with_private_from_the_web_ui_sends_one_delete_and_nothing_more() {
    let (core, cloud, server, games) = setup(true, 1).await;
    let game = games[0];
    cloud.start_presence();
    let session = start(&core, &cloud, game).await;
    until("the first PUT", || !calls(&server, game).is_empty()).await;
    // The web UI starts a private session; the desktop has not read it.
    server.with(|s| s.set_privacy(protocol::Visibility::Public, PrivateSession::On));
    until("the DELETE", || {
        methods(&server, game).last() == Some(&"DELETE")
    })
    .await;
    let seen = methods(&server, game);
    assert!(seen.len() >= 3, "{seen:?}");
    assert!(seen[..seen.len() - 1].iter().all(|m| *m == "PUT"));
    tokio::time::sleep(BEAT * 3).await;
    end(&core, &cloud, &session).await;
    cloud.stop_presence().await;
    assert_eq!(methods(&server, game), seen, "nothing after the DELETE");
}

#[tokio::test]
async fn without_social_nothing_is_sent() {
    let (core, cloud, server, games) = setup(false, 1).await;
    let game = games[0];
    cloud.start_presence();
    let session = start(&core, &cloud, game).await;
    assert_eq!(session.visibility, Visibility::Public);
    tokio::time::sleep(BEAT * 3).await;
    end(&core, &cloud, &session).await;
    cloud.stop_presence().await;
    assert_eq!(total(&server), 0);
}

#[tokio::test]
async fn an_unmapped_game_sends_nothing_until_it_is_mapped() {
    let (core, cloud, server, games) = setup(true, 1).await;
    let game = games[0];
    let id = account(&core).await.id;
    let remote = {
        let mut conn = core.pool().acquire().await.expect("acquire");
        let row = mapping::get(&mut conn, id, game)
            .await
            .expect("mapping")
            .expect("mapped");
        mapping::clear(&mut conn, id, game).await.expect("clear");
        row.remote_user_game_id
    };
    cloud.start_presence();
    let session = start(&core, &cloud, game).await;
    tokio::time::sleep(BEAT * 3).await;
    assert_eq!(calls(&server, game), vec![]);

    {
        let mut conn = core.pool().acquire().await.expect("acquire");
        mapping::set(&mut conn, id, game, remote, 0)
            .await
            .expect("set");
    }
    until("a PUT", || methods(&server, game).first() == Some(&"PUT")).await;
    end(&core, &cloud, &session).await;
    until("the DELETE", || {
        methods(&server, game).last() == Some(&"DELETE")
    })
    .await;
    cloud.stop_presence().await;
}

#[tokio::test]
async fn not_mapped_clears_the_mapping_and_queues_a_resolve() {
    let (core, cloud, server, games) = setup(true, 1).await;
    let game = games[0];
    // The server lost the mapping.
    server.with(|s| s.mappings.clear());
    cloud.start_presence();
    let session = start(&core, &cloud, game).await;
    until("the PUT", || !calls(&server, game).is_empty()).await;
    let id = account(&core).await.id;
    let resolve = || async {
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM sync_outbox WHERE kind = ?1 AND entity_id = ?2",
        )
        .bind(OutboxKind::GameResolve)
        .bind(game.as_uuid())
        .fetch_one(core.pool())
        .await
        .expect("rows")
    };
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while resolve().await == 0 {
        assert!(tokio::time::Instant::now() < deadline, "no game.resolve");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let mut conn = core.pool().acquire().await.expect("acquire");
    assert_eq!(mapping::get(&mut conn, id, game).await.expect("get"), None);
    drop(conn);

    // The next sync maps the game again; the run goes on with its next heartbeat.
    run(&cloud).await;
    until("a live entry", || {
        server.with(|s| s.social.presence_live.contains_key(&game.as_uuid()))
    })
    .await;
    end(&core, &cloud, &session).await;
    until("the DELETE", || {
        methods(&server, game).last() == Some(&"DELETE")
    })
    .await;
    cloud.stop_presence().await;
}

#[tokio::test]
async fn a_429_stops_every_call_until_retry_after() {
    let (core, cloud, server, games) = setup(true, 1).await;
    let game = games[0];
    cloud.start_presence();
    let session = start(&core, &cloud, game).await;
    until("the first PUT", || !calls(&server, game).is_empty()).await;
    let before = calls(&server, game).len();
    server.with(|s| s.limit_presence(1, 1));
    until("the limited PUT", || {
        calls(&server, game).len() == before + 1
    })
    .await;
    // Three heartbeats would fall in the second of the wait.
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(
        calls(&server, game).len(),
        before + 1,
        "no call during the wait"
    );
    until("the calls resume", || {
        calls(&server, game).len() > before + 1
    })
    .await;
    end(&core, &cloud, &session).await;
    until("the DELETE", || {
        methods(&server, game).last() == Some(&"DELETE")
    })
    .await;
    cloud.stop_presence().await;
}

#[tokio::test]
async fn the_token_bucket_allows_30_calls_at_once() {
    let (core, cloud, server, games) = setup(true, 40).await;
    cloud.start_presence();
    for game in &games {
        start(&core, &cloud, *game).await;
    }
    until("30 calls", || total(&server) >= 30).await;
    // The next token comes 2 s after the burst.
    tokio::time::sleep(Duration::from_millis(1200)).await;
    let sent = total(&server);
    assert!(sent <= 31, "{sent} calls");
    tokio::time::sleep(Duration::from_millis(2500)).await;
    let later = total(&server);
    assert!(later > 30 && later <= 33, "{later} calls");
    cloud.stop_presence().await;
}

#[tokio::test]
async fn recovery_deletes_the_presence_of_sessions_that_sent_a_put_only() {
    let (_core, cloud, server, games) = setup(true, 4).await;
    let recovered = |n: usize, visibility, presence_sent| RecoveredSession {
        session_id: SessionId::generate(),
        game_id: games[n],
        visibility,
        presence_sent,
    };
    cloud.keep_recovery(Recovery {
        closed: vec![
            recovered(0, Visibility::Public, true),
            recovered(1, Visibility::Private, false),
            // A public run that never sent a PUT, or already sent its last DELETE.
            recovered(3, Visibility::Public, false),
        ],
        discarded: vec![
            recovered(0, Visibility::Public, true),
            recovered(2, Visibility::Public, true),
        ],
    });
    cloud.start_presence();
    until("the DELETEs", || total(&server) == 2).await;
    tokio::time::sleep(BEAT).await;
    assert_eq!(methods(&server, games[0]), ["DELETE"]);
    assert_eq!(methods(&server, games[1]), Vec::<&str>::new());
    assert_eq!(methods(&server, games[2]), ["DELETE"]);
    assert_eq!(methods(&server, games[3]), Vec::<&str>::new());
    assert!(cloud.take_recovery().is_none(), "taken");
    cloud.stop_presence().await;
}

#[tokio::test]
async fn shutdown_deletes_the_presence_of_a_running_public_game() {
    let (core, cloud, server, games) = setup(true, 2).await;
    cloud.start_presence();
    start(&core, &cloud, games[0]).await;
    until("the PUT", || !calls(&server, games[0]).is_empty()).await;
    // A private run sends nothing at shutdown either.
    cloud.set_private_session(true).await.expect("private");
    until("the DELETE", || {
        methods(&server, games[0]).last() == Some(&"DELETE")
    })
    .await;
    cloud.set_private_session(false).await.expect("public");
    // After the toggle: a start before it would be private (the local boundary).
    start_at(&core, &cloud, games[1], crate::db::now() + 1).await;
    until("the PUT", || !calls(&server, games[1]).is_empty()).await;
    let first = methods(&server, games[0]);
    cloud.stop_presence().await;
    let second = methods(&server, games[1]);
    assert_eq!(second.last(), Some(&"DELETE"));
    assert!(second[..second.len() - 1].iter().all(|m| *m == "PUT"));
    assert_eq!(
        methods(&server, games[0]),
        first,
        "the silenced run sends nothing"
    );
    assert_eq!(first.iter().filter(|m| **m == "DELETE").count(), 1);
    assert!(server.with(|s| s.social.presence_live.is_empty()));
}

#[tokio::test]
async fn the_web_ui_turning_private_without_a_sync_run_silences_a_new_run() {
    let (core, cloud, server, games) = setup(true, 1).await;
    let game = games[0];
    // The web UI starts a private session; no sync run reads it.
    server.with(|s| s.set_privacy(protocol::Visibility::Public, PrivateSession::On));
    let gets = server.with(|s| s.count("privacy-get"));
    cloud.start_presence();
    let session = start(&core, &cloud, game).await;
    assert_eq!(
        session.visibility,
        Visibility::Public,
        "the stored state was public"
    );
    until("the read before the first PUT", || {
        server.with(|s| s.count("privacy-get")) > gets
    })
    .await;
    tokio::time::sleep(BEAT * 3).await;
    end(&core, &cloud, &session).await;
    cloud.stop_presence().await;
    assert_eq!(calls(&server, game), vec![], "no presence call at all");
    let state = cloud.privacy().await.expect("privacy");
    assert!(state.private_session_on, "the read was stored");
    assert!(!presence_sent(&core, &session).await);
}

#[tokio::test]
async fn settings_never_read_send_nothing_until_a_read_succeeds() {
    let (core, cloud, server, games) = setup(true, 1).await;
    let game = games[0];
    sqlx::query(
        "UPDATE cloud_accounts SET privacy_default = NULL, privacy_session = NULL,
                                   privacy_session_until = NULL, privacy_read_at = NULL",
    )
    .execute(core.pool())
    .await
    .expect("never read");
    let gets = server.with(|s| s.count("privacy-get"));
    server.with(|s| {
        for _ in 0..3 {
            s.fail("privacy-get", 503, "busy", None);
        }
    });
    cloud.start_presence();
    let session = start(&core, &cloud, game).await;
    until("three failed reads", || {
        server.with(|s| s.count("privacy-get")) >= gets + 3
    })
    .await;
    assert_eq!(
        calls(&server, game),
        vec![],
        "no PUT before a read succeeds"
    );
    // The fourth read succeeds and says public: the run sends.
    until("a PUT", || methods(&server, game).first() == Some(&"PUT")).await;
    assert!(account(&core).await.privacy_read_at.is_some());
    end(&core, &cloud, &session).await;
    until("the DELETE", || {
        methods(&server, game).last() == Some(&"DELETE")
    })
    .await;
    cloud.stop_presence().await;
}

#[tokio::test]
async fn a_session_that_started_while_private_stays_private_when_written_after_the_toggle_off() {
    let (core, cloud, server, games) = setup(true, 1).await;
    let game = games[0];
    cloud.start_presence();
    cloud.set_private_session(true).await.expect("private");
    // The game starts at T0 while private; the private session ends before the tracker writes
    // the session (at T0 + min_session_s).
    let t0 = crate::db::now();
    tokio::time::sleep(Duration::from_millis(20)).await;
    cloud.set_private_session(false).await.expect("public");
    let session = start_at(&core, &cloud, game, t0).await;
    assert_eq!(session.visibility, Visibility::Private);
    tokio::time::sleep(BEAT * 3).await;
    end(&core, &cloud, &session).await;
    tokio::time::sleep(BEAT).await;
    assert_eq!(calls(&server, game), vec![], "nothing for the private run");
    // A game that starts after the toggle is public.
    let later = start_at(&core, &cloud, game, crate::db::now() + 1).await;
    assert_eq!(later.visibility, Visibility::Public);
    until("the later run's PUT", || {
        methods(&server, game).first() == Some(&"PUT")
    })
    .await;
    end(&core, &cloud, &later).await;
    cloud.stop_presence().await;
}

#[tokio::test]
async fn a_put_that_waited_for_a_token_checks_the_privacy_state_again() {
    // One call at once, then one a second: the second run's PUT waits for a token.
    let timing = PresenceTiming {
        heartbeat: Duration::from_secs(60),
        burst: 1,
        refill: Duration::from_millis(1500),
        ..PresenceTiming::default()
    };
    let (core, cloud, server, games) = setup_with(true, 3, timing, None).await;
    cloud.start_presence();
    start(&core, &cloud, games[0]).await;
    until("the first PUT", || !calls(&server, games[0]).is_empty()).await;
    // Two more runs are due at once; the first waits for a token.
    let gets = server.with(|s| s.count("privacy-get"));
    start(&core, &cloud, games[1]).await;
    start(&core, &cloud, games[2]).await;
    until("the read before their first PUT", || {
        server.with(|s| s.count("privacy-get")) > gets
    })
    .await;
    cloud.set_private_session(true).await.expect("private");
    until("the DELETE of the first run", || {
        methods(&server, games[0]).last() == Some(&"DELETE")
    })
    .await;
    tokio::time::sleep(Duration::from_millis(2000)).await;
    cloud.stop_presence().await;
    assert_eq!(methods(&server, games[1]), Vec::<&str>::new());
    assert_eq!(methods(&server, games[2]), Vec::<&str>::new());
    assert_eq!(methods(&server, games[0]), ["PUT", "DELETE"]);
}

#[tokio::test]
async fn missed_events_turn_the_runs_private_when_the_stored_state_is_private() {
    // A long heartbeat: only the resync after the lag can notice the change soon.
    let timing = PresenceTiming {
        heartbeat: Duration::from_secs(60),
        ..PresenceTiming::default()
    };
    let bus = EventBus::new(2);
    let (core, cloud, server, games) = setup_with(true, 1, timing, Some(bus.clone())).await;
    let game = games[0];
    cloud.start_presence();
    start(&core, &cloud, game).await;
    until("the PUT", || !calls(&server, game).is_empty()).await;
    // The settings turn private without an event the task sees: it lags behind the bus.
    sqlx::query("UPDATE cloud_accounts SET privacy_session = 'on'")
        .execute(core.pool())
        .await
        .expect("private");
    for _ in 0..10 {
        bus.emit(GamesChanged { game_ids: vec![] });
    }
    until("the DELETE", || {
        methods(&server, game).last() == Some(&"DELETE")
    })
    .await;
    cloud.stop_presence().await;
    assert_eq!(methods(&server, game), ["PUT", "DELETE"]);
}

#[tokio::test]
async fn presence_sent_follows_the_first_put_and_the_last_delete() {
    let (core, cloud, server, games) = setup(true, 2).await;
    cloud.start_presence();
    let first = start(&core, &cloud, games[0]).await;
    until("the PUT", || !calls(&server, games[0]).is_empty()).await;
    until_db("presence_sent = 1", || presence_sent(&core, &first)).await;
    end(&core, &cloud, &first).await;
    until("the DELETE", || {
        methods(&server, games[0]).last() == Some(&"DELETE")
    })
    .await;
    until_db("presence_sent = 0", || async {
        !presence_sent(&core, &first).await
    })
    .await;

    // Turning private: the DELETE resets it too.
    let second = start(&core, &cloud, games[1]).await;
    until_db("presence_sent = 1", || presence_sent(&core, &second)).await;
    cloud.set_private_session(true).await.expect("private");
    until("the DELETE", || {
        methods(&server, games[1]).last() == Some(&"DELETE")
    })
    .await;
    until_db("presence_sent = 0", || async {
        !presence_sent(&core, &second).await
    })
    .await;
    cloud.stop_presence().await;
}

#[tokio::test]
async fn session_sync_off_sends_no_presence() {
    let (core, cloud, server, games) = setup(true, 2).await;
    let id = account(&core).await.id;
    let set = async |sync| {
        let mut conn = core.pool().acquire().await.expect("acquire");
        accounts::set_session_sync(&mut conn, id, sync, 0)
            .await
            .expect("session sync");
    };
    set(SessionSync::Off).await;
    cloud.start_presence();
    let session = start(&core, &cloud, games[0]).await;
    tokio::time::sleep(BEAT * 3).await;
    end(&core, &cloud, &session).await;
    assert_eq!(calls(&server, games[0]), vec![]);

    // Turned off while a public run sends: one DELETE, then nothing.
    set(SessionSync::On).await;
    let session = start(&core, &cloud, games[1]).await;
    until("the PUT", || !calls(&server, games[1]).is_empty()).await;
    set(SessionSync::Off).await;
    until("the DELETE", || {
        methods(&server, games[1]).last() == Some(&"DELETE")
    })
    .await;
    let seen = methods(&server, games[1]);
    tokio::time::sleep(BEAT * 3).await;
    end(&core, &cloud, &session).await;
    cloud.stop_presence().await;
    assert_eq!(methods(&server, games[1]), seen);
    assert_eq!(seen.iter().filter(|m| **m == "DELETE").count(), 1);
}
