//! Saving the picture of a chart ([ADR 0099] § 5): what the page sends, the native save dialog
//! ([ADR 0014]) and the file.
//!
//! The page draws the chart on a canvas and sends the PNG as the raw body of the request, because a
//! JSON array of numbers would take several times the size. A raw body has no named arguments, so
//! the two dates of the range come in the headers [`FROM_HEADER`] and [`TO_HEADER`].
//!
//! Nothing that the page sends reaches the disk as it is: the core makes the file name from the
//! parsed dates (`desktop_core::stats::chart_file_name`), and decodes the picture and encodes it
//! again (`desktop_core::stats::clean_chart_image`). The page learns only whether a file was saved.
//!
//! [ADR 0014]: ../../../../docs/decisions/0014-file-paths-from-native-pickers.md
//! [ADR 0099]: ../../../../docs/decisions/0099-the-shared-chart-the-chart-palettes-and-the-chart-as-a-png.md

use std::path::PathBuf;

use desktop_core::error::{CoreError, CoreResult};
use desktop_core::stats::{MAX_CHART_IMAGE_BYTES, chart_file_name, clean_chart_image};
use serde::{Deserialize, Serialize};
use tauri::http::HeaderMap;
use tauri::ipc::{InvokeBody, Request};
use tauri::{WebviewWindow, Wry};
use tauri_plugin_dialog::DialogExt;

use crate::picker::{self, OpenGuard};

/// The header with the first date of the range, `YYYY-MM-DD`.
pub(crate) const FROM_HEADER: &str = "gtt-chart-from";
/// The header with the last date of the range, `YYYY-MM-DD`.
pub(crate) const TO_HEADER: &str = "gtt-chart-to";

/// What `stats_chart_save_via_picker` did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ChartSaveOutcome {
    /// The picture is in the file that the user chose.
    Saved,
    /// The user cancelled the dialog, or another native dialog was open. Nothing was written.
    Cancelled,
}

/// Checks the picture and the dates, then asks where to save it, then writes it.
///
/// The one native-dialog slot is held from before the picture is decoded until the file is
/// written, so a page that calls this in a loop gets one dialog and one decoded picture at a time.
pub(crate) async fn save(
    window: &WebviewWindow<Wry>,
    request: &Request<'_>,
) -> CoreResult<ChartSaveOutcome> {
    let file_name = offered_name(request.headers())?;
    let bytes = picture_bytes(request.body())?;
    let Some(slot) = picker::begin() else {
        return Ok(ChartSaveOutcome::Cancelled);
    };
    // The slot goes along: when the page goes away, the command is dropped, but the decoding runs
    // to its end, and only then may the next one start.
    let (slot, picture) = blocking(move || (slot, clean_chart_image(&bytes))).await?;
    let picture = picture?;
    let Some(path) = pick_target(window, &file_name, &slot).await else {
        return Ok(ChartSaveOutcome::Cancelled);
    };
    tracing::debug!(path = %path.display(), "saving a chart");
    blocking(move || crate::theme_files::write_atomic(&path, &picture)).await??;
    Ok(ChartSaveOutcome::Saved)
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> CoreResult<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|e| CoreError::Internal {
            detail: e.to_string(),
        })
}

/// The file name for the dialog, from the two date headers.
fn offered_name(headers: &HeaderMap) -> CoreResult<String> {
    // A missing header, or one that is no visible ASCII, is no date: the core refuses it by field.
    let date = |name| {
        headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
    };
    chart_file_name(date(FROM_HEADER), date(TO_HEADER))
}

/// The bytes of the picture from the request body, with the size checked before they are copied.
/// (Tauri itself already read the body.)
///
/// When the webview cannot reach Tauri's IPC protocol, Tauri falls back to a message channel, which
/// carries only JSON: the bytes then arrive as an array of numbers.
fn picture_bytes(body: &InvokeBody) -> CoreResult<Vec<u8>> {
    let too_large = || {
        CoreError::invalid_field(
            "image",
            format!(
                "The picture is larger than {} MiB",
                MAX_CHART_IMAGE_BYTES / (1024 * 1024)
            ),
        )
    };
    match body {
        InvokeBody::Raw(bytes) if bytes.len() > MAX_CHART_IMAGE_BYTES => Err(too_large()),
        InvokeBody::Raw(bytes) => Ok(bytes.clone()),
        InvokeBody::Json(serde_json::Value::Array(items)) => {
            if items.len() > MAX_CHART_IMAGE_BYTES {
                return Err(too_large());
            }
            items
                .iter()
                .map(|item| item.as_u64().and_then(|byte| u8::try_from(byte).ok()))
                .collect::<Option<Vec<u8>>>()
                .ok_or_else(not_a_picture)
        }
        InvokeBody::Json(_) => Err(not_a_picture()),
    }
}

fn not_a_picture() -> CoreError {
    CoreError::invalid_field("image", "The request holds no picture")
}

/// Lets the user choose where to save the picture, in a save dialog that is modal to `window` and
/// offers `file_name`. The page sets no option. The caller holds the dialog slot (`_slot`).
async fn pick_target(
    window: &WebviewWindow<Wry>,
    file_name: &str,
    _slot: &OpenGuard,
) -> Option<PathBuf> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    window
        .dialog()
        .file()
        .set_title("Save the chart")
        .set_parent(window)
        .set_file_name(file_name)
        .add_filter("PNG image", &["png"])
        .save_file(move |picked| {
            // The receiver is gone if the command was dropped: nothing to do.
            let _ = tx.send(picked);
        });
    match rx.await.ok().flatten()?.into_path() {
        Ok(path) => Some(path),
        Err(error) => {
            tracing::warn!(%error, "the picker returned no local path");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use tauri::http::HeaderValue;

    use super::*;

    fn headers(from: Option<&'static str>, to: Option<&'static str>) -> HeaderMap {
        let mut headers = HeaderMap::new();
        for (name, value) in [(FROM_HEADER, from), (TO_HEADER, to)] {
            if let Some(value) = value {
                headers.insert(name, HeaderValue::from_static(value));
            }
        }
        headers
    }

    #[track_caller]
    fn assert_field(error: &CoreError, wanted: &str) {
        assert!(
            matches!(error, CoreError::Validation { field: Some(field), .. } if field == wanted),
            "{error:?}"
        );
    }

    #[test]
    fn the_offered_name_comes_from_the_date_headers() {
        let name = offered_name(&headers(Some("2026-01-01"), Some("2026-12-31"))).expect("name");
        assert_eq!(name, "gtt-playtime-2026-01-01-to-2026-12-31.png");
    }

    #[test]
    fn a_missing_or_bad_date_header_is_refused() {
        let good = Some("2026-01-01");
        for (from, to, field) in [
            (None, good, "from"),
            (good, None, "to"),
            (Some("../../evil"), good, "from"),
            (good, Some("2026-01-01/x"), "to"),
            (Some("2026-01-02"), good, "from"),
        ] {
            assert_field(
                &offered_name(&headers(from, to)).expect_err("refused"),
                field,
            );
        }
        let mut binary = headers(good, None);
        binary.insert(
            TO_HEADER,
            HeaderValue::from_bytes(b"\xff\xfe").expect("value"),
        );
        assert_field(&offered_name(&binary).expect_err("refused"), "to");
    }

    #[test]
    fn the_picture_comes_raw_or_as_the_json_of_tauris_fallback() {
        let raw = InvokeBody::Raw(vec![0, 1, 255]);
        assert_eq!(picture_bytes(&raw).expect("raw"), [0, 1, 255]);
        let fallback = InvokeBody::Json(json!([0, 1, 255]));
        assert_eq!(picture_bytes(&fallback).expect("fallback"), [0, 1, 255]);
    }

    #[test]
    fn any_other_body_is_refused() {
        for body in [
            json!({}),
            json!(null),
            json!("iVBORw0KGgo="),
            json!([1, 256]),
            json!([1, -1]),
            json!([1.5]),
            json!(["a"]),
        ] {
            assert_field(
                &picture_bytes(&InvokeBody::Json(body)).expect_err("refused"),
                "image",
            );
        }
    }

    #[test]
    fn a_body_over_the_limit_is_refused() {
        let at_limit = InvokeBody::Raw(vec![0; MAX_CHART_IMAGE_BYTES]);
        assert!(picture_bytes(&at_limit).is_ok());
        let over = InvokeBody::Raw(vec![0; MAX_CHART_IMAGE_BYTES + 1]);
        assert_field(&picture_bytes(&over).expect_err("refused"), "image");
    }

    #[test]
    fn the_outcomes_are_plain_words() {
        assert_eq!(json!(ChartSaveOutcome::Saved), json!("saved"));
        assert_eq!(json!(ChartSaveOutcome::Cancelled), json!("cancelled"));
    }
}
