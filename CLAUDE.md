# Rustyfin: rules for code changes

Rustyfin is a media server in Rust. These rules are binding for every change. The full picture is in
[docs/architecture.md](docs/architecture.md).

## Layers

The server is built in layers. Each layer depends only on the ones below it.

```text
rustyfin-server            glue: config, startup, builds the data layer, mounts the API routers
├── rustyfin-jellyfin      the Jellyfin API and everything Jellyfin compatibility needs
├── rustyfin-api           the Rustyfin API
└── rustyfin-services      all runtime business logic and rules
    └── rustyfin-data      the only crate that talks to a database
        rustyfin-models    models and data-layer traits shared by services and data
```

### `rustyfin-data`

- It is the only crate that touches the database. Database types never leave it: sqlx, pools, transactions, row
  structs, SQL errors.
- It implements the data traits that `rustyfin-services` consumes. Another data layer must be possible by writing
  another implementation of those traits.
- It has its own models, used for data only.
- SQL stays SQL. Filtering, joining and sorting belong in queries; do not hoist database logic out of them.
- Meilisearch (the search index) also lives here.

### `rustyfin-models`

- Models shared by services and data, and the data traits.
- When a service needs a model shaped differently from the data model, the service gets its own model. Never bend a
  shared model to suit one side.

### `rustyfin-services`

- All runtime business logic and rules for the Rustyfin ecosystem: scans, linked servers, sessions, permissions,
  playback decisions, and anything else that decides something.
- No HTTP and no serialisation formats. Services return typed results and their own error type.
- Services are generic over the data traits. They never name a concrete database.

### `rustyfin-jellyfin`

- The Jellyfin API and everything needed to make Jellyfin clients work: routes, Jellyfin's JSON shapes, its error
  shape, ID format, case rules, stubs and no-op sign-in. It has its own models.
- Serialisation and translation only. It calls services for anything that decides something.
- Removing Jellyfin support must be removing this crate and its line in `rustyfin-server`. Nothing outside it may
  depend on it or copy its conventions.

### `rustyfin-api`

- The Rustyfin API, under `/api/v1`. Serialisation only; it calls services for all runtime logic.
- Its models are completely separate from the data-layer models. Its wire models live in a serde-only crate the client
  can share.
- It makes its own design decisions (error shape, naming, formats). Nothing in it is inherited from Jellyfin.

### Between the two APIs

- `rustyfin-jellyfin` and `rustyfin-api` share no HTTP code: each owns its request identity, error responses and routing
  rules. They share only services and models.
- Metrics and tracing are applied to both routers by `rustyfin-server`.

## Where new code goes

- New SQL goes in `rustyfin-data`, behind a trait method.
- New logic goes in `rustyfin-services`, never in a route handler.
- New Jellyfin behaviour goes in `rustyfin-jellyfin`; new Rustyfin API routes go in `rustyfin-api`.
- An API crate never depends on `rustyfin-data`.

## Migration status

The crates follow this layout. Left on purpose, to change with the native client's work:

- `rustyfin-api` reads the session token from the headers the admin and linked servers send today (`Authorization:
  MediaBrowser ... Token=`, `X-Emby-Token`, `api_key`), writes ids as 32 hex digits and answers 404 with the same body
  as before, so nothing that works today breaks. Its own identity, error shape and wire-model crate come with the
  client endpoints.
- Choosing direct play, remux or transcode is in `rustyfin-jellyfin` (`play_method.rs`): it reads a Jellyfin app's
  device profile. A neutral playback decision moves into services when the native client needs one.
- Every route under `/api/v1` is `rustyfin-api`'s, and every route outside it is `rustyfin-jellyfin`'s (owner,
  2026-11-26). The relay of a linked copy's transcode (`/api/v1/links/{id}/relay/...`) is Rustyfin's: Jellyfin's
  `PlaybackInfo` offers its address (`rustyfin_services::link::relay`) and `rustyfin-api` serves it.

Code you touch keeps to the layout; never add new direct database access outside `rustyfin-data`.

<!-- BEGIN BEADS INTEGRATION v:1 profile:minimal hash:cdcea925 -->
## Beads Issue Tracker

This project uses **bd (beads)** for issue tracking. Run `bd prime` to see full workflow context and commands.

### Quick Reference

```bash
bd ready              # Find available work
bd show <id>          # View issue details
bd update <id> --claim  # Claim work
bd close <id>         # Complete work
```

### Rules

- Use `bd` for ALL task tracking — do NOT use TodoWrite, TaskCreate, or markdown TODO lists
- Run `bd prime` for detailed command reference and session close protocol
- Use `bd remember` for durable project facts — not per-tool memory files, which fragment across accounts; keep per-operator preferences in your harness's own memory

**Architecture in one line:** issues live in a local Dolt DB; sync uses `refs/dolt/data` on your git remote; `.beads/issues.jsonl` is a passive export. See https://github.com/gastownhall/beads/blob/main/docs/core-concepts/sync-concepts.md for details and anti-patterns.

## Agent Context Profiles

The managed Beads block is task-tracking guidance, not permission to override repository, user, or orchestrator instructions.

- **Conservative (default)**: Use `bd` for task tracking. Do not run git commits, git pushes, or Dolt remote sync unless explicitly asked. At handoff, report changed files, validation, and suggested next commands.
- **Minimal**: Keep tool instruction files as pointers to `bd prime`; use the same conservative git policy unless active instructions say otherwise.
- **Team-maintainer**: Only when the repository explicitly opts in, agents may close beads, run quality gates, commit, and push as part of session close. A current "do not commit" or "do not push" instruction still wins.

## Session Completion

This protocol applies when ending a Beads implementation workflow. It is subordinate to explicit user, repository, and orchestrator instructions.

1. **File issues for remaining work** - Create beads for anything that needs follow-up
2. **Run quality gates** (if code changed) - Tests, linters, builds
3. **Update issue status** - Close finished work, update in-progress items
4. **Handle git/sync by active profile**:
   ```bash
   # Conservative/minimal/default: report status and proposed commands; wait for approval.
   git status

   # Team-maintainer opt-in only, unless current instructions forbid it:
   git pull --rebase
   git push
   git status
   ```
5. **Hand off** - Summarize changes, validation, issue status, and any blocked sync/commit/push step

**Critical rules:**
- Explicit user or orchestrator instructions override this Beads block.
- Do not commit or push without clear authority from the active profile or the current user request.
- If a required sync or push is blocked, stop and report the exact command and error.
<!-- END BEADS INTEGRATION -->
