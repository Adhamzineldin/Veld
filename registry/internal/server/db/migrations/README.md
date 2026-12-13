# Schema migrations

The registry schema is a set of SQL files in this directory. They are embedded in the
server binary and applied at start-up, in numeric order, by `applyMigrations` in
`../migrate.go`.

## File rules

- Name: `NNNN_short_name.sql`, four digits, then lower-case letters, digits and `_`.
- Numbers are unique. Gaps are allowed. `0001` must exist: it is the baseline.
- A file is never edited after it has shipped. Fix a mistake with a new, higher number.
- Each file runs in its own transaction together with its row in `schema_migrations`.
  Write only statements that are safe in one transaction.
- Use `IF NOT EXISTS` where the statement allows it, so a file that was applied by hand
  on a test database does not stop start-up.

## Ledger

`schema_migrations(version INTEGER PRIMARY KEY, name TEXT, applied_at TIMESTAMPTZ)` records
each applied file. Start-up applies only the numbers missing from it.

- A database that has the tables but no `schema_migrations` (created before numbered
  migrations) is adopted at `0001`: the ledger row is written, `0001` is not run, and no
  data is changed. That old schema lacks `tokens.parent_token_id`, `package_versions.deleted_at`
  and the case-insensitive unique indexes on users, so `0002` adds them with idempotent
  statements (a no-op on a fresh database). If two accounts differ only by letter case,
  `0002` stops start-up with a message and rolls back; merge the accounts and start again.
- Migrations run under `pg_advisory_lock`, so servers that start at the same time apply
  each file once.
- If a file fails, start-up stops with an error that names the file. Earlier files stay
  applied; the failed file is rolled back.

## Number ranges

Each workstream takes its own range so that branches merged in parallel do not collide.

| Range       | Owner                         |
|-------------|-------------------------------|
| 0001-0099   | Core schema                   |
| 0100-0199   | T1 package rules              |
| 0200-0299   | T2 sessions, rate limits, TOTP |
| 0300-0399   | T3 security (headers, CORS, logs) |
| 0400-0499   | T4 audit log and ownership    |
| 0500-0599   | T5 content-addressed storage  |
| 0600-0699   | T6 versioning, yank, dependents |
| 0700-0799   | T7 operations                 |
| 0850-0899   | Organization invitations      |

Use the next free number in your range. Do not take a number from another range.
