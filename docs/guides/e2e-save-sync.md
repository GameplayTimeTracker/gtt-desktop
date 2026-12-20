# Run the end-to-end test of save sync

This test runs the desktop core against the real `gtt-server`, not the fake server of the unit tests
([ADR 0067](../decisions/0067-d1-cloud-backups-switches-existing-snapshots-shared-rules-and-cloud-restore.md)
§ The end-to-end test). You run it by hand on your machine. **It is not part of CI.**

## What you need

- Docker Engine with **Compose v2** and the **buildx** plugin. The server's Dockerfile uses BuildKit cache mounts.
- A checkout of `gtt-server`. The script looks for `../gtt-server` and `../../gtt-server`. Otherwise set
  `GTT_SERVER_DIR=<server checkout>`.
- Network access: the server image build downloads crates and npm packages, and the first start pulls Postgres.
- A Rust toolchain.

## Run it

```sh
scripts/e2e-save-sync.sh
```

The first run builds the server image and compiles it, so it takes several minutes. Later runs reuse the Docker cache.
Options (environment variables): `GTT_SERVER_DIR`, `E2E_PORT` (default: a free port on 127.0.0.1),
`E2E_KEEP=1` (leave the stack running, to debug), `E2E_REMOVE_IMAGE=1` (remove the image `gtt-server:e2e` at the end).

The script:

1. builds the image `gtt-server:e2e` from the server checkout;
2. starts the server, its Postgres and a data volume with `scripts/e2e-save-sync.compose.yml`. The server listens on
   `127.0.0.1` only. A bootstrap admin is created from test-only credentials that are in the script and the compose
   file;
3. waits for `GET /api/v1/server-info`;
4. runs the ignored test `e2e_save_sync` of `desktop-core` (`crates/desktop-core/src/cloud/e2e_tests.rs`);
5. always runs `docker compose down -v`, so no container or volume stays.

To run the test alone against a server that is up, set `GTT_E2E_SERVER_URL`, `GTT_E2E_EMAIL` and
`GTT_E2E_PASSWORD`, and run `cargo test -p desktop-core --lib e2e_save_sync -- --ignored --nocapture`. The account must
have no game on the server.

## What it covers

- **Pairing** through the real routes. The test plays the browser: it logs in on `POST /api/v1/auth/login` (cookie and
  CSRF headers), loads the consent page, calls `POST /api/v1/oauth/authorize` as the consent page does, and opens the
  `redirect_to` address on the desktop's loopback listener. The core then gets a real device token from `/oauth/token`
  (PKCE). The device shows in `GET /api/v1/devices`.
- The first-connect questions (backfill, the cloud backups modal with **Upload**), `games:resolve` and `:map` by SGDB ID.
- The upload worker: chunked upload of a file over 4 MiB, `blobs:check`, snapshot commit, `cloud_synced_at`; a second
  snapshot that shares blobs with the first.
- The server's view: `snapshot_count` of the user game, `GET /api/v1/me/storage` (a shared blob is stored once).
- `cloud_snapshots` (the list), and `cloud_restore` with an approving confirmer, exact mode: the files, including a
  subfolder and an empty file, are back byte for byte, and a stray file is gone.

## What it does not cover

Windows, the native dialogs and the UI, token refresh over time, quota and permission errors, retention, the trash, and
a server with the SGDB proxy on. The unit tests cover most of these against the fake server.
