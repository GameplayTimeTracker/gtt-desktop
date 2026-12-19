# Open questions

Each question here needs a decision before the milestone named in brackets. When a question is decided, move the
answer into the relevant document or ADR and delete the question from this list.

The Proton and Wine matching question is now a gate in the [roadmap](roadmap.md#m1-tracking-core), and S3 storage and
federation are in the [backlog](roadmap.md#backlog).

## Splitting the documentation between the repositories [before the repository split]

The server, and `protocol` with `sgdb`, move to repositories of their own ([ADR 0054]). The documentation in `docs/`
describes both products together: one numbered set of ADRs, `architecture/sync.md` for the wire, `cloud.md` and
`cloud-schema.md` for the server, the operator guide, and a roadmap with desktop and cloud milestones. Open points:

- where each document goes, and where `sync.md` lives, since both sides depend on it
- whether the ADRs keep one numbering across the repositories, or each repository starts its own set, and how an ADR
  in one repository links to one in another
- whether the roadmap stays one document for both products
- what happens to the skills in `.claude/skills/` that read the roadmap and the open questions

[ADR 0054]: decisions/0054-three-repositories-and-a-published-server-image.md
