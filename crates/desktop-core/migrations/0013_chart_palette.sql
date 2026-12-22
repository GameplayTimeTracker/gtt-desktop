-- D4: chart palettes and the palette in use (docs/data/desktop-schema.md, desktop.md § Chart palettes, ADR 0099).
--
-- Conventions as in 0001: STRICT tables, 16-byte BLOB ids, INTEGER epoch-millisecond timestamps,
-- INTEGER 0/1 booleans.
--
-- The built-in palettes (`Pastel`, `Vivid`) are not inserted here. The core seeds them on every
-- start from the JSON file it embeds, under fixed ids (src/palettes), as it does for the themes.
--
-- ON DELETE rules, as in 0004:
-- - `chart_palette.local_user_id` → `local_users`: CASCADE. Palettes are the user's own preferences.
-- - `local_users.active_chart_palette_id` → `chart_palette`: SET NULL. Deleting the palette in use
--   goes back to the default palette. The core does the same itself and emits `palettes-changed`.

CREATE TABLE chart_palette (
    id            BLOB    NOT NULL PRIMARY KEY CHECK (length(id) = 16),
    local_user_id BLOB    NOT NULL CHECK (length(local_user_id) = 16)
                          REFERENCES local_users (id) ON DELETE CASCADE,
    -- Trimmed, 1 to 100 characters; the core checks the characters.
    name          TEXT    NOT NULL CHECK (length(name) BETWEEN 1 AND 100),
    -- Built-in palettes are read-only: the core refuses to change or delete them.
    is_builtin    INTEGER NOT NULL DEFAULT 0 CHECK (is_builtin IN (0, 1)),
    -- A JSON array of 10 colors in the form "#RRGGBB". The core checks each color before it writes
    -- and after it reads. 101 is the length of that array as compact JSON.
    colors        TEXT    NOT NULL CHECK (
                      json_valid(colors) AND json_type(colors) = 'array'
                      AND json_array_length(colors) = 10 AND length(colors) = 101),
    created_at    INTEGER NOT NULL,
    -- Set on every change, also when the row is created: the palette sync (D5) goes by it.
    updated_at    INTEGER NOT NULL
) STRICT;

-- Names are unique per user. NOCASE folds ASCII only; the core also compares Unicode lower-case.
CREATE UNIQUE INDEX chart_palette_user_name ON chart_palette (local_user_id, name COLLATE NOCASE);

-- NULL means the default palette. No index, as for the theme: `local_users` has one row.
ALTER TABLE local_users ADD COLUMN active_chart_palette_id BLOB
    CHECK (active_chart_palette_id IS NULL OR length(active_chart_palette_id) = 16)
    REFERENCES chart_palette (id) ON DELETE SET NULL;
