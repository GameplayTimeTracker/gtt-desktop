-- D4: when the account's server last answered (ADR 0097; docs/data/desktop-schema.md).
--
-- An answer in the API's own form: a success, or an error with the API's error body. Written at
-- most once a minute. NULL until the first answer.
ALTER TABLE cloud_accounts ADD COLUMN last_answer_at INTEGER;
