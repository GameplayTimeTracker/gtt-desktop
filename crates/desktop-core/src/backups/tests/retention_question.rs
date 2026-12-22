//! The question of a stricter retention ([ADR 0097] § 2): its three answers, and what may change
//! while it is open or before the delete runs.
//!
//! [ADR 0097]: ../../../../../docs/decisions/0097-d4-owner-answers-the-retention-question-and-the-cloud-state.md

use std::future::Future;
use std::pin::Pin;
use std::sync::Mutex;
use std::time::Duration;

use serde_json::json;
use sha2::Digest as _;

use super::retention::{age_snapshot, blob_count, snapshot_ids, write};
use super::*;
use crate::backups::lock::{Acquired, Admission, OperationGuard, OperationKey, OperationKind};
use crate::backups::{
    BackupConfig, BackupConfigPatch, BackupConfirmRequest, BackupConfirmer, ConfigUpdateOutcome,
    ROOT_DIR_KEY, RetentionAnswer, RetentionConfirmRequest, RetentionConfirmer, SnapshotsWait,
};
use crate::db::testing::insert_game;
use crate::ids::SnapshotId;
use crate::launcher::Confirmation;

type Meanwhile<'a> = Pin<Box<dyn Future<Output = ()> + Send + 'a>>;

/// Answers both questions, keeps them, and runs `meanwhile` while the one with three answers is
/// open.
struct Dialog<'a> {
    two: Confirmation,
    three: RetentionAnswer,
    asked_two: Mutex<Vec<BackupConfirmRequest>>,
    asked_three: Mutex<Vec<RetentionConfirmRequest>>,
    meanwhile: Mutex<Option<Meanwhile<'a>>>,
}

impl<'a> Dialog<'a> {
    fn new(two: Confirmation, three: RetentionAnswer) -> Self {
        Self {
            two,
            three,
            asked_two: Mutex::default(),
            asked_three: Mutex::default(),
            meanwhile: Mutex::default(),
        }
    }

    /// A dialog for the question with three answers; the one with two must not come.
    fn three(answer: RetentionAnswer) -> Self {
        Self::new(Confirmation::Declined, answer)
    }

    fn during(answer: RetentionAnswer, meanwhile: impl Future<Output = ()> + Send + 'a) -> Self {
        let dialog = Self::three(answer);
        *dialog.meanwhile.lock().expect("lock") = Some(Box::pin(meanwhile));
        dialog
    }

    fn asked(&self) -> (usize, usize) {
        (
            self.asked_two.lock().expect("lock").len(),
            self.asked_three.lock().expect("lock").len(),
        )
    }
}

impl BackupConfirmer for Dialog<'_> {
    async fn confirm(&self, request: &BackupConfirmRequest) -> Confirmation {
        self.asked_two.lock().expect("lock").push(request.clone());
        self.two
    }
}

impl RetentionConfirmer for Dialog<'_> {
    async fn confirm_retention(&self, request: &RetentionConfirmRequest) -> RetentionAnswer {
        self.asked_three.lock().expect("lock").push(request.clone());
        let meanwhile = self.meanwhile.lock().expect("lock").take();
        if let Some(meanwhile) = meanwhile {
            meanwhile.await;
        }
        self.three
    }
}

fn patch(value: serde_json::Value) -> BackupConfigPatch {
    serde_json::from_value(value).expect("patch")
}

/// A game with `count` manual snapshots (the default manual policy keeps all of them). Each has a
/// file of its own and one that all of them share. The IDs are newest first.
async fn game_with_snapshots(
    core: &Core,
    count: u8,
) -> (GameId, tempfile::TempDir, Vec<SnapshotId>) {
    let saves = super::tempdir().expect("tempdir");
    let game = insert_game(core, "Hades").await;
    pick(core, game, saves.path()).await.expect("pick");
    write(saves.path(), "shared.sav", b"shared");
    for n in 0..count {
        snapshot(core, game, &saves, n).await;
    }
    let ids = snapshot_ids(core, game).await;
    assert_eq!(ids.len(), usize::from(count));
    (game, saves, ids)
}

async fn snapshot(core: &Core, game: GameId, saves: &tempfile::TempDir, n: u8) -> SnapshotId {
    write(saves.path(), "own.sav", &[b'0' + n]);
    core.backups()
        .snapshot_create(game, None)
        .await
        .expect("snapshot")
        .snapshot
        .id
}

async fn config(core: &Core, game: GameId) -> BackupConfig {
    core.backups()
        .config_get(game)
        .await
        .expect("get")
        .expect("config")
}

async fn update(
    core: &Core,
    game: GameId,
    change: serde_json::Value,
    dialog: &Dialog<'_>,
) -> ConfigUpdateOutcome {
    core.backups()
        .config_update(game, patch(change), dialog)
        .await
        .expect("update")
}

/// `(deleted, waiting, wait_reason)` of an update that stored the config.
fn updated(outcome: &ConfigUpdateOutcome) -> (u32, u32, Option<SnapshotsWait>) {
    match outcome {
        ConfigUpdateOutcome::Updated {
            deleted,
            waiting,
            wait_reason,
            ..
        } => (*deleted, *waiting, *wait_reason),
        ConfigUpdateOutcome::Declined => panic!("declined"),
    }
}

/// Holds the root lock, as a snapshot of another game or a root move does.
async fn hold_lock(core: &Core) -> OperationGuard {
    match core
        .backups()
        .lock()
        .acquire(OperationKey::global(OperationKind::Move), Admission::Refuse)
        .await
        .expect("lock")
    {
        Acquired::Run(guard) => guard,
        Acquired::Joined => panic!("joined"),
    }
}

async fn blob_exists(core: &Core, content: &[u8]) -> bool {
    let sha = crate::backups::blobs::hex(&sha2::Sha256::digest(content));
    let root = core.backups().root().await.expect("root");
    root.blobs().join(&sha[..2]).join(&sha).exists()
}

#[tokio::test]
async fn delete_now_stores_the_config_and_deletes_the_counted_snapshots_and_their_blobs() {
    let core = core().await;
    let (game, _saves, ids) = game_with_snapshots(&core, 3).await;
    assert_eq!(blob_count(&core).await, 4);
    let mut rx = core.events().subscribe();
    let dialog = Dialog::three(RetentionAnswer::DeleteNow);
    let outcome = update(&core, game, json!({ "manual_keep_last": 1 }), &dialog).await;

    assert_eq!(updated(&outcome), (2, 0, None));
    assert_eq!(dialog.asked(), (0, 1));
    assert_eq!(config(&core, game).await.manual_keep_last, Some(1));
    assert_eq!(snapshot_ids(&core, game).await, ids[..1]);
    // One event for the config, one for the snapshots.
    assert_eq!(changed(&mut rx), vec![game; 2]);
    // The blob that the kept snapshot shares with the deleted ones stays.
    assert_eq!(blob_count(&core).await, 2);
    assert!(blob_exists(&core, b"shared").await);
    assert!(blob_exists(&core, b"2").await);
    assert!(!blob_exists(&core, b"0").await);
    assert!(!blob_exists(&core, b"1").await);
}

#[tokio::test]
async fn the_question_names_the_policies_the_count_and_the_next_clean_up() {
    let core = core().await;
    let (game, _saves, _) = game_with_snapshots(&core, 3).await;
    let dialog = Dialog::three(RetentionAnswer::Cancel);
    update(&core, game, json!({ "manual_keep_last": 1 }), &dialog).await;
    let asked = dialog.asked_three.lock().expect("lock").remove(0);
    assert_eq!(asked.title, "Keep fewer snapshots?");
    assert_eq!(asked.keep, "Save and keep for now");
    assert_eq!(asked.delete, "Save and delete now");
    assert_eq!(asked.cancel, "Cancel");
    let lines: Vec<&str> = asked.message.lines().collect();
    assert!(
        lines.contains(
            &"Manual and before-restore snapshots: keep every snapshot → keep the newest 1 snapshot"
        ),
        "{lines:?}"
    );
    assert!(!asked.message.contains("Automatic snapshots"));
    assert!(lines.contains(&"Snapshots to delete: 2"), "{lines:?}");
    assert!(
        asked
            .message
            .contains("the next clean-up deletes them anyway")
    );
    assert_eq!(lines.last(), Some(&"Game: Hades"));
}

#[tokio::test]
async fn keep_for_now_stores_the_config_and_the_next_clean_up_deletes() {
    let core = core().await;
    let (game, _saves, ids) = game_with_snapshots(&core, 3).await;
    let dialog = Dialog::three(RetentionAnswer::KeepForNow);
    let outcome = update(&core, game, json!({ "manual_keep_last": 1 }), &dialog).await;
    assert_eq!(updated(&outcome), (0, 2, Some(SnapshotsWait::Kept)));
    assert_eq!(config(&core, game).await.manual_keep_last, Some(1));
    assert_eq!(snapshot_ids(&core, game).await, ids);
    assert_eq!(blob_count(&core).await, 4);

    core.backups().daily_run().await;
    assert_eq!(snapshot_ids(&core, game).await, ids[..1]);
}

#[tokio::test]
async fn cancel_changes_nothing() {
    let core = core().await;
    let (game, _saves, ids) = game_with_snapshots(&core, 3).await;
    let before = config(&core, game).await;
    let mut rx = core.events().subscribe();
    let dialog = Dialog::three(RetentionAnswer::Cancel);
    let outcome = update(&core, game, json!({ "manual_keep_last": 1 }), &dialog).await;
    assert_eq!(outcome, ConfigUpdateOutcome::Declined);
    assert_eq!(dialog.asked(), (0, 1));
    assert_eq!(config(&core, game).await, before);
    assert_eq!(snapshot_ids(&core, game).await, ids);
    assert!(changed(&mut rx).is_empty());
}

/// A stricter policy that deletes nothing now still asks, with two answers.
#[tokio::test]
async fn a_stricter_retention_that_deletes_nothing_now_has_two_answers() {
    let core = core().await;
    let (game, _saves, ids) = game_with_snapshots(&core, 3).await;
    let before = config(&core, game).await;
    // `DeleteNow` would show if the wrong question came.
    let dialog = Dialog::new(Confirmation::Declined, RetentionAnswer::DeleteNow);
    let outcome = update(&core, game, json!({ "manual_keep_days": 7 }), &dialog).await;
    assert_eq!(outcome, ConfigUpdateOutcome::Declined);
    assert_eq!(config(&core, game).await, before);
    assert_eq!(dialog.asked(), (1, 0));
    let asked = dialog.asked_two.lock().expect("lock").remove(0);
    assert_eq!(asked.approve, "Change");
    assert!(
        asked.message.contains(
            "Snapshots deleted now: none. The new settings delete more snapshots over time."
        ),
        "{}",
        asked.message
    );

    let dialog = Dialog::new(Confirmation::Approved, RetentionAnswer::Cancel);
    let outcome = update(&core, game, json!({ "manual_keep_days": 7 }), &dialog).await;
    assert_eq!(updated(&outcome), (0, 0, None));
    assert_eq!(config(&core, game).await.manual_keep_days, Some(7));
    assert_eq!(snapshot_ids(&core, game).await, ids);
}

#[tokio::test]
async fn a_change_needs_no_dialog_unless_it_is_stricter() {
    let core = core().await;
    let (game, _saves, _) = game_with_snapshots(&core, 3).await;
    let dialog = Dialog::new(Confirmation::Declined, RetentionAnswer::Cancel);
    for change in [
        json!({ "min_session_minutes": 5, "include_globs": ["*.sav"] }),
        json!({ "auto_keep_days": 60 }),
        json!({ "auto_keep_days": null }),
        json!({ "auto_keep_rule": "and" }),
    ] {
        let outcome = update(&core, game, change.clone(), &dialog).await;
        assert_eq!(updated(&outcome), (0, 0, None), "{change}");
    }
    // A bad value fails before any dialog.
    let error = core
        .backups()
        .config_update(game, patch(json!({ "manual_keep_last": 0 })), &dialog)
        .await
        .expect_err("out of range");
    assert_eq!(error.code(), "validation.invalid");
    assert_eq!(dialog.asked(), (0, 0));
}

/// What the old policy deletes already is not counted, so the question does not delete it.
#[tokio::test]
async fn a_snapshot_that_the_old_policy_deletes_too_is_not_part_of_the_question() {
    let core = core().await;
    let (game, _saves, ids) = game_with_snapshots(&core, 4).await;
    core.backups()
        .config_update_unconfirmed(game, patch(json!({ "manual_keep_last": 3 })))
        .await
        .expect("config");
    let dialog = Dialog::three(RetentionAnswer::DeleteNow);
    let outcome = update(&core, game, json!({ "manual_keep_last": 1 }), &dialog).await;
    let asked = dialog.asked_three.lock().expect("lock").remove(0);
    assert!(asked.message.contains("Snapshots to delete: 2"));
    assert_eq!(updated(&outcome), (2, 0, None));
    // The oldest waits for the next clean-up, as before the question.
    assert_eq!(snapshot_ids(&core, game).await, [ids[0], ids[3]]);
}

#[tokio::test]
async fn a_retention_change_while_the_question_is_open_declines_and_deletes_nothing() {
    for answer in [RetentionAnswer::DeleteNow, RetentionAnswer::KeepForNow] {
        let core = core().await;
        let (game, _saves, ids) = game_with_snapshots(&core, 3).await;
        let dialog = Dialog::during(answer, async {
            core.backups()
                .config_update_unconfirmed(game, patch(json!({ "manual_keep_last": 2 })))
                .await
                .expect("another change");
        });
        let outcome = update(&core, game, json!({ "manual_keep_last": 1 }), &dialog).await;
        assert_eq!(outcome, ConfigUpdateOutcome::Declined, "{answer:?}");
        assert_eq!(config(&core, game).await.manual_keep_last, Some(2));
        assert_eq!(snapshot_ids(&core, game).await, ids);
    }
}

/// Another field that changed meanwhile is no reason to decline, and it stays.
#[tokio::test]
async fn another_change_while_the_question_is_open_is_kept() {
    let core = core().await;
    let (game, _saves, ids) = game_with_snapshots(&core, 3).await;
    let dialog = Dialog::during(RetentionAnswer::DeleteNow, async {
        core.backups()
            .config_update_unconfirmed(game, patch(json!({ "min_session_minutes": 7 })))
            .await
            .expect("another change");
    });
    let outcome = update(&core, game, json!({ "manual_keep_last": 1 }), &dialog).await;
    assert_eq!(updated(&outcome), (2, 0, None));
    let config = config(&core, game).await;
    assert_eq!(config.manual_keep_last, Some(1));
    assert_eq!(config.min_session_minutes, 7);
    assert_eq!(snapshot_ids(&core, game).await, ids[..1]);
}

#[tokio::test]
async fn a_config_that_goes_while_the_question_is_open_deletes_nothing() {
    let core = core().await;
    let (game, _saves, ids) = game_with_snapshots(&core, 3).await;
    let dialog = Dialog::during(RetentionAnswer::DeleteNow, async {
        core.backups().config_clear(game).await.expect("clear");
    });
    let error = core
        .backups()
        .config_update(game, patch(json!({ "manual_keep_last": 1 })), &dialog)
        .await
        .expect_err("no config");
    assert_eq!(error.code(), "backups.no_config");
    assert_eq!(snapshot_ids(&core, game).await, ids);
}

/// A snapshot made while the question is open pushes one more out of "the newest 2". That one was
/// not counted, so it stays until the next clean-up.
#[tokio::test]
async fn a_snapshot_made_while_the_question_is_open_deletes_no_other_one() {
    let core = core().await;
    let (game, saves, ids) = game_with_snapshots(&core, 3).await;
    let dialog = Dialog::during(RetentionAnswer::DeleteNow, async {
        snapshot(&core, game, &saves, 5).await;
    });
    let outcome = update(&core, game, json!({ "manual_keep_last": 2 }), &dialog).await;
    assert_eq!(updated(&outcome), (1, 0, None));
    let left = snapshot_ids(&core, game).await;
    assert_eq!(left.len(), 3);
    assert_eq!(left[1..], ids[..2], "only the counted one went");

    core.backups().daily_run().await;
    assert_eq!(snapshot_ids(&core, game).await, left[..2]);
}

#[tokio::test]
async fn a_snapshot_that_becomes_old_while_the_question_is_open_stays() {
    let core = core().await;
    let (game, _saves, ids) = game_with_snapshots(&core, 3).await;
    age_snapshot(&core, ids[2], 30, "manual").await;
    let dialog = Dialog::during(RetentionAnswer::DeleteNow, async {
        age_snapshot(&core, ids[1], 20, "manual").await;
    });
    let outcome = update(&core, game, json!({ "manual_keep_days": 7 }), &dialog).await;
    assert_eq!(updated(&outcome), (1, 0, None));
    assert_eq!(snapshot_ids(&core, game).await, ids[..2]);
}

/// Every snapshot but the newest is counted; the newest goes by hand while the question is open.
/// The one that is the newest now was counted, and stays all the same.
#[tokio::test]
async fn the_newest_snapshot_of_the_game_is_never_deleted() {
    let core = core().await;
    let (game, _saves, ids) = game_with_snapshots(&core, 3).await;
    for (id, days) in ids.iter().zip([10, 20, 30]) {
        age_snapshot(&core, *id, days, "manual").await;
    }
    let dialog = Dialog::during(RetentionAnswer::DeleteNow, async {
        sqlx::query("DELETE FROM backup_snapshot WHERE id = ?1")
            .bind(ids[0])
            .execute(core.pool())
            .await
            .expect("delete");
    });
    let outcome = update(&core, game, json!({ "manual_keep_days": 1 }), &dialog).await;
    let asked = dialog.asked_three.lock().expect("lock").remove(0);
    assert!(asked.message.contains("Snapshots to delete: 2"));
    assert_eq!(updated(&outcome), (1, 0, None));
    assert_eq!(snapshot_ids(&core, game).await, [ids[1]]);
}

#[tokio::test]
async fn a_missing_root_stores_the_config_and_the_snapshots_wait() {
    let core = core().await;
    let (game, _saves, ids) = game_with_snapshots(&core, 3).await;
    let gone = super::tempdir().expect("tempdir");
    let path = gone.path().join("unplugged");
    sqlx::query("INSERT INTO application_settings (key, value, updated_at) VALUES (?1, ?2, 1)")
        .bind(ROOT_DIR_KEY)
        .bind(serde_json::to_string(&path).expect("json"))
        .execute(core.pool())
        .await
        .expect("root");
    let dialog = Dialog::three(RetentionAnswer::DeleteNow);
    let outcome = update(&core, game, json!({ "manual_keep_last": 1 }), &dialog).await;
    assert_eq!(
        updated(&outcome),
        (0, 2, Some(SnapshotsWait::RootUnavailable))
    );
    assert_eq!(config(&core, game).await.manual_keep_last, Some(1));
    assert_eq!(snapshot_ids(&core, game).await, ids);
    assert_eq!(blob_count(&core).await, 4, "nothing is half deleted");
}

#[tokio::test]
async fn a_lock_that_is_held_for_too_long_stores_the_config_and_the_snapshots_wait() {
    let core = core().await;
    let (game, _saves, ids) = game_with_snapshots(&core, 3).await;
    let guard = hold_lock(&core).await;
    let dialog = Dialog::three(RetentionAnswer::DeleteNow);
    let outcome = update(&core, game, json!({ "manual_keep_last": 1 }), &dialog).await;
    assert_eq!(updated(&outcome), (0, 2, Some(SnapshotsWait::Busy)));
    assert_eq!(config(&core, game).await.manual_keep_last, Some(1));
    assert_eq!(snapshot_ids(&core, game).await, ids);
    // The wait is over: it does not delete later behind the user's back, and leaves its place.
    let key = OperationKey::game(game, OperationKind::Retention);
    assert!(!core.backups().lock().is_pending(key));
    drop(guard);
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(snapshot_ids(&core, game).await, ids);
}

#[tokio::test]
async fn a_lock_that_gets_free_in_time_lets_the_delete_run() {
    let core = core().await;
    let (game, _saves, ids) = game_with_snapshots(&core, 3).await;
    let guard = hold_lock(&core).await;
    let release = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(80)).await;
        drop(guard);
    });
    let dialog = Dialog::three(RetentionAnswer::DeleteNow);
    let outcome = update(&core, game, json!({ "manual_keep_last": 1 }), &dialog).await;
    release.await.expect("release");
    assert_eq!(updated(&outcome), (2, 0, None));
    assert_eq!(snapshot_ids(&core, game).await, ids[..1]);
}

/// The policies change again while the delete waits for the lock: the stored ones decide.
#[tokio::test]
async fn a_policy_that_keeps_them_again_before_the_delete_wins() {
    let core = core().await;
    let (game, _saves, ids) = game_with_snapshots(&core, 3).await;
    let guard = hold_lock(&core).await;
    let mut rx = core.events().subscribe();
    let loosen = async {
        // The first event: the stricter config is stored.
        rx.recv().await.expect("event");
        core.backups()
            .config_update_unconfirmed(game, patch(json!({ "manual_keep_last": null })))
            .await
            .expect("loosen");
        drop(guard);
    };
    let dialog = Dialog::three(RetentionAnswer::DeleteNow);
    let (outcome, ()) = tokio::join!(
        update(&core, game, json!({ "manual_keep_last": 1 }), &dialog),
        loosen
    );
    assert_eq!(updated(&outcome), (0, 0, None));
    assert_eq!(snapshot_ids(&core, game).await, ids);
}

/// A clean-up that ran while the delete waited for the lock did the work: the answer says so.
#[tokio::test]
async fn snapshots_that_a_clean_up_deleted_meanwhile_count_as_deleted() {
    let core = core().await;
    let (game, _saves, ids) = game_with_snapshots(&core, 3).await;
    let guard = hold_lock(&core).await;
    let mut rx = core.events().subscribe();
    let clean_up = async {
        rx.recv().await.expect("event");
        core.backups().retention_after_snapshot(&guard, game).await;
        drop(guard);
    };
    let dialog = Dialog::three(RetentionAnswer::DeleteNow);
    let (outcome, ()) = tokio::join!(
        update(&core, game, json!({ "manual_keep_last": 1 }), &dialog),
        clean_up
    );
    assert_eq!(updated(&outcome), (2, 0, None));
    assert_eq!(snapshot_ids(&core, game).await, ids[..1]);
}

#[tokio::test]
async fn other_games_keep_their_snapshots() {
    let core = core().await;
    let (game, _saves, _) = game_with_snapshots(&core, 3).await;
    let (other, _other_saves, other_ids) = game_with_snapshots(&core, 3).await;
    core.backups()
        .config_update_unconfirmed(other, patch(json!({ "manual_keep_last": 1 })))
        .await
        .expect("config");
    let dialog = Dialog::three(RetentionAnswer::DeleteNow);
    update(&core, game, json!({ "manual_keep_last": 1 }), &dialog).await;
    assert_eq!(snapshot_ids(&core, other).await, other_ids);
}

#[test]
fn the_outcome_is_flat_json() {
    let declined = serde_json::to_value(ConfigUpdateOutcome::Declined).expect("json");
    assert_eq!(declined, json!({ "outcome": "declined" }));
    let updated = ConfigUpdateOutcome::Updated {
        config: Box::new(BackupConfig::new(
            GameId::generate(),
            "/saves".to_owned(),
            1,
        )),
        deleted: 0,
        waiting: 2,
        wait_reason: Some(SnapshotsWait::RootUnavailable),
    };
    let json = serde_json::to_value(updated).expect("json");
    assert_eq!(json["outcome"], "updated");
    assert_eq!(json["config"]["save_path"], "/saves");
    assert_eq!(json["waiting"], 2);
    assert_eq!(json["wait_reason"], "root_unavailable");
}
