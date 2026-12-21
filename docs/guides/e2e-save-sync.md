# Run the end-to-end tests of the cloud

These tests run the desktop core against the real `gtt-server`, not the fake server of the unit tests. There are two:

- `e2e_save_sync` (D1): save sync
  ([ADR 0067](../decisions/0067-d1-cloud-backups-switches-existing-snapshots-shared-rules-and-cloud-restore.md)
  § The end-to-end test).
- `e2e_social` (D2): presence, the private session and the profile picture
  ([ADR 0090](../decisions/0090-d2-presence-privacy-pictures-and-sgdb-images-on-the-desktop.md) § Tests).

You run them by hand on your machine. **They are not part of CI.**

## What you need

- Docker Engine with **Compose v2**. With the **buildx** plugin, the server image builds with the BuildKit cache
  mounts of the server's Dockerfile. Without it, the script builds a copy of the Dockerfile without the cache mounts
  with the classic builder. That build compiles every crate each time the server's sources change, so it is slower.
- A checkout of `gtt-server`. The script looks for `../gtt-server` and `../../gtt-server`. Otherwise set
  `GTT_SERVER_DIR=<server checkout>`.
- Network access: the server image build downloads crates and npm packages, and the first start pulls Postgres.
- A Rust toolchain.

## Run them

```sh
scripts/e2e-save-sync.sh            # both tests, D1 then D2
scripts/e2e-save-sync.sh save-sync  # only e2e_save_sync
scripts/e2e-save-sync.sh social     # only e2e_social
```

The first run builds the server image and compiles it, so it takes several minutes. Later runs reuse the Docker cache.
Options (environment variables): `GTT_SERVER_DIR`, `E2E_PORT` (default: a free port on 127.0.0.1),
`E2E_KEEP=1` (leave the stack running, to debug), `E2E_REMOVE_IMAGE=1` (remove the image `gtt-server:e2e` at the end).

The script:

1. builds the image `gtt-server:e2e` from the server checkout;
2. starts the server, its Postgres and a data volume with `scripts/e2e-save-sync.compose.yml` (Compose project
   `gtt-e2e`). The server listens on `127.0.0.1` only. A bootstrap admin is created from test-only credentials that are
   in the script and the compose file;
3. waits for `GET /api/v1/server-info`;
4. runs the ignored tests of `desktop-core` one after the other, with the same account (`cargo test` once for each,
   because the tests share the account);
5. always runs `docker compose down -v`, also when a test fails, so no container, network or volume stays.

To run one test alone against a server that is up, set `GTT_E2E_SERVER_URL`, `GTT_E2E_EMAIL` and `GTT_E2E_PASSWORD`,
and run `cargo test -p desktop-core --lib <test> -- --ignored --nocapture`. For `e2e_save_sync` the account must have
no game on the server. For `e2e_social` it must have no profile picture and no live session. Set also
`GTT_E2E_COMPOSE_FILE=<compose file>` when the server runs from the compose file, so that `e2e_social` reads the
server's database too.

## What `e2e_save_sync` covers

The code is in `crates/desktop-core/src/cloud/e2e_tests.rs`.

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

## What `e2e_social` covers

The code is in `crates/desktop-core/src/cloud/e2e_social_tests.rs`. The desktop pairs as in `e2e_save_sync`, but
through a small recording proxy in the test: every request of the desktop goes through it, so the test can show that a
call was not sent. The test plays a second, logged-in web client with the cookie and the CSRF headers of the web UI.
The presence heartbeat of the test is 1 s.

- **The game is identified.** The first sync run maps the game by its SGDB ID (`games:resolve`). The user game has a
  catalog game, which is unverified because the server has no SGDB key, so the feed shows it under the desktop's name.
- **Presence of a public run.** A session starts and the presence task runs. The feed (`GET /api/v1/presence`) shows
  one entry for the user and the game, with the session's `started_at`, and `live_sessions` has one public row. The
  proxy sees at least two `PUT`s (the start and a heartbeat). After the end, the proxy sees one `DELETE`, the feed
  has no entry, and `live_sessions` is empty.
- **No call for a private run.** `set_private_session(true)`, then a session starts and runs for three heartbeats and
  ends. The proxy sees no presence request, the feed stays empty and `live_sessions` has no row. After a sync run,
  `GET /api/v1/sessions?user_game_id=` shows the private session as `private` and the public one as `public`.
- **The tray toggle's round trip.** `set_private_session(true)` shows as `{ "mode": "on" }` in `GET /api/v1/me/privacy`.
  The web client sets `{ "mode": "off" }`, and after a sync run `Cloud::privacy()` has `private_session_on: false`.
  The web client sets `{ "mode": "for", "hours": 1 }`, and after a run the desktop shows the private session on, with
  an end in about one hour. The desktop then turns it off.
- **The profile picture.** A 300×200 PNG is picked (`pictures_choose`) and uploaded with the crop
  `{ x: 50, y: 0, size: 200 }`. The web client reads `GET /api/v1/me/pictures` (a current picture, `updated_at` equal to
  the desktop's, a history of one) and `GET /api/v1/pictures/{id}/512`: `image/webp`, the WebP magic number, 512×512,
  and the colors of the crop at its center and edges, none from outside it. `pictures_remove` gives `current: null`.
  A web upload (`POST /api/v1/me/pictures` with the cookie) reaches the desktop at its next sync run: the local
  picture is 512×512 and has the uploaded color.

The database checks use `docker compose exec db psql`. They run only when `GTT_E2E_COMPOSE_FILE` is set, which the
script does.

## What they do not cover

Windows, the native dialogs and the UI, the tray menu itself, token refresh over time, quota and permission errors,
retention, the trash, a server with an SGDB key or the SGDB proxy on (verified games, SGDB icons and heroes), the
presence stream (`GET /api/v1/presence/stream`), a run that turns private while it plays, rate limits, an SVG picture,
and a change made while the server cannot be reached. The unit tests cover most of these against the fake server.
