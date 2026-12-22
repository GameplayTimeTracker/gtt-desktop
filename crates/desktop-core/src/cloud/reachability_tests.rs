//! Whether the account's server answers ([ADR 0097] § 3), against the fake server: what counts as
//! an answer, whose calls count, the stored time, the event and the check for the page.
//!
//! [ADR 0097]: ../../../../docs/decisions/0097-d4-owner-answers-the-retention-question-and-the-cloud-state.md

use std::time::Duration;

use reqwest::Method;
use tokio::sync::broadcast::Receiver;

use super::fake_server::{ApproveAll, Browser, FakeServer, FakeUi, InfoReply, user};
use super::http::{Exchange, Payload, Request};
use super::reachability::ReachTiming;
use super::service::Timing;
use super::sync::Trigger;
use super::sync_tests::{account, connect, timing};
use super::{AccountStatus, Cloud, CloudStatus, ConnectOutcome, ServerUrl, accounts};
use crate::Core;
use crate::db;
use crate::events::CoreEvent;

/// A service whose checks are never fresh, so that each [`Cloud::check_connection`] calls.
fn eager() -> Timing {
    Timing {
        reach: ReachTiming {
            fresh: Duration::ZERO,
            ..ReachTiming::default()
        },
        ..timing()
    }
}

/// A service over the core's database: a second one is a restart.
fn service(core: &Core, timing: Timing) -> Cloud {
    Cloud::new(
        core.pool().clone(),
        core.local_user_id(),
        core.events().clone(),
        core.secrets().clone(),
        timing,
        core.backups().data_folder().to_path_buf(),
    )
}

/// A connected account.
async fn connected(timing: Timing) -> (Core, Cloud, FakeServer) {
    let core = Core::open_temporary().await.expect("core");
    let cloud = service(&core, timing);
    let server = FakeServer::start().await;
    connect(&cloud, &server).await;
    (core, cloud, server)
}

async fn status(cloud: &Cloud) -> CloudStatus {
    cloud.status().await.expect("status").expect("account")
}

async fn check(cloud: &Cloud) -> CloudStatus {
    cloud
        .check_connection()
        .await
        .expect("check")
        .expect("account")
}

/// The number of `cloud-sync-changed` events since the last call.
fn changes(rx: &mut Receiver<CoreEvent>) -> usize {
    let mut count = 0;
    while let Ok(event) = rx.try_recv() {
        count += usize::from(matches!(event, CoreEvent::CloudSyncChanged(_)));
    }
    count
}

/// Moves the account to `url`, as a changed address in the database.
async fn move_to(core: &Core, url: &str) {
    let id = account(core).await.id;
    let mut conn = core.pool().acquire().await.expect("acquire");
    accounts::set_server_url(&mut conn, id, url, 1)
        .await
        .expect("move");
}

async fn stored_time(core: &Core) -> Option<i64> {
    account(core).await.last_answer_at
}

async fn set_stored_time(core: &Core, at: Option<i64>) {
    sqlx::query("UPDATE cloud_accounts SET last_answer_at = ?1")
        .bind(at)
        .execute(core.pool())
        .await
        .expect("update");
}

#[tokio::test]
async fn a_new_account_is_not_known_until_its_first_call() {
    let (core, cloud, _server) = connected(eager()).await;
    let before = status(&cloud).await;
    assert_eq!(before.reachable, None);
    assert_eq!(before.last_answer_at, None);

    let from = db::now();
    let after = check(&cloud).await;
    assert_eq!(after.reachable, Some(true));
    assert!(after.last_answer_at.expect("time") >= from);
    assert_eq!(stored_time(&core).await, after.last_answer_at);
}

#[tokio::test]
async fn an_answer_in_the_form_of_the_api_is_an_answer() {
    for reply in ["success", "error"] {
        let (_core, cloud, server) = connected(eager()).await;
        if reply == "error" {
            server.with(|s| s.fail("server-info", 503, "internal.error", None));
        }
        let status = check(&cloud).await;
        assert_eq!(status.reachable, Some(true), "{reply}");
        assert!(status.last_answer_at.is_some(), "{reply}");
    }
}

#[tokio::test]
async fn any_other_answer_is_no_answer() {
    for reply in [
        InfoReply::Redirect,
        InfoReply::NotJson,
        InfoReply::BadGateway,
        InfoReply::ForeignJson,
        InfoReply::Huge,
    ] {
        let (core, cloud, server) = connected(eager()).await;
        server.with(|s| s.info_reply = Some(reply));
        let status = check(&cloud).await;
        assert_eq!(status.reachable, Some(false), "{reply:?}");
        assert_eq!(status.last_answer_at, None, "{reply:?}");
        assert_eq!(stored_time(&core).await, None, "{reply:?}");
    }
}

#[tokio::test]
async fn a_refused_connection_and_a_timeout_are_no_answer() {
    let mut fast = eager();
    fast.client.timeout = Duration::from_millis(200);
    let (core, cloud, _server) = connected(fast).await;
    check(&cloud).await;

    // A port that nothing listens on any more.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let refused = format!("http://{}", listener.local_addr().expect("addr"));
    drop(listener);
    move_to(&core, &refused).await;
    assert_eq!(check(&cloud).await.reachable, Some(false));

    // A server that takes the connection and never answers.
    let silent = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    move_to(
        &core,
        &format!("http://{}", silent.local_addr().expect("addr")),
    )
    .await;
    assert_eq!(status(&cloud).await.reachable, None, "another address");
    assert_eq!(check(&cloud).await.reachable, Some(false));
}

#[tokio::test]
async fn the_last_answer_stays_while_the_server_is_away() {
    let (_core, cloud, server) = connected(eager()).await;
    let answered = check(&cloud).await.last_answer_at;
    assert!(answered.is_some());
    server.with(|s| s.info_reply = Some(InfoReply::BadGateway));
    let away = check(&cloud).await;
    assert_eq!(away.reachable, Some(false));
    assert_eq!(away.last_answer_at, answered);
    server.with(|s| s.info_reply = None);
    assert_eq!(check(&cloud).await.reachable, Some(true));
}

/// Each way in which the desktop calls the server counts, without help of the caller.
#[tokio::test]
async fn every_call_of_the_account_counts() {
    async fn known(cloud: &Cloud, what: &str) {
        assert_eq!(status(cloud).await.reachable, Some(true), "{what}");
    }
    let request = Request {
        method: Method::GET,
        path: "/api/v1/user-games",
        query: &[],
        max_body: None,
    };

    let (_core, cloud, _server) = connected(timing()).await;
    cloud.run(Trigger::Manual).await;
    known(&cloud, "a sync run").await;

    let (_core, cloud, _server) = connected(timing()).await;
    cloud.refresh().await.expect("refresh");
    known(&cloud, "a token refresh").await;

    let (_core, cloud, _server) = connected(timing()).await;
    let _: Vec<protocol::UserGame> = cloud.api(&request, None::<&()>).await.expect("user games");
    known(&cloud, "an API call").await;

    let (_core, cloud, _server) = connected(timing()).await;
    let _ = cloud.api_empty(Method::DELETE, "/api/v1/devices/me").await;
    known(&cloud, "a call without a body").await;

    let (_core, cloud, _server) = connected(timing()).await;
    cloud
        .exchange(&Exchange {
            method: Method::GET,
            path: "/api/v1/user-games",
            query: &[],
            headers: &[],
            body: Payload::Empty,
            max_body: None,
            timeout: None,
        })
        .await
        .expect("exchange");
    known(&cloud, "an upload or picture call").await;

    let (_core, cloud, _server) = connected(timing()).await;
    cloud.sgdb_proxy_on().await;
    known(&cloud, "the proxy's server-info").await;
}

/// A download counts at its head and at its end.
#[tokio::test]
async fn a_download_counts_and_a_broken_one_is_no_answer() {
    let (_core, cloud, server) = connected(timing()).await;
    let (_, blob) = server.with(|s| s.store_blob(&[7; 5000]));
    let path = format!("/api/v1/blobs/{blob}");
    let (url, token) = cloud.access_token().await.expect("token");
    let stall = Duration::from_secs(5);
    let mut download = cloud
        .client()
        .download(&url, &path, &[], Some(&token), stall)
        .await
        .expect("download");
    assert_eq!(status(&cloud).await.reachable, Some(true));
    let mut bytes = Vec::new();
    while download
        .chunk_into(&mut bytes)
        .await
        .expect("chunk")
        .is_some()
    {}
    assert_eq!(bytes.len(), 5000);
    assert_eq!(status(&cloud).await.reachable, Some(true));

    server.with(|s| s.drop_next_blob_download_after(1000));
    let mut download = cloud
        .client()
        .download(&url, &path, &[], Some(&token), stall)
        .await
        .expect("download");
    let mut bytes = Vec::new();
    let broke = loop {
        match download.chunk_into(&mut bytes).await {
            Ok(Some(_)) => {}
            Ok(None) => break false,
            Err(_) => break true,
        }
    };
    assert!(broke, "the fake server breaks the connection");
    assert_eq!(status(&cloud).await.reachable, Some(false));
}

/// The check of a new server, and a pairing with it that is not stored, say nothing about the
/// account's server.
#[tokio::test]
async fn a_call_to_another_address_does_not_count() {
    let (_core, cloud, _server) = connected(eager()).await;
    let other = FakeServer::start().await;
    let ui = FakeUi::new(&other, false, Browser::Approve);
    let new_url = super::normalize(&other.url).expect("url");
    let outcome = cloud
        .change_url_checked(new_url.clone(), &ui)
        .await
        .expect("change");
    assert_eq!(outcome, ConnectOutcome::Declined);
    assert_eq!(other.with(|s| s.count("server-info")), 1);
    assert_eq!(status(&cloud).await.reachable, None);

    // Neither does its failure once the account's server answered.
    check(&cloud).await;
    other.with(|s| s.info_reply = Some(InfoReply::BadGateway));
    cloud
        .change_url_checked(new_url, &ui)
        .await
        .expect_err("bad gateway");
    assert_eq!(status(&cloud).await.reachable, Some(true));
}

#[tokio::test]
async fn a_forgotten_account_and_its_running_calls_leave_nothing() {
    let (_core, cloud, server) = connected(eager()).await;
    assert_eq!(check(&cloud).await.reachable, Some(true));
    let running = cloud.reachability().call_start();
    cloud.disconnect().await.expect("disconnect");
    cloud.forget(&ApproveAll).await.expect("forget");
    assert_eq!(cloud.status().await.expect("status"), None);
    assert_eq!(cloud.check_connection().await.expect("check"), None);

    connect(&cloud, &server).await;
    let fresh = status(&cloud).await;
    assert_eq!((fresh.reachable, fresh.last_answer_at), (None, None));
    // A call of the forgotten account ends now, at the same address.
    let url = ServerUrl::from_stored(&server.url).expect("url");
    cloud.record_call(running, &url, true).await;
    let fresh = status(&cloud).await;
    assert_eq!((fresh.reachable, fresh.last_answer_at), (None, None));
}

#[tokio::test]
async fn a_replaced_account_starts_unknown() {
    let (core, cloud, server) = connected(eager()).await;
    check(&cloud).await;
    let old = account(&core).await.id;
    server.with(|s| s.user = user("bob"));
    let ui = FakeUi::new(&server, true, Browser::Approve);
    let outcome = cloud
        .connect_begin(&server.url, "PC", &ui)
        .await
        .expect("connect");
    assert!(matches!(outcome, ConnectOutcome::OtherUser { .. }));
    cloud
        .connect_replace(true, &ApproveAll)
        .await
        .expect("replace");
    assert_ne!(account(&core).await.id, old);
    let fresh = status(&cloud).await;
    assert_eq!((fresh.reachable, fresh.last_answer_at), (None, None));
}

/// Calls overlap: a failure counts only when nothing answered since it began.
#[tokio::test]
async fn an_old_failure_does_not_hide_a_newer_answer() {
    let (_core, cloud, server) = connected(timing()).await;
    let url = ServerUrl::from_stored(&server.url).expect("url");
    let slow = cloud.reachability().call_start();
    let quick = cloud.reachability().call_start();
    cloud.record_call(quick, &url, true).await;
    cloud.record_call(slow, &url, false).await;
    assert_eq!(status(&cloud).await.reachable, Some(true));

    tokio::time::sleep(Duration::from_millis(5)).await;
    let later = cloud.reachability().call_start();
    cloud.record_call(later, &url, false).await;
    assert_eq!(status(&cloud).await.reachable, Some(false));
    // An answer counts when it comes, whenever its call began.
    cloud.record_call(slow, &url, true).await;
    assert_eq!(status(&cloud).await.reachable, Some(true));
}

#[tokio::test]
async fn only_a_change_of_reachable_is_an_event() {
    let (core, cloud, server) = connected(eager()).await;
    let mut rx = core.events().subscribe();
    check(&cloud).await;
    assert_eq!(changes(&mut rx), 1, "unknown to reachable");
    check(&cloud).await;
    check(&cloud).await;
    assert_eq!(changes(&mut rx), 0);
    server.with(|s| s.info_reply = Some(InfoReply::BadGateway));
    check(&cloud).await;
    assert_eq!(changes(&mut rx), 1, "reachable to not");
    check(&cloud).await;
    assert_eq!(changes(&mut rx), 0);
}

/// The caller drops its call right after the answer: the event still comes.
#[tokio::test]
async fn a_dropped_call_still_sends_its_event() {
    let (core, cloud, server) = connected(timing()).await;
    let mut rx = core.events().subscribe();
    let url = ServerUrl::from_stored(&server.url).expect("url");
    let call = cloud.reachability().call_start();
    let _ = tokio::time::timeout(Duration::ZERO, cloud.record_call(call, &url, true)).await;
    let event = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("in time")
        .expect("event");
    assert!(matches!(event, CoreEvent::CloudSyncChanged(_)));
    assert_eq!(status(&cloud).await.reachable, Some(true));
}

#[tokio::test]
async fn the_time_is_written_at_most_once_a_minute() {
    let (core, cloud, _server) = connected(eager()).await;
    check(&cloud).await;
    assert!(stored_time(&core).await.is_some());
    // A marker that a second write would replace.
    set_stored_time(&core, Some(5)).await;
    let from = db::now();
    let shown = check(&cloud).await;
    assert_eq!(stored_time(&core).await, Some(5));
    assert!(
        shown.last_answer_at.expect("time") >= from,
        "the status has the exact time all the same"
    );

    // The limit holds across a restart, through the stored time.
    let recent = db::now() - 20_000;
    set_stored_time(&core, Some(recent)).await;
    let restarted = service(&core, eager());
    let before = status(&restarted).await;
    assert_eq!(
        (before.reachable, before.last_answer_at),
        (None, Some(recent))
    );
    check(&restarted).await;
    assert_eq!(stored_time(&core).await, Some(recent));

    // An old one is replaced, and so is one from a clock that was ahead.
    for old in [db::now() - 61_000, db::now() + 3_600_000] {
        set_stored_time(&core, Some(old)).await;
        let from = db::now();
        check(&service(&core, eager())).await;
        let stored = stored_time(&core).await.expect("time");
        assert!((from..=db::now()).contains(&stored), "{old}");
    }
}

#[tokio::test]
async fn the_time_is_written_again_when_the_limit_is_over() {
    let mut fast = eager();
    fast.reach.store_every = Duration::from_millis(60);
    let (core, cloud, _server) = connected(fast).await;
    check(&cloud).await;
    let first = stored_time(&core).await.expect("time");
    tokio::time::sleep(Duration::from_millis(80)).await;
    check(&cloud).await;
    assert!(stored_time(&core).await.expect("time") > first);
}

#[tokio::test]
async fn a_check_runs_only_when_the_newest_one_is_old() {
    let mut slow = timing();
    slow.reach.fresh = Duration::from_millis(300);
    let (_core, cloud, server) = connected(slow).await;
    let count = || server.with(|s| s.count("server-info"));
    let paired = count();
    check(&cloud).await;
    assert_eq!(count(), paired + 1);
    check(&cloud).await;
    assert_eq!(count(), paired + 1, "the check is fresh");

    tokio::time::sleep(Duration::from_millis(350)).await;
    // Another call of the account is a check too.
    cloud.refresh().await.expect("refresh");
    check(&cloud).await;
    assert_eq!(count(), paired + 1);

    tokio::time::sleep(Duration::from_millis(350)).await;
    check(&cloud).await;
    assert_eq!(count(), paired + 2);
}

#[tokio::test]
async fn checks_at_the_same_time_make_one_call() {
    let (_core, cloud, server) = connected(timing()).await;
    let before = server.with(|s| s.count("server-info"));
    let (a, b, c) = tokio::join!(check(&cloud), check(&cloud), check(&cloud));
    assert_eq!(server.with(|s| s.count("server-info")), before + 1);
    for status in [a, b, c] {
        assert_eq!(status.reachable, Some(true));
    }
}

/// A failed check is a check too: the page does not call a dead server again and again.
#[tokio::test]
async fn a_failed_check_is_fresh_too() {
    let (_core, cloud, server) = connected(timing()).await;
    server.with(|s| s.info_reply = Some(InfoReply::BadGateway));
    let before = server.with(|s| s.count("server-info"));
    assert_eq!(check(&cloud).await.reachable, Some(false));
    assert_eq!(check(&cloud).await.reachable, Some(false));
    assert_eq!(server.with(|s| s.count("server-info")), before + 1);
}

#[tokio::test]
async fn a_disconnected_account_is_not_contacted() {
    let (_core, cloud, server) = connected(eager()).await;
    cloud.disconnect().await.expect("disconnect");
    let before = server.with(|s| s.calls.len());
    let status = check(&cloud).await;
    assert_eq!(status.status, AccountStatus::Disconnected);
    assert_eq!(server.with(|s| s.calls.len()), before);
}
