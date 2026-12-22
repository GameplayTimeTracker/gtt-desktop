//! Tests of the cloud repository and of the outbox rows that session writes make (ADR 0047), on
//! real temporary SQLite files. The game writes are tested in `games::tests::deleted`, and the
//! replace import in `transfer::tests::replace`.

use sqlx::SqliteConnection;
use uuid::Uuid;

use super::outbox::{BACKOFF_BASE_MS, BACKOFF_MAX_MS, backoff_ms};
use super::*;
use crate::Core;
use crate::db::testing::{break_outbox, insert_cloud_account, insert_game, outbox_rows};
use crate::ids::{CloudAccountId, GameId, OutboxEntryId, SessionId};
use crate::sessions::MANUAL_EARLIEST_START;

async fn core() -> Core {
    Core::open_temporary().await.expect("open core")
}

fn new_account(url: &str) -> NewCloudAccount {
    NewCloudAccount {
        server_url: url.to_owned(),
        remote_user_id: Uuid::now_v7(),
        remote_device_id: Uuid::now_v7(),
        display_name: "Player".to_owned(),
        plain_http_acknowledged: true,
    }
}

async fn conn(core: &Core) -> sqlx::pool::PoolConnection<sqlx::Sqlite> {
    core.pool().acquire().await.expect("acquire")
}

/// Always the same jitter.
struct Fixed(f64);

impl Jitter for Fixed {
    fn unit(&self) -> f64 {
        self.0
    }
}

async fn active(core: &Core) -> CloudAccountId {
    insert_cloud_account(core, AccountStatus::Active, SessionSync::On).await
}

/// Starts and ends a tracked session.
async fn play(core: &Core, game: GameId, started_at: i64, ended_at: i64) -> SessionId {
    let session = core
        .sessions()
        .start_tracked(
            SessionId::generate(),
            game,
            started_at,
            started_at,
            crate::model::Visibility::Public,
        )
        .await
        .expect("start");
    core.sessions()
        .close(session.id, ended_at)
        .await
        .expect("close");
    session.id
}

fn upsert(id: SessionId) -> (OutboxKind, Uuid) {
    (OutboxKind::SessionUpsert, id.as_uuid())
}

fn tombstone(id: SessionId) -> (OutboxKind, Uuid) {
    (OutboxKind::SessionDelete, id.as_uuid())
}

async fn session_count(core: &Core) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM game_session")
        .fetch_one(core.pool())
        .await
        .expect("count")
}

// The repository.

#[tokio::test]
async fn an_account_is_written_read_changed_and_deleted() {
    let core = core().await;
    let mut conn = conn(&core).await;
    assert_eq!(accounts::current(&mut conn).await.expect("current"), None);

    let account = accounts::insert(
        &mut conn,
        core.local_user_id(),
        &new_account("https://a.example"),
        100,
    )
    .await
    .expect("insert");
    assert_eq!(account.status, AccountStatus::Active);
    assert_eq!(account.session_sync, SessionSync::On);
    assert!(account.plain_http_acknowledged);
    assert_eq!(account.last_connected_at, Some(100));
    assert_eq!(account.last_synced_at, None);
    assert_eq!(
        accounts::get(&mut conn, account.id).await.expect("get"),
        Some(account.clone())
    );
    assert_eq!(
        accounts::current(&mut conn).await.expect("current"),
        Some(account.clone())
    );

    // One account in M6.
    let error = accounts::insert(
        &mut conn,
        core.local_user_id(),
        &new_account("https://b.example"),
        200,
    )
    .await
    .expect_err("second account");
    assert_eq!(error.code(), "cloud.account_exists");
    assert_eq!(accounts::list(&mut conn).await.expect("list").len(), 1);

    assert!(
        accounts::set_status(&mut conn, account.id, AccountStatus::NeedsReauth, 300)
            .await
            .expect("status")
    );
    assert!(
        accounts::set_session_sync(&mut conn, account.id, SessionSync::Off, 300)
            .await
            .expect("sync")
    );
    assert!(
        accounts::set_last_synced(&mut conn, account.id, 400)
            .await
            .expect("synced")
    );
    let changed = accounts::get(&mut conn, account.id)
        .await
        .expect("get")
        .expect("there");
    assert_eq!(changed.status, AccountStatus::NeedsReauth);
    assert_eq!(changed.session_sync, SessionSync::Off);
    assert_eq!(changed.last_synced_at, Some(400));
    assert_eq!(changed.updated_at, Some(300));

    let pairing = new_account("https://a.example");
    assert!(
        accounts::update_pairing(&mut conn, account.id, &pairing, 500)
            .await
            .expect("pairing")
    );
    let paired = accounts::get(&mut conn, account.id)
        .await
        .expect("get")
        .expect("there");
    assert_eq!(paired.status, AccountStatus::Active);
    assert_eq!(paired.remote_device_id, pairing.remote_device_id);
    assert_eq!(paired.session_sync, SessionSync::Off, "the choice stays");
    assert_eq!(paired.last_connected_at, Some(500));

    assert!(
        accounts::delete(&mut conn, account.id)
            .await
            .expect("delete")
    );
    assert!(
        !accounts::delete(&mut conn, account.id)
            .await
            .expect("again")
    );
    let missing = CloudAccountId::generate();
    assert!(
        !accounts::set_status(&mut conn, missing, AccountStatus::Active, 1)
            .await
            .expect("missing")
    );
    // The row is gone, so a new account can be added.
    accounts::insert(
        &mut conn,
        core.local_user_id(),
        &new_account("https://b.example"),
        600,
    )
    .await
    .expect("insert after delete");
}

#[tokio::test]
async fn a_mapping_is_set_replaced_and_cleared() {
    let core = core().await;
    let account = active(&core).await;
    let game = insert_game(&core, "Game").await;
    let mut conn = conn(&core).await;
    assert_eq!(
        mapping::get(&mut conn, account, game).await.expect("get"),
        None
    );
    let first = Uuid::now_v7();
    mapping::set(&mut conn, account, game, first, 10)
        .await
        .expect("set");
    let second = Uuid::now_v7();
    mapping::set(&mut conn, account, game, second, 20)
        .await
        .expect("replace");
    assert_eq!(
        mapping::get(&mut conn, account, game).await.expect("get"),
        Some(GameMapping {
            cloud_account_id: account,
            game_id: game,
            remote_user_game_id: second,
            mapped_at: 20,
        })
    );
    assert!(
        mapping::clear(&mut conn, account, game)
            .await
            .expect("clear")
    );
    assert!(
        !mapping::clear(&mut conn, account, game)
            .await
            .expect("again")
    );
}

async fn entries(conn: &mut SqliteConnection, account: CloudAccountId) -> Vec<OutboxEntry> {
    let mut all = Vec::new();
    for kind in [
        OutboxKind::GameResolve,
        OutboxKind::SessionDelete,
        OutboxKind::SessionUpsert,
    ] {
        all.extend(
            outbox::due(conn, account, kind, i64::MAX, 1000)
                .await
                .expect("due"),
        );
    }
    all
}

#[tokio::test]
async fn enqueuing_the_same_work_twice_keeps_one_row() {
    let core = core().await;
    let account = active(&core).await;
    let mut conn = conn(&core).await;
    let entity = Uuid::now_v7();
    outbox::enqueue(&mut conn, account, OutboxKind::SessionUpsert, entity, 1_000)
        .await
        .expect("enqueue");
    let [entry] = entries(&mut conn, account).await.try_into().expect("one");
    outbox::mark_attempt(&mut conn, entry.id, "offline", 2_000, &Fixed(0.5))
        .await
        .expect("attempt");

    // Again, later: still one row, with its attempts, and due now.
    outbox::enqueue(&mut conn, account, OutboxKind::SessionUpsert, entity, 3_000)
        .await
        .expect("enqueue again");
    let [again] = entries(&mut conn, account).await.try_into().expect("one");
    assert_eq!(again.id, entry.id);
    assert_eq!(again.attempts, 1);
    assert_eq!(again.created_at, 1_000);
    assert_eq!(again.next_attempt_at, 3_000);
    assert_eq!(again.payload, None);

    // An earlier due time is not moved later.
    outbox::enqueue(&mut conn, account, OutboxKind::SessionUpsert, entity, 9_000)
        .await
        .expect("enqueue later");
    let [later] = entries(&mut conn, account).await.try_into().expect("one");
    assert_eq!(later.next_attempt_at, 3_000);

    // Another kind for the same entity is other work.
    outbox::enqueue(&mut conn, account, OutboxKind::SessionDelete, entity, 9_000)
        .await
        .expect("enqueue delete");
    assert_eq!(
        outbox::count_pending(&mut conn, account)
            .await
            .expect("count"),
        2
    );
}

#[tokio::test]
async fn due_rows_come_oldest_first_by_kind_and_time() {
    let core = core().await;
    let account = active(&core).await;
    let mut conn = conn(&core).await;
    let (a, b, c, d) = (
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
    );
    outbox::enqueue(&mut conn, account, OutboxKind::SessionUpsert, b, 200)
        .await
        .expect("b");
    outbox::enqueue(&mut conn, account, OutboxKind::SessionUpsert, a, 100)
        .await
        .expect("a");
    outbox::enqueue(&mut conn, account, OutboxKind::SessionUpsert, c, 5_000)
        .await
        .expect("c");
    outbox::enqueue(&mut conn, account, OutboxKind::GameResolve, d, 50)
        .await
        .expect("d");

    let due = outbox::due(&mut conn, account, OutboxKind::SessionUpsert, 1_000, 10)
        .await
        .expect("due");
    assert_eq!(
        due.iter().map(|e| e.entity_id).collect::<Vec<_>>(),
        vec![a, b]
    );
    let limited = outbox::due(&mut conn, account, OutboxKind::SessionUpsert, 9_000, 2)
        .await
        .expect("due");
    assert_eq!(
        limited.iter().map(|e| e.entity_id).collect::<Vec<_>>(),
        vec![a, b]
    );
    let resolve = outbox::due(&mut conn, account, OutboxKind::GameResolve, 1_000, 10)
        .await
        .expect("due");
    assert_eq!(resolve.len(), 1);
    assert_eq!(resolve[0].kind, OutboxKind::GameResolve);

    // A row that waits for its backoff is not due.
    outbox::mark_attempt(&mut conn, due[0].id, "x", 1_000, &Fixed(0.5))
        .await
        .expect("attempt");
    let due = outbox::due(&mut conn, account, OutboxKind::SessionUpsert, 1_000, 10)
        .await
        .expect("due");
    assert_eq!(due.iter().map(|e| e.entity_id).collect::<Vec<_>>(), vec![b]);

    // Another account's rows are not listed.
    let other = CloudAccountId::generate();
    assert!(
        outbox::due(&mut conn, other, OutboxKind::SessionUpsert, i64::MAX, 10)
            .await
            .expect("due")
            .is_empty()
    );
}

#[test]
fn the_backoff_doubles_from_30_seconds_up_to_an_hour_with_20_percent_jitter() {
    assert_eq!(BACKOFF_BASE_MS, 30_000);
    assert_eq!(BACKOFF_MAX_MS, 3_600_000);
    // No jitter in the middle.
    let expected = [
        30_000, 60_000, 120_000, 240_000, 480_000, 960_000, 1_920_000, 3_600_000, 3_600_000,
    ];
    for (attempts, want) in expected.iter().enumerate() {
        let attempts = i64::try_from(attempts).expect("small");
        assert_eq!(backoff_ms(attempts, 0.5), *want, "attempts {attempts}");
    }
    assert_eq!(backoff_ms(1_000, 0.5), 3_600_000);
    assert_eq!(backoff_ms(i64::MAX, 0.5), 3_600_000);
    // ±20 %.
    assert_eq!(backoff_ms(0, 0.0), 24_000);
    assert_eq!(backoff_ms(0, 1.0), 36_000);
    assert_eq!(backoff_ms(10, 0.0), 2_880_000);
    assert_eq!(backoff_ms(10, 1.0), 4_320_000);
    // Out of range is clamped, and a negative count is the first delay.
    assert_eq!(backoff_ms(0, -5.0), 24_000);
    assert_eq!(backoff_ms(0, 7.0), 36_000);
    assert_eq!(backoff_ms(-1, 0.5), 30_000);
    // The system jitter stays in range.
    for _ in 0..1000 {
        let unit = SystemJitter.unit();
        assert!((0.0..=1.0).contains(&unit), "{unit}");
    }
}

#[tokio::test]
async fn a_failed_attempt_counts_and_waits_for_the_backoff() {
    let core = core().await;
    let account = active(&core).await;
    let mut conn = conn(&core).await;
    outbox::enqueue(
        &mut conn,
        account,
        OutboxKind::SessionDelete,
        Uuid::now_v7(),
        0,
    )
    .await
    .expect("enqueue");
    let [entry] = entries(&mut conn, account).await.try_into().expect("one");

    let next = outbox::mark_attempt(&mut conn, entry.id, "timeout", 1_000, &Fixed(0.5))
        .await
        .expect("first");
    assert_eq!(next, Some(31_000));
    let next = outbox::mark_attempt(&mut conn, entry.id, "timeout", 40_000, &Fixed(1.0))
        .await
        .expect("second");
    assert_eq!(next, Some(40_000 + 72_000));
    let long = "e".repeat(5_000);
    outbox::mark_attempt(&mut conn, entry.id, &long, 200_000, &Fixed(0.0))
        .await
        .expect("third");
    let [entry] = entries(&mut conn, account).await.try_into().expect("one");
    assert_eq!(entry.attempts, 3);
    assert_eq!(entry.next_attempt_at, 200_000 + 96_000);
    assert_eq!(entry.last_error.map(|e| e.chars().count()), Some(1000));

    // A row that is gone.
    assert_eq!(
        outbox::mark_attempt(&mut conn, OutboxEntryId::generate(), "x", 0, &Fixed(0.5))
            .await
            .expect("gone"),
        None
    );
    assert_eq!(
        outbox::delete(&mut conn, &[entry.id, OutboxEntryId::generate()])
            .await
            .expect("delete"),
        1
    );
    assert_eq!(
        outbox::count_pending(&mut conn, account)
            .await
            .expect("count"),
        0
    );
}

#[tokio::test]
async fn rejections_keep_the_newest_200_per_account() {
    let core = core().await;
    let account = active(&core).await;
    let mut conn = conn(&core).await;
    for i in 0..205 {
        rejections::insert(
            &mut conn,
            account,
            OutboxKind::SessionUpsert,
            Uuid::now_v7(),
            "sessions.too_long",
            Some(&format!("number {i}")),
            i,
        )
        .await
        .expect("insert");
    }
    let list = rejections::list(&mut conn, account).await.expect("list");
    assert_eq!(list.len(), 200);
    assert_eq!(list[0].rejected_at, 204, "newest first");
    assert_eq!(list[199].rejected_at, 5, "the oldest five are gone");
    assert_eq!(list[0].message.as_deref(), Some("number 204"));
    assert_eq!(list[0].code, "sessions.too_long");
    assert_eq!(list[0].kind, OutboxKind::SessionUpsert);

    rejections::insert(
        &mut conn,
        account,
        OutboxKind::GameResolve,
        Uuid::now_v7(),
        "",
        None,
        1_000,
    )
    .await
    .expect("empty code");
    let list = rejections::list(&mut conn, account).await.expect("list");
    assert_eq!(list.len(), 200);
    assert_eq!(list[0].code, "unknown");
    assert_eq!(list[0].message, None);
}

#[tokio::test]
async fn forgetting_the_account_drops_its_mappings_outbox_and_rejections() {
    let core = core().await;
    let account = active(&core).await;
    let game = insert_game(&core, "Game").await;
    let mut conn = conn(&core).await;
    mapping::set(&mut conn, account, game, Uuid::now_v7(), 1)
        .await
        .expect("map");
    outbox::enqueue(
        &mut conn,
        account,
        OutboxKind::GameResolve,
        game.as_uuid(),
        1,
    )
    .await
    .expect("enqueue");
    rejections::insert(
        &mut conn,
        account,
        OutboxKind::GameResolve,
        game.as_uuid(),
        "x",
        None,
        1,
    )
    .await
    .expect("reject");
    assert!(accounts::delete(&mut conn, account).await.expect("forget"));
    for table in ["game_cloud_mapping", "sync_outbox", "sync_rejection"] {
        let n: i64 =
            sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT count(*) FROM {table}")))
                .fetch_one(&mut *conn)
                .await
                .expect("count");
        assert_eq!(n, 0, "{table}");
    }
    // The game stays.
    assert!(core.games().get(game).await.is_ok());
}

// The social columns of migration 0011 (ADR 0090).

/// An account read again.
async fn reread(core: &Core, id: CloudAccountId) -> CloudAccount {
    accounts::get(&mut *conn(core).await, id)
        .await
        .expect("get")
        .expect("account")
}

#[tokio::test]
async fn a_new_account_has_the_defaults_of_migration_11() {
    let core = core().await;
    let id = active(&core).await;
    let account = reread(&core, id).await;
    assert!(!account.social);
    assert!(!account.pictures);
    assert_eq!(account.privacy_default, None);
    assert_eq!(account.privacy_session, None);
    assert_eq!(account.privacy_session_until, None);
    assert_eq!(account.privacy_read_at, None);
    assert_eq!(account.picture_id, None);
}

#[tokio::test]
async fn record_server_flags_writes_only_a_change() {
    let core = core().await;
    let id = active(&core).await;
    let mut conn = conn(&core).await;
    assert!(
        !accounts::record_server_flags(&mut conn, id, false, false)
            .await
            .expect("same")
    );
    assert!(
        accounts::record_server_flags(&mut conn, id, true, false)
            .await
            .expect("social")
    );
    assert!(
        !accounts::record_server_flags(&mut conn, id, true, false)
            .await
            .expect("same again")
    );
    assert!(
        accounts::record_server_flags(&mut conn, id, true, true)
            .await
            .expect("pictures")
    );
    drop(conn);
    let account = reread(&core, id).await;
    assert!(account.social && account.pictures);
    assert!(
        !accounts::record_server_flags(
            &mut *self::conn(&core).await,
            CloudAccountId::generate(),
            true,
            true
        )
        .await
        .expect("no account")
    );
}

fn privacy(
    default: protocol::Visibility,
    session: protocol::PrivateSession,
) -> protocol::PrivacySettings {
    protocol::PrivacySettings {
        default_visibility: default,
        private_session: session,
        effective_visibility: default,
    }
}

#[tokio::test]
async fn store_privacy_round_trips_every_mode() {
    use crate::model::Visibility;
    use protocol::{PrivateSession, WireTime};

    let core = core().await;
    let id = active(&core).await;
    let until = 1_700_000_000_000;
    let cases = [
        (
            privacy(protocol::Visibility::Public, protocol::PrivateSession::Off),
            (Visibility::Public, PrivateSessionMode::Off, None),
        ),
        (
            privacy(protocol::Visibility::Private, protocol::PrivateSession::On),
            (Visibility::Private, PrivateSessionMode::On, None),
        ),
        (
            privacy(
                protocol::Visibility::Public,
                PrivateSession::Until {
                    until: WireTime::from_unix_ms(until).expect("time"),
                },
            ),
            (Visibility::Public, PrivateSessionMode::Until, Some(until)),
        ),
        // Back to `off` clears the end.
        (
            privacy(protocol::Visibility::Public, protocol::PrivateSession::Off),
            (Visibility::Public, PrivateSessionMode::Off, None),
        ),
    ];
    for (n, (settings, (default, session, end))) in cases.into_iter().enumerate() {
        let now = 1_000 + n as i64;
        assert!(
            accounts::store_privacy(&mut *conn(&core).await, id, &settings, now)
                .await
                .expect("store")
        );
        let account = reread(&core, id).await;
        assert_eq!(account.privacy_default, Some(default), "{settings:?}");
        assert_eq!(account.privacy_session, Some(session), "{settings:?}");
        assert_eq!(account.privacy_session_until, end, "{settings:?}");
        assert_eq!(account.privacy_read_at, Some(now));
    }
    assert!(
        !accounts::store_privacy(
            &mut *conn(&core).await,
            CloudAccountId::generate(),
            &privacy(protocol::Visibility::Public, protocol::PrivateSession::Off),
            1,
        )
        .await
        .expect("no account")
    );
}

#[tokio::test]
async fn the_privacy_columns_are_checked() {
    let core = core().await;
    let id = active(&core).await;
    for (set, what) in [
        ("privacy_default = 'friends'", "default"),
        ("privacy_session = 'later'", "session"),
        ("privacy_session = 'until'", "until without an end"),
        (
            "privacy_session = 'on', privacy_session_until = 5",
            "an end without until",
        ),
        ("privacy_session_until = 5", "an end without a session"),
        ("social = 2", "social"),
        ("pictures = 2", "pictures"),
        ("picture_id = x'00'", "picture_id"),
    ] {
        let result = sqlx::query(sqlx::AssertSqlSafe(format!(
            "UPDATE cloud_accounts SET {set} WHERE id = ?1"
        )))
        .bind(id)
        .execute(core.pool())
        .await;
        assert!(result.is_err(), "{what}: accepted");
    }
}

#[test]
fn is_private_at_follows_the_stored_settings() {
    use crate::model::Visibility::{Private, Public};
    use PrivateSessionMode::{Off, On, Until};

    let base = CloudAccount {
        id: CloudAccountId::generate(),
        local_user_id: crate::ids::LocalUserId::generate(),
        server_url: "https://a.example".to_owned(),
        remote_user_id: Uuid::now_v7(),
        remote_device_id: Uuid::now_v7(),
        display_name: "Player".to_owned(),
        status: AccountStatus::Active,
        plain_http_acknowledged: false,
        session_sync: SessionSync::On,
        backfill_choice: None,
        save_storage: false,
        cloud_backups: CloudBackups::Off,
        cloud_backups_since: None,
        existing_snapshots_choice: None,
        uploads_paused: None,
        uploads_paused_at: None,
        last_connected_at: None,
        last_synced_at: None,
        created_at: 0,
        updated_at: None,
        social: true,
        pictures: false,
        privacy_default: None,
        privacy_session: None,
        privacy_session_until: None,
        privacy_read_at: None,
        picture_id: None,
        privacy_private_until: None,
        last_answer_at: None,
    };
    let t = 10_000_000;
    let margin = accounts::PRIVATE_UNTIL_MARGIN_MS;
    let cases = [
        // (social, default, session, until, private)
        (true, None, None, None, false),
        (true, Some(Public), Some(Off), None, false),
        (true, Some(Private), Some(Off), None, true),
        (true, Some(Public), Some(On), None, true),
        (true, Some(Public), Some(Until), Some(t + 1), true),
        // A timed private session counts until its end plus the margin (clock skew).
        (true, Some(Public), Some(Until), Some(t), true),
        (true, Some(Public), Some(Until), Some(t - margin + 1), true),
        (true, Some(Public), Some(Until), Some(t - margin), false),
        (true, Some(Public), Some(Until), Some(t - margin - 1), false),
        (false, Some(Private), Some(On), None, false),
    ];
    for (social, default, session, until, private) in cases {
        let account = CloudAccount {
            social,
            privacy_default: default,
            privacy_session: session,
            privacy_session_until: until,
            privacy_read_at: default.map(|_| 1),
            ..base.clone()
        };
        assert_eq!(
            accounts::is_private_at(&account, t),
            private,
            "{social} {default:?} {session:?} {until:?}"
        );
    }

    // The local boundary: a start at or before the moment the desktop learned that it is public
    // again is private; the settings alone say public.
    let public = CloudAccount {
        privacy_default: Some(Public),
        privacy_session: Some(Off),
        privacy_read_at: Some(1),
        privacy_private_until: Some(t),
        ..base.clone()
    };
    assert!(accounts::is_private_at(&public, t - 1));
    assert!(accounts::is_private_at(&public, t));
    assert!(!accounts::is_private_at(&public, t + 1));
    assert!(!accounts::settings_private_at(&public, t - 1));
    assert!(!accounts::is_private_at(
        &CloudAccount {
            social: false,
            ..public
        },
        t - 1
    ));
}

#[tokio::test]
async fn store_privacy_sets_the_private_until_boundary_when_private_turns_public() {
    let core = core().await;
    let id = active(&core).await;
    let settings = |default, session| protocol::PrivacySettings {
        default_visibility: default,
        private_session: session,
        effective_visibility: protocol::Visibility::Public,
    };
    let store = async |s: &protocol::PrivacySettings, now| {
        accounts::store_privacy(&mut *conn(&core).await, id, s, now)
            .await
            .expect("store")
    };
    // The first read, public: no boundary.
    store(
        &settings(protocol::Visibility::Public, protocol::PrivateSession::Off),
        1_000,
    )
    .await;
    assert_eq!(reread(&core, id).await.privacy_private_until, None);
    // Private, then public again: the boundary is the moment of the public read.
    store(
        &settings(protocol::Visibility::Public, protocol::PrivateSession::On),
        2_000,
    )
    .await;
    assert_eq!(reread(&core, id).await.privacy_private_until, None);
    store(
        &settings(protocol::Visibility::Public, protocol::PrivateSession::Off),
        3_000,
    )
    .await;
    assert_eq!(reread(&core, id).await.privacy_private_until, Some(3_000));
    // Public stays public: the boundary stays.
    store(
        &settings(protocol::Visibility::Public, protocol::PrivateSession::Off),
        4_000,
    )
    .await;
    assert_eq!(reread(&core, id).await.privacy_private_until, Some(3_000));
    // A private default that turns public moves it.
    store(
        &settings(protocol::Visibility::Private, protocol::PrivateSession::Off),
        5_000,
    )
    .await;
    store(
        &settings(protocol::Visibility::Public, protocol::PrivateSession::Off),
        6_000,
    )
    .await;
    assert_eq!(reread(&core, id).await.privacy_private_until, Some(6_000));
}

#[tokio::test]
async fn set_picture_id_sets_and_clears() {
    let core = core().await;
    let id = active(&core).await;
    let picture = Uuid::now_v7();
    assert!(
        accounts::set_picture_id(&mut *conn(&core).await, id, Some(picture))
            .await
            .expect("set")
    );
    assert_eq!(reread(&core, id).await.picture_id, Some(picture));
    assert!(
        accounts::set_picture_id(&mut *conn(&core).await, id, None)
            .await
            .expect("clear")
    );
    assert_eq!(reread(&core, id).await.picture_id, None);
}

// The session writes.

#[tokio::test]
async fn a_tracked_session_goes_into_the_outbox_when_it_ends() {
    let core = core().await;
    active(&core).await;
    let game = insert_game(&core, "Game").await;
    let session = core
        .sessions()
        .start_tracked(
            SessionId::generate(),
            game,
            1_000,
            11_000,
            crate::model::Visibility::Public,
        )
        .await
        .expect("start");
    core.sessions()
        .heartbeat(session.id, 20_000)
        .await
        .expect("heartbeat");
    assert!(outbox_rows(&core).await.is_empty(), "a running session");

    core.sessions()
        .close(session.id, 30_000)
        .await
        .expect("close");
    assert_eq!(outbox_rows(&core).await, vec![upsert(session.id)]);
    // A repeated close writes nothing more.
    core.sessions()
        .close(session.id, 30_000)
        .await
        .expect("close again");
    assert_eq!(outbox_rows(&core).await, vec![upsert(session.id)]);
}

#[tokio::test]
async fn a_session_of_a_deleted_game_is_queued_too() {
    let core = core().await;
    active(&core).await;
    let game = insert_game(&core, "Game").await;
    let session = core
        .sessions()
        .start_tracked(
            SessionId::generate(),
            game,
            1_000,
            11_000,
            crate::model::Visibility::Public,
        )
        .await
        .expect("start");
    core.games().delete(game).await.expect("delete game");
    core.sessions()
        .close(session.id, 30_000)
        .await
        .expect("close");
    assert_eq!(outbox_rows(&core).await, vec![upsert(session.id)]);
}

/// Inserts a running session directly, as a crashed run leaves it.
async fn insert_running(core: &Core, game: GameId, started_at: i64, last: i64) -> SessionId {
    let id = SessionId::generate();
    sqlx::query(
        "INSERT INTO game_session (id, game_id, local_user_id, started_at, last_activity_at,
                                   created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?4)",
    )
    .bind(id)
    .bind(game)
    .bind(core.local_user_id())
    .bind(started_at)
    .bind(last)
    .execute(core.pool())
    .await
    .expect("insert");
    id
}

#[tokio::test]
async fn crash_recovery_queues_the_sessions_it_closes() {
    let core = core().await;
    active(&core).await;
    let a = insert_game(&core, "A").await;
    let b = insert_game(&core, "B").await;
    let closed = insert_running(&core, a, 1_000, 31_000).await;
    let discarded = insert_running(&core, b, 5_000, 5_000).await;

    let recovery = core.sessions().recover_crashed().await.expect("recover");
    assert_eq!(
        recovery
            .closed
            .iter()
            .map(|s| (s.session_id, s.game_id))
            .collect::<Vec<_>>(),
        vec![(closed, a)]
    );
    assert_eq!(
        recovery
            .discarded
            .iter()
            .map(|s| (s.session_id, s.game_id))
            .collect::<Vec<_>>(),
        vec![(discarded, b)]
    );
    // The discarded session ran, so it was never queued: no tombstone either.
    assert_eq!(outbox_rows(&core).await, vec![upsert(closed)]);
}

#[tokio::test]
async fn a_manual_session_is_queued() {
    let core = core().await;
    active(&core).await;
    let game = insert_game(&core, "Game").await;
    let session = core
        .sessions()
        .add_manual(
            game,
            MANUAL_EARLIEST_START,
            3_600,
            crate::model::Visibility::Public,
        )
        .await
        .expect("add");
    assert_eq!(outbox_rows(&core).await, vec![upsert(session.id)]);
}

#[tokio::test]
async fn a_delete_replaces_the_pending_upsert_with_a_tombstone() {
    let core = core().await;
    active(&core).await;
    let game = insert_game(&core, "Game").await;
    let kept = play(&core, game, 1_000, 2_000).await;
    let deleted = play(&core, game, 3_000, 4_000).await;
    core.sessions().delete(deleted).await.expect("delete");
    let mut expected = vec![upsert(kept), tombstone(deleted)];
    expected.sort_by_key(|(kind, id)| (kind.as_str(), *id));
    assert_eq!(outbox_rows(&core).await, expected);
}

#[tokio::test]
async fn nothing_is_queued_without_an_account() {
    let core = core().await;
    let game = insert_game(&core, "Game").await;
    let session = play(&core, game, 1_000, 2_000).await;
    core.sessions()
        .add_manual(
            game,
            MANUAL_EARLIEST_START,
            60,
            crate::model::Visibility::Public,
        )
        .await
        .expect("manual");
    core.sessions().delete(session).await.expect("delete");
    assert!(outbox_rows(&core).await.is_empty());
}

#[tokio::test]
async fn a_disconnected_account_gets_only_tombstones() {
    let core = core().await;
    insert_cloud_account(&core, AccountStatus::Disconnected, SessionSync::On).await;
    let game = insert_game(&core, "Game").await;
    let session = play(&core, game, 1_000, 2_000).await;
    let manual = core
        .sessions()
        .add_manual(
            game,
            MANUAL_EARLIEST_START,
            60,
            crate::model::Visibility::Public,
        )
        .await
        .expect("manual");
    assert!(outbox_rows(&core).await.is_empty());
    core.sessions().delete(session).await.expect("delete");
    core.sessions().delete(manual.id).await.expect("delete");
    let mut expected = vec![tombstone(session), tombstone(manual.id)];
    expected.sort_by_key(|(kind, id)| (kind.as_str(), *id));
    assert_eq!(outbox_rows(&core).await, expected);
}

#[tokio::test]
async fn session_sync_off_queues_no_session_but_tombstones() {
    let core = core().await;
    insert_cloud_account(&core, AccountStatus::Active, SessionSync::Off).await;
    let game = insert_game(&core, "Game").await;
    let session = play(&core, game, 1_000, 2_000).await;
    assert!(outbox_rows(&core).await.is_empty());
    core.sessions().delete(session).await.expect("delete");
    assert_eq!(outbox_rows(&core).await, vec![tombstone(session)]);
}

#[tokio::test]
async fn an_account_that_needs_reauth_keeps_queuing() {
    let core = core().await;
    insert_cloud_account(&core, AccountStatus::NeedsReauth, SessionSync::On).await;
    let game = insert_game(&core, "Game").await;
    let session = play(&core, game, 1_000, 2_000).await;
    assert_eq!(outbox_rows(&core).await, vec![upsert(session)]);
}

// Atomicity: a change whose outbox row cannot be written does not happen.

#[tokio::test]
async fn an_end_that_cannot_be_queued_is_not_written() {
    let core = core().await;
    active(&core).await;
    let game = insert_game(&core, "Game").await;
    let session = core
        .sessions()
        .start_tracked(
            SessionId::generate(),
            game,
            1_000,
            11_000,
            crate::model::Visibility::Public,
        )
        .await
        .expect("start: no outbox row");
    break_outbox(&core).await;
    let error = core
        .sessions()
        .close(session.id, 30_000)
        .await
        .expect_err("outbox broken");
    assert!(error.is_internal(), "{error:?}");
    let row = core.sessions().get(session.id).await.expect("get");
    assert_eq!(row.ended_at, None, "the end rolled back");
    assert_eq!(row.last_activity_at, Some(11_000));
}

#[tokio::test]
async fn a_manual_session_that_cannot_be_queued_is_not_added() {
    let core = core().await;
    active(&core).await;
    let game = insert_game(&core, "Game").await;
    break_outbox(&core).await;
    let error = core
        .sessions()
        .add_manual(
            game,
            MANUAL_EARLIEST_START,
            60,
            crate::model::Visibility::Public,
        )
        .await
        .expect_err("outbox broken");
    assert!(error.is_internal(), "{error:?}");
    assert_eq!(session_count(&core).await, 0);
}

#[tokio::test]
async fn a_delete_that_cannot_be_queued_keeps_the_session() {
    let core = core().await;
    // A disconnected account still takes tombstones.
    insert_cloud_account(&core, AccountStatus::Disconnected, SessionSync::Off).await;
    let game = insert_game(&core, "Game").await;
    let session = play(&core, game, 1_000, 2_000).await;
    break_outbox(&core).await;
    let error = core
        .sessions()
        .delete(session)
        .await
        .expect_err("outbox broken");
    assert!(error.is_internal(), "{error:?}");
    assert!(core.sessions().get(session).await.is_ok());
}

#[tokio::test]
async fn a_recovery_that_cannot_be_queued_closes_nothing() {
    let core = core().await;
    active(&core).await;
    let game = insert_game(&core, "Game").await;
    let other = insert_game(&core, "Other").await;
    let running = insert_running(&core, game, 1_000, 31_000).await;
    let zero = insert_running(&core, other, 5_000, 5_000).await;
    break_outbox(&core).await;
    core.sessions()
        .recover_crashed()
        .await
        .expect_err("outbox broken");
    assert_eq!(
        core.sessions().get(running).await.expect("get").ended_at,
        None
    );
    assert!(core.sessions().get(zero).await.is_ok(), "nothing discarded");
}
