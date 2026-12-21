//! Tests of the save storage routes of the fake cloud server, over HTTP.

use protocol::saves::{
    BlobsCheckResponse, Snapshot, SnapshotListPage, SnapshotManifest, SnapshotTrigger, StorageUsage,
};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use uuid::Uuid;

use super::fake_server::{FakeServer, sha256_of};

struct Rig {
    server: FakeServer,
    http: reqwest::Client,
    token: String,
    game: Uuid,
}

impl Rig {
    async fn new() -> Self {
        let server = FakeServer::start().await;
        let (token, game) = server.with(|s| {
            let game = s.add_user_game("Game", Some(1)).id;
            (s.authorize(), game)
        });
        Self {
            server,
            http: reqwest::Client::new(),
            token,
            game,
        }
    }

    fn request(&self, method: Method, path: &str) -> reqwest::RequestBuilder {
        self.http
            .request(method, format!("{}{path}", self.server.url))
            .bearer_auth(&self.token)
    }

    async fn json(&self, method: Method, path: &str, body: Value) -> (u16, Value) {
        let response = self
            .request(method, path)
            .header("content-type", "application/json")
            .body(body.to_string())
            .send()
            .await
            .expect("send");
        let status = response.status().as_u16();
        let text = response.text().await.expect("text");
        (status, serde_json::from_str(&text).unwrap_or(Value::Null))
    }

    async fn get(&self, path: &str) -> (u16, Value) {
        let response = self.request(Method::GET, path).send().await.expect("send");
        let status = response.status().as_u16();
        let text = response.text().await.expect("text");
        (status, serde_json::from_str(&text).unwrap_or(Value::Null))
    }

    async fn create(&self, bytes: &[u8]) -> (u16, Value) {
        self.json(
            Method::POST,
            "/api/v1/uploads",
            json!({ "sha256": sha256_of(bytes).as_str(), "size": bytes.len() }),
        )
        .await
    }

    async fn patch(&self, id: &str, offset: u64, bytes: &[u8]) -> reqwest::Response {
        self.request(Method::PATCH, &format!("/api/v1/uploads/{id}"))
            .header("content-type", "application/offset+octet-stream")
            .header("upload-offset", offset.to_string())
            .body(bytes.to_vec())
            .send()
            .await
            .expect("send")
    }

    /// Uploads `bytes` in one go.
    async fn upload(&self, bytes: &[u8]) {
        let (_, created) = self.create(bytes).await;
        let id = created["upload_id"].as_str().expect("id").to_owned();
        assert_eq!(
            self.patch(&id, 0, bytes).await.status(),
            StatusCode::NO_CONTENT
        );
    }

    fn commit_body(&self, client: Uuid, created_at: &str, files: &[(&str, &[u8])]) -> Value {
        let files: Vec<Value> = files
            .iter()
            .map(|(path, bytes)| {
                json!({
                    "path": path,
                    "sha256": sha256_of(bytes).as_str(),
                    "size": bytes.len(),
                    "mtime": created_at,
                })
            })
            .collect();
        json!({
            "client_snapshot_id": client,
            "created_at": created_at,
            "trigger": "auto",
            "files": files,
        })
    }

    async fn commit(&self, body: Value) -> (u16, Value) {
        self.json(
            Method::POST,
            &format!("/api/v1/user-games/{}/snapshots", self.game),
            body,
        )
        .await
    }
}

fn code(body: &Value) -> &str {
    body["code"].as_str().expect("code")
}

#[tokio::test]
async fn an_upload_in_two_chunks_makes_the_blob_exist() {
    let rig = Rig::new().await;
    rig.server.with(|s| s.set_chunk_size(4));
    let bytes = b"abcdefg";
    let hash = sha256_of(bytes);

    let (status, body) = rig
        .json(
            Method::POST,
            "/api/v1/blobs:check",
            json!({ "hashes": [hash.as_str(), hash.as_str()] }),
        )
        .await;
    assert_eq!(status, 200);
    let missing: BlobsCheckResponse = serde_json::from_value(body).expect("body");
    assert_eq!(missing.missing, vec![hash.clone()]);

    let (status, body) = rig.create(bytes).await;
    assert_eq!(status, 201);
    assert_eq!(body["status"], "created");
    assert_eq!(body["offset"], 0);
    assert_eq!(body["chunk_size"], 4);
    let id = body["upload_id"].as_str().expect("id").to_owned();

    let first = rig.patch(&id, 0, &bytes[..4]).await;
    assert_eq!(first.status(), 204);
    assert_eq!(first.headers()["upload-offset"], "4");
    assert_eq!(first.headers()["tus-resumable"], "1.0.0");

    // A repeated create answers the open upload at its current offset.
    let (status, again) = rig.create(bytes).await;
    assert_eq!((status, again["offset"].clone()), (201, json!(4)));
    assert_eq!(again["upload_id"], id.as_str());

    let head = rig
        .request(Method::HEAD, &format!("/api/v1/uploads/{id}"))
        .send()
        .await
        .expect("head");
    assert_eq!(head.status(), 200);
    assert_eq!(head.headers()["upload-offset"], "4");
    assert_eq!(head.headers()["upload-length"], "7");

    let (status, _) = rig
        .json(
            Method::POST,
            &format!("/api/v1/uploads/{id}/complete"),
            json!({}),
        )
        .await;
    assert_eq!(status, 409);

    let second = rig.patch(&id, 4, &bytes[4..]).await;
    assert_eq!(second.status(), 204);
    assert_eq!(second.headers()["upload-offset"], "7");

    let (status, body) = rig.create(bytes).await;
    assert_eq!((status, body["status"].clone()), (200, json!("exists")));
    let (status, done) = rig
        .json(
            Method::POST,
            &format!("/api/v1/uploads/{id}/complete"),
            json!({}),
        )
        .await;
    assert_eq!(status, 200);
    assert_eq!(done["blob_id"], body["blob_id"]);
    rig.server.with(|s| {
        assert_eq!(s.blob_bytes(&hash).as_deref(), Some(&bytes[..]));
        let lens: Vec<_> = s.saves.patches.iter().map(|p| (p.offset, p.len)).collect();
        assert_eq!(lens, vec![(0, 4), (4, 3)]);
        assert!(s.open_upload_ids().is_empty());
        assert!(s.calls.contains(&"upload-patch"));
    });
    let (_, body) = rig
        .json(
            Method::POST,
            "/api/v1/blobs:check",
            json!({ "hashes": [hash.as_str()] }),
        )
        .await;
    assert_eq!(body["missing"], json!([]));
}

#[tokio::test]
async fn the_empty_file_exists_and_only_for_its_hash() {
    let rig = Rig::new().await;
    let (status, body) = rig.create(b"").await;
    assert_eq!((status, body["status"].clone()), (200, json!("exists")));
    let (status, body) = rig
        .json(
            Method::POST,
            "/api/v1/uploads",
            json!({ "sha256": sha256_of(b"x").as_str(), "size": 0 }),
        )
        .await;
    assert_eq!(status, 422);
    assert_eq!(code(&body), "uploads.hash_mismatch");
}

#[tokio::test]
async fn a_wrong_offset_and_a_hash_mismatch_are_refused() {
    let rig = Rig::new().await;
    rig.server.with(|s| s.set_chunk_size(4));
    let (_, body) = rig.create(b"abcdefg").await;
    let id = body["upload_id"].as_str().expect("id").to_owned();
    assert_eq!(rig.patch(&id, 0, b"abcd").await.status(), 204);

    let response = rig.patch(&id, 0, b"abcd").await;
    assert_eq!(response.status(), 409);
    assert_eq!(response.headers()["upload-offset"], "4");
    let body: Value = response.json_text().await;
    assert_eq!(code(&body), "uploads.offset_mismatch");
    assert_eq!(body["details"]["offset"], 4);

    // The last chunk is wrong: the upload fails.
    let response = rig.patch(&id, 4, b"XYZ").await;
    assert_eq!(response.status(), 422);
    let body: Value = response.json_text().await;
    assert_eq!(code(&body), "uploads.hash_mismatch");
    let response = rig.patch(&id, 4, b"efg").await;
    assert_eq!(response.status(), 409);
    let body: Value = response.json_text().await;
    assert_eq!(code(&body), "uploads.not_open");
    assert_eq!(body["details"]["status"], "failed");
    let head = rig
        .request(Method::HEAD, &format!("/api/v1/uploads/{id}"))
        .send()
        .await
        .expect("head");
    assert_eq!(head.status(), 409);
    let (status, _) = rig
        .json(
            Method::POST,
            &format!("/api/v1/uploads/{id}/complete"),
            json!({}),
        )
        .await;
    assert_eq!(status, 409);
}

#[tokio::test]
async fn the_create_limits() {
    let rig = Rig::new().await;
    rig.server.with(|s| s.set_max_blob_bytes(10));
    let (status, body) = rig.create(&[0; 11]).await;
    assert_eq!((status, code(&body)), (422, "uploads.blob_too_large"));
    for i in 0..8u8 {
        assert_eq!(rig.create(&[i + 1; 3]).await.0, 201);
    }
    let (status, body) = rig.create(&[99; 3]).await;
    assert_eq!((status, code(&body)), (409, "uploads.too_many_open"));
    let (status, _) = rig.get("/api/v1/me/storage").await;
    assert_eq!(status, 200);
    let usage: StorageUsage =
        serde_json::from_value(rig.get("/api/v1/me/storage").await.1).expect("usage");
    assert_eq!(usage.reserved_bytes, 24);
}

#[tokio::test]
async fn a_commit_needs_its_blobs_and_a_retry_answers_200() {
    let rig = Rig::new().await;
    let files: &[(&str, &[u8])] = &[("b.sav", b"two"), ("a.sav", b"one")];
    let client = Uuid::new_v4();
    let body = rig.commit_body(client, "2026-12-01T10:00:00Z", files);

    let (status, error) = rig.commit(body.clone()).await;
    assert_eq!((status, code(&error)), (422, "snapshots.missing_blobs"));
    assert_eq!(
        error["details"]["missing"].as_array().expect("list").len(),
        2
    );

    rig.upload(b"one").await;
    rig.upload(b"two").await;
    let (status, stored) = rig.commit(body.clone()).await;
    assert_eq!(status, 201);
    let snapshot: Snapshot = serde_json::from_value(stored.clone()).expect("snapshot");
    assert_eq!((snapshot.file_count, snapshot.total_size), (2, 6));
    assert_eq!(snapshot.user_game_id, rig.game);

    let (status, retry) = rig.commit(body).await;
    assert_eq!((status, retry["id"].clone()), (200, stored["id"].clone()));
    assert_eq!(rig.server.with(|s| s.saves.snapshots.len()), 1);

    // The manifest is ordered by path and names the blobs.
    let (status, manifest) = rig.get(&format!("/api/v1/snapshots/{}", snapshot.id)).await;
    assert_eq!(status, 200);
    let manifest: SnapshotManifest = serde_json::from_value(manifest).expect("manifest");
    let paths: Vec<_> = manifest.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, ["a.sav", "b.sav"]);
    assert_eq!(manifest.files[0].sha256, sha256_of(b"one"));

    // The user game list counts it.
    let (_, games) = rig.get("/api/v1/user-games").await;
    assert_eq!(games[0]["snapshot_count"], 1);
    assert_eq!(games[0]["latest_snapshot_at"], "2026-12-01T10:00:00.000Z");
}

#[tokio::test]
async fn a_bad_commit_is_refused() {
    let rig = Rig::new().await;
    rig.upload(b"one").await;
    let wrong_size = rig.commit_body(Uuid::new_v4(), "2026-12-01T10:00:00Z", &[("a.sav", b"one")]);
    let mut wrong_size = wrong_size;
    wrong_size["files"][0]["size"] = json!(9);
    let (status, body) = rig.commit(wrong_size).await;
    assert_eq!((status, code(&body)), (422, "snapshots.invalid_manifest"));
    assert_eq!(body["details"]["reason"], "size_mismatch");
    assert_eq!(body["details"]["index"], 0);

    let bad_path = rig.commit_body(
        Uuid::new_v4(),
        "2026-12-01T10:00:00Z",
        &[("../a.sav", b"one")],
    );
    let (status, body) = rig.commit(bad_path).await;
    assert_eq!((status, code(&body)), (422, "snapshots.invalid_manifest"));
    assert_eq!(body["details"]["reason"], "path_invalid");

    let (status, body) = rig
        .json(
            Method::POST,
            &format!("/api/v1/user-games/{}/snapshots", Uuid::new_v4()),
            rig.commit_body(Uuid::new_v4(), "2026-12-01T10:00:00Z", &[]),
        )
        .await;
    assert_eq!((status, code(&body)), (404, "not_found"));
}

#[tokio::test]
async fn the_list_pages_newest_first() {
    let rig = Rig::new().await;
    let game = rig.game;
    let ids: Vec<Uuid> = rig.server.with(|s| {
        (1..=5)
            .map(|day| {
                let at = format!("2026-12-0{day}T10:00:00Z").parse().expect("time");
                s.seed_snapshot(game, SnapshotTrigger::Manual, at, &[("a", b"x")])
                    .snapshot
                    .id
            })
            .collect()
    });
    let (status, page) = rig
        .get(&format!("/api/v1/user-games/{game}/snapshots?limit=2"))
        .await;
    assert_eq!(status, 200);
    let page: SnapshotListPage = serde_json::from_value(page).expect("page");
    let got: Vec<Uuid> = page.snapshots.iter().map(|s| s.id).collect();
    assert_eq!(got, [ids[4], ids[3]]);
    let next = page.next_before.expect("a next page");

    let (_, page) = rig
        .get(&format!(
            "/api/v1/user-games/{game}/snapshots?limit=2&before={next}"
        ))
        .await;
    let page: SnapshotListPage = serde_json::from_value(page).expect("page");
    let got: Vec<Uuid> = page.snapshots.iter().map(|s| s.id).collect();
    assert_eq!(got, [ids[2], ids[1]]);
    let next = page.next_before.expect("a next page");
    let (_, page) = rig
        .get(&format!(
            "/api/v1/user-games/{game}/snapshots?limit=2&before={next}"
        ))
        .await;
    let page: SnapshotListPage = serde_json::from_value(page).expect("page");
    assert_eq!(page.snapshots.len(), 1);
    assert_eq!(page.next_before, None);

    let (status, _) = rig
        .get(&format!("/api/v1/user-games/{game}/snapshots?limit=201"))
        .await;
    assert_eq!(status, 422);

    // A trashed snapshot leaves the list and the count.
    rig.server.with(|s| s.trash_snapshot(ids[4]));
    let (status, _) = rig.get(&format!("/api/v1/snapshots/{}", ids[4])).await;
    assert_eq!(status, 404);
    let (_, games) = rig.get("/api/v1/user-games").await;
    assert_eq!(games[0]["snapshot_count"], 4);
}

#[tokio::test]
async fn a_blob_download_honours_ranges() {
    let rig = Rig::new().await;
    let game = rig.game;
    let manifest = rig.server.with(|s| {
        s.seed_snapshot(
            game,
            SnapshotTrigger::Auto,
            "2026-12-01T10:00:00Z".parse().expect("time"),
            &[("a", b"0123456789")],
        )
    });
    let path = format!("/api/v1/blobs/{}", manifest.files[0].blob_id);
    let fetch = |range: Option<&'static str>| {
        let mut request = rig.request(Method::GET, &path);
        if let Some(range) = range {
            request = request.header("range", range);
        }
        async move { request.send().await.expect("send") }
    };

    let whole = fetch(None).await;
    assert_eq!(whole.status(), 200);
    assert_eq!(whole.headers()["content-length"], "10");
    assert_eq!(whole.headers()["accept-ranges"], "bytes");
    assert_eq!(
        whole.headers()["etag"].to_str().expect("etag"),
        format!("\"{}\"", sha256_of(b"0123456789"))
    );
    assert_eq!(whole.bytes().await.expect("body").as_ref(), b"0123456789");

    for (range, expected, content_range) in [
        ("bytes=4-", "456789", "bytes 4-9/10"),
        ("bytes=2-3", "23", "bytes 2-3/10"),
        ("bytes=-3", "789", "bytes 7-9/10"),
        ("bytes=8-100", "89", "bytes 8-9/10"),
    ] {
        let response = fetch(Some(range)).await;
        assert_eq!(response.status(), 206, "{range}");
        assert_eq!(response.headers()["content-range"], content_range);
        assert_eq!(
            response.bytes().await.expect("body").as_ref(),
            expected.as_bytes()
        );
    }
    let response = fetch(Some("bytes=10-")).await;
    assert_eq!(response.status(), 416);
    assert_eq!(response.headers()["content-range"], "bytes */10");
    let body: Value = response.json_text().await;
    assert_eq!(code(&body), "request.range_not_satisfiable");
    assert_eq!(fetch(Some("bytes=0-1,3-4")).await.status(), 200);
    assert_eq!(rig.server.with(|s| s.saves.blob_ranges.len()), 7);

    let (status, _) = rig.get(&format!("/api/v1/blobs/{}", Uuid::new_v4())).await;
    assert_eq!(status, 404);
}

#[tokio::test]
async fn the_download_hooks() {
    let rig = Rig::new().await;
    let game = rig.game;
    let manifest = rig.server.with(|s| {
        s.seed_snapshot(
            game,
            SnapshotTrigger::Auto,
            "2026-12-01T10:00:00Z".parse().expect("time"),
            &[("a", b"0123456789")],
        )
    });
    let path = format!("/api/v1/blobs/{}", manifest.files[0].blob_id);

    rig.server.with(|s| s.drop_next_blob_download_after(3));
    let cut = rig.request(Method::GET, &path).send().await.expect("head");
    assert_eq!(cut.headers()["content-length"], "10");
    assert!(cut.bytes().await.is_err(), "the connection drops");
    let rest = rig
        .request(Method::GET, &path)
        .header("range", "bytes=3-")
        .send()
        .await
        .expect("send");
    assert_eq!(rest.bytes().await.expect("body").as_ref(), b"3456789");

    rig.server.with(|s| s.corrupt_blob_downloads(true));
    let bytes = rig.request(Method::GET, &path).send().await.expect("send");
    let bytes = bytes.bytes().await.expect("body");
    assert_eq!(bytes.len(), 10);
    assert_ne!(sha256_of(&bytes), manifest.files[0].sha256);

    rig.server.with(|s| {
        s.corrupt_blob_downloads(false);
        s.extend_blob_downloads(5);
    });
    let bytes = rig.request(Method::GET, &path).send().await.expect("send");
    assert_eq!(bytes.bytes().await.expect("body").len(), 15);

    rig.server
        .with(|s| s.fail("blob-get", 503, "unavailable", Some(7)));
    let response = rig.request(Method::GET, &path).send().await.expect("send");
    assert_eq!(response.status(), 503);
    assert_eq!(response.headers()["retry-after"], "7");
}

#[tokio::test]
async fn the_device_permissions() {
    let rig = Rig::new().await;
    let game = rig.game;
    rig.server.with(|s| s.set_permissions(false, true));
    let (status, body) = rig.create(b"abc").await;
    assert_eq!((status, code(&body)), (403, "devices.upload_not_allowed"));
    let (status, body) = rig
        .json(Method::POST, "/api/v1/blobs:check", json!({ "hashes": [] }))
        .await;
    assert_eq!((status, code(&body)), (403, "devices.upload_not_allowed"));
    let (status, _) = rig
        .get(&format!("/api/v1/user-games/{game}/snapshots"))
        .await;
    assert_eq!(status, 200);

    rig.server.with(|s| s.set_permissions(true, false));
    let (status, body) = rig
        .get(&format!("/api/v1/user-games/{game}/snapshots"))
        .await;
    assert_eq!((status, code(&body)), (403, "devices.download_not_allowed"));
    let (status, body) = rig.get(&format!("/api/v1/blobs/{}", Uuid::new_v4())).await;
    assert_eq!((status, code(&body)), (403, "devices.download_not_allowed"));
    // The storage route needs no flag.
    assert_eq!(rig.get("/api/v1/me/storage").await.0, 200);
    assert_eq!(rig.create(b"abc").await.0, 201);
}

#[tokio::test]
async fn the_quota_counts_blobs_reservations_and_entries() {
    let rig = Rig::new().await;
    rig.server.with(|s| s.set_quota(Some(300)));
    let (status, body) = rig.create(&[1; 301]).await;
    assert_eq!((status, code(&body)), (403, "storage.quota_exceeded"));
    assert_eq!(body["details"]["quota_bytes"], 300);
    assert_eq!(body["details"]["used_bytes"], 0);
    assert_eq!(body["details"]["reserved_bytes"], 0);

    // A reservation counts.
    assert_eq!(rig.create(&[1; 200]).await.0, 201);
    let (status, body) = rig.create(&[2; 101]).await;
    assert_eq!((status, code(&body)), (403, "storage.quota_exceeded"));
    assert_eq!(body["details"]["reserved_bytes"], 200);

    // Lowering the quota under the reservation fails the upload when it completes.
    let id = rig.server.with(|s| s.open_upload_ids()[0]);
    rig.server.with(|s| s.set_quota(Some(100)));
    let response = rig.patch(&id.to_string(), 0, &[1; 200]).await;
    assert_eq!(response.status(), 403);

    // The entries of a snapshot count: one file of 3 bytes costs 3 + 256.
    rig.server.with(|s| s.set_quota(Some(258)));
    rig.upload(b"abc").await;
    let (status, body) = rig
        .commit(rig.commit_body(Uuid::new_v4(), "2026-12-01T10:00:00Z", &[("a", b"abc")]))
        .await;
    assert_eq!((status, code(&body)), (403, "storage.quota_exceeded"));
    rig.server.with(|s| s.set_quota(Some(259)));
    let (status, _) = rig
        .commit(rig.commit_body(Uuid::new_v4(), "2026-12-01T10:00:00Z", &[("a", b"abc")]))
        .await;
    assert_eq!(status, 201);
    let usage: StorageUsage =
        serde_json::from_value(rig.get("/api/v1/me/storage").await.1).expect("usage");
    assert_eq!(
        (usage.used_bytes, usage.reserved_bytes, usage.quota_bytes),
        (259, 0, Some(259))
    );
}

#[tokio::test]
async fn failures_and_the_tus_version() {
    let rig = Rig::new().await;
    rig.server
        .with(|s| s.fail("upload-create", 429, "rate_limited", Some(2)));
    let response = rig
        .request(Method::POST, "/api/v1/uploads")
        .header("content-type", "application/json")
        .body(json!({ "sha256": sha256_of(b"a").as_str(), "size": 1 }).to_string())
        .send()
        .await
        .expect("send");
    assert_eq!(response.status(), 429);
    assert_eq!(response.headers()["retry-after"], "2");
    let body: Value = response.json_text().await;
    assert_eq!(code(&body), "rate_limited");

    let (_, body) = rig.create(b"a").await;
    let id = body["upload_id"].as_str().expect("id");
    let response = rig
        .request(Method::PATCH, &format!("/api/v1/uploads/{id}"))
        .header("content-type", "application/offset+octet-stream")
        .header("upload-offset", "0")
        .header("tus-resumable", "0.2.0")
        .body("a")
        .send()
        .await
        .expect("send");
    assert_eq!(response.status(), 412);
    let response = rig
        .request(Method::PATCH, &format!("/api/v1/uploads/{id}"))
        .header("content-type", "text/plain")
        .header("upload-offset", "0")
        .body("a")
        .send()
        .await
        .expect("send");
    assert_eq!(response.status(), 415);
    // No token, no access.
    let response = rig
        .http
        .get(format!("{}/api/v1/me/storage", rig.server.url))
        .send()
        .await
        .expect("send");
    assert_eq!(response.status(), 401);
}

impl Rig {
    async fn put_json(&self, path: &str, body: Value) -> reqwest::Response {
        self.request(Method::PUT, path)
            .header("content-type", "application/json")
            .body(body.to_string())
            .send()
            .await
            .expect("send")
    }

    async fn upload_picture(&self, query: &str, content_type: &str, body: Vec<u8>) -> (u16, Value) {
        let response = self
            .request(Method::POST, &format!("/api/v1/me/pictures{query}"))
            .header("content-type", content_type)
            .body(body)
            .send()
            .await
            .expect("send");
        let status = response.status().as_u16();
        let text = response.text().await.expect("text");
        (status, serde_json::from_str(&text).unwrap_or(Value::Null))
    }
}

#[tokio::test]
async fn privacy_patch_and_get_round_trip() {
    use protocol::{PrivacySettings, PrivateSession, Visibility};
    let rig = Rig::new().await;
    let (status, body) = rig.get("/api/v1/me/privacy").await;
    assert_eq!(status, 200);
    assert_eq!(body["effective_visibility"], "public");

    let (status, body) = rig
        .json(
            Method::PATCH,
            "/api/v1/me/privacy",
            json!({ "private_session": { "mode": "for", "hours": 2 } }),
        )
        .await;
    assert_eq!(status, 200);
    let settings: PrivacySettings = serde_json::from_value(body).expect("settings");
    assert!(matches!(
        settings.private_session,
        PrivateSession::Until { .. }
    ));
    assert_eq!(settings.effective_visibility, Visibility::Private);

    let (_, body) = rig
        .json(
            Method::PATCH,
            "/api/v1/me/privacy",
            json!({ "default_visibility": "private", "private_session": { "mode": "off" } }),
        )
        .await;
    assert_eq!(body["default_visibility"], "private");
    assert_eq!(body["private_session"], json!({ "mode": "off" }));
    assert_eq!(body["effective_visibility"], "private");

    // From the web UI.
    rig.server
        .with(|s| s.set_privacy(Visibility::Public, PrivateSession::On));
    let (_, body) = rig.get("/api/v1/me/privacy").await;
    assert_eq!(body["private_session"], json!({ "mode": "on" }));
    assert_eq!(body["effective_visibility"], "private");

    for bad in [
        json!({ "private_mode_until": null }),
        json!({ "private_session": { "mode": "for", "hours": 0 } }),
    ] {
        let (status, body) = rig.json(Method::PATCH, "/api/v1/me/privacy", bad).await;
        assert_eq!(status, 422);
        assert!(
            body["code"]
                .as_str()
                .expect("code")
                .starts_with("validation.")
        );
    }
    rig.server.with(|s| {
        assert_eq!(s.social.privacy_patches.len(), 2);
        assert_eq!(s.count("privacy-patch"), 4);
        assert_eq!(s.count("privacy-get"), 2);
    });
}

#[tokio::test]
async fn presence_needs_a_mapping_and_keeps_private_sticky() {
    let rig = Rig::new().await;
    let game = Uuid::new_v4();
    let path = format!("/api/v1/presence/{game}");
    let started = protocol::WireTime::now().to_string();
    let public = json!({ "started_at": started, "visibility": "public" });

    let (status, body) = rig.json(Method::PUT, &path, public.clone()).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (409, Some("games.not_mapped"))
    );
    let (status, _) = rig
        .json(Method::PUT, "/api/v1/presence/nope", public.clone())
        .await;
    assert_eq!(status, 404);
    let mut unknown = public.clone();
    unknown["x"] = json!(1);
    let (status, _) = rig.json(Method::PUT, &path, unknown).await;
    assert_eq!(status, 422);

    let user_game = rig.game;
    rig.server.with(|s| s.mappings.insert(game, user_game));
    let (status, body) = rig.json(Method::PUT, &path, public.clone()).await;
    assert_eq!((status, &body), (200, &json!({ "visibility": "public" })));
    // Private by the request, then it stays private.
    let private = json!({ "started_at": started, "visibility": "private" });
    let (_, body) = rig.json(Method::PUT, &path, private).await;
    assert_eq!(body["visibility"], "private");
    let (_, body) = rig.json(Method::PUT, &path, public.clone()).await;
    assert_eq!(body["visibility"], "private");

    // Delete: 204, also when nothing is live or the game is unmapped.
    for _ in 0..2 {
        let response = rig
            .request(Method::DELETE, &path)
            .send()
            .await
            .expect("send");
        assert_eq!(response.status(), 204);
    }
    let other = format!("/api/v1/presence/{}", Uuid::new_v4());
    let response = rig
        .request(Method::DELETE, &other)
        .send()
        .await
        .expect("send");
    assert_eq!(response.status(), 204);
    // The entry is gone: public again.
    let (_, body) = rig.json(Method::PUT, &path, public.clone()).await;
    assert_eq!(body["visibility"], "public");

    // The user is private now.
    rig.server.with(|s| {
        s.set_privacy(protocol::Visibility::Private, protocol::PrivateSession::Off);
    });
    let (_, body) = rig.json(Method::PUT, &path, public).await;
    assert_eq!(body["visibility"], "private");

    rig.server.with(|s| {
        let calls = s.presence_calls_for(game);
        let methods: Vec<_> = calls.iter().map(|c| c.method).collect();
        assert_eq!(
            methods,
            [
                "PUT", "PUT", "PUT", "PUT", "PUT", "DELETE", "DELETE", "PUT", "PUT"
            ]
        );
        assert!(calls[8].body.is_some());
        assert_eq!(s.social.presence_calls.len(), 10);
        assert_eq!(s.count("presence-put"), 8);
    });
}

#[tokio::test]
async fn presence_rate_limit_hook_answers_429_with_retry_after() {
    let rig = Rig::new().await;
    let path = format!("/api/v1/presence/{}", Uuid::new_v4());
    rig.server.with(|s| s.limit_presence(2, 7));
    for _ in 0..2 {
        let response = rig
            .request(Method::DELETE, &path)
            .send()
            .await
            .expect("send");
        assert_eq!(response.status(), 429);
        assert_eq!(response.headers()["retry-after"], "7");
    }
    let response = rig
        .request(Method::DELETE, &path)
        .send()
        .await
        .expect("send");
    assert_eq!(response.status(), 204);
    rig.server
        .with(|s| s.fail("presence-delete", 503, "unavailable", None));
    let response = rig
        .request(Method::DELETE, &path)
        .send()
        .await
        .expect("send");
    assert_eq!(response.status(), 503);
}

#[tokio::test]
async fn pictures_upload_pick_remove_and_serve() {
    use protocol::{PictureCrop, ProfilePictures};
    let rig = Rig::new().await;
    let (status, body) = rig.get("/api/v1/me/pictures").await;
    assert_eq!(status, 200);
    assert_eq!(body["current"], Value::Null);

    // A wrong type, a bad crop, no permission.
    let (status, body) = rig.upload_picture("", "text/plain", vec![1]).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (415, Some("pictures.unsupported_type"))
    );
    let (status, body) = rig.upload_picture("?x=1", "image/png", vec![1]).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (422, Some("validation.invalid_body"))
    );
    let (status, _) = rig
        .upload_picture("?x=1&y=1&size=0", "image/png", vec![1])
        .await;
    assert_eq!(status, 422);
    rig.server.with(|s| s.set_permissions(false, true));
    let (status, body) = rig.upload_picture("", "image/png", vec![1]).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (403, Some("devices.upload_not_allowed"))
    );
    rig.server.with(|s| s.set_permissions(true, true));
    let (status, _) = rig
        .upload_picture("", "image/png", vec![0; 10 * 1024 * 1024 + 1])
        .await;
    assert_eq!(status, 413);

    // Without and with a crop; each is current and the clock moves forward.
    let future: protocol::WireTime = "2030-01-01T00:00:00Z".parse().expect("time");
    rig.server.with(|s| s.set_picture_clock(future));
    let (status, body) = rig.upload_picture("", "image/png", vec![1, 2, 3]).await;
    assert_eq!(status, 201);
    let first: ProfilePictures = serde_json::from_value(body).expect("pictures");
    assert_eq!(first.updated_at, Some(future));
    let (_, body) = rig
        .upload_picture("?x=1&y=2&size=3", "image/svg+xml", b"<svg/>".to_vec())
        .await;
    let second: ProfilePictures = serde_json::from_value(body).expect("pictures");
    assert_ne!(first.current, second.current);
    assert!(second.updated_at > first.updated_at);
    assert_eq!(second.pictures.len(), 2);
    assert_eq!(second.pictures[0].id, second.current.expect("current"));
    rig.server.with(|s| {
        let uploads = &s.social.picture_uploads;
        assert_eq!(uploads.len(), 2);
        assert_eq!(uploads[0].bytes, [1, 2, 3]);
        assert_eq!(uploads[0].crop, None);
        assert_eq!(uploads[1].content_type, "image/svg+xml");
        assert_eq!(
            uploads[1].crop,
            Some(PictureCrop {
                x: 1,
                y: 2,
                size: 3
            })
        );
    });

    // The history keeps 5, newest first.
    let mut last = second;
    for _ in 0..5 {
        let (_, body) = rig.upload_picture("", "image/jpeg", vec![9]).await;
        last = serde_json::from_value(body).expect("pictures");
    }
    assert_eq!(last.pictures.len(), 5);
    assert!(!last.pictures.iter().any(|p| Some(p.id) == first.current));

    // Pick an older one; an unknown one is 404.
    let older = last.pictures[3].id;
    let response = rig
        .put_json(
            "/api/v1/me/pictures/current",
            json!({ "picture_id": older }),
        )
        .await;
    assert_eq!(response.status(), 200);
    let picked: ProfilePictures = response.json_text().await;
    assert_eq!(picked.current, Some(older));
    assert!(picked.updated_at > last.updated_at);
    let response = rig
        .put_json(
            "/api/v1/me/pictures/current",
            json!({ "picture_id": Uuid::new_v4() }),
        )
        .await;
    assert_eq!(response.status(), 404);

    // The image: real WebP of the size asked.
    let response = rig
        .request(Method::GET, &format!("/api/v1/pictures/{older}/128"))
        .send()
        .await
        .expect("send");
    assert_eq!(response.headers()["content-type"], "image/webp");
    let bytes = response.bytes().await.expect("bytes");
    let image =
        image::load_from_memory_with_format(&bytes, image::ImageFormat::WebP).expect("a webp");
    assert_eq!((image.width(), image.height()), (128, 128));
    for path in [
        format!("/api/v1/pictures/{older}/100"),
        format!("/api/v1/pictures/{}/64", Uuid::new_v4()),
        "/api/v1/pictures/x/64".to_owned(),
    ] {
        let response = rig.request(Method::GET, &path).send().await.expect("send");
        assert_eq!(response.status(), 404, "{path}");
    }
    // A hostile answer.
    rig.server
        .with(|s| s.set_picture_image("image/png", vec![1, 2]));
    let response = rig
        .request(Method::GET, &format!("/api/v1/pictures/{older}/64"))
        .send()
        .await
        .expect("send");
    assert_eq!(response.headers()["content-type"], "image/png");
    assert_eq!(response.bytes().await.expect("bytes").as_ref(), [1, 2]);

    // Remove, and a picture from the web UI.
    let response = rig
        .request(Method::DELETE, "/api/v1/me/pictures/current")
        .send()
        .await
        .expect("send");
    let removed: ProfilePictures = response.json_text().await;
    assert_eq!(removed.current, None);
    assert!(removed.updated_at > picked.updated_at);
    let id = rig.server.with(|s| s.seed_picture(true));
    let (_, body) = rig.get("/api/v1/me/pictures").await;
    assert_eq!(body["current"], json!(id));
    rig.server.with(|s| {
        assert_eq!(s.count("pictures-upload"), 12);
        assert_eq!(s.count("pictures-pick"), 2);
        assert_eq!(s.count("pictures-remove"), 1);
        assert_eq!(s.count("picture-image"), 5);
    });
}

#[tokio::test]
async fn sgdb_assets_and_images_follow_the_proxy_flag() {
    use protocol::SgdbAssetKind;
    let rig = Rig::new().await;
    let assets = "/api/v1/sgdb/games/5/assets";
    let (status, body) = rig.get(&format!("{assets}?kind=icon")).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (404, Some("sgdb.disabled"))
    );

    rig.server.with(|s| {
        s.info.sgdb_proxy = true;
        s.seed_sgdb_asset(5, SgdbAssetKind::Icon, 11, 256, 256);
        s.seed_sgdb_asset(5, SgdbAssetKind::Hero, 12, 1920, 620);
    });
    let (status, body) = rig.get(&format!("{assets}?kind=hero")).await;
    assert_eq!(status, 200);
    assert_eq!(body["assets"].as_array().expect("assets").len(), 1);
    assert_eq!(body["assets"][0]["id"], 12);
    assert_eq!(body["assets"][0]["kind"], "hero");
    assert_eq!(rig.get(assets).await.0, 422);
    assert_eq!(rig.get(&format!("{assets}?kind=grid")).await.0, 422);
    assert_eq!(
        rig.get("/api/v1/sgdb/games/6/assets?kind=icon").await.0,
        404
    );

    let response = rig
        .request(Method::GET, &format!("{assets}/11/image"))
        .send()
        .await
        .expect("send");
    assert_eq!(response.headers()["content-type"], "image/png");
    let bytes = response.bytes().await.expect("bytes");
    assert!(image::load_from_memory_with_format(&bytes, image::ImageFormat::Png).is_ok());
    let response = rig
        .request(Method::GET, &format!("{assets}/99/image"))
        .send()
        .await
        .expect("send");
    assert_eq!(response.status(), 404);

    rig.server
        .with(|s| s.set_sgdb_asset_image(5, 11, "text/html", b"<p>".to_vec()));
    let response = rig
        .request(Method::GET, &format!("{assets}/11/image"))
        .send()
        .await
        .expect("send");
    assert_eq!(response.headers()["content-type"], "text/html");
    rig.server.with(|s| {
        s.info.sgdb_proxy = false;
    });
    let response = rig
        .request(Method::GET, &format!("{assets}/11/image"))
        .send()
        .await
        .expect("send");
    assert_eq!(response.status(), 404);
}

/// `Response::json` needs a reqwest feature that the crate does not use.
trait JsonText {
    async fn json_text<T: serde::de::DeserializeOwned>(self) -> T;
}

impl JsonText for reqwest::Response {
    async fn json_text<T: serde::de::DeserializeOwned>(self) -> T {
        serde_json::from_str(&self.text().await.expect("text")).expect("json")
    }
}
