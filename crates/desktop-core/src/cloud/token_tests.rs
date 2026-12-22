//! A token goes only to the address that issued it (ADR 0102): two servers with the same user, and
//! a refresh that the old one holds while the account moves, disconnects or is forgotten.

use std::sync::Arc;
use std::time::Duration;

use protocol::SecretToken;
use tokio::sync::Semaphore;
use tokio::task::JoinHandle;

use super::fake_server::{ApproveAll, Browser, FakeServer, FakeUi};
use super::service_tests::{account, authorized_requests, connect, setup, stored_token, timing};
use super::{AccountStatus, Cloud, ConnectOutcome, ForgetOutcome, accounts, url};
use crate::Core;
use crate::error::CoreResult;
use crate::secrets::{SecretKey, SecretName};

async fn until(what: &str, done: impl Fn() -> bool) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{what} does not happen"));
}

/// The service after a restart: no access token in memory.
fn restarted(core: &Core) -> Cloud {
    Cloud::new(
        core.pool().clone(),
        core.local_user_id(),
        core.events().clone(),
        core.secrets().clone(),
        timing(),
        core.backups().data_folder().to_path_buf(),
    )
}

/// Another address that says it is the same user, as the same server or a hostile one would.
async fn second(server: &FakeServer) -> FakeServer {
    let new = FakeServer::start().await;
    let ada = server.with(|s| s.user.clone());
    new.with(|s| s.user = ada);
    new
}

fn change_to(cloud: &Cloud, new: &FakeServer) -> JoinHandle<CoreResult<ConnectOutcome>> {
    let (cloud, new) = (cloud.clone(), new.clone());
    tokio::spawn(async move {
        let address = url::normalize(&new.url).expect("url");
        let ui = FakeUi::new(&new, true, Browser::Approve);
        cloud.change_url_checked(address, &ui).await
    })
}

/// Closes the server's refresh gate. A permit opens it.
fn hold_refreshes(server: &FakeServer) -> Arc<Semaphore> {
    let gate = Arc::new(Semaphore::new(0));
    server.with(|s| s.refresh_gate = Some(Arc::clone(&gate)));
    gate
}

/// Neither server saw a token of the other one, in a header or in a body.
#[track_caller]
fn assert_apart(a: &FakeServer, b: &FakeServer) {
    for (issuer, other) in [(a, b), (b, a)] {
        let sent = other.with(|s| format!("{:?} {:?}", s.seen, s.token_requests));
        for token in issuer.with(|s| s.issued.clone()) {
            assert!(!sent.contains(&token), "{} got {token}", other.url);
        }
    }
}

type Tokens = CoreResult<(url::ServerUrl, SecretToken)>;

/// The token was issued by the server at the address next to it.
#[track_caller]
fn assert_belongs(access: &Tokens, servers: [&FakeServer; 2]) {
    let (address, token) = access.as_ref().expect("a token");
    let server = servers
        .into_iter()
        .find(|s| s.url == address.as_str())
        .expect("a known address");
    assert!(
        server.with(|s| s.issued.iter().any(|t| t == token.expose())),
        "a token of another server for {address}"
    );
}

#[tokio::test]
async fn callers_that_wait_for_a_refresh_during_a_change_of_address_get_a_pair_that_belongs() {
    let (core, cloud, old) = setup().await;
    connect(&cloud, &old).await;
    let new = second(&old).await;
    let cloud = restarted(&core);
    let gate = hold_refreshes(&old);
    let ask = || {
        let cloud = cloud.clone();
        tokio::spawn(async move { cloud.access_token().await })
    };

    // The first caller refreshes at the old address, which holds the answer. The new address is
    // paired meanwhile, and waits to store its tokens.
    let first = ask();
    until("the refresh", || old.with(|s| s.refresh_calls) == 1).await;
    let change = change_to(&cloud, &new);
    until("the exchange", || new.with(|s| s.token_requests.len()) == 1).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    // These callers read the old address, and come to their turn after the change.
    let late = [ask(), ask()];
    let call = {
        let cloud = cloud.clone();
        tokio::spawn(async move { cloud.user_games().await })
    };
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        account(&core).await.expect("account").server_url,
        old.url,
        "nothing moved yet"
    );
    gate.add_permits(100);

    assert_eq!(
        change.await.expect("task").expect("moved"),
        ConnectOutcome::Connected
    );
    assert_belongs(&first.await.expect("task"), [&old, &new]);
    for late in late {
        let access = late.await.expect("task");
        assert_belongs(&access, [&old, &new]);
        assert_eq!(access.expect("a token").0.as_str(), new.url);
    }
    call.await.expect("task").expect("answered");
    assert_apart(&old, &new);

    // The answer of the old server did not overwrite the new pair.
    let row = account(&core).await.expect("account");
    assert_eq!(row.server_url, new.url);
    assert_eq!(
        stored_token(&core, row.id).await,
        new.with(|s| s.current_refresh())
    );
    cloud.refresh().await.expect("a refresh at the new address");
    assert_eq!(old.with(|s| s.refresh_calls), 1);
    assert_apart(&old, &new);
}

#[tokio::test]
async fn a_refusal_of_the_old_server_does_not_touch_the_new_pairing() {
    let (core, cloud, old) = setup().await;
    connect(&cloud, &old).await;
    let new = second(&old).await;
    let row = account(&core).await.expect("account");
    // The old server does not know this token: it answers 401, but late.
    let unknown = SecretKey::cloud_token("r0.unknown").expect("token");
    core.secrets()
        .set(SecretName::CloudRefresh(row.id), unknown)
        .await
        .expect("set");
    let gate = hold_refreshes(&old);
    let refresh = {
        let cloud = cloud.clone();
        tokio::spawn(async move { cloud.refresh().await })
    };
    until("the refresh", || old.with(|s| s.refresh_calls) == 1).await;
    let change = change_to(&cloud, &new);
    until("the exchange", || new.with(|s| s.token_requests.len()) == 1).await;
    gate.add_permits(100);
    let error = refresh.await.expect("task").expect_err("refused");
    assert_eq!(error.code(), "cloud.needs_reauth");
    change.await.expect("task").expect("moved");
    let row = account(&core).await.expect("account");
    assert_eq!(
        (row.status, row.server_url),
        (AccountStatus::Active, new.url.clone())
    );
    assert_belongs(&cloud.access_token().await, [&old, &new]);
    assert_apart(&old, &new);
}

/// The moment between the new address in the database and the new tokens in memory, and a crash in
/// it: no old token is left that could go with the new address.
#[tokio::test]
async fn an_old_token_is_never_used_with_an_address_that_did_not_issue_it() {
    let (core, cloud, old) = setup().await;
    connect(&cloud, &old).await;
    let new = second(&old).await;
    let row = account(&core).await.expect("account");
    // A pairing that cannot store the new address has deleted the old token before.
    sqlx::query(
        "CREATE TRIGGER no_move BEFORE UPDATE OF server_url ON cloud_accounts
         BEGIN SELECT RAISE(ABORT, 'no'); END",
    )
    .execute(core.pool())
    .await
    .expect("trigger");
    let error = change_to(&cloud, &new)
        .await
        .expect("task")
        .expect_err("not stored");
    assert_eq!(error.code(), "internal.database");
    assert_eq!(stored_token(&core, row.id).await, None);
    sqlx::query("DROP TRIGGER no_move")
        .execute(core.pool())
        .await
        .expect("trigger");

    // An access token in memory next to another address in the database.
    let (core, cloud, old) = setup().await;
    connect(&cloud, &old).await;
    let row = account(&core).await.expect("account");
    core.secrets()
        .clear(SecretName::CloudRefresh(row.id))
        .await
        .expect("clear");
    {
        let mut conn = core.pool().acquire().await.expect("conn");
        accounts::set_server_url(&mut conn, row.id, &new.url, 5)
            .await
            .expect("moved");
    }
    let error = cloud.access_token().await.expect_err("no token for it");
    assert_eq!(error.code(), "cloud.needs_reauth");
    assert!(cloud.user_games().await.is_err());
    assert!(authorized_requests(&new).is_empty());
    assert_eq!(new.with(|s| s.refresh_calls), 0);
}

#[tokio::test]
async fn a_refresh_that_ends_after_a_disconnect_brings_no_token_back() {
    for known in [true, false] {
        let (core, cloud, server) = setup().await;
        connect(&cloud, &server).await;
        let row = account(&core).await.expect("account");
        if !known {
            let unknown = SecretKey::cloud_token("r0.unknown").expect("token");
            core.secrets()
                .set(SecretName::CloudRefresh(row.id), unknown)
                .await
                .expect("set");
        }
        let gate = hold_refreshes(&server);
        let refresh = {
            let cloud = cloud.clone();
            tokio::spawn(async move { cloud.refresh().await })
        };
        until("the refresh", || server.with(|s| s.refresh_calls) == 1).await;
        // The access token in memory still counts, so this does not wait for the refresh.
        cloud.disconnect().await.expect("disconnect");
        gate.add_permits(100);
        let error = refresh.await.expect("task").expect_err("too late");
        assert_eq!(error.code(), "cloud.not_connected");
        assert_eq!(stored_token(&core, row.id).await, None);
        assert_eq!(
            account(&core).await.expect("account").status,
            AccountStatus::Disconnected
        );
        assert!(cloud.access_token().await.is_err());
        assert_eq!(server.with(|s| s.refresh_calls), 1);
    }
}

#[tokio::test]
async fn a_refresh_that_ends_after_forget_does_not_reach_the_next_account() {
    let (core, cloud, old) = setup().await;
    connect(&cloud, &old).await;
    let gone = account(&core).await.expect("account");
    let new = second(&old).await;
    let gate = hold_refreshes(&old);
    let refresh = {
        let cloud = cloud.clone();
        tokio::spawn(async move { cloud.refresh().await })
    };
    until("the refresh", || old.with(|s| s.refresh_calls) == 1).await;
    cloud.disconnect().await.expect("disconnect");
    assert_eq!(
        cloud.forget(&ApproveAll).await.expect("forget"),
        ForgetOutcome::Forgotten
    );
    let connecting = {
        let (cloud, new) = (cloud.clone(), new.clone());
        tokio::spawn(async move { connect(&cloud, &new).await })
    };
    until("the exchange", || new.with(|s| s.token_requests.len()) == 1).await;
    gate.add_permits(100);
    assert!(refresh.await.expect("task").is_err());
    assert_eq!(connecting.await.expect("task"), ConnectOutcome::Connected);
    let row = account(&core).await.expect("account");
    assert_eq!(stored_token(&core, gone.id).await, None);
    assert_eq!(
        stored_token(&core, row.id).await,
        new.with(|s| s.current_refresh())
    );
    assert_belongs(&cloud.access_token().await, [&old, &new]);
    assert_apart(&old, &new);
}

/// **Disconnect** right after a change of address revokes at the address that knows the token.
#[tokio::test]
async fn disconnect_revokes_at_the_address_of_the_token() {
    let (_core, cloud, old) = setup().await;
    connect(&cloud, &old).await;
    let new = second(&old).await;
    change_to(&cloud, &new).await.expect("task").expect("moved");
    cloud.disconnect().await.expect("disconnect");
    assert_eq!(new.with(|s| s.deletes), 1);
    assert_eq!(old.with(|s| s.deletes), 0);
    assert_apart(&old, &new);
}
