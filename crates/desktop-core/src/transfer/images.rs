//! The images of an export with images, after the data is written ([ADR 0101] § 4).
//!
//! They come one at a time from the zip: read again with every check, decoded with the limits of
//! the asset pipeline and encoded again, then written under the game's lock. A failure costs this
//! one image, which is listed.
//!
//! [ADR 0101]: ../../../../docs/decisions/0101-export-with-images-format-version-3.md

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::archive::Archive;
use super::check::CheckedGame;
use super::{ImportMode, MAX_LISTED};
use crate::assets::{Assets, ImageKind};
use crate::error::CoreError;
use crate::ids::GameId;

/// Why an image of the file was not imported.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum ImageSkipReason {
    /// Its game was skipped.
    GameSkipped,
    /// It is not a PNG image that GTT can read: damaged, or too large.
    InvalidImage,
    /// The file changed or could not be read any more after it was checked.
    Unreadable,
    /// It could not be stored: a full disk, or the game is gone.
    NotStored,
}

/// An image of the file that was not imported.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct SkippedImage {
    pub game_id: GameId,
    pub kind: ImageKind,
    pub reason: ImageSkipReason,
}

/// What an import did with the images of the file. `in_file` is `written`, `kept` and
/// `skipped_total` together.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct ImportedImages {
    /// The images in the file. The only number that the import review knows.
    pub in_file: u32,
    pub written: u32,
    /// Merge only: the game has an image of this kind, and it stays.
    pub kept: u32,
    /// At most [`MAX_LISTED`].
    pub skipped: Vec<SkippedImage>,
    pub skipped_total: u32,
}

impl ImportedImages {
    pub(super) const fn empty() -> Self {
        Self {
            in_file: 0,
            written: 0,
            kept: 0,
            skipped: Vec::new(),
            skipped_total: 0,
        }
    }

    pub(super) fn skip(&mut self, game_id: GameId, kind: ImageKind, reason: ImageSkipReason) {
        self.skipped_total += 1;
        if self.skipped.len() < MAX_LISTED {
            self.skipped.push(SkippedImage {
                game_id,
                kind,
                reason,
            });
        }
    }
}

/// Writes the images of `games`. A merge fills the gaps only, a replace writes every image.
pub(super) async fn import(
    assets: &Assets,
    archive: Archive,
    games: &[&CheckedGame],
    mode: ImportMode,
    result: &mut ImportedImages,
) {
    let archive = Arc::new(archive);
    for game in games {
        for (kind, image) in game.images() {
            let archive = Arc::clone(&archive);
            let game_id = game.id;
            let load = move || {
                archive.read(game_id, kind).map_err(|error| {
                    tracing::info!(code = %error.code(), "cannot read an image of the import");
                    // One code for every reason, so that it is not taken for a failed write.
                    CoreError::TransferInvalid {
                        message: "The file changed while it was imported".to_owned(),
                        details: None,
                    }
                })
            };
            let keep = mode == ImportMode::Merge;
            match assets
                .import_image(game_id, kind, image.picked, image.sgdb_asset_id, keep, load)
                .await
            {
                Ok(true) => result.written += 1,
                Ok(false) => result.kept += 1,
                Err(error) => {
                    tracing::info!(
                        %game_id, kind = kind.as_str(), code = %error.code(),
                        "skipped an image of the import"
                    );
                    let reason = match error {
                        CoreError::ImageRejected { .. } => ImageSkipReason::InvalidImage,
                        CoreError::TransferInvalid { .. } => ImageSkipReason::Unreadable,
                        _ => ImageSkipReason::NotStored,
                    };
                    result.skip(game_id, kind, reason);
                }
            }
        }
    }
    tracing::info!(
        written = result.written,
        kept = result.kept,
        skipped = result.skipped_total,
        "images of the import done"
    );
}
