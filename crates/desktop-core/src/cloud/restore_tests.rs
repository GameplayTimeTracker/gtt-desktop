//! Cloud restore ([ADR 0068] § Cloud restore) against the fake server, with a real blob store and
//! a real save folder: the list, the checks of the manifest, the downloads and their failures, the
//! `cloud_restore` snapshot and the local restore after it.
//!
//! [ADR 0068]: ../../../../docs/decisions/0068-the-upload-worker-and-cloud-restore.md

use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use protocol::WireTime;
use protocol::saves::{SnapshotManifest, SnapshotTrigger as Shared};
use uuid::Uuid;

use super::backups_tests::{current, known, set};
use super::fake_server::ApproveAll;
use super::restore::CloudRestored;
use super::sync_tests::run;
use super::upload_tests::{Fx, bytes, fixture};
use super::{CloudSnapshotPage, MapChoice};
use crate::backups::PauseHook;
use crate::backups::{
    BackupConfirmRequest, BackupConfirmer, RestoreOutcome, Snapshot, SnapshotTrigger,
};
use crate::db::testing::insert_game;
use crate::error::CoreError;
use crate::events::{BackupOperation, BackupProgress, CoreEvent};
use crate::ids::SnapshotId;
use crate::launcher::Confirmation;

/// The native dialog of the local restore: one answer, and what it was asked.
struct Dialog {
    answer: Confirmation,
    asked: Mutex<Vec<BackupConfirmRequest>>,
}

impl Dialog {
    fn approve() -> Self {
        Self {
            answer: Confirmation::Approved,
            asked: Mutex::default(),
        }
    }

    fn decline() -> Self {
        Self {
            answer: Confirmation::Declined,
            asked: Mutex::default(),
        }
    }

    fn asked(&self) -> usize {
        self.asked.lock().expect("lock").len()
    }
}

impl BackupConfirmer for Dialog {
    async fn confirm(&self, request: &BackupConfirmRequest) -> Confirmation {
        self.asked.lock().expect("lock").push(request.clone());
        self.answer
    }
}

/// A time a minute ago, as the server sends it.
fn a_minute_ago() -> WireTime {
    WireTime::from_unix_ms(crate::db::now() - 60_000).expect("time")
}

impl Fx {
    /// Seeds a server snapshot of the fixture's user game.
    fn seed(&self, files: &[(&str, &[u8])]) -> SnapshotManifest {
        self.server
            .with(|s| s.seed_snapshot(self.user_game, Shared::Manual, a_minute_ago(), files))
    }

    async fn restore(&self, remote: Uuid, dialog: &Dialog) -> Result<CloudRestored, CoreError> {
        self.cloud
            .cloud_restore_with(
                self.core.backups(),
                self.game,
                remote,
                false,
                dialog,
                known(),
            )
            .await
    }

    async fn snapshots(&self) -> Vec<Snapshot> {
        self.core
            .backups()
            .snapshots_list(self.game)
            .await
            .expect("list")
    }

    async fn blob_rows(&self) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM backup_blob")
            .fetch_one(self.core.pool())
            .await
            .expect("count")
    }

    async fn synced_of(&self, snapshot: SnapshotId) -> Option<i64> {
        sqlx::query_scalar("SELECT cloud_synced_at FROM backup_snapshot WHERE id = ?1")
            .bind(snapshot)
            .fetch_one(self.core.pool())
            .await
            .expect("snapshot")
    }

    fn read(&self, path: &str) -> Vec<u8> {
        std::fs::read(self.folder.path().join(path)).expect("read")
    }

    fn ranges(&self) -> Vec<Option<String>> {
        self.server.with(|s| s.saves.blob_ranges.clone())
    }

    /// The names in the blob store that end in `.tmp`.
    fn tmp_files(&self) -> Vec<String> {
        let blobs = self
            .core
            .backups()
            .data_folder()
            .join("backups")
            .join("blobs");
        let mut found = Vec::new();
        collect_tmp(&blobs, &mut found);
        found
    }
}

fn collect_tmp(folder: &Path, found: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_tmp(&path, found);
        } else if path.to_string_lossy().ends_with(".tmp") {
            found.push(path.to_string_lossy().into_owned());
        }
    }
}

fn restored(result: &CloudRestored) -> &crate::backups::RestoreSummary {
    match &result.restore {
        RestoreOutcome::Restored(summary) => summary,
        RestoreOutcome::Declined => panic!("declined"),
    }
}

fn code(result: Result<CloudRestored, CoreError>) -> String {
    result.expect_err("an error").code()
}

/// What must hold after a restore that failed before its snapshot: no new snapshot, no new blob
/// row or file, no `.tmp` file, the save folder as it was.
async fn nothing_stored(fx: &Fx, manifest: &SnapshotManifest, before: usize, rows: i64) {
    assert_eq!(fx.snapshots().await.len(), before);
    assert_eq!(fx.blob_rows().await, rows);
    assert_eq!(fx.tmp_files(), Vec::<String>::new());
    for file in &manifest.files {
        assert!(!fx.blob_path(&file.sha256).exists(), "{}", file.path);
    }
}

// The list.

#[tokio::test]
async fn the_list_pages_newest_first_with_the_device_name() {
    let fx = fixture(&[("slot.sav", b"old")]).await;
    let base = crate::db::now() - 1_000_000;
    let ids: Vec<Uuid> = (0..120_i64)
        .map(|i| {
            let at = WireTime::from_unix_ms(base + i * 1000).expect("time");
            fx.server.with(|s| {
                s.seed_snapshot(fx.user_game, Shared::Auto, at, &[("a.sav", b"x")])
                    .snapshot
                    .id
            })
        })
        .collect();
    let mut seen = Vec::new();
    let mut before = None;
    let mut pages = 0;
    loop {
        let page: CloudSnapshotPage = fx
            .cloud
            .cloud_snapshots(fx.game, before.clone())
            .await
            .expect("page");
        pages += 1;
        assert!(page.snapshots.len() <= 50);
        for snapshot in &page.snapshots {
            assert_eq!(snapshot.trigger, SnapshotTrigger::Auto);
            assert_eq!(snapshot.file_count, 1);
            assert_eq!(snapshot.total_size, 1);
            assert_eq!(snapshot.device_name.as_deref(), Some("Laptop"));
        }
        seen.extend(page.snapshots.iter().map(|s| (s.created_at, s.id)));
        match page.next_before {
            Some(next) => before = Some(next),
            None => break,
        }
    }
    assert_eq!(pages, 3);
    let newest_first: Vec<Uuid> = ids.iter().rev().copied().collect();
    assert_eq!(seen.iter().map(|s| s.1).collect::<Vec<_>>(), newest_first);
    assert!(seen.windows(2).all(|w| w[0].0 > w[1].0));
}

#[tokio::test]
async fn the_list_needs_a_mapping_save_storage_and_the_permission() {
    let fx = fixture(&[("slot.sav", b"old")]).await;
    let other = insert_game(&fx.core, "Celeste").await;
    let error = fx
        .cloud
        .cloud_snapshots(other, None)
        .await
        .expect_err("no map");
    assert_eq!(error.code(), "cloud.not_mapped");
    let error = fx
        .cloud
        .cloud_restore_with(
            fx.core.backups(),
            other,
            Uuid::new_v4(),
            false,
            &Dialog::approve(),
            known(),
        )
        .await
        .expect_err("no map");
    assert_eq!(error.code(), "cloud.not_mapped");

    fx.server.with(|s| s.set_permissions(true, false));
    let error = fx
        .cloud
        .cloud_snapshots(fx.game, None)
        .await
        .expect_err("403");
    assert_eq!(error.code(), "cloud.download_not_allowed");

    let account = current(&fx.core).await.id;
    set(&fx.core, account, "save_storage = 0").await;
    let error = fx
        .cloud
        .cloud_snapshots(fx.game, None)
        .await
        .expect_err("m6");
    assert_eq!(error.code(), "cloud.no_save_storage");
}

// The whole restore.

#[tokio::test]
async fn a_restore_downloads_checks_snapshots_and_restores() {
    let fx = fixture(&[("slot.sav", b"old"), ("cfg/options.ini", b"old options")]).await;
    let slot = bytes(300_000, 3);
    let options = bytes(20, 4);
    let manifest = fx.seed(&[("slot.sav", &slot), ("cfg/options.ini", &options)]);
    let mut events = fx.core.events().subscribe();
    let dialog = Dialog::approve();

    let result = fx
        .restore(manifest.snapshot.id, &dialog)
        .await
        .expect("restore");

    // The files are in the save folder, and the old ones in the `pre_restore` snapshot.
    let summary = restored(&result);
    assert_eq!(summary.files_written, 2);
    assert!(summary.pre_restore_snapshot_id.is_some());
    assert_eq!(dialog.asked(), 1);
    assert_eq!(fx.read("slot.sav"), slot);
    assert_eq!(fx.read("cfg/options.ini"), options);

    // The `cloud_restore` snapshot: synced from the start, the files of the manifest.
    let snapshots = fx.snapshots().await;
    let local = snapshots
        .iter()
        .find(|s| s.id == result.snapshot_id)
        .expect("the cloud_restore snapshot");
    assert_eq!(local.trigger, SnapshotTrigger::CloudRestore);
    assert_eq!(local.file_count, 2);
    assert_eq!(local.total_size, 300_020);
    assert!(fx.synced_of(local.id).await.is_some());
    assert_eq!(fx.row(local.id).await, None, "never queued for upload");
    assert!(
        snapshots
            .iter()
            .any(|s| s.trigger == SnapshotTrigger::PreRestore)
    );
    let files = fx
        .core
        .backups()
        .snapshot_files(local.id, None)
        .await
        .expect("files");
    for file in &manifest.files {
        let row = files
            .iter()
            .find(|f| f.relative_path == file.path)
            .expect("row");
        assert_eq!(row.sha256, file.sha256.as_str());
        assert_eq!(u64::try_from(row.size).expect("size"), file.size);
        assert_eq!(row.mtime, file.mtime.unix_ms());
        assert!(fx.blob_path(&file.sha256).exists());
    }
    assert_eq!(fx.calls("blob-get"), 2);
    assert_eq!(fx.ranges(), vec![None, None]);
    assert_eq!(fx.tmp_files(), Vec::<String>::new());

    // `backup-progress` with `cloud_download`, ending with all the bytes.
    let progress: Vec<BackupProgress> = std::iter::from_fn(|| events.try_recv().ok())
        .filter_map(|event| match event {
            CoreEvent::BackupProgress(p) if p.operation == BackupOperation::CloudDownload => {
                Some(p)
            }
            _ => None,
        })
        .collect();
    let last = progress.last().expect("progress");
    assert!(last.finished);
    assert_eq!(last.game_id, Some(fx.game));
    assert_eq!((last.done_files, last.total_files), (2, 2));
    assert_eq!((last.done_bytes, last.total_bytes), (300_020, 300_020));
}

#[tokio::test]
async fn a_blob_that_the_store_has_is_not_downloaded() {
    let shared = bytes(5000, 1);
    let fx = fixture(&[("slot.sav", &shared)]).await;
    fx.snapshot().await;
    let other = bytes(10, 2);
    let manifest = fx.seed(&[("slot.sav", &shared), ("other.sav", &other)]);
    let result = fx
        .restore(manifest.snapshot.id, &Dialog::approve())
        .await
        .expect("restore");
    assert_eq!(restored(&result).files_written, 2);
    assert_eq!(fx.calls("blob-get"), 1);
    assert_eq!(fx.read("other.sav"), other);
}

#[tokio::test]
async fn a_declined_dialog_keeps_the_snapshot_and_writes_nothing() {
    let fx = fixture(&[("slot.sav", b"old")]).await;
    let manifest = fx.seed(&[("slot.sav", b"new")]);
    let dialog = Dialog::decline();
    let result = fx
        .restore(manifest.snapshot.id, &dialog)
        .await
        .expect("restore");
    assert_eq!(result.restore, RestoreOutcome::Declined);
    assert_eq!(dialog.asked(), 1);
    assert_eq!(fx.read("slot.sav"), b"old");
    let snapshots = fx.snapshots().await;
    assert_eq!(snapshots.len(), 1, "no pre_restore snapshot");
    assert_eq!(snapshots[0].id, result.snapshot_id);
    assert_eq!(snapshots[0].trigger, SnapshotTrigger::CloudRestore);

    // The upload worker never sends it.
    fx.due_now().await;
    run(&fx.cloud).await;
    assert_eq!(fx.calls("snapshot-commit"), 0);
    assert_eq!(fx.calls("upload-create"), 0);
    assert_eq!(fx.row(result.snapshot_id).await, None);
}

#[tokio::test]
async fn the_pre_restore_snapshot_uploads_and_the_cloud_restore_one_does_not() {
    let fx = fixture(&[("slot.sav", b"old")]).await;
    let manifest = fx.seed(&[("slot.sav", b"new")]);
    let result = fx
        .restore(manifest.snapshot.id, &Dialog::approve())
        .await
        .expect("restore");
    let pre = restored(&result).pre_restore_snapshot_id.expect("pre");
    run(&fx.cloud).await;
    let committed = fx.server.with(|s| s.snapshots_of(fx.user_game));
    assert_eq!(committed.len(), 2, "the seeded one and the pre_restore one");
    assert!(
        committed
            .iter()
            .any(|s| s.snapshot.trigger == Shared::PreRestore)
    );
    assert!(fx.synced_of(pre).await.is_some());
    assert!(!committed.iter().any(|s| {
        s.key
            .is_some_and(|(_, id)| id == result.snapshot_id.as_uuid())
    }));
}

// The manifest.

#[tokio::test]
async fn a_manifest_of_another_user_game_is_refused_before_any_download() {
    let fx = fixture(&[("slot.sav", b"old")]).await;
    let other = fx.server.with(|s| s.add_user_game("Celeste", None)).id;
    let manifest = fx
        .server
        .with(|s| s.seed_snapshot(other, Shared::Manual, a_minute_ago(), &[("a", b"x")]));
    let rows = fx.blob_rows().await;
    let result = fx.restore(manifest.snapshot.id, &Dialog::approve()).await;
    assert_eq!(code(result), "cloud.bad_response");
    assert_eq!(fx.calls("blob-get"), 0);
    assert_eq!(fx.blob_rows().await, rows);
    assert!(fx.snapshots().await.is_empty());
}

#[tokio::test]
async fn a_manifest_that_the_path_rules_refuse_is_refused_before_any_download() {
    let fx = fixture(&[("slot.sav", b"old")]).await;
    let cases: Vec<Vec<(&str, &[u8])>> = vec![
        vec![("a?b", b"x")],
        vec![("CON", b"x")],
        vec![("save/../x", b"x")],
        vec![("..", b"x")],
        vec![("/etc/x", b"x")],
        vec![("a\\b", b"x")],
        vec![("caf\u{e9}", b"x"), ("cafe\u{301}", b"y")],
        vec![("Save/a", b"x"), ("save", b"y")],
    ];
    for files in cases {
        let manifest = fx.seed(&files);
        let result = fx.restore(manifest.snapshot.id, &Dialog::approve()).await;
        assert_eq!(code(result), "cloud.bad_response", "{files:?}");
    }
    assert_eq!(fx.calls("blob-get"), 0);
    assert!(fx.snapshots().await.is_empty());
    assert_eq!(fx.read("slot.sav"), b"old");
}

#[tokio::test]
async fn a_manifest_whose_counts_do_not_add_up_is_refused() {
    let fx = fixture(&[("slot.sav", b"old")]).await;
    let manifest = fx.seed(&[("a.sav", b"abc")]);
    fx.server.with(|s| {
        let stored = s
            .saves
            .snapshots
            .iter_mut()
            .find(|x| x.snapshot.id == manifest.snapshot.id)
            .expect("stored");
        stored.snapshot.total_size = 1;
    });
    let result = fx.restore(manifest.snapshot.id, &Dialog::approve()).await;
    assert_eq!(code(result), "cloud.bad_response");
    assert_eq!(fx.calls("blob-get"), 0);
}

#[tokio::test]
async fn a_snapshot_that_the_server_lacks_is_not_found() {
    let fx = fixture(&[("slot.sav", b"old")]).await;
    let manifest = fx.seed(&[("a.sav", b"abc")]);
    fx.server.with(|s| s.trash_snapshot(manifest.snapshot.id));
    let result = fx.restore(manifest.snapshot.id, &Dialog::approve()).await;
    assert_eq!(code(result), "backups.snapshot_not_found");
}

// The downloads.

#[tokio::test]
async fn corrupted_bytes_store_nothing() {
    let fx = fixture(&[("slot.sav", b"old")]).await;
    let manifest = fx.seed(&[("slot.sav", &bytes(70_000, 5))]);
    fx.server.with(|s| s.corrupt_blob_downloads(true));
    let rows = fx.blob_rows().await;
    let result = fx.restore(manifest.snapshot.id, &Dialog::approve()).await;
    assert_eq!(code(result), "cloud.bad_response");
    nothing_stored(&fx, &manifest, 0, rows).await;
    assert_eq!(fx.read("slot.sav"), b"old");
}

#[tokio::test]
async fn a_longer_download_is_stopped() {
    let fx = fixture(&[("slot.sav", b"old")]).await;
    let manifest = fx.seed(&[("slot.sav", &bytes(1000, 5))]);
    fx.server.with(|s| s.extend_blob_downloads(10));
    let rows = fx.blob_rows().await;
    let result = fx.restore(manifest.snapshot.id, &Dialog::approve()).await;
    assert_eq!(code(result), "cloud.bad_response");
    nothing_stored(&fx, &manifest, 0, rows).await;
}

#[tokio::test]
async fn a_later_failure_removes_the_blobs_already_stored() {
    let fx = fixture(&[("slot.sav", b"old")]).await;
    let manifest = fx.seed(&[("a.sav", &bytes(1000, 1)), ("b.sav", &bytes(1000, 2))]);
    fx.server
        .with(|s| s.fail_after("blob-get", 1, 500, "internal"));
    let rows = fx.blob_rows().await;
    let result = fx.restore(manifest.snapshot.id, &Dialog::approve()).await;
    assert_eq!(code(result), "cloud.server_error");
    assert_eq!(fx.calls("blob-get"), 2);
    nothing_stored(&fx, &manifest, 0, rows).await;
}

#[tokio::test]
async fn a_dropped_connection_resumes_with_a_range() {
    let fx = fixture(&[("slot.sav", b"old")]).await;
    let slot = bytes(200_000, 6);
    let manifest = fx.seed(&[("slot.sav", &slot)]);
    fx.server.with(|s| s.drop_next_blob_download_after(50_000));
    let result = fx
        .restore(manifest.snapshot.id, &Dialog::approve())
        .await
        .expect("restore");
    assert_eq!(restored(&result).files_written, 1);
    assert_eq!(fx.ranges(), vec![None, Some("bytes=50000-".to_owned())]);
    assert_eq!(fx.read("slot.sav"), slot);
    assert!(fx.blob_path(&manifest.files[0].sha256).exists());
    assert_eq!(fx.tmp_files(), Vec::<String>::new());
}

#[tokio::test]
async fn a_corrupted_resume_is_caught_by_the_hash() {
    let fx = fixture(&[("slot.sav", b"old")]).await;
    let manifest = fx.seed(&[("slot.sav", &bytes(100_000, 6))]);
    fx.server.with(|s| s.drop_next_blob_download_after(10));
    // The first byte only changes in the first answer: the rest of the resumed blob is right,
    // its start is not.
    fx.server.with(|s| s.corrupt_blob_downloads(true));
    let rows = fx.blob_rows().await;
    let result = fx.restore(manifest.snapshot.id, &Dialog::approve()).await;
    assert_eq!(code(result), "cloud.bad_response");
    nothing_stored(&fx, &manifest, 0, rows).await;
}

#[tokio::test]
async fn a_refused_range_starts_the_blob_again() {
    let fx = fixture(&[("slot.sav", b"old")]).await;
    let slot = bytes(100_000, 7);
    let manifest = fx.seed(&[("slot.sav", &slot)]);
    fx.server.with(|s| {
        s.drop_next_blob_download_after(30_000);
        s.fail_after(
            "blob-get",
            1,
            416,
            protocol::codes::REQUEST_RANGE_NOT_SATISFIABLE,
        );
    });
    let result = fx
        .restore(manifest.snapshot.id, &Dialog::approve())
        .await
        .expect("restore");
    assert_eq!(restored(&result).files_written, 1);
    // The cut one, the refused range (not recorded), and the whole blob again.
    assert_eq!(fx.calls("blob-get"), 3);
    assert_eq!(fx.ranges(), vec![None, None]);
    assert_eq!(fx.read("slot.sav"), slot);
}

#[tokio::test]
async fn too_many_requests_waits_and_tries_again() {
    let fx = fixture(&[("slot.sav", b"old")]).await;
    let slot = bytes(1000, 8);
    let manifest = fx.seed(&[("slot.sav", &slot)]);
    fx.server
        .with(|s| s.fail("blob-get", 429, protocol::codes::RATE_LIMITED, Some(1)));
    let started = std::time::Instant::now();
    let result = fx
        .restore(manifest.snapshot.id, &Dialog::approve())
        .await
        .expect("restore");
    // `Retry-After: 1`, cut to the tests' 200 ms.
    assert!(started.elapsed() >= Duration::from_millis(200));
    assert_eq!(restored(&result).files_written, 1);
    assert_eq!(fx.calls("blob-get"), 2);
    assert_eq!(fx.read("slot.sav"), slot);
}

#[tokio::test]
async fn too_many_requests_four_times_gives_up_and_stores_nothing() {
    let fx = fixture(&[("slot.sav", b"old")]).await;
    let manifest = fx.seed(&[("slot.sav", &bytes(1000, 8))]);
    fx.server.with(|s| {
        for _ in 0..4 {
            s.fail("blob-get", 429, protocol::codes::RATE_LIMITED, Some(0));
        }
    });
    let rows = fx.blob_rows().await;
    let result = fx.restore(manifest.snapshot.id, &Dialog::approve()).await;
    assert_eq!(code(result), "cloud.rate_limited");
    assert_eq!(fx.calls("blob-get"), 4);
    nothing_stored(&fx, &manifest, 0, rows).await;
}

#[tokio::test]
async fn download_not_allowed_writes_nothing() {
    let fx = fixture(&[("slot.sav", b"old")]).await;
    let manifest = fx.seed(&[("slot.sav", b"new")]);
    fx.server.with(|s| s.set_permissions(true, false));
    let rows = fx.blob_rows().await;
    let result = fx.restore(manifest.snapshot.id, &Dialog::approve()).await;
    assert_eq!(code(result), "cloud.download_not_allowed");
    nothing_stored(&fx, &manifest, 0, rows).await;

    // Refused at the blob, after the manifest.
    fx.server.with(|s| {
        s.set_permissions(true, true);
        s.fail(
            "blob-get",
            403,
            protocol::codes::DEVICES_DOWNLOAD_NOT_ALLOWED,
            None,
        );
    });
    let result = fx.restore(manifest.snapshot.id, &Dialog::approve()).await;
    assert_eq!(code(result), "cloud.download_not_allowed");
    nothing_stored(&fx, &manifest, 0, rows).await;
    assert_eq!(fx.read("slot.sav"), b"old");
}

#[tokio::test]
async fn a_game_without_a_config_or_a_running_game_downloads_nothing() {
    let fx = fixture(&[("slot.sav", b"old")]).await;
    let manifest = fx.seed(&[("slot.sav", b"new")]);
    sqlx::query(
        "INSERT INTO game_session (id, game_id, local_user_id, started_at, ended_at, created_at)
         VALUES (?1, ?2, ?3, 0, NULL, 0)",
    )
    .bind(crate::ids::SessionId::generate())
    .bind(fx.game)
    .bind(fx.core.local_user_id())
    .execute(fx.core.pool())
    .await
    .expect("running session");
    let result = fx.restore(manifest.snapshot.id, &Dialog::approve()).await;
    assert_eq!(code(result), "backups.game_running");
    assert_eq!(fx.calls("snapshot-get"), 0);

    fx.core
        .backups()
        .config_clear(fx.game)
        .await
        .expect("clear");
    let result = fx.restore(manifest.snapshot.id, &Dialog::approve()).await;
    assert_eq!(code(result), "backups.no_config");
    assert_eq!(fx.calls("blob-get"), 0);
}

// The root lock.

#[tokio::test]
async fn gc_waits_for_the_download_and_keeps_its_blobs() {
    let fx = fixture(&[("slot.sav", b"old")]).await;
    let manifest = fx.seed(&[("a.sav", &bytes(1000, 1)), ("b.sav", &bytes(2000, 2))]);
    let hook = PauseHook {
        reached: std::sync::Arc::default(),
        resume: std::sync::Arc::default(),
    };
    let backups = fx.core.backups().clone();
    backups.set_pause_before_insert(Some(hook.clone()));
    let restore = {
        let cloud = fx.cloud.clone();
        let backups = backups.clone();
        let (game, remote) = (fx.game, manifest.snapshot.id);
        tokio::spawn(async move {
            cloud
                .cloud_restore_with(&backups, game, remote, false, &Dialog::decline(), known())
                .await
        })
    };
    hook.reached.notified().await;
    // The blobs are downloaded and have no row yet: GC must wait for the lock.
    let gc = {
        let backups = backups.clone();
        tokio::spawn(async move {
            backups.gc_db().await;
            backups.daily_run().await;
        })
    };
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(
        !gc.is_finished(),
        "GC ran while the cloud restore held the lock"
    );
    backups.set_pause_before_insert(None);
    hook.resume.notify_one();
    let result = restore.await.expect("task").expect("restore");
    gc.await.expect("gc");
    assert_eq!(result.restore, RestoreOutcome::Declined);
    for file in &manifest.files {
        assert!(fx.blob_path(&file.sha256).exists(), "{}", file.path);
    }
    assert_eq!(fx.blob_rows().await, 2);
    // Later GC keeps them too: the snapshot references them.
    backups.daily_run().await;
    for file in &manifest.files {
        assert!(fx.blob_path(&file.sha256).exists(), "{}", file.path);
    }
}

// The add-game step.

#[tokio::test]
async fn the_add_game_step_lists_games_with_snapshots_and_maps_one() {
    let fx = fixture(&[("slot.sav", b"old")]).await;
    let celeste = fx.server.with(|s| {
        let game = s.add_user_game("Celeste", Some(504_230));
        s.seed_snapshot(game.id, Shared::Manual, a_minute_ago(), &[("a", b"x")]);
        game
    });
    fx.server.with(|s| s.add_user_game("Empty", None));
    let games = fx.cloud.restorable_user_games().await.expect("list");
    assert_eq!(
        games.iter().map(|g| g.id).collect::<Vec<_>>(),
        vec![celeste.id]
    );
    assert_eq!(games[0].snapshot_count, 1);
    assert!(games[0].latest_snapshot_at.is_some());

    let local = insert_game(&fx.core, "Celeste").await;
    fx.cloud
        .game_map(
            local,
            MapChoice::UserGame {
                user_game_id: celeste.id,
            },
            &ApproveAll,
        )
        .await
        .expect("map");
    let sgdb: Option<i64> = sqlx::query_scalar("SELECT sgdb_id FROM game WHERE id = ?1")
        .bind(local)
        .fetch_one(fx.core.pool())
        .await
        .expect("game");
    assert_eq!(sgdb, Some(504_230));

    // Not while cloud backups are off.
    let account = current(&fx.core).await.id;
    set(&fx.core, account, "cloud_backups = 'off'").await;
    assert!(
        fx.cloud
            .restorable_user_games()
            .await
            .expect("list")
            .is_empty()
    );
}

// The source in the dialog (ADR 0069 § M1).

impl Dialog {
    fn message(&self) -> String {
        self.asked.lock().expect("lock")[0].message.clone()
    }
}

#[tokio::test]
async fn the_dialog_names_the_server_snapshot_its_device_and_its_game() {
    let fx = fixture(&[("slot.sav", b"old")]).await;
    let manifest = fx.seed(&[("slot.sav", b"new")]);
    // A device name with bidi and format controls: they go.
    fx.server.with(|s| {
        for stored in &mut s.saves.snapshots {
            stored.snapshot.device_name = Some("Steam\u{202e}\u{200b}Deck\u{2066}".to_owned());
        }
    });
    let dialog = Dialog::approve();
    fx.restore(manifest.snapshot.id, &dialog)
        .await
        .expect("restore");
    let message = dialog.message();
    let lines: Vec<&str> = message.lines().collect();
    let taken = crate::backups::confirm::local_time(
        manifest.snapshot.created_at.unix_ms(),
        &jiff::tz::TimeZone::system(),
    );
    assert!(
        lines.contains(&format!("Taken: {taken}").as_str()),
        "{message}"
    );
    assert!(lines.contains(&"Trigger: From the cloud"), "{message}");
    let n = lines.len();
    assert_eq!(lines[n - 3], "Uploaded from: SteamDeck");
    assert_eq!(lines[n - 2], "Game on the server: Hades");
    assert_eq!(lines[n - 1], "Game: Hades");
}

#[tokio::test]
async fn without_the_servers_game_name_the_dialog_leaves_that_line_out() {
    let fx = fixture(&[("slot.sav", b"old")]).await;
    let manifest = fx.seed(&[("slot.sav", b"new")]);
    fx.server.with(|s| {
        s.fail("user-games", 500, "internal", None);
        for stored in &mut s.saves.snapshots {
            stored.snapshot.device_name = None;
        }
    });
    let dialog = Dialog::approve();
    let result = fx
        .restore(manifest.snapshot.id, &dialog)
        .await
        .expect("restore");
    assert_eq!(restored(&result).files_written, 1);
    let message = dialog.message();
    assert!(!message.contains("Game on the server"), "{message}");
    assert!(!message.contains("Uploaded from"), "{message}");
    assert!(message.ends_with("Game: Hades"), "{message}");
}

// No retention before the dialog (ADR 0069 § L1).

#[tokio::test]
async fn a_declined_cloud_restore_expires_nothing() {
    let fx = fixture(&[("slot.sav", b"old")]).await;
    fx.core
        .backups()
        .config_update_unconfirmed(
            fx.game,
            serde_json::from_value(serde_json::json!({ "manual_keep_last": 1 })).expect("patch"),
        )
        .await
        .expect("retention");
    let manual = fx.snapshot().await;
    let manifest = fx.seed(&[("slot.sav", b"new")]);
    let result = fx
        .restore(manifest.snapshot.id, &Dialog::decline())
        .await
        .expect("restore");
    assert_eq!(result.restore, RestoreOutcome::Declined);
    let ids: Vec<SnapshotId> = fx.snapshots().await.iter().map(|s| s.id).collect();
    assert!(ids.contains(&manual), "the manual snapshot stays");
    assert!(ids.contains(&result.snapshot_id));
    assert_eq!(ids.len(), 2);
}

#[tokio::test]
async fn an_approved_cloud_restore_runs_retention_at_its_end() {
    let fx = fixture(&[("slot.sav", b"old")]).await;
    fx.core
        .backups()
        .config_update_unconfirmed(
            fx.game,
            serde_json::from_value(serde_json::json!({ "manual_keep_last": 1 })).expect("patch"),
        )
        .await
        .expect("retention");
    let manifest = fx.seed(&[("slot.sav", b"new")]);
    let result = fx
        .restore(manifest.snapshot.id, &Dialog::approve())
        .await
        .expect("restore");
    let pre = restored(&result).pre_restore_snapshot_id.expect("pre");
    // The newest of the manual policy stays: the `pre_restore` snapshot.
    let ids: Vec<SnapshotId> = fx.snapshots().await.iter().map(|s| s.id).collect();
    assert_eq!(ids, vec![pre]);
}

// The deadlines of the downloads (ADR 0069 § L2).

#[tokio::test]
async fn a_blob_that_arrives_too_slowly_fails_the_restore_and_stores_nothing() {
    let mut timing = super::sync_tests::timing();
    timing.restore.blob_base = Duration::from_millis(300);
    timing.restore.min_rate = 1_000_000;
    let fx = super::upload_tests::fixture_with(&[("slot.sav", b"old")], timing).await;
    let manifest = fx.seed(&[("slot.sav", &bytes(100, 9))]);
    // 10 bytes every 100 ms: each piece is far within the stall limit, the whole is not.
    fx.server
        .with(|s| s.saves.drip_blob_download = Some((10, Duration::from_millis(100))));
    let rows = fx.blob_rows().await;
    let before = fx.snapshots().await.len();
    let started = std::time::Instant::now();
    let result = fx.restore(manifest.snapshot.id, &Dialog::approve()).await;
    assert_eq!(code(result), "cloud.unreachable");
    assert!(
        started.elapsed() < Duration::from_millis(900),
        "stopped at the deadline"
    );
    assert_eq!(fx.calls("blob-get"), 1);
    nothing_stored(&fx, &manifest, before, rows).await;
    assert_eq!(fx.read("slot.sav"), b"old");
}

#[test]
fn the_deadline_of_a_blob_is_a_minute_and_its_size_at_64_kib_a_second() {
    let timing = super::restore::RestoreTiming::default();
    assert_eq!(timing.blob_deadline(0), Duration::from_secs(60));
    assert_eq!(
        timing.blob_deadline(64 * 1024 * 30),
        Duration::from_secs(90)
    );
    assert_eq!(timing.max_total_wait, Duration::from_secs(180));
}

#[tokio::test]
async fn the_waits_of_one_restore_are_bounded_in_all() {
    let mut timing = super::sync_tests::timing();
    timing.restore.max_total_wait = Duration::from_millis(300);
    let fx = super::upload_tests::fixture_with(&[("slot.sav", b"old")], timing).await;
    let manifest = fx.seed(&[("slot.sav", &bytes(1000, 8))]);
    // Two waits of 200 ms (the tests' longest): the second would pass the 300 ms in all.
    fx.server.with(|s| {
        for _ in 0..2 {
            s.fail("blob-get", 429, protocol::codes::RATE_LIMITED, Some(1));
        }
    });
    let rows = fx.blob_rows().await;
    let result = fx.restore(manifest.snapshot.id, &Dialog::approve()).await;
    assert_eq!(code(result), "cloud.rate_limited");
    assert_eq!(fx.calls("blob-get"), 2);
    nothing_stored(&fx, &manifest, 0, rows).await;
}

// A remap asks first (ADR 0069 § M1).

impl Fx {
    async fn mapped_to(&self, game: crate::ids::GameId) -> Option<Uuid> {
        self.cloud
            .game_mapping(game)
            .await
            .expect("mapping")
            .map(|m| m.user_game_id)
    }
}

#[tokio::test]
async fn replacing_a_mapping_asks_first_and_a_declined_dialog_changes_nothing() {
    let fx = fixture(&[("slot.sav", b"old")]).await;
    let celeste = fx
        .server
        .with(|s| s.add_user_game("Cel\u{202e}este", Some(504_230)));
    let to_celeste = MapChoice::UserGame {
        user_game_id: celeste.id,
    };
    let maps = fx.calls("map");

    let declined = Dialog::decline();
    let outcome = fx
        .cloud
        .game_map(fx.game, to_celeste, &declined)
        .await
        .expect("map");
    assert_eq!(outcome, super::MapOutcome::Declined);
    assert_eq!(declined.asked(), 1);
    let request = declined.asked.lock().expect("lock")[0].clone();
    assert_eq!(request.approve, "Change");
    let lines: Vec<&str> = request.message.lines().collect();
    let n = lines.len();
    assert_eq!(lines[n - 3], "Now on the server: Hades");
    assert_eq!(lines[n - 2], "New on the server: Celeste");
    assert_eq!(lines[n - 1], "Game: Hades");
    assert_eq!(fx.calls("map"), maps, "nothing was sent");
    assert_eq!(fx.mapped_to(fx.game).await, Some(fx.user_game));

    let approved = Dialog::approve();
    let outcome = fx
        .cloud
        .game_map(fx.game, to_celeste, &approved)
        .await
        .expect("map");
    assert_eq!(outcome.user_game().id, celeste.id);
    assert_eq!(approved.asked(), 1);
    assert_eq!(fx.mapped_to(fx.game).await, Some(celeste.id));

    // The same user game again, or its SGDB ID: no dialog.
    let none = Dialog::decline();
    fx.cloud
        .game_map(fx.game, to_celeste, &none)
        .await
        .expect("map")
        .user_game();
    fx.cloud
        .game_map(fx.game, MapChoice::Sgdb { sgdb_id: 504_230 }, &none)
        .await
        .expect("map")
        .user_game();
    assert_eq!(none.asked(), 0);

    // Keep as unidentified makes a new user game: it asks.
    let declined = Dialog::decline();
    let outcome = fx
        .cloud
        .game_map(fx.game, MapChoice::Unidentified, &declined)
        .await
        .expect("map");
    assert_eq!(outcome, super::MapOutcome::Declined);
    assert_eq!(declined.asked(), 1);
    assert_eq!(fx.mapped_to(fx.game).await, Some(celeste.id));
}

#[tokio::test]
async fn mapping_a_game_without_a_mapping_needs_no_dialog() {
    let fx = fixture(&[("slot.sav", b"old")]).await;
    let local = insert_game(&fx.core, "Homebrew").await;
    // The worker resolves new games on its own; this one waits for the user.
    assert_eq!(fx.mapped_to(local).await, None);
    let dialog = Dialog::decline();
    let user_game = fx
        .cloud
        .game_map(local, MapChoice::Unidentified, &dialog)
        .await
        .expect("map")
        .user_game();
    assert_eq!(dialog.asked(), 0);
    assert_eq!(fx.mapped_to(local).await, Some(user_game.id));
}
