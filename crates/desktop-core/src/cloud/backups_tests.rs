//! Cloud backups ([ADR 0067], [ADR 0068]): the save storage flag and the switch that turns on
//! once, the `snapshot.upload` rows that a snapshot, a switch and the modal queue, the rows that
//! wait, the modal's numbers, and the retention that `games:resolve` and `:map` send.
//!
//! [ADR 0067]: ../../../../docs/decisions/0067-d1-cloud-backups-switches-existing-snapshots-shared-rules-and-cloud-restore.md
//! [ADR 0068]: ../../../../docs/decisions/0068-the-upload-worker-and-cloud-restore.md

use std::path::Path;

use protocol::saves::{GameRetention, RetentionPolicy, RetentionRule};
use uuid::Uuid;

use super::fake_server::ApproveAll;
use super::sync::{RunOutcome, Trigger};
use super::sync_tests::{account, connect, run, setup};
use super::{
    AccountStatus, BackfillChoice, CloudBackups, ExistingSnapshotsChoice, MapChoice, OutboxKind,
    SessionSync, UploadsPaused, accounts, outbox,
};
use crate::Core;
use crate::backups::SnapshotTrigger;
use crate::backups::save_path::KnownFolders;
use crate::db::testing::{insert_cloud_account, insert_game, outbox_rows};
use crate::events::CoreEvent;
use crate::games::validate::Platform;
use crate::ids::{CloudAccountId, GameId, SnapshotId};

// Helpers.

/// The known folders of a test: only a home folder that no test path is in.
pub(super) fn known() -> KnownFolders {
    KnownFolders {
        platform: Platform::NATIVE,
        home: Some(if cfg!(windows) {
            r"C:\Users\nobody-gtt-test".to_owned()
        } else {
            "/home/nobody-gtt-test".to_owned()
        }),
        user_folders: Vec::new(),
        windows_folder: cfg!(windows).then(|| r"C:\Windows".to_owned()),
        shared_folders: Vec::new(),
    }
}

/// A game with a real save folder (one file) and a backup config.
async fn game_with_saves(core: &Core, folder: &Path) -> GameId {
    std::fs::write(folder.join("slot1.sav"), b"save").expect("write");
    let game = insert_game(core, "Hades").await;
    core.backups()
        .set_save_path_picked_with(game, folder, known())
        .await
        .expect("pick");
    game
}

/// A config row with `cloud_sync`, without a real folder.
async fn config(core: &Core, game: GameId, cloud_sync: bool) {
    sqlx::query(
        "INSERT INTO game_backup_config (game_id, save_path, created_at, cloud_sync)
         VALUES (?1, '/s', 0, ?2)",
    )
    .bind(game)
    .bind(cloud_sync)
    .execute(core.pool())
    .await
    .expect("config");
}

/// A snapshot row with its files `(path, sha256 byte, size)`; the blobs are shared by hash.
async fn snapshot(
    core: &Core,
    game: GameId,
    trigger: &str,
    created_at: i64,
    synced: bool,
    files: &[(&str, u8, i64)],
) -> SnapshotId {
    let id = SnapshotId::generate();
    sqlx::query(
        "INSERT INTO backup_snapshot (id, game_id, trigger, file_count, total_size, created_at,
                                      cloud_synced_at)
         VALUES (?1, ?2, ?3, ?4, 0, ?5, ?6)",
    )
    .bind(id)
    .bind(game)
    .bind(trigger)
    .bind(i64::try_from(files.len()).expect("len"))
    .bind(created_at)
    .bind(synced.then_some(created_at + 1))
    .execute(core.pool())
    .await
    .expect("snapshot");
    for (path, byte, size) in files {
        let sha = format!("{byte:02x}").repeat(32);
        sqlx::query(
            "INSERT INTO backup_blob (sha256, size, created_at) VALUES (?1, ?2, 0)
             ON CONFLICT (sha256) DO NOTHING",
        )
        .bind(&sha)
        .bind(size)
        .execute(core.pool())
        .await
        .expect("blob");
        sqlx::query(
            "INSERT INTO backup_snapshot_file (snapshot_id, relative_path, sha256, size, mtime)
             VALUES (?1, ?2, ?3, ?4, 0)",
        )
        .bind(id)
        .bind(path)
        .bind(&sha)
        .bind(size)
        .execute(core.pool())
        .await
        .expect("file");
    }
    id
}

/// Sets columns of the account, as SQL.
pub(super) async fn set(core: &Core, account: CloudAccountId, assignments: &str) {
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "UPDATE cloud_accounts SET {assignments} WHERE id = ?1"
    )))
    .bind(account)
    .execute(core.pool())
    .await
    .expect("update account");
}

/// An `active` account whose server has save storage, with the switch on since `since` and the
/// backfill question answered.
async fn backups_account(core: &Core, since: i64) -> CloudAccountId {
    let id = insert_cloud_account(core, AccountStatus::Active, SessionSync::On).await;
    set(
        core,
        id,
        &format!(
            "save_storage = 1, cloud_backups = 'on', cloud_backups_since = {since},
             backfill_choice = 'from_now'"
        ),
    )
    .await;
    id
}

/// The snapshots that have a `snapshot.upload` row, sorted.
async fn queued(core: &Core) -> Vec<Uuid> {
    outbox_rows(core)
        .await
        .into_iter()
        .filter(|(kind, _)| *kind == OutboxKind::SnapshotUpload)
        .map(|(_, id)| id)
        .collect()
}

fn sorted(mut ids: Vec<Uuid>) -> Vec<Uuid> {
    ids.sort();
    ids
}

pub(super) async fn pending(core: &Core, account: CloudAccountId) -> i64 {
    let mut conn = core.pool().acquire().await.expect("acquire");
    outbox::count_pending(&mut conn, account)
        .await
        .expect("pending")
}

pub(super) async fn current(core: &Core) -> accounts::CloudAccount {
    let mut conn = core.pool().acquire().await.expect("acquire");
    accounts::current(&mut conn)
        .await
        .expect("current")
        .expect("account")
}

// The migration's rows.

#[tokio::test]
async fn a_new_account_and_config_have_the_defaults_of_migration_10() {
    let core = Core::open_temporary().await.expect("open");
    let id = insert_cloud_account(&core, AccountStatus::Active, SessionSync::On).await;
    let account = current(&core).await;
    assert_eq!(account.id, id);
    assert!(!account.save_storage);
    assert_eq!(account.cloud_backups, CloudBackups::Off);
    assert_eq!(account.cloud_backups_since, None);
    assert_eq!(account.existing_snapshots_choice, None);
    assert_eq!(account.uploads_paused, None);
    assert_eq!(account.uploads_paused_at, None);
    assert!(!account.cloud_backups_prompt());

    let dir = tempfile::tempdir_in(crate::db::temp_folder()).expect("tempdir");
    let game = game_with_saves(&core, dir.path()).await;
    let config = core
        .backups()
        .config_get(game)
        .await
        .expect("get")
        .expect("config");
    assert!(config.cloud_sync, "the game's toggle is on by default");
}

// Save storage and the switch that turns on once.

#[tokio::test]
async fn save_storage_turns_cloud_backups_on_once_at_connect_and_never_again() {
    let (core, cloud, server) = setup().await;
    server.set_save_storage(true);
    connect(&cloud, &server).await;
    let first = account(&core).await;
    assert!(first.save_storage);
    assert_eq!(first.cloud_backups, CloudBackups::On);
    let since = first.cloud_backups_since.expect("since");
    // The backfill question comes first.
    assert!(!first.cloud_backups_prompt());
    cloud
        .backfill(BackfillChoice::FromNow)
        .await
        .expect("backfill");
    assert!(account(&core).await.cloud_backups_prompt());

    // The user turns it off: a run that sees save storage again leaves it off.
    cloud.set_cloud_backups(false).await.expect("off");
    assert_eq!(
        run(&cloud).await.outcome,
        RunOutcome::Done { errors: false }
    );
    let after = account(&core).await;
    assert_eq!(after.cloud_backups, CloudBackups::Off);
    assert_eq!(after.cloud_backups_since, Some(since));

    // The server loses save storage: the flag follows, every other column stays.
    server.set_save_storage(false);
    run(&cloud).await;
    let lost = account(&core).await;
    assert!(!lost.save_storage);
    assert_eq!(lost.cloud_backups, CloudBackups::Off);
    assert_eq!(lost.cloud_backups_since, Some(since));
    assert!(!lost.cloud_backups_prompt(), "no save storage, no modal");
    let status = cloud.status().await.expect("status").expect("account");
    assert!(!status.save_storage);
    assert!(!status.cloud_backups_prompt);
}

#[tokio::test]
async fn a_server_that_gets_save_storage_later_turns_the_switch_on_at_a_run() {
    let (core, cloud, server) = setup().await;
    connect(&cloud, &server).await;
    let before = account(&core).await;
    assert!(!before.save_storage);
    assert_eq!(before.cloud_backups, CloudBackups::Off);
    assert_eq!(before.cloud_backups_since, None);
    cloud
        .backfill(BackfillChoice::FromNow)
        .await
        .expect("backfill");

    server.set_save_storage(true);
    let mut events = core.events().subscribe();
    run(&cloud).await;
    let after = account(&core).await;
    assert!(after.save_storage);
    assert_eq!(after.cloud_backups, CloudBackups::On);
    assert!(after.cloud_backups_since.is_some());
    // The backfill question was answered already: the modal waits at once.
    assert!(after.cloud_backups_prompt());
    let status = cloud.status().await.expect("status").expect("account");
    assert!(status.save_storage);
    assert_eq!(status.cloud_backups, CloudBackups::On);
    assert!(status.cloud_backups_prompt);
    let mut seen = None;
    while let Ok(event) = events.try_recv() {
        if let CoreEvent::CloudSyncChanged(changed) = event {
            seen = Some(changed);
        }
    }
    let seen = seen.expect("cloud-sync-changed");
    assert!(seen.save_storage);
    assert_eq!(seen.cloud_backups, CloudBackups::On);
    assert!(seen.cloud_backups_prompt);
    assert_eq!(seen.uploads_paused, None);
}

#[tokio::test]
async fn record_save_storage_returns_true_only_the_first_time() {
    let core = Core::open_temporary().await.expect("open");
    let id = insert_cloud_account(&core, AccountStatus::Active, SessionSync::On).await;
    let mut conn = core.pool().acquire().await.expect("acquire");
    assert!(
        !accounts::record_save_storage(&mut conn, id, false, 10)
            .await
            .expect("record")
    );
    assert!(
        accounts::record_save_storage(&mut conn, id, true, 20)
            .await
            .expect("record")
    );
    assert!(
        !accounts::record_save_storage(&mut conn, id, true, 30)
            .await
            .expect("record")
    );
    drop(conn);
    let account = current(&core).await;
    assert_eq!(account.cloud_backups_since, Some(20));
}

#[tokio::test]
async fn uploads_paused_is_set_and_cleared() {
    let core = Core::open_temporary().await.expect("open");
    let id = insert_cloud_account(&core, AccountStatus::Active, SessionSync::On).await;
    let mut conn = core.pool().acquire().await.expect("acquire");
    accounts::set_uploads_paused(&mut conn, id, Some(UploadsPaused::QuotaExceeded), 50)
        .await
        .expect("pause");
    drop(conn);
    let paused = current(&core).await;
    assert_eq!(paused.uploads_paused, Some(UploadsPaused::QuotaExceeded));
    assert_eq!(paused.uploads_paused_at, Some(50));
    let status = core
        .cloud()
        .status()
        .await
        .expect("status")
        .expect("account");
    assert_eq!(status.uploads_paused, Some(UploadsPaused::QuotaExceeded));

    let mut conn = core.pool().acquire().await.expect("acquire");
    accounts::set_uploads_paused(&mut conn, id, None, 60)
        .await
        .expect("clear");
    drop(conn);
    let cleared = current(&core).await;
    assert_eq!(cleared.uploads_paused, None);
    assert_eq!(cleared.uploads_paused_at, None);
}

// The rows of a new snapshot.

#[tokio::test]
async fn a_new_snapshot_is_queued_only_when_every_gate_is_open() {
    let core = Core::open_temporary().await.expect("open");
    let dir = tempfile::tempdir_in(crate::db::temp_folder()).expect("tempdir");
    let game = game_with_saves(&core, dir.path()).await;
    let account = backups_account(&core, 1).await;
    let counter = std::sync::atomic::AtomicUsize::new(0);
    let make = async |trigger: SnapshotTrigger| -> Uuid {
        // New content each time: an auto snapshot of unchanged saves is not made.
        let n = counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        std::fs::write(dir.path().join("slot1.sav"), format!("save {n}")).expect("write");
        core.backups()
            .snapshot_create_as(game, trigger)
            .await
            .expect("snapshot")
            .snapshot
            .id
            .as_uuid()
    };
    let is_queued = async |id: Uuid| queued(&core).await.contains(&id);

    // Every gate open: queued, for each trigger but `cloud_restore`.
    for trigger in [
        SnapshotTrigger::Manual,
        SnapshotTrigger::Auto,
        SnapshotTrigger::PreRestore,
    ] {
        let id = make(trigger).await;
        assert!(is_queued(id).await, "{trigger:?}");
    }
    let row: (Option<String>, i64) = sqlx::query_as(
        "SELECT payload, attempts FROM sync_outbox WHERE kind = 'snapshot.upload' LIMIT 1",
    )
    .fetch_one(core.pool())
    .await
    .expect("row");
    assert_eq!(row, (None, 0), "no payload until the upload starts");

    // `cloud_restore`: never queued, and synced from the start.
    let restored = make(SnapshotTrigger::CloudRestore).await;
    assert!(!is_queued(restored).await);
    let (created, synced): (i64, Option<i64>) =
        sqlx::query_as("SELECT created_at, cloud_synced_at FROM backup_snapshot WHERE id = ?1")
            .bind(restored)
            .fetch_one(core.pool())
            .await
            .expect("restored");
    assert_eq!(synced, Some(created));
    let listed = core.backups().snapshots_list(game).await.expect("list");
    assert!(
        listed
            .iter()
            .any(|s| s.trigger == SnapshotTrigger::CloudRestore)
    );

    // `needs_reauth` still takes snapshots.
    set(&core, account, "status = 'needs_reauth'").await;
    let id = make(SnapshotTrigger::Manual).await;
    assert!(is_queued(id).await, "needs_reauth");

    // Each closed gate alone stops the row.
    for (close, open) in [
        ("status = 'disconnected'", "status = 'active'"),
        ("save_storage = 0", "save_storage = 1"),
        ("cloud_backups = 'off'", "cloud_backups = 'on'"),
    ] {
        set(&core, account, close).await;
        let id = make(SnapshotTrigger::Manual).await;
        assert!(!is_queued(id).await, "{close}");
        set(&core, account, open).await;
    }
    core.backups()
        .set_cloud_sync(game, false)
        .await
        .expect("toggle off");
    let id = make(SnapshotTrigger::Manual).await;
    assert!(!is_queued(id).await, "the game's toggle is off");
    core.backups()
        .set_cloud_sync(game, true)
        .await
        .expect("toggle on");

    // A pause does not stop new rows: they wait with the others.
    set(&core, account, "uploads_paused = 'quota_exceeded'").await;
    let id = make(SnapshotTrigger::Manual).await;
    assert!(is_queued(id).await, "paused");
}

#[tokio::test]
async fn without_an_account_a_snapshot_writes_no_row() {
    let core = Core::open_temporary().await.expect("open");
    let dir = tempfile::tempdir_in(crate::db::temp_folder()).expect("tempdir");
    let game = game_with_saves(&core, dir.path()).await;
    core.backups()
        .snapshot_create(game, None)
        .await
        .expect("snapshot");
    assert!(outbox_rows(&core).await.is_empty());
}

// The rows that wait.

#[tokio::test]
async fn pending_leaves_out_the_rows_that_wait_behind_a_switch_or_a_pause() {
    let core = Core::open_temporary().await.expect("open");
    let account = backups_account(&core, 1_000).await;
    let game = insert_game(&core, "Hades").await;
    config(&core, game, true).await;
    let snap = snapshot(&core, game, "manual", 2_000, false, &[]).await;
    let session = crate::ids::SessionId::generate();
    let mut conn = core.pool().acquire().await.expect("acquire");
    outbox::enqueue_snapshots(&mut conn, account, &[snap], 3_000)
        .await
        .expect("snapshot row");
    outbox::enqueue(
        &mut conn,
        account,
        OutboxKind::SessionDelete,
        session.as_uuid(),
        3_000,
    )
    .await
    .expect("tombstone");
    drop(conn);
    assert_eq!(pending(&core, account).await, 2);

    for (close, open) in [
        ("save_storage = 0", "save_storage = 1"),
        ("cloud_backups = 'off'", "cloud_backups = 'on'"),
        (
            "uploads_paused = 'upload_not_allowed', uploads_paused_at = 1",
            "uploads_paused = NULL, uploads_paused_at = NULL",
        ),
    ] {
        set(&core, account, close).await;
        assert_eq!(pending(&core, account).await, 1, "{close}");
        let status = core
            .cloud()
            .status()
            .await
            .expect("status")
            .expect("account");
        assert_eq!(status.pending_changes, 1, "{close}");
        set(&core, account, open).await;
    }
    sqlx::query("UPDATE game_backup_config SET cloud_sync = 0 WHERE game_id = ?1")
        .bind(game)
        .execute(core.pool())
        .await
        .expect("toggle");
    assert_eq!(pending(&core, account).await, 1, "the game's toggle");
    // A dialog that drops the rows names every one of them.
    let mut conn = core.pool().acquire().await.expect("acquire");
    assert_eq!(outbox::count_all(&mut conn, account).await.expect("all"), 2);
    drop(conn);
    sqlx::query("UPDATE game_backup_config SET cloud_sync = 1 WHERE game_id = ?1")
        .bind(game)
        .execute(core.pool())
        .await
        .expect("toggle");
    assert_eq!(pending(&core, account).await, 2);
}

#[tokio::test]
async fn a_snapshot_upload_row_of_an_unmapped_game_waits_untouched() {
    let (core, cloud, server) = setup().await;
    server.set_save_storage(true);
    connect(&cloud, &server).await;
    cloud
        .backfill(BackfillChoice::FromNow)
        .await
        .expect("backfill");
    run(&cloud).await;
    let id = account(&core).await.id;
    let game = insert_game(&core, "Hades").await;
    config(&core, game, true).await;
    let snap = snapshot(&core, game, "manual", 2_000, false, &[]).await;
    let mut conn = core.pool().acquire().await.expect("acquire");
    outbox::enqueue_snapshots(&mut conn, id, &[snap], 3_000)
        .await
        .expect("row");
    drop(conn);
    let before: (i64, i64, Option<String>) = sqlx::query_as(
        "SELECT attempts, next_attempt_at, last_error FROM sync_outbox WHERE entity_id = ?1",
    )
    .bind(snap)
    .fetch_one(core.pool())
    .await
    .expect("row");
    let calls = server.with(|s| s.calls.len());

    // The game is not mapped: an outbox write alone does not start a run.
    let report = cloud.run(Trigger::Outbox).await;
    assert_eq!(report.outcome, RunOutcome::Skipped);
    // A full run goes through and does not touch the row (ADR 0068 § Rows that wait).
    let report = run(&cloud).await;
    assert_eq!(report.outcome, RunOutcome::Done { errors: false });
    let after: (i64, i64, Option<String>) = sqlx::query_as(
        "SELECT attempts, next_attempt_at, last_error FROM sync_outbox WHERE entity_id = ?1",
    )
    .bind(snap)
    .fetch_one(core.pool())
    .await
    .expect("row");
    assert_eq!(after, before);
    let new_calls: Vec<&str> = server.with(|s| s.calls[calls..].to_vec());
    assert_eq!(new_calls, vec!["server-info"]);
    let status = cloud.status().await.expect("status").expect("account");
    assert_eq!(status.pending_changes, 1);
}

// The modal.

#[tokio::test]
async fn the_modal_counts_the_newest_existing_snapshot_of_each_game_and_their_distinct_blobs() {
    let core = Core::open_temporary().await.expect("open");
    let since = 10_000;
    let account = backups_account(&core, since).await;
    set(&core, account, "backfill_choice = NULL").await;

    // A: the newest before `since` counts, the older one not; it shares a blob with B.
    let a = insert_game(&core, "A").await;
    config(&core, a, true).await;
    let _a_old = snapshot(&core, a, "auto", 1_000, false, &[("old", 0x01, 1_000)]).await;
    let a_new = snapshot(
        &core,
        a,
        "manual",
        2_000,
        false,
        &[("x", 0x02, 10), ("shared", 0x03, 100)],
    )
    .await;
    let _a_after = snapshot(&core, a, "auto", 20_000, false, &[("y", 0x04, 7)]).await;
    // B: the newest before `since` is a `cloud_restore` snapshot, which never counts; the one
    // before it does.
    let b = insert_game(&core, "B").await;
    config(&core, b, true).await;
    let b_manual = snapshot(
        &core,
        b,
        "pre_restore",
        3_000,
        false,
        &[("shared", 0x03, 100), ("b", 0x05, 1)],
    )
    .await;
    let _b_restore = snapshot(&core, b, "cloud_restore", 4_000, true, &[("r", 0x06, 50)]).await;
    // C: toggle off. D: deleted. E: its newest is synced already (no older one instead). F: no
    // config. G: only snapshots after `since`.
    let c = insert_game(&core, "C").await;
    config(&core, c, false).await;
    snapshot(&core, c, "manual", 1_000, false, &[("c", 0x07, 1)]).await;
    let d = insert_game(&core, "D").await;
    config(&core, d, true).await;
    snapshot(&core, d, "manual", 1_000, false, &[("d", 0x08, 1)]).await;
    sqlx::query("UPDATE game SET is_deleted = 1 WHERE id = ?1")
        .bind(d)
        .execute(core.pool())
        .await
        .expect("delete");
    let e = insert_game(&core, "E").await;
    config(&core, e, true).await;
    snapshot(&core, e, "manual", 1_000, false, &[("e1", 0x09, 1)]).await;
    snapshot(&core, e, "manual", 2_000, true, &[("e2", 0x0a, 1)]).await;
    let f = insert_game(&core, "F").await;
    snapshot(&core, f, "manual", 1_000, false, &[("f", 0x0b, 1)]).await;
    let g = insert_game(&core, "G").await;
    config(&core, g, true).await;
    snapshot(&core, g, "manual", 20_000, false, &[("g", 0x0c, 1)]).await;

    let cloud = core.cloud();
    let shown = cloud.existing_snapshots().await.expect("existing");
    assert!(!shown.waits, "the backfill question comes first");
    assert_eq!(shown.games, 2);
    assert_eq!(shown.total_size, 10 + 100 + 1, "a shared blob counts once");

    set(&core, account, "backfill_choice = 'all'").await;
    assert!(cloud.existing_snapshots().await.expect("existing").waits);
    assert!(
        cloud
            .status()
            .await
            .expect("status")
            .expect("account")
            .cloud_backups_prompt
    );

    let queued_now = cloud
        .answer_existing_snapshots(ExistingSnapshotsChoice::Upload)
        .await
        .expect("answer");
    assert_eq!(queued_now, 2);
    assert_eq!(
        queued(&core).await,
        sorted(vec![a_new.as_uuid(), b_manual.as_uuid()])
    );
    let after = cloud.existing_snapshots().await.expect("existing");
    assert!(!after.waits, "answered");
    assert_eq!(
        current(&core).await.existing_snapshots_choice,
        Some(ExistingSnapshotsChoice::Upload)
    );
    // Answering again queues nothing twice.
    assert_eq!(
        cloud
            .answer_existing_snapshots(ExistingSnapshotsChoice::Upload)
            .await
            .expect("again"),
        0
    );
    assert_eq!(queued(&core).await.len(), 2);
}

#[tokio::test]
async fn not_now_queues_nothing_and_the_modal_does_not_come_back() {
    let core = Core::open_temporary().await.expect("open");
    let account = backups_account(&core, 10_000).await;
    let a = insert_game(&core, "A").await;
    config(&core, a, true).await;
    snapshot(&core, a, "manual", 1_000, false, &[("x", 0x01, 5)]).await;
    let cloud = core.cloud();
    let shown = cloud.existing_snapshots().await.expect("existing");
    assert!(shown.waits);
    assert_eq!((shown.games, shown.total_size), (1, 5));
    assert_eq!(
        cloud
            .answer_existing_snapshots(ExistingSnapshotsChoice::Skip)
            .await
            .expect("skip"),
        0
    );
    assert!(queued(&core).await.is_empty());
    assert!(!cloud.existing_snapshots().await.expect("existing").waits);
    assert_eq!(
        current(&core).await.existing_snapshots_choice,
        Some(ExistingSnapshotsChoice::Skip)
    );

    // A disconnected account cannot answer, and its modal does not wait.
    set(
        &core,
        account,
        "existing_snapshots_choice = NULL, status = 'disconnected'",
    )
    .await;
    assert!(!cloud.existing_snapshots().await.expect("existing").waits);
    let error = cloud
        .answer_existing_snapshots(ExistingSnapshotsChoice::Upload)
        .await
        .expect_err("disconnected");
    assert_eq!(error.code(), "cloud.not_connected");
}

#[tokio::test]
async fn without_the_switch_ever_on_nothing_is_existing() {
    let core = Core::open_temporary().await.expect("open");
    let account = insert_cloud_account(&core, AccountStatus::Active, SessionSync::On).await;
    set(&core, account, "save_storage = 1, backfill_choice = 'all'").await;
    let a = insert_game(&core, "A").await;
    config(&core, a, true).await;
    snapshot(&core, a, "manual", 1_000, false, &[("x", 0x01, 5)]).await;
    let shown = core.cloud().existing_snapshots().await.expect("existing");
    assert!(!shown.waits);
    assert_eq!((shown.games, shown.total_size), (0, 0));
}

// The switches.

#[tokio::test]
async fn turning_the_global_switch_on_again_queues_the_newest_snapshot_of_each_game_only() {
    let core = Core::open_temporary().await.expect("open");
    let account = backups_account(&core, 1).await;
    let a = insert_game(&core, "A").await;
    config(&core, a, true).await;
    let a_old = snapshot(&core, a, "manual", 1_000, false, &[]).await;
    let a_new = snapshot(&core, a, "auto", 2_000, false, &[]).await;
    // B's newest is synced, C's newest is a cloud restore, D's newest is queued already, E's
    // toggle is off, F is deleted.
    let b = insert_game(&core, "B").await;
    config(&core, b, true).await;
    snapshot(&core, b, "manual", 1_000, false, &[]).await;
    snapshot(&core, b, "manual", 2_000, true, &[]).await;
    let c = insert_game(&core, "C").await;
    config(&core, c, true).await;
    snapshot(&core, c, "manual", 1_000, false, &[]).await;
    snapshot(&core, c, "cloud_restore", 2_000, true, &[]).await;
    let d = insert_game(&core, "D").await;
    config(&core, d, true).await;
    let d_new = snapshot(&core, d, "manual", 2_000, false, &[]).await;
    let e = insert_game(&core, "E").await;
    config(&core, e, false).await;
    snapshot(&core, e, "manual", 2_000, false, &[]).await;
    let f = insert_game(&core, "F").await;
    config(&core, f, true).await;
    snapshot(&core, f, "manual", 2_000, false, &[]).await;
    sqlx::query("UPDATE game SET is_deleted = 1 WHERE id = ?1")
        .bind(f)
        .execute(core.pool())
        .await
        .expect("delete");
    let mut conn = core.pool().acquire().await.expect("acquire");
    outbox::enqueue_snapshots(&mut conn, account, &[d_new, a_old], 5)
        .await
        .expect("queued");
    let attempts =
        sqlx::query("UPDATE sync_outbox SET attempts = 3, payload = '{}' WHERE entity_id = ?1")
            .bind(d_new)
            .execute(&mut *conn)
            .await
            .expect("attempts");
    assert_eq!(attempts.rows_affected(), 1);
    drop(conn);

    let cloud = core.cloud();
    // Off keeps the rows; they leave `pending`.
    assert_eq!(cloud.set_cloud_backups(false).await.expect("off"), 0);
    assert_eq!(
        queued(&core).await,
        sorted(vec![a_old.as_uuid(), d_new.as_uuid()])
    );
    assert_eq!(pending(&core, account).await, 0);
    assert_eq!(current(&core).await.cloud_backups, CloudBackups::Off);

    // On again: A's newest only. D's row keeps its attempts and payload.
    assert_eq!(cloud.set_cloud_backups(true).await.expect("on"), 1);
    assert_eq!(
        queued(&core).await,
        sorted(vec![a_old.as_uuid(), a_new.as_uuid(), d_new.as_uuid()])
    );
    assert_eq!(pending(&core, account).await, 3);
    let kept: (i64, Option<String>) =
        sqlx::query_as("SELECT attempts, payload FROM sync_outbox WHERE entity_id = ?1")
            .bind(d_new)
            .fetch_one(core.pool())
            .await
            .expect("row");
    assert_eq!(kept, (3, Some("{}".to_owned())));
    // On while on: nothing.
    assert_eq!(cloud.set_cloud_backups(true).await.expect("on"), 0);

    // Without save storage, the switch changes and nothing is queued.
    sqlx::query("DELETE FROM sync_outbox")
        .execute(core.pool())
        .await
        .expect("clear");
    set(&core, account, "save_storage = 0, cloud_backups = 'off'").await;
    assert_eq!(cloud.set_cloud_backups(true).await.expect("on"), 0);
    assert!(queued(&core).await.is_empty());
    assert_eq!(current(&core).await.cloud_backups, CloudBackups::On);
}

#[tokio::test]
async fn the_switch_without_an_account_is_an_error() {
    let core = Core::open_temporary().await.expect("open");
    let error = core
        .cloud()
        .set_cloud_backups(true)
        .await
        .expect_err("no account");
    assert_eq!(error.code(), "cloud.no_account");
    let error = core
        .cloud()
        .existing_snapshots()
        .await
        .expect_err("no account");
    assert_eq!(error.code(), "cloud.no_account");
}

#[tokio::test]
async fn turning_a_games_toggle_on_again_queues_its_newest_snapshot() {
    let core = Core::open_temporary().await.expect("open");
    let dir = tempfile::tempdir_in(crate::db::temp_folder()).expect("tempdir");
    let game = game_with_saves(&core, dir.path()).await;
    let other = insert_game(&core, "Other").await;
    config(&core, other, true).await;
    let other_snap = snapshot(&core, other, "manual", 1_000, false, &[]).await;
    let account = backups_account(&core, 1).await;

    let backups = core.backups();
    let off = backups.set_cloud_sync(game, false).await.expect("off");
    assert!(!off.cloud_sync);
    let older = backups
        .snapshot_create(game, None)
        .await
        .expect("snapshot")
        .snapshot
        .id;
    let newest = backups
        .snapshot_create(game, None)
        .await
        .expect("snapshot")
        .snapshot
        .id;
    assert!(queued(&core).await.is_empty(), "the toggle is off");

    let mut events = core.events().subscribe();
    let on = backups.set_cloud_sync(game, true).await.expect("on");
    assert!(on.cloud_sync);
    assert_eq!(queued(&core).await, vec![newest.as_uuid()]);
    assert!(!queued(&core).await.contains(&older.as_uuid()));
    assert!(
        !queued(&core).await.contains(&other_snap.as_uuid()),
        "only that game"
    );
    let mut changed = false;
    while let Ok(event) = events.try_recv() {
        changed |= matches!(event, CoreEvent::BackupsChanged(c) if c.game_id == game);
    }
    assert!(changed);
    // Its value again: nothing.
    backups.set_cloud_sync(game, true).await.expect("on");
    assert_eq!(queued(&core).await.len(), 1);

    // Off keeps the row; it leaves `pending`.
    backups.set_cloud_sync(game, false).await.expect("off");
    assert_eq!(queued(&core).await, vec![newest.as_uuid()]);
    assert_eq!(pending(&core, account).await, 0);

    // With the global switch off, the toggle queues nothing.
    sqlx::query("DELETE FROM sync_outbox")
        .execute(core.pool())
        .await
        .expect("clear");
    set(&core, account, "cloud_backups = 'off'").await;
    backups.set_cloud_sync(game, true).await.expect("on");
    assert!(queued(&core).await.is_empty());

    // A game without a config has no toggle.
    let bare = insert_game(&core, "Bare").await;
    let error = backups
        .set_cloud_sync(bare, true)
        .await
        .expect_err("no config");
    assert_eq!(error.code(), "backups.no_config");
}

// Retention in `games:resolve` and `:map`.

#[tokio::test]
async fn resolve_and_map_send_the_games_retention() {
    let (core, cloud, server) = setup().await;
    let dir = tempfile::tempdir_in(crate::db::temp_folder()).expect("tempdir");
    let with = game_with_saves(&core, dir.path()).await;
    core.backups()
        .config_update_unconfirmed(
            with,
            serde_json::from_value(serde_json::json!({
                "auto_keep_last": 5, "auto_keep_rule": "and", "manual_keep_days": 90
            }))
            .expect("patch"),
        )
        .await
        .expect("update");
    let without = insert_game(&core, "Celeste").await;
    connect(&cloud, &server).await;
    run(&cloud).await;

    let expected = GameRetention {
        auto: RetentionPolicy {
            keep_last: Some(5),
            keep_days: Some(30),
            rule: RetentionRule::And,
        },
        manual: RetentionPolicy {
            keep_last: None,
            keep_days: Some(90),
            rule: RetentionRule::Or,
        },
    };
    let sent = server.with(|s| s.resolve_requests.clone());
    let items: Vec<_> = sent.iter().flat_map(|r| r.games.iter()).collect();
    let of = |game: GameId| {
        items
            .iter()
            .find(|i| i.local_game_id == game.as_uuid())
            .expect("sent")
            .retention
    };
    assert_eq!(of(with), Some(expected));
    assert_eq!(of(without), None);

    cloud
        .game_map(with, MapChoice::Unidentified, &ApproveAll)
        .await
        .expect("map");
    cloud
        .game_map(without, MapChoice::Unidentified, &ApproveAll)
        .await
        .expect("map");
    let maps = server.with(|s| s.map_requests.clone());
    let map_of = |game: GameId| {
        maps.iter()
            .find(|(path, _)| path.contains(&game.as_uuid().to_string()))
            .expect("map sent")
            .1
            .retention
    };
    assert_eq!(map_of(with), Some(expected));
    assert_eq!(map_of(without), None);
}
