# Open questions

Each question here needs a decision before the milestone named in brackets. When a question is decided, move the
answer into the relevant document or ADR and delete the question from this list.

The Proton and Wine matching question is now a gate in the [roadmap](roadmap.md#m1-tracking-core), and S3-compatible
blob storage and federation are in the [backlog](roadmap.md#backlog).

- **The declared minimum Rust version [S4].** The workspace `Cargo.toml` of `gtt-server` sets `rust-version = "1.88"`.
  Its dependencies need more: `sqlx` 0.9 needs 1.94, `specta` rc.29 needs 1.95 and `uuid` 1.29.3 needs 1.89. So the
  declared minimum version is not true: a toolchain of 1.88 cannot build the server. Decide whether to raise the field
  to the real minimum (1.95 today, and it moves with each dependency update) or to drop the field.
- **Presence while session sync is None [S4].** The desktop sends no presence while the account's session sync is
  **None**, and switching it off during a run ends the run's presence ([ADR 0091] I4). That is the safe reading: the
  user chose not to share play. Decide whether presence should follow the session sync choice, or only the privacy
  settings.

[ADR 0091]: decisions/0091-d2-security-review-and-implementation-details.md
