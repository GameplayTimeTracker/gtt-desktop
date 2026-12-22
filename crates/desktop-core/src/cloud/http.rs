//! The HTTP client of the cloud API ([ADR 0044], [ADR 0047]).
//!
//! Everything the server sends is untrusted network input:
//!
//! - Each call has one time limit around the request *and* the body (10 s by default), so a server
//!   that sends one byte a second cannot hold a call open.
//! - A body is read as a stream and counted, and the call stops at the cap (64 KiB by default). A
//!   `Content-Length` above the cap fails before the body is read.
//! - A blob download ([`CloudClient::download`], [ADR 0068]) is the one exception: its body has no
//!   total limit and is never held whole. The caller takes it piece by piece, and each piece (and
//!   the answer's head) must come within the stall limit (30 s). The caller counts the bytes
//!   against the size it expects. An error answer is read with the usual cap.
//! - No redirect is followed: a `3xx` is a bad response. The token and the address therefore
//!   never move to another host.
//! - No system proxy: the desktop talks to the address the user confirmed.
//! - TLS is rustls with the platform's certificate store. Plain `http` is allowed ([ADR 0003]):
//!   the address comes from the user, who confirmed the plain-HTTP warning.
//!
//! Each call that ends is reported to the service that owns the client, which knows from it whether
//! the account's server answers ([`super::reachability`], [ADR 0097]).
//!
//! The bearer token goes into a header marked sensitive, and no error or log line holds it.
//!
//! [ADR 0003]: ../../../../docs/decisions/0003-plain-http-allowed.md
//! [ADR 0044]: ../../../../docs/decisions/0044-connecting-the-desktop-url-native-confirmation-browser-loopback-token.md
//! [ADR 0047]: ../../../../docs/decisions/0047-session-sync-outbox-worker-batch-api-tombstones.md
//! [ADR 0068]: ../../../../docs/decisions/0068-the-upload-worker-and-cloud-restore.md
//! [ADR 0097]: ../../../../docs/decisions/0097-d4-owner-answers-the-retention-question-and-the-cloud-state.md

use std::sync::{OnceLock, Weak};
use std::time::Duration;

use protocol::{SecretToken, ServerInfo};
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderValue};
use reqwest::{Method, StatusCode, redirect};
use serde::Serialize;
use serde::de::DeserializeOwned;

use super::reachability::CallStart;
use super::service::{Cloud, Inner};
use super::url::ServerUrl;
use crate::error::{CloudFailure, CoreError, CoreResult};

/// The version of this desktop, as sent in `client_version` and checked against
/// `min_desktop_version`.
pub const DESKTOP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// The `User-Agent` of every request. It names the app, nothing about the user.
const USER_AGENT: &str = concat!("GameplayTimeTracker/", env!("CARGO_PKG_VERSION"));

/// The time and size limits of the client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ClientLimits {
    /// The limit of one call, from the request to the last byte of the body.
    pub(crate) timeout: Duration,
    /// The largest body that is read.
    pub(crate) max_body: usize,
}

impl Default for ClientLimits {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(10),
            max_body: 64 * 1024,
        }
    }
}

/// Why a call failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum HttpError {
    /// No answer: DNS, TCP, TLS, a timeout, or the connection broke during the body.
    Network,
    /// The server answered with a status other than 2xx (and not a redirect). `code` is the
    /// project's error code from the body, if it had one; `retry_after` the `Retry-After` header
    /// in seconds, capped at [`MAX_RETRY_AFTER`]; `details` the body's `details`, untrusted;
    /// `upload_offset` the `Upload-Offset` header (`uploads.offset_mismatch`).
    Status {
        status: u16,
        code: Option<String>,
        retry_after: Option<Duration>,
        details: Option<serde_json::Value>,
        upload_offset: Option<u64>,
    },
    /// A redirect, a body above the cap, or a body that is not the expected JSON.
    BadResponse,
}

impl HttpError {
    /// Whether the server answered `status`.
    pub(crate) fn has_status(&self, status: u16) -> bool {
        matches!(self, Self::Status { status: s, .. } if *s == status)
    }

    /// Whether this is an answer in the API's own form: an error with the API's error body. The
    /// server was reached then ([ADR 0097] § 3).
    ///
    /// [ADR 0097]: ../../../../docs/decisions/0097-d4-owner-answers-the-retention-question-and-the-cloud-state.md
    fn is_api_answer(&self) -> bool {
        self.code().is_some()
    }

    /// The server's error code, if it answered with one.
    pub(crate) fn code(&self) -> Option<&str> {
        match self {
            Self::Status { code, .. } => code.as_deref(),
            _ => None,
        }
    }
}

/// The longest `Retry-After` the desktop honours: 1 hour ([ADR 0047]).
///
/// [ADR 0047]: ../../../../docs/decisions/0047-session-sync-outbox-worker-batch-api-tombstones.md
pub(crate) const MAX_RETRY_AFTER: Duration = Duration::from_secs(3600);

impl From<HttpError> for CoreError {
    fn from(error: HttpError) -> Self {
        match error {
            HttpError::Network => CloudFailure::Unreachable.into(),
            HttpError::BadResponse => CloudFailure::BadResponse.into(),
            HttpError::Status { status, code, .. } => Self::Cloud {
                failure: CloudFailure::ServerError,
                details: Some(serde_json::json!({ "status": status, "code": code })),
            },
        }
    }
}

/// The error body of the API: `{ code, message, details? }`. The message is not read.
#[derive(serde::Deserialize)]
struct ErrorBody {
    code: String,
    #[serde(default)]
    details: Option<serde_json::Value>,
}

/// The cloud client. Cheap to clone: the connection pool is shared.
#[derive(Clone)]
pub(crate) struct CloudClient {
    limits: ClientLimits,
    http: std::sync::Arc<OnceLock<reqwest::Client>>,
    /// The service that learns from each call whether its server answers. `None` in tests of the
    /// client alone.
    service: Option<Weak<Inner>>,
}

impl std::fmt::Debug for CloudClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CloudClient")
            .field("limits", &self.limits)
            .finish_non_exhaustive()
    }
}

impl CloudClient {
    pub(crate) fn new(limits: ClientLimits) -> Self {
        Self {
            limits,
            http: std::sync::Arc::default(),
            service: None,
        }
    }

    /// A client whose calls are reported to `service` ([`Cloud::record_call`]).
    pub(super) fn for_service(limits: ClientLimits, service: Weak<Inner>) -> Self {
        Self {
            service: Some(service),
            ..Self::new(limits)
        }
    }

    /// Notes the begin of a call, for [`Report::end`].
    fn report(&self, server: &ServerUrl) -> Report {
        let call = self
            .service
            .as_ref()
            .and_then(Weak::upgrade)
            .map(|inner| Cloud::from_inner(inner).reachability().call_start());
        Report {
            service: self.service.clone(),
            server: server.clone(),
            call,
        }
    }

    /// The `reqwest` client, built on first use. A TLS stack that cannot start (no certificate
    /// store) fails this call and is tried again on the next.
    fn http(&self) -> CoreResult<&reqwest::Client> {
        if let Some(client) = self.http.get() {
            return Ok(client);
        }
        let client = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .connect_timeout(self.limits.timeout)
            .redirect(redirect::Policy::none())
            .no_proxy()
            .referer(false)
            .build()
            .map_err(|e| CoreError::Internal {
                detail: format!("cannot start the HTTP client: {e}"),
            })?;
        Ok(self.http.get_or_init(|| client))
    }

    /// `GET /api/v1/server-info`.
    pub(crate) async fn server_info(&self, server: &ServerUrl) -> Result<ServerInfo, HttpError> {
        self.call(
            Method::GET,
            server,
            "/api/v1/server-info",
            None,
            None::<&()>,
        )
        .await
    }

    /// A call with a JSON answer. `bearer` goes into `Authorization`; `body` is sent as JSON.
    pub(crate) async fn call<T: DeserializeOwned, B: Serialize + ?Sized>(
        &self,
        method: Method,
        server: &ServerUrl,
        path: &str,
        bearer: Option<&SecretToken>,
        body: Option<&B>,
    ) -> Result<T, HttpError> {
        let request = Request {
            method,
            path,
            query: &[],
            max_body: None,
        };
        self.call_with(server, &request, bearer, body).await
    }

    /// [`call`](Self::call) with a query and a body cap of its own.
    pub(crate) async fn call_with<T: DeserializeOwned, B: Serialize + ?Sized>(
        &self,
        server: &ServerUrl,
        request: &Request<'_>,
        bearer: Option<&SecretToken>,
        body: Option<&B>,
    ) -> Result<T, HttpError> {
        let report = self.report(server);
        let answer = self
            .send(server, request, bearer, body)
            .await
            .and_then(|answer| answer.json());
        report.end_of(&answer).await;
        answer
    }

    /// A call whose answer has no body that matters (`204`).
    pub(crate) async fn call_empty(
        &self,
        method: Method,
        server: &ServerUrl,
        path: &str,
        bearer: Option<&SecretToken>,
    ) -> Result<(), HttpError> {
        let request = Request {
            method,
            path,
            query: &[],
            max_body: None,
        };
        let report = self.report(server);
        let answer = self.send(server, &request, bearer, None::<&()>).await;
        report.end(answered(&answer)).await;
        answer.map(drop)
    }

    async fn send<B: Serialize + ?Sized>(
        &self,
        server: &ServerUrl,
        spec: &Request<'_>,
        bearer: Option<&SecretToken>,
        body: Option<&B>,
    ) -> Result<Answer, HttpError> {
        let body = match body {
            Some(body) => {
                Payload::Json(serde_json::to_vec(body).map_err(|_| HttpError::BadResponse)?)
            }
            None => Payload::Empty,
        };
        let exchange = Exchange {
            method: spec.method.clone(),
            path: spec.path,
            query: spec.query,
            headers: &[],
            body,
            max_body: spec.max_body,
            timeout: None,
        };
        self.exchange_unreported(server, &exchange, bearer).await
    }

    /// One request with any body and extra headers: the upload routes ([ADR 0068]). A `2xx`
    /// answer is `Ok`, with its status, its `Upload-Offset` header and its body; any other
    /// answer is an [`HttpError`], as for [`call`](Self::call).
    ///
    /// [ADR 0068]: ../../../../docs/decisions/0068-the-upload-worker-and-cloud-restore.md
    pub(crate) async fn exchange(
        &self,
        server: &ServerUrl,
        spec: &Exchange<'_>,
        bearer: Option<&SecretToken>,
    ) -> Result<Answer, HttpError> {
        let report = self.report(server);
        let answer = self.exchange_unreported(server, spec, bearer).await;
        if spec.method == Method::HEAD {
            // An answer to `HEAD` has no body, so an error cannot show whose it is: only the
            // header of the upload protocol, or no answer at all, says something.
            match &answer {
                Ok(answer) if answer.upload_offset.is_some() => report.end(true).await,
                Err(HttpError::Network | HttpError::BadResponse) => report.end(false).await,
                Ok(_) | Err(HttpError::Status { .. }) => {}
            }
        } else {
            report.end(answered(&answer)).await;
        }
        answer
    }

    async fn exchange_unreported(
        &self,
        server: &ServerUrl,
        spec: &Exchange<'_>,
        bearer: Option<&SecretToken>,
    ) -> Result<Answer, HttpError> {
        let http = self.http().map_err(|error| {
            tracing::error!(code = %error.code(), ?error, "no HTTP client");
            HttpError::Network
        })?;
        let mut url = server.endpoint(spec.path);
        if !spec.query.is_empty() {
            url.query_pairs_mut()
                .extend_pairs(spec.query.iter().copied());
        }
        let mut request = http
            .request(spec.method.clone(), url)
            .header(ACCEPT, "application/json");
        for (name, value) in spec.headers {
            request = request.header(*name, value.as_str());
        }
        if let Some(token) = bearer {
            let mut value = HeaderValue::from_str(&format!("Bearer {}", token.expose()))
                .map_err(|_| HttpError::BadResponse)?;
            value.set_sensitive(true);
            request = request.header(AUTHORIZATION, value);
        }
        match &spec.body {
            Payload::Empty => {}
            Payload::Json(json) => {
                request = request
                    .header(CONTENT_TYPE, "application/json")
                    .body(json.clone());
            }
            Payload::Bytes {
                content_type,
                bytes,
            } => {
                request = request
                    .header(CONTENT_TYPE, *content_type)
                    .body(bytes.to_vec());
            }
        }
        let max_body = spec.max_body.unwrap_or(self.limits.max_body);
        let exchange = async move {
            let mut response = request.send().await.map_err(|error| {
                // `reqwest` errors name the URL, never a header.
                tracing::debug!(%error, "cloud request failed");
                HttpError::Network
            })?;
            let status = response.status();
            let retry_after = retry_after(response.headers());
            let upload_offset = upload_offset(response.headers());
            let content_type = response
                .headers()
                .get(CONTENT_TYPE)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned);
            if status.is_redirection() {
                tracing::warn!(status = status.as_u16(), "the server sent a redirect");
                return Err(HttpError::BadResponse);
            }
            if response
                .content_length()
                .is_some_and(|length| length > max_body as u64)
            {
                return Err(HttpError::BadResponse);
            }
            let mut bytes = Vec::new();
            while let Some(chunk) = response.chunk().await.map_err(|_| HttpError::Network)? {
                if bytes.len() + chunk.len() > max_body {
                    return Err(HttpError::BadResponse);
                }
                bytes.extend_from_slice(&chunk);
            }
            Ok((status, retry_after, upload_offset, content_type, bytes))
        };
        let timeout = spec.timeout.unwrap_or(self.limits.timeout);
        let (status, retry_after, upload_offset, content_type, bytes) =
            tokio::time::timeout(timeout, exchange)
                .await
                .map_err(|_| HttpError::Network)??;
        if status.is_success() {
            return Ok(Answer {
                status: status.as_u16(),
                upload_offset,
                content_type,
                body: bytes,
            });
        }
        Err(status_error(status, retry_after, upload_offset, &bytes))
    }

    /// A streamed `GET` of `path` ([ADR 0068] § Downloads under the root lock): the head of a
    /// `2xx` answer, and its body to take piece by piece ([`Download::chunk_into`]). `headers`
    /// go with the request (`Range`). The head must come within `stall`, and later each piece
    /// of the body; there is no limit on the whole. A redirect is a bad response; any other
    /// answer is an [`HttpError::Status`], its body read with the client's cap.
    ///
    /// [ADR 0068]: ../../../../docs/decisions/0068-the-upload-worker-and-cloud-restore.md
    pub(crate) async fn download(
        &self,
        server: &ServerUrl,
        path: &str,
        headers: &[(&'static str, String)],
        bearer: Option<&SecretToken>,
        stall: Duration,
    ) -> Result<Download, HttpError> {
        let report = self.report(server);
        let mut answer = self
            .download_unreported(server, path, headers, bearer, stall)
            .await;
        match &mut answer {
            Ok(download) => {
                report.end(!download.is_text()).await;
                download.report = Some(self.report(server));
            }
            Err(error) => report.end(error.is_api_answer()).await,
        }
        answer
    }

    async fn download_unreported(
        &self,
        server: &ServerUrl,
        path: &str,
        headers: &[(&'static str, String)],
        bearer: Option<&SecretToken>,
        stall: Duration,
    ) -> Result<Download, HttpError> {
        let http = self.http().map_err(|error| {
            tracing::error!(code = %error.code(), ?error, "no HTTP client");
            HttpError::Network
        })?;
        let mut request = http
            .request(Method::GET, server.endpoint(path))
            .header(ACCEPT, "application/octet-stream");
        for (name, value) in headers {
            request = request.header(*name, value.as_str());
        }
        if let Some(token) = bearer {
            let mut value = HeaderValue::from_str(&format!("Bearer {}", token.expose()))
                .map_err(|_| HttpError::BadResponse)?;
            value.set_sensitive(true);
            request = request.header(AUTHORIZATION, value);
        }
        let mut response = tokio::time::timeout(stall, request.send())
            .await
            .map_err(|_| HttpError::Network)?
            .map_err(|error| {
                tracing::debug!(%error, "cloud download failed");
                HttpError::Network
            })?;
        let status = response.status();
        if status.is_redirection() {
            tracing::warn!(status = status.as_u16(), "the server sent a redirect");
            return Err(HttpError::BadResponse);
        }
        if !status.is_success() {
            let retry_after = retry_after(response.headers());
            let max_body = self.limits.max_body;
            let body = async {
                let mut bytes = Vec::new();
                if response
                    .content_length()
                    .is_some_and(|length| length > max_body as u64)
                {
                    return Err(HttpError::BadResponse);
                }
                while let Some(chunk) = response.chunk().await.map_err(|_| HttpError::Network)? {
                    if bytes.len() + chunk.len() > max_body {
                        return Err(HttpError::BadResponse);
                    }
                    bytes.extend_from_slice(&chunk);
                }
                Ok(bytes)
            };
            // An error body that does not come in time still tells the status.
            let bytes = match tokio::time::timeout(stall, body).await {
                Ok(Ok(bytes)) => bytes,
                Ok(Err(_)) | Err(_) => Vec::new(),
            };
            return Err(status_error(status, retry_after, None, &bytes));
        }
        let content_range = response
            .headers()
            .get(reqwest::header::CONTENT_RANGE)
            .and_then(|value| value.to_str().ok())
            .and_then(ContentRange::parse);
        let content_type = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        Ok(Download {
            status: status.as_u16(),
            content_length: response.content_length(),
            content_type,
            content_range,
            response,
            stall,
            report: None,
        })
    }
}

/// A call that runs, for the service that owns the client.
struct Report {
    service: Option<Weak<Inner>>,
    server: ServerUrl,
    call: Option<CallStart>,
}

impl std::fmt::Debug for Report {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Report")
            .field("server", &self.server)
            .finish_non_exhaustive()
    }
}

impl Report {
    /// The call ended: `answered` is whether the server answered in the API's form.
    async fn end(&self, answered: bool) {
        if let (Some(call), Some(inner)) =
            (self.call, self.service.as_ref().and_then(Weak::upgrade))
        {
            Cloud::from_inner(inner)
                .record_call(call, &self.server, answered)
                .await;
        }
    }

    /// [`end`](Self::end) of a call whose answer was read as the type it must have.
    async fn end_of<T>(&self, answer: &Result<T, HttpError>) {
        self.end(match answer {
            Ok(_) => true,
            Err(error) => error.is_api_answer(),
        })
        .await;
    }
}

/// Whether the server answered in the API's own form ([ADR 0097] § 3): a success with a body
/// that the API sends, or an error with the API's error body.
///
/// [ADR 0097]: ../../../../docs/decisions/0097-d4-owner-answers-the-retention-question-and-the-cloud-state.md
fn answered(answer: &Result<Answer, HttpError>) -> bool {
    match answer {
        Ok(answer) => answer.is_api_body(),
        Err(error) => error.is_api_answer(),
    }
}

/// The answer of [`CloudClient::download`]: its head, and the body still to read.
#[derive(Debug)]
pub(crate) struct Download {
    /// `200` or `206` (any `2xx`).
    pub(crate) status: u16,
    /// `Content-Length`, when the server sent it.
    pub(crate) content_length: Option<u64>,
    /// `Content-Type`, when the server sent one that is text (the picture downloads check it).
    pub(crate) content_type: Option<String>,
    /// `Content-Range` of a `206`, when it parses.
    pub(crate) content_range: Option<ContentRange>,
    response: reqwest::Response,
    stall: Duration,
    /// Reports how the body ends.
    report: Option<Report>,
}

impl Download {
    /// Whether the body is text: a page of something else than the API, which sends images and
    /// plain bytes here.
    fn is_text(&self) -> bool {
        self.content_type
            .as_deref()
            .is_some_and(|content_type| content_type.trim_start().starts_with("text/"))
    }

    /// Appends the next piece of the body to `out`: its length, or `None` at the end. A piece
    /// that takes longer than the stall limit, or a connection that breaks, is
    /// [`HttpError::Network`].
    pub(crate) async fn chunk_into(
        &mut self,
        out: &mut Vec<u8>,
    ) -> Result<Option<usize>, HttpError> {
        let chunk = match tokio::time::timeout(self.stall, self.response.chunk()).await {
            Ok(Ok(chunk)) => chunk,
            Ok(Err(error)) => {
                tracing::debug!(%error, "a cloud download broke");
                self.end_report(false).await;
                return Err(HttpError::Network);
            }
            Err(_) => {
                self.end_report(false).await;
                return Err(HttpError::Network);
            }
        };
        if chunk.is_none() {
            let answered = !self.is_text();
            self.end_report(answered).await;
        }
        Ok(chunk.map(|chunk| {
            out.extend_from_slice(&chunk);
            chunk.len()
        }))
    }

    /// Reports the end of the body, once.
    async fn end_report(&mut self, answered: bool) {
        if let Some(report) = self.report.take() {
            report.end(answered).await;
        }
    }
}

/// `Content-Range: bytes <first>-<last>/<size>` of a `206` ([ADR 0063]); `size` may be `*`.
///
/// [ADR 0063]: ../../../../docs/decisions/0063-downloads-the-streamed-zip-range-and-headers.md
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ContentRange {
    pub(crate) first: u64,
    pub(crate) last: u64,
    pub(crate) size: Option<u64>,
}

impl ContentRange {
    fn parse(text: &str) -> Option<Self> {
        let (range, size) = text.trim().strip_prefix("bytes ")?.split_once('/')?;
        let (first, last) = range.split_once('-')?;
        let number = |text: &str| -> Option<u64> {
            (!text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()))
                .then(|| text.parse().ok())
                .flatten()
        };
        let (first, last) = (number(first)?, number(last)?);
        if last < first {
            return None;
        }
        let size = if size == "*" {
            None
        } else {
            Some(number(size)?)
        };
        if size.is_some_and(|size| last >= size) {
            return None;
        }
        Some(Self { first, last, size })
    }
}

/// The body of an [`Exchange`].
#[derive(Debug, Clone)]
pub(crate) enum Payload<'a> {
    Empty,
    /// Serialized JSON, sent with `Content-Type: application/json`.
    Json(Vec<u8>),
    /// Raw bytes with their content type (a `PATCH` chunk).
    Bytes {
        content_type: &'static str,
        bytes: &'a [u8],
    },
}

/// A request of [`CloudClient::exchange`]: [`Request`] with extra headers, any body, and a time
/// limit other than the client's.
#[derive(Debug, Clone)]
pub(crate) struct Exchange<'a> {
    pub(crate) method: Method,
    pub(crate) path: &'a str,
    pub(crate) query: &'a [(&'a str, &'a str)],
    pub(crate) headers: &'a [(&'static str, String)],
    pub(crate) body: Payload<'a>,
    pub(crate) max_body: Option<usize>,
    pub(crate) timeout: Option<Duration>,
}

/// A `2xx` answer of [`CloudClient::exchange`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Answer {
    pub(crate) status: u16,
    /// The `Upload-Offset` header, when it is a number.
    pub(crate) upload_offset: Option<u64>,
    /// The `Content-Type` header, when it is visible ASCII; untrusted.
    pub(crate) content_type: Option<String>,
    pub(crate) body: Vec<u8>,
}

impl Answer {
    /// Whether the API can have sent this body: none, an image, plain bytes, or JSON. A proxy or
    /// the sign-in page of a public network answers with HTML.
    fn is_api_body(&self) -> bool {
        let binary = self.content_type.as_deref().is_some_and(|content_type| {
            let content_type = content_type.trim_start();
            content_type.starts_with("image/")
                || content_type.starts_with("application/octet-stream")
        });
        binary
            || self.body.is_empty()
            || serde_json::from_slice::<serde::de::IgnoredAny>(&self.body).is_ok()
    }

    /// The body as JSON.
    pub(crate) fn json<T: DeserializeOwned>(&self) -> Result<T, HttpError> {
        serde_json::from_slice(&self.body).map_err(|_| HttpError::BadResponse)
    }
}

/// One request: the method, the path, the query pairs (encoded here) and a body cap other than
/// the client's.
#[derive(Debug, Clone)]
pub(crate) struct Request<'a> {
    pub(crate) method: Method,
    pub(crate) path: &'a str,
    pub(crate) query: &'a [(&'a str, &'a str)],
    pub(crate) max_body: Option<usize>,
}

/// `Retry-After` in seconds, capped at [`MAX_RETRY_AFTER`]. The HTTP-date form is ignored.
fn retry_after(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    let seconds: u64 = headers
        .get(reqwest::header::RETRY_AFTER)?
        .to_str()
        .ok()?
        .trim()
        .parse()
        .ok()?;
    Some(Duration::from_secs(seconds).min(MAX_RETRY_AFTER))
}

/// `Upload-Offset` as a number ([tus](https://tus.io) core).
fn upload_offset(headers: &reqwest::header::HeaderMap) -> Option<u64> {
    headers
        .get(protocol::saves::UPLOAD_OFFSET_HEADER)?
        .to_str()
        .ok()?
        .trim()
        .parse()
        .ok()
}

fn status_error(
    status: StatusCode,
    retry_after: Option<Duration>,
    upload_offset: Option<u64>,
    body: &[u8],
) -> HttpError {
    let (code, details) = match serde_json::from_slice::<ErrorBody>(body) {
        Ok(body) => (Some(body.code), body.details),
        Err(_) => (None, None),
    };
    let code = code.filter(|c| c.len() <= 100 && c.chars().all(|c| c.is_ascii_graphic()));
    HttpError::Status {
        status: status.as_u16(),
        code,
        retry_after,
        details,
        upload_offset,
    }
}

/// Checks the answer of `server-info` against this desktop ([ADR 0044] § The server-info check):
/// exactly [`protocol::API_VERSION`], a `min_desktop_version` at most [`DESKTOP_VERSION`], and an
/// admin on the server.
///
/// # Errors
///
/// `cloud.server_too_old`, `cloud.server_too_new`, `cloud.desktop_too_old` (with
/// `min_desktop_version` in the details), `cloud.server_not_set_up` (with `registration_mode`),
/// or `cloud.bad_response` for a `min_desktop_version` that is no version.
///
/// [ADR 0044]: ../../../../docs/decisions/0044-connecting-the-desktop-url-native-confirmation-browser-loopback-token.md
pub(crate) fn check_server_info(info: &ServerInfo, desktop_version: &str) -> CoreResult<()> {
    match info.api_version.cmp(&protocol::API_VERSION) {
        std::cmp::Ordering::Less => return Err(CloudFailure::ServerTooOld.into()),
        std::cmp::Ordering::Greater => return Err(CloudFailure::ServerTooNew.into()),
        std::cmp::Ordering::Equal => {}
    }
    let min = semver::Version::parse(info.min_desktop_version.trim())
        .map_err(|_| CoreError::from(CloudFailure::BadResponse))?;
    let ours = semver::Version::parse(desktop_version).map_err(|e| CoreError::Internal {
        detail: format!("the desktop version is no semantic version: {e}"),
    })?;
    if ours < min {
        return Err(CoreError::Cloud {
            failure: CloudFailure::DesktopTooOld,
            details: Some(serde_json::json!({ "min_desktop_version": min.to_string() })),
        });
    }
    if info.setup_required {
        return Err(CoreError::Cloud {
            failure: CloudFailure::ServerNotSetUp,
            details: Some(serde_json::json!({
                "registration_mode": info.registration_mode.as_str(),
            })),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use protocol::RegistrationMode;

    use super::*;

    fn info(api_version: u32, min: &str, setup_required: bool) -> ServerInfo {
        ServerInfo {
            version: "3.0.0".to_owned(),
            min_desktop_version: min.to_owned(),
            registration_mode: RegistrationMode::Invite,
            tls: true,
            sgdb_proxy: false,
            setup_required,
            api_version,
            save_storage: false,
            social: false,
            pictures: false,
        }
    }

    #[test]
    fn the_version_matrix() {
        let code = |info: &ServerInfo, ours: &str| {
            check_server_info(info, ours)
                .err()
                .map_or_else(|| "ok".to_owned(), |e| e.code())
        };
        assert_eq!(code(&info(1, "3.0.0", false), "3.0.0"), "ok");
        assert_eq!(code(&info(1, "3.0.0", false), "3.2.1"), "ok");
        assert_eq!(
            code(&info(0, "3.0.0", false), "3.0.0"),
            "cloud.server_too_old"
        );
        assert_eq!(
            code(&info(2, "3.0.0", false), "3.0.0"),
            "cloud.server_too_new"
        );
        assert_eq!(
            code(&info(1, "3.1.0", false), "3.0.0"),
            "cloud.desktop_too_old"
        );
        assert_eq!(
            code(&info(1, "3.0.0", false), "3.0.0-rc.1"),
            "cloud.desktop_too_old"
        );
        assert_eq!(code(&info(1, "4", false), "3.0.0"), "cloud.bad_response");
        assert_eq!(
            code(&info(1, "3.0.0", true), "3.0.0"),
            "cloud.server_not_set_up"
        );
        // The API version is checked first: an M5 server is "too old" whatever else it says.
        assert_eq!(
            code(&info(0, "9.0.0", true), "3.0.0"),
            "cloud.server_too_old"
        );
        // This build is accepted by a server of the same version.
        assert_eq!(
            code(
                &info(1, protocol::MIN_DESKTOP_VERSION, false),
                DESKTOP_VERSION
            ),
            "ok"
        );
    }

    #[test]
    fn the_details_name_the_versions_and_the_registration_mode() {
        let error = check_server_info(&info(1, "3.5.0", false), "3.0.0").expect_err("old");
        let payload = crate::error::ErrorPayload::from(error);
        assert_eq!(
            payload.details,
            Some(serde_json::json!({ "min_desktop_version": "3.5.0" }))
        );
        let error = check_server_info(&info(1, "3.0.0", true), "3.0.0").expect_err("setup");
        let payload = crate::error::ErrorPayload::from(error);
        assert_eq!(
            payload.details,
            Some(serde_json::json!({ "registration_mode": "invite" }))
        );
    }

    #[test]
    fn content_range_parses_only_a_satisfied_single_range() {
        let range = |first, last, size| ContentRange { first, last, size };
        assert_eq!(
            ContentRange::parse("bytes 10-19/20"),
            Some(range(10, 19, Some(20)))
        );
        assert_eq!(ContentRange::parse("bytes 0-0/*"), Some(range(0, 0, None)));
        for bad in [
            "bytes */20",
            "bytes 10-9/20",
            "bytes 10-20/20",
            "bytes -1-2/3",
            "bytes 1-2",
            "items 1-2/3",
            "bytes +1-2/3",
            "bytes 1-2/x",
        ] {
            assert_eq!(ContentRange::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn http_errors_become_cloud_codes() {
        assert_eq!(
            CoreError::from(HttpError::Network).code(),
            "cloud.unreachable"
        );
        assert_eq!(
            CoreError::from(HttpError::BadResponse).code(),
            "cloud.bad_response"
        );
        let payload = crate::error::ErrorPayload::from(CoreError::from(HttpError::Status {
            status: 503,
            code: Some("internal".to_owned()),
            retry_after: None,
            details: None,
            upload_offset: None,
        }));
        assert_eq!(payload.code, "cloud.server_error");
        assert_eq!(
            payload.details,
            Some(serde_json::json!({ "status": 503, "code": "internal" }))
        );
    }
}
