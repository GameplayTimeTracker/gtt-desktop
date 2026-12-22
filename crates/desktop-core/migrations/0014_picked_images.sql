-- D4: which SteamGridDB asset an image is, and whether the user picked the image (ADR 0100 § 4;
-- docs/data/desktop-schema.md).
--
-- An image from before this migration has no asset ID and is not picked: nobody can tell
-- afterwards. No row is changed, so the CHECKs hold for every existing one.
--
-- `*_sgdb_asset_id`: the SteamGridDB asset that the image shows. NULL for an image from another
-- source, and without an image.
-- `*_picked`: 1 for an image that the user chose. A SteamGridDB refresh leaves it alone.
--
-- Both describe the image in `icon_path` or `hero_path`, so neither can be set without one: a
-- writer that removes the path must clear them in the same statement.

ALTER TABLE game ADD COLUMN icon_sgdb_asset_id INTEGER
    CHECK (icon_sgdb_asset_id IS NULL OR (icon_sgdb_asset_id > 0 AND icon_path IS NOT NULL));
ALTER TABLE game ADD COLUMN icon_picked INTEGER NOT NULL DEFAULT 0
    CHECK (icon_picked = 0 OR (icon_picked = 1 AND icon_path IS NOT NULL));
ALTER TABLE game ADD COLUMN hero_sgdb_asset_id INTEGER
    CHECK (hero_sgdb_asset_id IS NULL OR (hero_sgdb_asset_id > 0 AND hero_path IS NOT NULL));
ALTER TABLE game ADD COLUMN hero_picked INTEGER NOT NULL DEFAULT 0
    CHECK (hero_picked = 0 OR (hero_picked = 1 AND hero_path IS NOT NULL));
