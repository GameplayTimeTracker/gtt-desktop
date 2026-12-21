//! The upload step of the sync worker ([ADR 0068] § The upload step, § The failure matrix, as
//! built), against the fake server of [`super::fake_server`], with real snapshots in a real blob
//! store.
//!
//! [ADR 0068]: ../../../../docs/decisions/0068-the-upload-worker-and-cloud-restore.md

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use protocol::WireTime;
use protocol::saves::Sha256;
use uuid::Uuid;

use super::backups_tests::{current, known, pending, set};
use super::fake_server::{FakeServer, PatchRecord, StoredSnapshot, sha256_of};
use super::outbox::Jitter;
use super::service::Timing;
use super::sync::{MIN_CHUNK, Progress, RunOutcome, Trigger};
use super::sync_tests::{connect, run, timing};
use super::{
    AccountStatus, BackfillChoice, Cloud, OutboxKind, UploadsPaused, accounts, mapping, outbox,
    rejections,
};
use crate::Core;
use crate::backups::SnapshotTrigger;
use crate::db::testing::{insert_game, outbox_rows};
use crate::ids::{GameId, SessionId, SnapshotId};

/// No jitter.
struct Middle;

impl Jitter for Middle {
    fn unit(&self) -> f64 {
        0.5
    }
}

fn timing_with(budget: Duration, chunk_timeout: Duration) -> Timing {
    let mut timing = timing();
    timing.sync.upload_budget = budget;
    timing.sync.chunk_timeout = chunk_timeout;
    timing
}

/// A `Cloud` of the core, as a new start of the app makes it.
pub(super) fn cloud_of(core: &Core, timing: Timing) -> Cloud {
    Cloud::with_jitter(
        core.pool().clone(),
        core.local_user_id(),
        core.events().clone(),
        core.secrets().clone(),
        timing,
        Arc::new(Middle),
        core.backups().data_folder().to_path_buf(),
    )
}

/// A connected core with one game that is mapped, has a save folder with `files`, and has cloud
/// backups on.
pub(super) struct Fx {
    pub(super) core: Core,
    pub(super) cloud: Cloud,
    pub(super) server: FakeServer,
    pub(super) game: GameId,
    pub(super) folder: tempfile::TempDir,
    pub(super) user_game: Uuid,
}

pub(super) fn write_files(folder: &Path, files: &[(&str, &[u8])]) {
    for (path, bytes) in files {
        let path = folder.join(path);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("folders");
        std::fs::write(path, bytes).expect("write");
    }
}

pub(super) async fn fixture(files: &[(&str, &[u8])]) -> Fx {
    fixture_with(files, timing()).await
}

pub(super) async fn fixture_with(files: &[(&str, &[u8])], timing: Timing) -> Fx {
    let core = Core::open_temporary().await.expect("core");
    let cloud = cloud_of(&core, timing);
    let server = FakeServer::start().await;
    server.set_save_storage(true);
    let folder = tempfile::tempdir_in(crate::db::temp_folder()).expect("tempdir");
    write_files(folder.path(), files);
    let game = insert_game(&core, "Hades").await;
    sqlx::query("UPDATE game SET sgdb_id = 1145 WHERE id = ?1")
        .bind(game)
        .execute(core.pool())
        .await
        .expect("sgdb");
    core.backups()
        .set_save_path_picked_with(game, folder.path(), known())
        .await
        .expect("pick");
    connect(&cloud, &server).await;
    cloud
        .backfill(BackfillChoice::FromNow)
        .await
        .expect("backfill");
    let report = run(&cloud).await;
    assert_eq!(report.outcome, RunOutcome::Done { errors: false });
    let user_game = server.with(|s| s.mappings[&game.as_uuid()]);
    assert!(current(&core).await.cloud_backups_since.is_some());
    Fx {
        core,
        cloud,
        server,
        game,
        folder,
        user_game,
    }
}

impl Fx {
    pub(super) async fn snapshot(&self) -> SnapshotId {
        self.core
            .backups()
            .snapshot_create(self.game, None)
            .await
            .expect("snapshot")
            .snapshot
            .id
    }

    pub(super) async fn account(&self) -> accounts::CloudAccount {
        current(&self.core).await
    }

    /// `(attempts, payload, last_error)` of the snapshot's row.
    pub(super) async fn row(
        &self,
        snapshot: SnapshotId,
    ) -> Option<(i64, Option<String>, Option<String>)> {
        sqlx::query_as(
            "SELECT attempts, payload, last_error FROM sync_outbox
             WHERE kind = 'snapshot.upload' AND entity_id = ?1",
        )
        .bind(snapshot)
        .fetch_optional(self.core.pool())
        .await
        .expect("row")
    }

    async fn progress(&self, snapshot: SnapshotId) -> Progress {
        let row = self.row(snapshot).await.expect("row");
        Progress::parse(row.1.as_deref())
    }

    async fn set_payload(&self, snapshot: SnapshotId, payload: Option<&str>) {
        sqlx::query("UPDATE sync_outbox SET payload = ?2 WHERE entity_id = ?1")
            .bind(snapshot)
            .bind(payload)
            .execute(self.core.pool())
            .await
            .expect("payload");
    }

    pub(super) async fn synced_at(&self, snapshot: SnapshotId) -> Option<i64> {
        sqlx::query_scalar("SELECT cloud_synced_at FROM backup_snapshot WHERE id = ?1")
            .bind(snapshot)
            .fetch_one(self.core.pool())
            .await
            .expect("snapshot")
    }

    /// Makes every row due now (as after its backoff).
    pub(super) async fn due_now(&self) {
        sqlx::query("UPDATE sync_outbox SET next_attempt_at = 0")
            .execute(self.core.pool())
            .await
            .expect("due");
    }

    pub(super) fn calls(&self, route: &str) -> usize {
        self.server.with(|s| s.count(route))
    }

    fn upload_calls(&self) -> Vec<&'static str> {
        self.server.with(|s| {
            s.calls
                .iter()
                .copied()
                .filter(|c| {
                    c.starts_with("upload") || *c == "blobs-check" || *c == "snapshot-commit"
                })
                .collect()
        })
    }

    fn patches(&self) -> Vec<PatchRecord> {
        self.server.with(|s| s.saves.patches.clone())
    }

    fn committed(&self) -> Vec<StoredSnapshot> {
        self.server.with(|s| s.snapshots_of(self.user_game))
    }

    async fn rejections(&self) -> Vec<rejections::Rejection> {
        let mut conn = self.core.pool().acquire().await.expect("acquire");
        let account = self.account().await.id;
        rejections::list(&mut conn, account).await.expect("list")
    }

    pub(super) async fn pending(&self) -> i64 {
        pending(&self.core, self.account().await.id).await
    }

    /// The path of the local blob `hash` in the default root.
    pub(super) fn blob_path(&self, hash: &Sha256) -> PathBuf {
        self.core
            .backups()
            .data_folder()
            .join("backups")
            .join("blobs")
            .join(&hash.as_str()[..2])
            .join(hash.as_str())
    }
}

/// Bytes that are not all alike, so that a chunk boundary shows.
pub(super) fn bytes(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|i| u8::try_from((i * 7 + usize::from(seed)) % 251).expect("byte"))
        .collect()
}

/// The 2xx `PATCH`es: what the server took.
fn accepted(patches: &[PatchRecord]) -> Vec<(u64, usize)> {
    patches
        .iter()
        .filter(|p| p.status == 204)
        .map(|p| (p.offset, p.len))
        .collect()
}

// The whole upload.

#[tokio::test]
async fn a_snapshot_uploads_in_chunks_and_is_marked_synced() {
    let slot = bytes(2500, 1);
    let options = bytes(10, 2);
    let fx = fixture(&[("slot1.sav", &slot), ("cfg/options.ini", &options)]).await;
    fx.server.with(|s| s.set_chunk_size(1000));
    let snap = fx.snapshot().await;
    assert!(fx.row(snap).await.is_some(), "a new snapshot is queued");
    assert_eq!(fx.pending().await, 1);

    let report = run(&fx.cloud).await;
    assert_eq!(report.outcome, RunOutcome::Done { errors: false });

    // Two blobs, the large one in three chunks; nothing was sent twice.
    assert_eq!(fx.calls("blobs-check"), 1);
    assert_eq!(fx.calls("upload-create"), 2);
    let patches = fx.patches();
    assert!(patches.iter().all(|p| p.status == 204), "{patches:?}");
    let slot_upload = patches
        .iter()
        .find(|p| p.len == 1000)
        .expect("a full chunk")
        .upload;
    let chunks: Vec<(u64, usize)> = patches
        .iter()
        .filter(|p| p.upload == slot_upload)
        .map(|p| (p.offset, p.len))
        .collect();
    assert_eq!(chunks, vec![(0, 1000), (1000, 1000), (2000, 500)]);
    assert_eq!(
        fx.server.with(|s| s.blob_bytes(&sha256_of(&slot))),
        Some(slot.clone())
    );
    assert_eq!(
        fx.server.with(|s| s.blob_bytes(&sha256_of(&options))),
        Some(options.clone())
    );

    // The commit: the local ID, the time, the trigger and the files.
    let committed = fx.committed();
    assert_eq!(committed.len(), 1);
    let stored = &committed[0];
    assert_eq!(stored.key.map(|k| k.1), Some(snap.as_uuid()));
    assert_eq!(
        stored.snapshot.trigger,
        protocol::saves::SnapshotTrigger::Manual
    );
    let local = fx.core.backups().snapshot_get(snap).await.expect("local");
    assert_eq!(stored.snapshot.created_at.unix_ms(), local.created_at);
    let mut files: Vec<(String, Sha256, u64)> = stored
        .files
        .iter()
        .map(|f| (f.path.clone(), f.sha256.clone(), f.size))
        .collect();
    files.sort();
    assert_eq!(
        files,
        vec![
            ("cfg/options.ini".to_owned(), sha256_of(&options), 10),
            ("slot1.sav".to_owned(), sha256_of(&slot), 2500),
        ]
    );
    let local_mtime: i64 = sqlx::query_scalar(
        "SELECT mtime FROM backup_snapshot_file WHERE snapshot_id = ?1 AND relative_path = 'slot1.sav'",
    )
    .bind(snap)
    .fetch_one(fx.core.pool())
    .await
    .expect("mtime");
    let wire = stored
        .files
        .iter()
        .find(|f| f.path == "slot1.sav")
        .expect("file")
        .mtime;
    assert_eq!(wire, WireTime::from_unix_ms(local_mtime).expect("mtime"));

    // Synced, the row gone, nothing waiting.
    assert!(fx.synced_at(snap).await.is_some());
    assert_eq!(fx.row(snap).await, None);
    assert_eq!(fx.pending().await, 0);
    assert!(fx.account().await.last_synced_at.is_some());
    assert!(fx.server.with(|s| s.open_upload_ids().is_empty()));
}

#[tokio::test]
async fn blobs_that_the_server_has_are_not_uploaded() {
    let old = bytes(300, 3);
    let new = bytes(400, 4);
    let fx = fixture(&[("a.sav", &old), ("b.sav", &new)]).await;
    fx.server.with(|s| s.store_blob(&old));
    let snap = fx.snapshot().await;
    run(&fx.cloud).await;
    assert_eq!(fx.calls("upload-create"), 1, "only the missing blob");
    let patches = fx.patches();
    assert_eq!(accepted(&patches), vec![(0, 400)]);
    assert_eq!(fx.committed().len(), 1);
    assert!(fx.synced_at(snap).await.is_some());

    // A second snapshot of the same files sends no bytes at all.
    let snap2 = fx.snapshot().await;
    run(&fx.cloud).await;
    assert_eq!(fx.calls("upload-create"), 1);
    assert_eq!(fx.patches().len(), 1);
    assert_eq!(fx.committed().len(), 2);
    assert!(fx.synced_at(snap2).await.is_some());
}

#[tokio::test]
async fn a_blob_that_two_files_share_uploads_once() {
    let same = bytes(700, 5);
    let fx = fixture(&[("a.sav", &same), ("backup/a.sav", &same)]).await;
    let snap = fx.snapshot().await;
    run(&fx.cloud).await;
    assert_eq!(fx.calls("upload-create"), 1);
    assert_eq!(accepted(&fx.patches()), vec![(0, 700)]);
    let committed = fx.committed();
    assert_eq!(committed[0].files.len(), 2);
    assert!(
        committed[0]
            .files
            .iter()
            .all(|f| f.sha256 == sha256_of(&same))
    );
    assert!(fx.synced_at(snap).await.is_some());
}

#[tokio::test]
async fn the_empty_file_is_created_and_never_patched() {
    let fx = fixture(&[("empty.sav", b""), ("slot.sav", b"x")]).await;
    let snap = fx.snapshot().await;
    run(&fx.cloud).await;
    assert_eq!(fx.calls("upload-create"), 2);
    assert_eq!(accepted(&fx.patches()), vec![(0, 1)]);
    let committed = fx.committed();
    let empty = committed[0]
        .files
        .iter()
        .find(|f| f.path == "empty.sav")
        .expect("empty");
    assert_eq!(empty.size, 0);
    assert_eq!(empty.sha256, sha256_of(b""));
    assert!(fx.synced_at(snap).await.is_some());
}

#[tokio::test]
async fn snapshots_upload_oldest_first() {
    let fx = fixture(&[("slot.sav", b"one")]).await;
    let first = fx.snapshot().await;
    write_files(fx.folder.path(), &[("slot.sav", b"two")]);
    let second = fx.snapshot().await;
    run(&fx.cloud).await;
    let keys: Vec<Uuid> = fx
        .committed()
        .iter()
        .filter_map(|s| s.key.map(|k| k.1))
        .collect();
    assert_eq!(keys, vec![first.as_uuid(), second.as_uuid()]);
}

// Resume.

/// A snapshot of one 3000-byte file in chunks of 1000 whose second chunk fails (`500`): the row
/// keeps the upload at offset 1000.
async fn interrupted() -> (Fx, SnapshotId, Vec<u8>) {
    let data = bytes(3000, 9);
    let fx = fixture(&[("slot.sav", &data)]).await;
    fx.server.with(|s| {
        s.set_chunk_size(1000);
        s.fail_after("upload-patch", 1, 500, "internal");
    });
    let snap = fx.snapshot().await;
    let report = run(&fx.cloud).await;
    assert_eq!(report.outcome, RunOutcome::Done { errors: true });
    let (attempts, _, error) = fx.row(snap).await.expect("row");
    assert_eq!(attempts, 1);
    assert_eq!(error.as_deref(), Some("HTTP 500 internal"));
    let progress = fx.progress(snap).await;
    let open = progress.uploads[sha256_of(&data).as_str()];
    assert_eq!(open.offset, 1000);
    assert_eq!(open.chunk_size, 1000);
    assert_eq!(
        fx.server.with(|s| s.open_upload_ids()),
        vec![open.upload_id]
    );
    (fx, snap, data)
}

#[tokio::test]
async fn a_restart_resumes_from_the_servers_offset() {
    let (fx, snap, data) = interrupted().await;
    fx.due_now().await;
    // A new start of the app: a new service, no token in memory.
    let cloud = cloud_of(&fx.core, timing());
    let report = cloud.run(Trigger::Start).await;
    assert_eq!(report.outcome, RunOutcome::Done { errors: false });
    assert_eq!(fx.calls("upload-head"), 1);
    assert_eq!(fx.calls("upload-create"), 1, "no new upload");
    // Every byte went once.
    assert_eq!(
        accepted(&fx.patches()),
        vec![(0, 1000), (1000, 1000), (2000, 1000)]
    );
    assert_eq!(
        fx.server.with(|s| s.blob_bytes(&sha256_of(&data))),
        Some(data)
    );
    assert!(fx.synced_at(snap).await.is_some());
    assert_eq!(fx.row(snap).await, None);
}

#[tokio::test]
async fn a_lost_payload_resumes_through_the_create() {
    let (fx, snap, data) = interrupted().await;
    fx.set_payload(snap, None).await;
    fx.due_now().await;
    run(&fx.cloud).await;
    assert_eq!(fx.calls("upload-head"), 0);
    assert_eq!(
        fx.calls("upload-create"),
        2,
        "the create answered the open upload"
    );
    assert_eq!(fx.server.with(|s| s.saves.uploads.len()), 1);
    assert_eq!(
        accepted(&fx.patches()),
        vec![(0, 1000), (1000, 1000), (2000, 1000)]
    );
    assert_eq!(
        fx.server.with(|s| s.blob_bytes(&sha256_of(&data))),
        Some(data)
    );
    assert!(fx.synced_at(snap).await.is_some());
}

#[tokio::test]
async fn a_payload_of_another_shape_starts_over_through_the_create() {
    let (fx, snap, _) = interrupted().await;
    fx.set_payload(snap, Some(r#"{"uploads": 5}"#)).await;
    fx.due_now().await;
    run(&fx.cloud).await;
    assert_eq!(fx.calls("upload-create"), 2);
    assert!(fx.synced_at(snap).await.is_some());
}

#[tokio::test]
async fn an_expired_upload_is_created_again() {
    let (fx, snap, data) = interrupted().await;
    let old = fx.progress(snap).await.uploads[sha256_of(&data).as_str()].upload_id;
    fx.server.with(|s| s.expire_upload(old));
    fx.due_now().await;
    run(&fx.cloud).await;
    assert_eq!(fx.calls("upload-head"), 1, "the HEAD found it expired");
    assert_eq!(fx.calls("upload-create"), 2);
    let new: Vec<(u64, usize)> = fx
        .patches()
        .iter()
        .filter(|p| p.upload != old && p.status == 204)
        .map(|p| (p.offset, p.len))
        .collect();
    assert_eq!(new, vec![(0, 1000), (1000, 1000), (2000, 1000)]);
    assert!(fx.synced_at(snap).await.is_some());
}

#[tokio::test]
async fn a_known_upload_past_its_expiry_is_created_again_without_a_head() {
    let (fx, snap, data) = interrupted().await;
    let mut progress = fx.progress(snap).await;
    let hash = sha256_of(&data);
    progress
        .uploads
        .get_mut(hash.as_str())
        .expect("upload")
        .expires_at = WireTime::from_unix_ms(1_000).expect("time");
    fx.set_payload(snap, Some(&serde_json::to_string(&progress).expect("json")))
        .await;
    fx.due_now().await;
    run(&fx.cloud).await;
    assert_eq!(fx.calls("upload-head"), 0);
    // The server still has it open: the create answers it, at its offset.
    assert_eq!(fx.calls("upload-create"), 2);
    assert_eq!(
        accepted(&fx.patches()),
        vec![(0, 1000), (1000, 1000), (2000, 1000)]
    );
    assert!(fx.synced_at(snap).await.is_some());
}

#[tokio::test]
async fn an_upload_that_the_server_forgot_is_created_again() {
    let (fx, snap, _) = interrupted().await;
    // Gone from the server altogether: `HEAD` answers 404.
    fx.server.with(|s| s.saves.uploads.clear());
    fx.due_now().await;
    run(&fx.cloud).await;
    assert_eq!(fx.calls("upload-head"), 1);
    assert_eq!(fx.calls("upload-create"), 2);
    assert!(fx.synced_at(snap).await.is_some());
}

#[tokio::test]
async fn an_upload_that_closed_under_a_patch_is_created_again() {
    let data = bytes(3000, 10);
    let fx = fixture(&[("slot.sav", &data)]).await;
    fx.server.with(|s| {
        s.set_chunk_size(1000);
        s.fail_after("upload-patch", 1, 409, "uploads.not_open");
    });
    let snap = fx.snapshot().await;
    run(&fx.cloud).await;
    // The create answered the same open upload, which goes on.
    assert_eq!(fx.calls("upload-create"), 2);
    assert_eq!(
        accepted(&fx.patches()),
        vec![(0, 1000), (1000, 1000), (2000, 1000)]
    );
    assert!(fx.synced_at(snap).await.is_some());
}

/// The `(offset, len, status)` of every `PATCH`.
fn sent(fx: &Fx) -> Vec<(u64, usize, u16)> {
    fx.patches()
        .iter()
        .map(|p| (p.offset, p.len, p.status))
        .collect()
}

fn kib(n: u64) -> u64 {
    n * 1024
}

fn len(n: u64) -> usize {
    usize::try_from(n).expect("len")
}

#[tokio::test]
async fn an_offset_mismatch_goes_on_from_the_servers_offset() {
    let data = bytes(len(kib(1536)), 11);
    let fx = fixture_with(
        &[("slot.sav", &data)],
        timing_with(Duration::from_secs(600), Duration::from_millis(1500)),
    )
    .await;
    // The first chunk is stored, but its answer comes too late: the worker sends from the same
    // offset again and learns the real one from the `409`.
    fx.server.with(|s| {
        s.set_chunk_size(kib(512));
        s.saves
            .patch_answer_delays
            .push_back(Duration::from_millis(5000));
    });
    let snap = fx.snapshot().await;
    let report = run(&fx.cloud).await;
    assert_eq!(report.outcome, RunOutcome::Done { errors: false });
    let q = len(kib(256));
    assert_eq!(
        sent(&fx),
        vec![
            (0, 2 * q, 204),
            (0, q, 409),
            (kib(512), q, 204),
            (kib(768), q, 204),
            (kib(1024), q, 204),
            (kib(1280), q, 204),
        ]
    );
    assert_eq!(
        fx.server.with(|s| s.blob_bytes(&sha256_of(&data))),
        Some(data)
    );
    assert!(fx.synced_at(snap).await.is_some());
}

#[tokio::test]
async fn a_chunk_that_times_out_halves_the_chunk_size_for_the_run() {
    assert_eq!(MIN_CHUNK, kib(256));
    let data = bytes(len(kib(256 * 9)), 12);
    // The chunk limit leaves a wide margin over a quick answer of a debug build on a busy machine,
    // so that only the delayed answer times out.
    let fx = fixture_with(
        &[("slot.sav", &data)],
        timing_with(Duration::from_secs(600), Duration::from_millis(1500)),
    )
    .await;
    fx.server.with(|s| {
        s.set_chunk_size(kib(1024));
        s.saves
            .patch_answer_delays
            .push_back(Duration::from_millis(5000));
    });
    let snap = fx.snapshot().await;
    let report = run(&fx.cloud).await;
    assert_eq!(report.outcome, RunOutcome::Done { errors: false });
    let half = len(kib(512));
    assert_eq!(
        sent(&fx),
        vec![
            (0, len(kib(1024)), 204),
            // The same offset again, half as long: the server had the first one.
            (0, half, 409),
            (kib(1024), half, 204),
            (kib(1536), half, 204),
            (kib(2048), len(kib(256)), 204),
        ]
    );
    assert_eq!(
        fx.server.with(|s| s.blob_bytes(&sha256_of(&data))),
        Some(data)
    );
    assert!(fx.synced_at(snap).await.is_some());
}

#[tokio::test]
async fn a_chunk_that_times_out_at_the_smallest_size_stops_the_run() {
    let data = bytes(2000, 13);
    let fx = fixture_with(
        &[("slot.sav", &data)],
        timing_with(Duration::from_secs(600), Duration::from_millis(300)),
    )
    .await;
    // Chunks of 1000 bytes cannot halve: below 256 KiB already.
    fx.server.with(|s| {
        s.set_chunk_size(1000);
        s.saves
            .patch_answer_delays
            .push_back(Duration::from_millis(1500));
    });
    let snap = fx.snapshot().await;
    let report = run(&fx.cloud).await;
    let RunOutcome::Failed { code, .. } = report.outcome else {
        panic!("{report:?}");
    };
    assert_eq!(code, "cloud.unreachable");
    // The row has no attempt: the run stopped, as for the network.
    let (attempts, payload, _) = fx.row(snap).await.expect("row");
    assert_eq!(attempts, 0);
    assert!(payload.is_some(), "the upload is kept");
}

// The time budget.

#[tokio::test]
async fn no_new_blob_starts_after_the_time_budget() {
    let fx = fixture_with(
        &[("slot.sav", b"data")],
        timing_with(Duration::ZERO, Duration::from_secs(5)),
    )
    .await;
    let snap = fx.snapshot().await;
    let report = run(&fx.cloud).await;
    assert_eq!(report.outcome, RunOutcome::Done { errors: false });
    assert_eq!(fx.calls("upload-create"), 0);
    let (attempts, _, _) = fx.row(snap).await.expect("row");
    assert_eq!(attempts, 0, "the row stays due");
    assert_eq!(
        report.wake_in,
        Some(Duration::from_secs(1)),
        "the worker goes on soon"
    );
    // An outbox trigger runs: the row is sendable.
    let report = fx.cloud.run(Trigger::Due).await;
    assert_eq!(report.outcome, RunOutcome::Done { errors: false });

    // A snapshot whose blobs the server has needs no new blob: it commits.
    fx.server.with(|s| s.store_blob(b"data"));
    let report = run(&fx.cloud).await;
    assert_eq!(report.outcome, RunOutcome::Done { errors: false });
    assert!(fx.synced_at(snap).await.is_some());
    assert_eq!(fx.calls("upload-create"), 0);
}

// Refusals.

#[tokio::test]
async fn a_hash_mismatch_of_an_intact_blob_gets_one_new_upload_in_the_run() {
    let data = bytes(500, 14);
    let fx = fixture(&[("slot.sav", &data)]).await;
    fx.server
        .with(|s| s.fail("upload-patch", 422, "uploads.hash_mismatch", None));
    let snap = fx.snapshot().await;
    let report = run(&fx.cloud).await;
    assert_eq!(report.outcome, RunOutcome::Done { errors: false });
    assert_eq!(fx.calls("upload-create"), 2);
    assert!(fx.synced_at(snap).await.is_some());

    // Twice in one run: the usual backoff.
    let data = bytes(600, 15);
    write_files(fx.folder.path(), &[("slot.sav", &data)]);
    fx.server.with(|s| {
        s.fail("upload-patch", 422, "uploads.hash_mismatch", None);
        s.fail("upload-patch", 422, "uploads.hash_mismatch", None);
    });
    let snap = fx.snapshot().await;
    let report = run(&fx.cloud).await;
    assert_eq!(report.outcome, RunOutcome::Done { errors: true });
    let (attempts, _, error) = fx.row(snap).await.expect("row");
    assert_eq!(attempts, 1);
    assert_eq!(error.as_deref(), Some("HTTP 422 uploads.hash_mismatch"));
    assert!(fx.rejections().await.is_empty());
}

#[tokio::test]
async fn a_hash_mismatch_of_a_damaged_blob_rejects_the_snapshot() {
    let data = bytes(500, 16);
    let fx = fixture(&[("slot.sav", &data)]).await;
    let snap = fx.snapshot().await;
    // The local blob changed on disk, at the same length.
    let path = fx.blob_path(&sha256_of(&data));
    std::fs::write(&path, bytes(500, 17)).expect("damage");
    let report = run(&fx.cloud).await;
    assert_eq!(report.outcome, RunOutcome::Done { errors: false });
    // The server hashed what it got: the real 422 of the fake.
    assert_eq!(fx.patches().last().map(|p| p.status), Some(422));
    assert_eq!(fx.row(snap).await, None);
    assert_eq!(fx.synced_at(snap).await, None);
    let rejections = fx.rejections().await;
    assert_eq!(rejections.len(), 1);
    assert_eq!(rejections[0].kind, OutboxKind::SnapshotUpload);
    assert_eq!(rejections[0].entity_id, snap.as_uuid());
    assert_eq!(rejections[0].code, "uploads.hash_mismatch");
    assert_eq!(fx.committed().len(), 0);
}

#[tokio::test]
async fn a_local_blob_of_the_wrong_length_rejects_the_snapshot_before_sending() {
    let data = bytes(500, 18);
    let fx = fixture(&[("slot.sav", &data)]).await;
    let snap = fx.snapshot().await;
    std::fs::write(fx.blob_path(&sha256_of(&data)), b"short").expect("damage");
    run(&fx.cloud).await;
    assert!(fx.patches().is_empty());
    assert_eq!(fx.row(snap).await, None);
    assert_eq!(fx.rejections().await[0].code, "uploads.hash_mismatch");
}

#[tokio::test]
async fn a_blob_that_is_gone_fails_the_row_and_a_gone_snapshot_drops_it() {
    let data = bytes(500, 19);
    let fx = fixture(&[("slot.sav", &data)]).await;
    let snap = fx.snapshot().await;
    std::fs::remove_file(fx.blob_path(&sha256_of(&data))).expect("remove");
    let report = run(&fx.cloud).await;
    assert_eq!(report.outcome, RunOutcome::Done { errors: true });
    let (attempts, _, error) = fx.row(snap).await.expect("row");
    assert_eq!(attempts, 1);
    assert_eq!(
        error.as_deref(),
        Some("a file of the snapshot cannot be read")
    );

    // Retention or a delete took the snapshot: the row goes without a request.
    fx.core
        .backups()
        .snapshot_delete_unconfirmed(snap)
        .await
        .expect("delete");
    fx.due_now().await;
    let before = fx.upload_calls().len();
    let report = run(&fx.cloud).await;
    assert_eq!(report.outcome, RunOutcome::Done { errors: false });
    assert_eq!(fx.row(snap).await, None);
    assert_eq!(fx.upload_calls().len(), before);
    assert!(fx.rejections().await.is_empty());
}

#[tokio::test]
async fn a_blob_over_the_servers_limit_rejects_the_snapshot() {
    let fx = fixture(&[("big.sav", &bytes(100, 20))]).await;
    fx.server.with(|s| s.set_max_blob_bytes(50));
    let snap = fx.snapshot().await;
    let report = run(&fx.cloud).await;
    assert_eq!(report.outcome, RunOutcome::Done { errors: false });
    assert_eq!(fx.row(snap).await, None);
    let rejections = fx.rejections().await;
    assert_eq!(rejections[0].code, "uploads.blob_too_large");
    assert!(rejections[0].message.is_some());
    assert_eq!(fx.calls("snapshot-commit"), 0);

    // It is never tried again.
    fx.due_now().await;
    run(&fx.cloud).await;
    assert_eq!(fx.calls("upload-create"), 1);
}

#[tokio::test]
async fn a_manifest_that_the_server_refuses_rejects_the_snapshot_with_the_reason() {
    let same = bytes(30, 21);
    let fx = fixture(&[("a.sav", &same), ("b.sav", &same)]).await;
    let snap = fx.snapshot().await;
    // A stored size that is not the blob's: only the server can see it.
    sqlx::query(
        "UPDATE backup_snapshot_file SET size = 31 WHERE snapshot_id = ?1 AND relative_path = 'b.sav'",
    )
    .bind(snap)
    .execute(fx.core.pool())
    .await
    .expect("size");
    let report = run(&fx.cloud).await;
    assert_eq!(report.outcome, RunOutcome::Done { errors: false });
    assert_eq!(fx.row(snap).await, None);
    let rejections = fx.rejections().await;
    assert_eq!(rejections[0].code, "snapshots.invalid_manifest");
    assert_eq!(
        rejections[0].message.as_deref(),
        Some("The server refused the snapshot: size_mismatch (file 1)")
    );
}

#[tokio::test]
async fn a_manifest_that_the_shared_rules_refuse_is_rejected_without_a_request() {
    let fx = fixture(&[("slot.sav", b"x")]).await;
    let snap = fx.snapshot().await;
    sqlx::query("UPDATE backup_snapshot_file SET relative_path = 'a/../b' WHERE snapshot_id = ?1")
        .bind(snap)
        .execute(fx.core.pool())
        .await
        .expect("path");
    let report = run(&fx.cloud).await;
    assert_eq!(report.outcome, RunOutcome::Done { errors: false });
    assert!(fx.upload_calls().is_empty());
    assert_eq!(fx.row(snap).await, None);
    let rejections = fx.rejections().await;
    assert_eq!(rejections[0].code, "snapshots.invalid_manifest");
    let message = rejections[0].message.clone().expect("message");
    assert!(
        message.starts_with("Refused on this PC before sending: path_invalid"),
        "{message}"
    );
}

#[tokio::test]
async fn missing_blobs_at_the_commit_are_uploaded_and_committed_again_once() {
    let data = bytes(40, 22);
    let fx = fixture(&[("slot.sav", &data)]).await;
    fx.server.with(|s| s.saves.commit_misses = 1);
    let snap = fx.snapshot().await;
    let report = run(&fx.cloud).await;
    assert_eq!(report.outcome, RunOutcome::Done { errors: false });
    assert_eq!(fx.calls("snapshot-commit"), 2);
    assert_eq!(
        fx.calls("upload-create"),
        2,
        "the blob again (the server has it)"
    );
    assert!(fx.synced_at(snap).await.is_some());

    // Missing again after the second commit: the usual backoff.
    write_files(fx.folder.path(), &[("slot.sav", b"other")]);
    fx.server.with(|s| s.saves.commit_misses = 2);
    let snap = fx.snapshot().await;
    let report = run(&fx.cloud).await;
    assert_eq!(report.outcome, RunOutcome::Done { errors: true });
    assert_eq!(fx.calls("snapshot-commit"), 4);
    let (attempts, _, error) = fx.row(snap).await.expect("row");
    assert_eq!(attempts, 1);
    assert_eq!(error.as_deref(), Some("HTTP 422 snapshots.missing_blobs"));
}

#[tokio::test]
async fn too_many_open_uploads_fail_the_row_with_backoff() {
    let fx = fixture(&[("slot.sav", b"data")]).await;
    fx.server
        .with(|s| s.fail("upload-create", 409, "uploads.too_many_open", None));
    let snap = fx.snapshot().await;
    let report = run(&fx.cloud).await;
    assert_eq!(report.outcome, RunOutcome::Done { errors: true });
    let (attempts, _, error) = fx.row(snap).await.expect("row");
    assert_eq!(attempts, 1);
    assert_eq!(error.as_deref(), Some("HTTP 409 uploads.too_many_open"));
    let next: i64 =
        sqlx::query_scalar("SELECT next_attempt_at FROM sync_outbox WHERE entity_id = ?1")
            .bind(snap)
            .fetch_one(fx.core.pool())
            .await
            .expect("next");
    assert!(next > crate::db::now() + 20_000, "about 30 s of backoff");
    // Before the backoff ends, a run does not send it.
    run(&fx.cloud).await;
    assert_eq!(fx.calls("upload-create"), 1);
}

// The answers that stop the run.

#[tokio::test]
async fn a_busy_server_stops_the_run_for_its_retry_after() {
    let fx = fixture(&[("slot.sav", &bytes(3000, 23))]).await;
    fx.server.with(|s| {
        s.set_chunk_size(1000);
        s.fail("upload-patch", 503, "uploads.busy", Some(7));
    });
    let snap = fx.snapshot().await;
    let report = run(&fx.cloud).await;
    let RunOutcome::Failed { code, retry_in } = report.outcome else {
        panic!("{report:?}");
    };
    assert_eq!(code, "uploads.busy");
    assert!(retry_in >= Duration::from_secs(7));
    let (attempts, payload, _) = fx.row(snap).await.expect("row");
    assert_eq!(attempts, 0, "the row is not failed");
    assert!(payload.is_some(), "the open upload is kept");
    let status = fx.cloud.status().await.expect("status").expect("account");
    assert_eq!(status.last_error.as_deref(), Some("uploads.busy"));

    // The commit's busy answer is the same.
    fx.server
        .with(|s| s.fail("snapshot-commit", 503, "snapshots.busy", Some(1)));
    let report = fx.cloud.run(Trigger::Manual).await;
    assert!(
        matches!(report.outcome, RunOutcome::Failed { ref code, .. } if code == "snapshots.busy")
    );
    assert_eq!(fx.row(snap).await.expect("row").0, 0);
    let report = fx.cloud.run(Trigger::Manual).await;
    assert_eq!(report.outcome, RunOutcome::Done { errors: false });
    assert!(fx.synced_at(snap).await.is_some());
}

#[tokio::test]
async fn a_full_disk_waits_at_least_ten_minutes() {
    let fx = fixture(&[("slot.sav", b"data")]).await;
    fx.server
        .with(|s| s.fail("upload-create", 503, "storage.disk_full", None));
    let snap = fx.snapshot().await;
    let report = run(&fx.cloud).await;
    let RunOutcome::Failed { code, retry_in } = report.outcome else {
        panic!("{report:?}");
    };
    assert_eq!(code, "storage.disk_full");
    assert!(retry_in >= Duration::from_secs(600));
    assert_eq!(fx.row(snap).await.expect("row").0, 0);
}

#[tokio::test]
async fn a_token_that_expired_mid_upload_is_refreshed() {
    let fx = fixture(&[("slot.sav", &bytes(3000, 24))]).await;
    fx.server.with(|s| {
        s.set_chunk_size(1000);
        s.expire_next = 1;
    });
    let snap = fx.snapshot().await;
    let report = run(&fx.cloud).await;
    assert_eq!(report.outcome, RunOutcome::Done { errors: false });
    assert!(fx.synced_at(snap).await.is_some());
    assert_eq!(fx.server.with(|s| s.refresh_calls), 1);
}

// The pause.

#[tokio::test]
async fn a_quota_pause_keeps_the_rows_and_is_tried_again_hourly_and_at_sync_now() {
    let fx = fixture(&[("slot.sav", &bytes(500, 25))]).await;
    fx.server.with(|s| s.set_quota(Some(100)));
    let snap = fx.snapshot().await;
    let report = run(&fx.cloud).await;
    assert_eq!(report.outcome, RunOutcome::Done { errors: false });
    let account = fx.account().await;
    assert_eq!(account.uploads_paused, Some(UploadsPaused::QuotaExceeded));
    let paused_at = account.uploads_paused_at.expect("paused at");
    let (attempts, _, _) = fx.row(snap).await.expect("row");
    assert_eq!(attempts, 0, "the row is kept as it was");
    assert_eq!(fx.pending().await, 0, "a paused row does not count");
    let status = fx.cloud.status().await.expect("status").expect("account");
    assert_eq!(status.uploads_paused, Some(UploadsPaused::QuotaExceeded));

    // The next runs send nothing for the snapshot while the hour lasts.
    let before = fx.upload_calls().len();
    run(&fx.cloud).await;
    assert_eq!(fx.upload_calls().len(), before);
    // An outbox write does not start a run for a paused row.
    assert_eq!(
        fx.cloud.run(Trigger::Outbox).await.outcome,
        RunOutcome::Skipped
    );

    // After an hour, one snapshot is tried; the quota still refuses it.
    set(&fx.core, account.id, "uploads_paused_at = 0").await;
    run(&fx.cloud).await;
    assert!(fx.upload_calls().len() > before);
    let account = fx.account().await;
    assert_eq!(account.uploads_paused, Some(UploadsPaused::QuotaExceeded));
    assert!(account.uploads_paused_at.expect("again") >= paused_at);

    // Sync now tries it too; with room it uploads, and the pause ends.
    fx.server.with(|s| s.set_quota(None));
    fx.cloud.sync_now().await.expect("sync now");
    let account = fx.account().await;
    assert_eq!(account.uploads_paused, None);
    assert_eq!(account.uploads_paused_at, None);
    assert!(fx.synced_at(snap).await.is_some());
    let status = fx.cloud.status().await.expect("status").expect("account");
    assert_eq!(status.uploads_paused, None);
}

#[tokio::test]
async fn a_pause_tries_one_snapshot_and_the_others_follow_when_it_works() {
    let fx = fixture(&[("slot.sav", b"one")]).await;
    fx.server.with(|s| s.set_permissions(false, true));
    let first = fx.snapshot().await;
    write_files(fx.folder.path(), &[("slot.sav", b"two")]);
    let second = fx.snapshot().await;
    run(&fx.cloud).await;
    assert_eq!(
        fx.account().await.uploads_paused,
        Some(UploadsPaused::UploadNotAllowed)
    );
    assert_eq!(fx.calls("blobs-check"), 1, "the step ends at the pause");

    // Sync now with the permission still off: one snapshot, then the pause again.
    fx.cloud.sync_now().await.expect("sync now");
    assert_eq!(fx.calls("blobs-check"), 2);

    // The permission is back: the first works, the pause ends, the second goes too.
    fx.server.with(|s| s.set_permissions(true, true));
    fx.cloud.sync_now().await.expect("sync now");
    assert_eq!(fx.account().await.uploads_paused, None);
    assert!(fx.synced_at(first).await.is_some());
    assert!(fx.synced_at(second).await.is_some());
}

#[tokio::test]
async fn the_first_run_after_a_start_tries_a_paused_upload() {
    let fx = fixture(&[("slot.sav", b"data")]).await;
    fx.server.with(|s| s.set_quota(Some(1)));
    let snap = fx.snapshot().await;
    run(&fx.cloud).await;
    assert!(fx.account().await.uploads_paused.is_some());
    fx.server.with(|s| s.set_quota(None));
    run(&fx.cloud).await;
    assert_eq!(fx.synced_at(snap).await, None, "still within the hour");

    let cloud = cloud_of(&fx.core, timing());
    let report = cloud.run(Trigger::Start).await;
    assert_eq!(report.outcome, RunOutcome::Done { errors: false });
    assert!(fx.synced_at(snap).await.is_some());
    assert_eq!(fx.account().await.uploads_paused, None);
}

#[tokio::test]
async fn a_quota_refused_at_the_commit_pauses_too() {
    let fx = fixture(&[("slot.sav", b"data")]).await;
    fx.server
        .with(|s| s.fail("snapshot-commit", 403, "storage.quota_exceeded", None));
    let snap = fx.snapshot().await;
    run(&fx.cloud).await;
    assert_eq!(
        fx.account().await.uploads_paused,
        Some(UploadsPaused::QuotaExceeded)
    );
    assert_eq!(fx.row(snap).await.expect("row").0, 0);
}

// The mapping.

#[tokio::test]
async fn a_commit_for_a_user_game_that_is_gone_maps_the_game_again() {
    let fx = fixture(&[("slot.sav", b"data")]).await;
    let snap = fx.snapshot().await;
    let gone = fx.user_game;
    fx.server.with(|s| {
        s.user_games.retain(|g| g.id != gone);
        s.mappings.clear();
    });
    let report = run(&fx.cloud).await;
    assert_eq!(report.outcome, RunOutcome::Done { errors: false });
    let account = fx.account().await.id;
    let mut conn = fx.core.pool().acquire().await.expect("acquire");
    assert_eq!(
        mapping::get(&mut conn, account, fx.game)
            .await
            .expect("mapping"),
        None
    );
    drop(conn);
    assert!(
        outbox_rows(&fx.core)
            .await
            .contains(&(OutboxKind::GameResolve, fx.game.as_uuid()))
    );
    assert_eq!(fx.row(snap).await.expect("row").0, 0, "the row waits");
    assert_eq!(fx.pending().await, 2);

    // The next run maps the game again, then uploads.
    let report = run(&fx.cloud).await;
    assert_eq!(report.outcome, RunOutcome::Done { errors: false });
    let new = fx.server.with(|s| s.mappings[&fx.game.as_uuid()]);
    assert_ne!(new, gone);
    assert!(fx.synced_at(snap).await.is_some());
    assert_eq!(fx.server.with(|s| s.snapshots_of(new).len()), 1);
}

#[tokio::test]
async fn not_mapped_from_the_commit_maps_the_game_again() {
    let fx = fixture(&[("slot.sav", b"data")]).await;
    fx.server
        .with(|s| s.fail("snapshot-commit", 404, "games.not_mapped", None));
    let snap = fx.snapshot().await;
    run(&fx.cloud).await;
    assert!(
        outbox_rows(&fx.core)
            .await
            .contains(&(OutboxKind::GameResolve, fx.game.as_uuid()))
    );
    assert_eq!(fx.row(snap).await.expect("row").0, 0);
    run(&fx.cloud).await;
    assert!(fx.synced_at(snap).await.is_some());
}

// The gates.

#[tokio::test]
async fn rows_wait_while_the_global_switch_is_off() {
    let fx = fixture(&[("slot.sav", b"data")]).await;
    let snap = fx.snapshot().await;
    fx.cloud.set_cloud_backups(false).await.expect("off");
    let report = run(&fx.cloud).await;
    assert_eq!(report.outcome, RunOutcome::Done { errors: false });
    assert!(fx.upload_calls().is_empty());
    assert_eq!(fx.row(snap).await.expect("row").0, 0);
    assert_eq!(
        fx.cloud.run(Trigger::Outbox).await.outcome,
        RunOutcome::Skipped
    );
    fx.cloud.set_cloud_backups(true).await.expect("on");
    run(&fx.cloud).await;
    assert!(fx.synced_at(snap).await.is_some());
}

#[tokio::test]
async fn rows_wait_while_the_games_toggle_is_off() {
    let fx = fixture(&[("slot.sav", b"data")]).await;
    let snap = fx.snapshot().await;
    fx.core
        .backups()
        .set_cloud_sync(fx.game, false)
        .await
        .expect("off");
    run(&fx.cloud).await;
    assert!(fx.upload_calls().is_empty());
    assert_eq!(fx.row(snap).await.expect("row").0, 0);
    fx.core
        .backups()
        .set_cloud_sync(fx.game, true)
        .await
        .expect("on");
    run(&fx.cloud).await;
    assert!(fx.synced_at(snap).await.is_some());
}

#[tokio::test]
async fn rows_wait_while_the_server_has_no_save_storage() {
    let fx = fixture(&[("slot.sav", b"data")]).await;
    let snap = fx.snapshot().await;
    fx.server.set_save_storage(false);
    run(&fx.cloud).await;
    assert!(!fx.account().await.save_storage);
    assert!(fx.upload_calls().is_empty());
    assert_eq!(fx.row(snap).await.expect("row").0, 0);
    fx.server.set_save_storage(true);
    run(&fx.cloud).await;
    assert!(fx.synced_at(snap).await.is_some());
}

#[tokio::test]
async fn rows_of_a_deleted_or_unmapped_game_wait() {
    let fx = fixture(&[("slot.sav", b"data")]).await;
    let snap = fx.snapshot().await;
    let account = fx.account().await.id;
    let mut conn = fx.core.pool().acquire().await.expect("acquire");
    let mapped = mapping::get(&mut conn, account, fx.game)
        .await
        .expect("mapping")
        .expect("mapped");
    mapping::clear(&mut conn, account, fx.game)
        .await
        .expect("clear");
    drop(conn);
    assert_eq!(
        fx.cloud.run(Trigger::Outbox).await.outcome,
        RunOutcome::Skipped
    );
    run(&fx.cloud).await;
    assert!(fx.upload_calls().is_empty());

    let mut conn = fx.core.pool().acquire().await.expect("acquire");
    mapping::set(&mut conn, account, fx.game, mapped.remote_user_game_id, 0)
        .await
        .expect("set");
    sqlx::query("UPDATE game SET is_deleted = 1 WHERE id = ?1")
        .bind(fx.game)
        .execute(&mut *conn)
        .await
        .expect("delete");
    drop(conn);
    run(&fx.cloud).await;
    assert!(fx.upload_calls().is_empty());
    assert_eq!(fx.row(snap).await.expect("row").0, 0);
}

#[tokio::test]
async fn needs_reauth_queues_and_uploads_after_a_new_pairing_but_disconnected_does_not() {
    let fx = fixture(&[("slot.sav", b"data")]).await;
    let account = fx.account().await.id;
    let mut conn = fx.core.pool().acquire().await.expect("acquire");
    accounts::set_status(&mut conn, account, AccountStatus::NeedsReauth, 0)
        .await
        .expect("status");
    drop(conn);
    let snap = fx.snapshot().await;
    assert!(fx.row(snap).await.is_some(), "needs_reauth still queues");
    assert_eq!(run(&fx.cloud).await.outcome, RunOutcome::Skipped);
    assert!(fx.upload_calls().is_empty());

    connect(&fx.cloud, &fx.server).await;
    assert_eq!(fx.account().await.status, AccountStatus::Active);
    run(&fx.cloud).await;
    assert!(fx.synced_at(snap).await.is_some());

    let mut conn = fx.core.pool().acquire().await.expect("acquire");
    accounts::set_status(&mut conn, account, AccountStatus::Disconnected, 0)
        .await
        .expect("status");
    drop(conn);
    write_files(fx.folder.path(), &[("slot.sav", b"new")]);
    let snap = fx.snapshot().await;
    assert_eq!(fx.row(snap).await, None);
    assert_eq!(run(&fx.cloud).await.outcome, RunOutcome::Skipped);
}

#[tokio::test]
async fn a_cloud_restore_snapshot_never_uploads() {
    let fx = fixture(&[("slot.sav", b"data")]).await;
    let snap = fx
        .core
        .backups()
        .snapshot_create_as(fx.game, SnapshotTrigger::CloudRestore)
        .await
        .expect("snapshot")
        .snapshot
        .id;
    assert_eq!(fx.row(snap).await, None);
    assert!(fx.synced_at(snap).await.is_some());
    // A row that names one anyway is dropped without a request.
    let account = fx.account().await.id;
    let mut conn = fx.core.pool().acquire().await.expect("acquire");
    outbox::enqueue_snapshots(&mut conn, account, &[snap], 0)
        .await
        .expect("row");
    drop(conn);
    run(&fx.cloud).await;
    assert_eq!(fx.row(snap).await, None);
    assert!(fx.upload_calls().is_empty());
}

// The other steps.

#[tokio::test]
async fn sessions_sync_in_the_same_run_and_a_failing_upload_does_not_block_them() {
    let fx = fixture(&[("slot.sav", b"data")]).await;
    let snap = fx.snapshot().await;
    let now = crate::db::now();
    let session = fx
        .core
        .sessions()
        .start_tracked(
            SessionId::generate(),
            fx.game,
            now - 3_600_000,
            now - 3_600_000,
            crate::model::Visibility::Public,
        )
        .await
        .expect("start");
    fx.core
        .sessions()
        .close(session.id, now - 1_800_000)
        .await
        .expect("close");
    fx.server
        .with(|s| s.fail("blobs-check", 500, "internal", None));
    let report = run(&fx.cloud).await;
    assert_eq!(report.outcome, RunOutcome::Done { errors: true });
    assert!(
        fx.server
            .with(|s| s.stored.contains_key(&session.id.as_uuid()))
    );
    assert_eq!(fx.row(snap).await.expect("row").0, 1);
    let calls = fx.server.with(|s| s.data_calls());
    let batch = calls.iter().position(|c| *c == "batch").expect("batch");
    let check = calls
        .iter()
        .position(|c| *c == "blobs-check")
        .expect("check");
    assert!(batch < check, "sessions go first: {calls:?}");

    // A run that an upload stops has sent its sessions already.
    let session = fx
        .core
        .sessions()
        .start_tracked(
            SessionId::generate(),
            fx.game,
            now - 1_000_000,
            now - 1_000_000,
            crate::model::Visibility::Public,
        )
        .await
        .expect("start");
    fx.core
        .sessions()
        .close(session.id, now - 900_000)
        .await
        .expect("close");
    fx.due_now().await;
    fx.server
        .with(|s| s.fail("blobs-check", 503, "uploads.busy", Some(1)));
    let report = run(&fx.cloud).await;
    assert!(matches!(report.outcome, RunOutcome::Failed { .. }));
    assert!(
        fx.server
            .with(|s| s.stored.contains_key(&session.id.as_uuid()))
    );
}

#[tokio::test]
async fn an_outbox_write_runs_the_worker_for_a_sendable_upload() {
    let fx = fixture(&[("slot.sav", b"data")]).await;
    let snap = fx.snapshot().await;
    let report = fx.cloud.run(Trigger::Outbox).await;
    assert_eq!(report.outcome, RunOutcome::Done { errors: false });
    assert!(fx.synced_at(snap).await.is_some());
}

// The bounds of one blob (ADR 0069 § M2).

#[test]
fn the_least_chunk_size_of_the_server_is_64_kib() {
    assert_eq!(super::sync::SyncTiming::default().min_server_chunk, kib(64));
}

#[tokio::test]
async fn no_new_chunk_starts_after_the_time_budget() {
    let data = bytes(5000, 40);
    let fx = fixture_with(
        &[("slot.sav", &data)],
        timing_with(Duration::from_millis(400), Duration::from_secs(5)),
    )
    .await;
    fx.server.with(|s| {
        s.set_chunk_size(1000);
        s.saves
            .patch_answer_delays
            .extend([Duration::from_millis(300), Duration::from_millis(300)]);
    });
    let snap = fx.snapshot().await;
    let report = run(&fx.cloud).await;
    assert_eq!(report.outcome, RunOutcome::Done { errors: false });
    // Two chunks of the five, then the budget: the row stays due, with its progress.
    assert_eq!(accepted(&fx.patches()), vec![(0, 1000), (1000, 1000)]);
    let (attempts, _, _) = fx.row(snap).await.expect("row");
    assert_eq!(attempts, 0, "the row stays due");
    let progress = fx.progress(snap).await;
    assert_eq!(
        progress
            .uploads
            .values()
            .map(|open| open.offset)
            .collect::<Vec<_>>(),
        vec![2000]
    );
    assert_eq!(report.wake_in, Some(Duration::from_secs(1)));
}

#[tokio::test]
async fn a_server_that_takes_one_byte_a_chunk_fails_the_row_after_twice_the_size() {
    let data = bytes(5000, 41);
    let fx = fixture(&[("slot.sav", &data)]).await;
    fx.server.with(|s| {
        s.set_chunk_size(1000);
        s.saves.patch_keep = Some(1);
    });
    let snap = fx.snapshot().await;
    let report = run(&fx.cloud).await;
    assert_eq!(report.outcome, RunOutcome::Done { errors: true });
    // 2 × 5000 + 4 × 1000 bytes: 14 chunks of 1000, each taken one byte at a time.
    let patches = fx.patches();
    assert_eq!(patches.len(), 14, "{patches:?}");
    assert_eq!(patches.last().map(|p| p.offset), Some(13));
    let (attempts, _, error) = fx.row(snap).await.expect("row");
    assert_eq!(attempts, 1);
    assert_eq!(error.as_deref(), Some("cloud.bad_response"));
    assert!(fx.synced_at(snap).await.is_none());
}

#[tokio::test]
async fn offset_mismatches_of_one_blob_are_never_reset_by_progress() {
    let data = bytes(5000, 42);
    let fx = fixture(&[("slot.sav", &data)]).await;
    // Each chunk after the first is answered "the server has 0": progress, then a rewind.
    fx.server.with(|s| {
        s.set_chunk_size(1000);
        s.saves.patch_rewinds = 100;
    });
    let snap = fx.snapshot().await;
    let report = run(&fx.cloud).await;
    assert_eq!(report.outcome, RunOutcome::Done { errors: true });
    // Five rounds of (0 taken, 1000 rewound): the fifth mismatch fails the row.
    let sent = sent(&fx);
    assert_eq!(sent.len(), 10, "{sent:?}");
    assert_eq!(sent.iter().filter(|p| p.2 == 409).count(), 5);
    let (attempts, _, error) = fx.row(snap).await.expect("row");
    assert_eq!(attempts, 1);
    assert_eq!(error.as_deref(), Some("HTTP 409 uploads.offset_mismatch"));
}

#[tokio::test]
async fn a_chunk_size_below_the_least_is_a_bad_response() {
    for chunk in [1, 999] {
        let fx = fixture(&[("slot.sav", &bytes(3000, 43))]).await;
        fx.server.with(|s| s.set_chunk_size(chunk));
        let snap = fx.snapshot().await;
        let report = run(&fx.cloud).await;
        assert_eq!(report.outcome, RunOutcome::Done { errors: true });
        assert!(fx.patches().is_empty(), "nothing sent with chunk {chunk}");
        let (attempts, _, error) = fx.row(snap).await.expect("row");
        assert_eq!(attempts, 1);
        assert_eq!(error.as_deref(), Some("cloud.bad_response"));
    }
}

// The gates, read again during a run (ADR 0069 § L3).

/// A fixture with two blobs of 3000 bytes each, sent in chunks of 1000, the first chunk answered
/// late so that a switch can be turned off while the first blob uploads.
async fn two_blobs() -> (Fx, SnapshotId) {
    let fx = fixture(&[("a.sav", &bytes(3000, 44)), ("b.sav", &bytes(3000, 45))]).await;
    fx.server.with(|s| {
        s.set_chunk_size(1000);
        s.saves
            .patch_answer_delays
            .push_back(Duration::from_millis(400));
    });
    let snap = fx.snapshot().await;
    (fx, snap)
}

#[tokio::test]
async fn turning_the_global_switch_off_stops_a_run_before_the_next_blob() {
    let (fx, snap) = two_blobs().await;
    let cloud = fx.cloud.clone();
    let off = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(150)).await;
        cloud.set_cloud_backups(false).await.expect("off");
    });
    let report = run(&fx.cloud).await;
    off.await.expect("off task");
    assert_eq!(report.outcome, RunOutcome::Done { errors: false });
    // The first blob finished; the second never started; no commit.
    assert_eq!(fx.calls("upload-create"), 1);
    assert_eq!(fx.calls("snapshot-commit"), 0);
    let (attempts, _, error) = fx.row(snap).await.expect("row");
    assert_eq!((attempts, error), (0, None), "the row waits, untouched");
    assert!(fx.synced_at(snap).await.is_none());
}

#[tokio::test]
async fn turning_the_games_toggle_off_stops_a_run_before_the_next_blob() {
    let (fx, snap) = two_blobs().await;
    let core = fx.core.clone();
    let game = fx.game;
    let off = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(150)).await;
        core.backups()
            .set_cloud_sync(game, false)
            .await
            .expect("off");
    });
    let report = run(&fx.cloud).await;
    off.await.expect("off task");
    assert_eq!(report.outcome, RunOutcome::Done { errors: false });
    assert_eq!(fx.calls("upload-create"), 1);
    assert_eq!(fx.calls("snapshot-commit"), 0);
    let (attempts, _, error) = fx.row(snap).await.expect("row");
    assert_eq!((attempts, error), (0, None), "the row waits, untouched");
}

// Clocks (ADR 0069 § L4).

#[tokio::test]
async fn a_snapshot_ahead_of_the_servers_clock_fails_with_backoff_and_is_never_rejected() {
    let fx = fixture(&[("slot.sav", b"data")]).await;
    let snap = fx.snapshot().await;
    // Made by a clock an hour fast: the local check takes the later of the two times.
    sqlx::query("UPDATE backup_snapshot SET created_at = ?2 WHERE id = ?1")
        .bind(snap)
        .bind(crate::db::now() + 3_600_000)
        .execute(fx.core.pool())
        .await
        .expect("time");
    let report = run(&fx.cloud).await;
    assert_eq!(report.outcome, RunOutcome::Done { errors: true });
    assert_eq!(fx.calls("snapshot-commit"), 1, "it was sent");
    assert!(fx.rejections().await.is_empty());
    let (attempts, _, error) = fx.row(snap).await.expect("row");
    assert_eq!(attempts, 1);
    let error = error.expect("error");
    assert!(error.contains("created_at_in_future"), "{error}");
}
