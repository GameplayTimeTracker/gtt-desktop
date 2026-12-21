# Open questions

Each question here needs a decision before the milestone named in brackets. When a question is decided, move the
answer into the relevant document or ADR and delete the question from this list.

The Proton and Wine matching question is now a gate in the [roadmap](roadmap.md#m1-tracking-core), and S3-compatible
blob storage and federation are in the [backlog](roadmap.md#backlog).

- **The declared minimum Rust version [S4].** The workspace `Cargo.toml` of `gtt-server` sets `rust-version = "1.88"`.
  Its dependencies need more: `sqlx` 0.9 needs 1.94, `specta` rc.29 needs 1.95 and `uuid` 1.29.3 needs 1.89. So the
  declared minimum version is not true: a toolchain of 1.88 cannot build the server. Decide whether to raise the field
  to the real minimum (1.95 today, and it moves with each dependency update) or to drop the field.
