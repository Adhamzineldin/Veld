# Veld Registry

The package registry server for Veld 2.0. It is a separate Go HTTP service (its own module);
the `veld` CLI talks to it through `veld login`, `veld add`, `veld publish` and `veld install`.

The registry stores v2 packages as opaque tarballs. On publish it only validates the v2 manifest
`veld-package.toml` at the tarball root:

```toml
name = "@org/name"        # must match the published org/name
version = "1.2.3"         # semver, must match the published version
language = "2"            # Veld 2 packages only
description = "optional"

[files]                   # sha256 of every file in the tarball except the manifest
"contracts/invoices.veld" = "<64 hex chars>"
```

It also enforces size limits (by default 5 MB upload, 20 MB unpacked, 1000 files; see below), rejects non-regular
entries and unsafe paths, and checks the publisher is an owner or admin of the org.

## Configuration

Precedence (highest first): flags, environment variables, `registry.config.json`, defaults.
See `registry.config.example.json`.

| Setting | Flag | Env | Config key | Default |
|---|---|---|---|---|
| Listen address | `--addr` | `VELD_ADDR` | `addr` | `:8080` |
| Config file (a named file that cannot be read or parsed stops start-up; none at all is fine) | `--config` | `VELD_CONFIG` | | `registry.config.json` or `veld/registry.config.json` if present |
| PostgreSQL DSN (required) | `--dsn` | `VELD_DSN` | `dsn` | |
| Tarball directory | `--storage` | `VELD_STORAGE` | `storage` | `./packages` |
| JWT secret, 16+ chars (required) | `--secret` | `VELD_SECRET` | `secret` | |
| Key that encrypts two-factor secrets at rest: 32 bytes as base64 or 64 hex characters (see Two-factor secrets) | `--totp-key` | `VELD_TOTP_KEY` | `totp_key` | none (stored plain, warning at start) |
| Public URL for email links | | `VELD_BASE_URL` | `base_url` | |
| SMTP | | `SMTP_HOST`, `SMTP_PORT` (1-65535, default 587), `SMTP_USERNAME`, `SMTP_PASSWORD`, `SMTP_FROM` | `smtp.*` | disabled |
| CORS allowed origins (comma-separated) | `--cors-allowed-origins` | `CORS_ALLOWED_ORIGINS` | `cors_allowed_origins` | none (same site only) |
| Trusted reverse proxies (addresses or CIDR, comma-separated) | | `TRUSTED_PROXIES` | `trusted_proxies` | none (use the connection address) |
| Registration: `open`, `domain` or `closed` | `--registration` | `REGISTRATION_MODE` | `registration` | `closed` |
| Email domains for mode `domain` | `--registration-domains` | `REGISTRATION_DOMAINS` | `registration_domains` | |
| Largest upload, bytes | `--max-upload-bytes` | `MAX_UPLOAD_BYTES` | `max_upload_bytes` | 5242880 |
| Largest unpacked package, bytes | `--max-unpacked-bytes` | `MAX_UNPACKED_BYTES` | `max_unpacked_bytes` | 20971520 |
| Most files in a package | `--max-package-files` | `MAX_PACKAGE_FILES` | `max_package_files` | 1000 |
| Storage cap per organization, bytes | `--org-quota-bytes` | `ORG_QUOTA_BYTES` | `org_quota_bytes` | 1073741824 |
| Refuse a breaking change without a major bump | | `VERSION_CHECK_ENFORCE` | `version_check_enforce` | `false` (warn only) |
| Rate limits (per minute, hour or 15 minutes, see the example config) | | `RATE_LOGIN_PER_IP`, `RATE_LOGIN_FAILURES`, `RATE_REGISTER_PER_IP`, `RATE_2FA_FAILURES`, `RATE_TOKENS_PER_ACCOUNT`, `RATE_PUBLISH_PER_TOKEN`, `RATE_RESEND_VERIFICATION`, `RATE_INVITATIONS_PER_ACCOUNT` | `rate_limits.*` | 10, 5, 5, 5, 20, 30, 5, 20 |

The schema is created automatically on first start. A rate limit must be a positive whole number in an environment variable, and zero (use the default) or positive in the config file; a negative file value stops start-up with an error.

## Running with PostgreSQL

```bash
createdb veld
export VELD_DSN='postgres://veld:secret@localhost:5432/veld?sslmode=disable'
export VELD_SECRET="$(openssl rand -hex 32)"
go run ./cmd/veld-registry --addr :8080
```

Terminate TLS in front of the registry (the CLI requires `https` except for localhost).
Registration is closed by default, so make the first account with `veld-registry admin create-user`
(see Operator commands); set `REGISTRATION_MODE=open` to let people sign up with
`POST /api/v1/auth/register`. Then create an org with `POST /api/v1/orgs`, and an API token
(`vtk_...`, scope `write` to publish) with `POST /api/v1/tokens`.

## Docker

```bash
docker build -t veld-registry .
docker run -p 8080:8080 -v veld-data:/data \
  -e VELD_DSN='postgres://veld:secret@db:5432/veld?sslmode=disable' \
  -e VELD_SECRET="$(openssl rand -hex 32)" veld-registry
```

## API

Every route is under `/api/v1`. Errors are JSON `{"error": "..."}`. The "Auth" column is what the
route demands: **none** reads no credential; **public** lets anyone in but shows more to a signed-in
caller (a private package is invisible to everyone who is not a member of its org: it answers 404
exactly as a missing one); **any** is a session or any valid API token; **session** is a login session
only (API tokens get 403); **read/write/delete/admin** is an API token with that scope (a session
holds every scope). Org routes also check the caller's role in the org, and an org-bound token only
works on its own org. A refused request is 401 (no or bad credential), 403 (role or scope too low)
or 404 (hidden or missing). Rate-limited routes answer 429 with `Retry-After`.
`/api` itself and an unknown path under `/api/` answer JSON 404, and a known path with the wrong method answers JSON 405
with an `Allow` header. A request that crashes inside the server answers JSON 500 with `error` and
`request_id` (the same ID is in the log line). Every `/api/` answer carries `Cache-Control: no-store`
except a successful package download, which keeps its own caching. `GET /stats` counts public packages
(and their versions) only. A publish checks the caller is an owner or admin of the target org before it
unpacks or validates the upload: a non-member gets 403 for any upload.

| Method and path | Auth | What it does |
|---|---|---|
| `POST /auth/register` | none | Create an account (`email`, `username`, and a `password` of 8 to 72 bytes). Honors the registration mode: `closed` answers 403. 5 per hour per client address. Answers 201 with the user and a session token. |
| `POST /auth/login` | none | Log in with `email` and `password`. 10 per minute per client address and 5 failures per account per 15 minutes (429). With 2FA on it answers `totp_required` and a short-lived `partial` token instead of a session. |
| `POST /auth/totp-login` | none | Second step of a 2FA login: `partial` and `code`. 5 wrong codes per account per 15 minutes (429). A code is accepted once. |
| `POST /auth/logout` | none | Ends this session on the server and clears the cookie. API tokens are not affected. |
| `POST /auth/logout-all` | session | Ends every session of the user, including this one. Audited. |
| `POST /auth/change-password` | session | `current_password`, `new_password`, and `current_code` when 2FA is on. Ends every other session, keeps this one. Wrong passwords count under the login account rule, wrong codes under the 2FA rule (429). Audited. |
| `GET /auth/me` | any | The current user. |
| `POST /auth/verify-email` | none | Confirm an address with the emailed `token`. |
| `POST /auth/resend-verification` | session | Email a new verification link (503 when SMTP is not set up). 5 per hour per account (429). |
| `POST /auth/setup-totp` | session | Start 2FA with the account `password`: returns a secret and an otpauth URL. A missing password is 400, a wrong one 401 and counts as a failed sign-in. |
| `POST /auth/confirm-totp` | session | Finish 2FA with a `code` and the account `password` (and the `current_code` too when replacing an existing 2FA). Audited. |
| `DELETE /auth/totp` | session | Turn 2FA off with the account `password` and a current `current_code` (400 without it, 401 when either is wrong, counted under the login and 2FA rules; the password alone is enough when 2FA is already off). A code is accepted once across login, change-password, replace and disable. Audited. |
| `GET /tokens` | admin | List the caller's API tokens (a token sees only the ones it created). |
| `POST /tokens` | admin | Create an API token (`name`, `scopes`, optional `org_id`, optional `expires_days`). 20 per hour per account. The plain token is shown once. Audited. |
| `DELETE /tokens/{id}` | admin | Delete a token. Audited. |
| `GET /stats` | none | Counts of users, orgs, packages and versions. |
| `GET /orgs` | public | Orgs of the caller, or all orgs when anonymous. |
| `POST /orgs` | admin | Create an org; the caller becomes its owner. Audited. |
| `GET /orgs/{org}` | public | One org. |
| `PATCH /orgs/{org}` | admin, owner or admin | Set `default_visibility` (`public` or `private`) for packages published later. Existing packages keep theirs. Audited. |
| `GET /orgs/{org}/audit?limit=&cursor=` | admin, owner | One page of the org's audit log, newest first, with `next_cursor`. |
| `POST /orgs/{org}/members` | admin, owner or admin | For a person who is not a member: create an invitation and answer **202** with it (`username`, `role`); the person joins only by accepting. For an existing member: change the role (200), as before. Audited. |
| `POST /orgs/{org}/invitations` | admin, owner or admin | Invite a registered user (`username`, `role`); 201 with the invitation. 409 when the person is a member or already invited, 403 when the caller may not grant the role (only owners invite owners), 429 over the limit (20 per hour per account, `RATE_INVITATIONS_PER_ACCOUNT`). Open for 14 days. Mails the invitee once when e-mail is set up. Not audited until accepted. |
| `GET /orgs/{org}/invitations` | admin, owner or admin | The org's open invitations. |
| `DELETE /orgs/{org}/invitations/{id}` | admin, owner or admin | Cancel an open invitation (204). |
| `GET /invitations` | session | The caller's own open invitations (`id`, `org`, `org_display_name`, `invitee`, `role`, `invited_by`, `created_at`, `expires_at`). No member e-mails. |
| `POST /invitations/{id}/accept` | session | Join the org with the invited role, in one transaction (200 with `org` and `role`). 404 for an unknown or foreign id, 410 expired, 409 when the inviter may no longer grant the role or the caller is already a member. Audited as `member.add` (actor: the inviter; detail `invitation`, `via`). |
| `POST /invitations/{id}/decline` | session | Drop the invitation (204). |
| `DELETE /orgs/{org}/members/{username}` | admin, owner or admin | Remove a member. The last owner cannot be removed. Audited. |
| `POST /orgs/{org}/transfer` | admin, owner | Hand the org to an existing member (`username`); the old owner becomes an admin. Audited. |
| `GET /packages?q=` | public | Search packages the caller may see. |
| `POST /packages` | write, owner or admin | Publish (multipart: manifest JSON and tarball). 30 per hour per token. Needs a verified email when SMTP is set up. 409 when the version exists, 403 over the org storage cap, 400 over the upload limit, 422 over the unpacked or file-count limit. Audited. |
| `GET /packages/{org}/{name}` | public | One package and its latest version. |
| `PATCH /packages/{org}/{name}` | write, owner or admin | Set `visibility` to `public` or `private`. Audited. |
| `GET /packages/{org}/{name}/versions` | public | All live versions with `yanked`, `deprecated`, `sunset_at`, `kind`, `consumes`, `check_status`. |
| `GET /packages/{org}/{name}/dependents` | public | Live versions of other packages that depend on this one. |
| `GET /packages/{org}/{name}/deployments` | public | The version recorded for each environment. |
| `POST /packages/{org}/{name}/deployments` | write, owner or admin | Record `environment` and `version`. Audited. |
| `GET /packages/{org}/{name}/{version}/download` | public | The tarball. Sends `Deprecation`, `Sunset`, `Link` and `X-Veld-Latest` headers where they apply. A yanked version still downloads. |
| `POST /packages/{org}/{name}/deprecate` | write, owner or admin | Deprecate every live version in a `range` (`message`, optional `sunset`). One audit row per changed version. |
| `POST /packages/{org}/{name}/{version}/deprecate` | write, owner or admin | Deprecate one version; an empty or blank `message` clears it (answer says so; clearing nothing is not audited). Audited. |
| `POST /packages/{org}/{name}/{version}/yank` | write, owner or admin | Yank with a required `reason`. 409 when already yanked. Audited. |
| `DELETE /packages/{org}/{name}/{version}/yank` | write, owner or admin | Restore a yanked version. 409 when not yanked. Audited. |
| `DELETE /packages/{org}/{name}/{version}` | delete, owner | Unpublish a version (the number is never reused: a later publish of it answers 409; its download answers 410). Audited. |
| `GET /healthz`, `GET /readyz` | none | Probes, outside `/api/v1`. See Health probes. They are exempt from every rate limit. |

Every other path serves the web UI (`GET`) or is refused.

## Request log, headers and CORS

Every request writes one JSON line to stderr: `request_id`, `method`, `path` (never the query
string), `status`, `bytes` and `duration_ms`. A safe incoming `X-Request-ID` header (letters, digits,
`.`, `_`, `-`; up to 64 characters) is kept, otherwise a new ID is made, and the response always
carries `X-Request-ID`. Tokens, passwords and email addresses are never logged. A rate-limit lockout
is one such line with status 429; it is logged, not audited.

Every response carries `Content-Security-Policy` (scripts from the registry itself only, styles from
itself and inline, images from itself and `data:`, no framing), `X-Content-Type-Options: nosniff` and
`Referrer-Policy: no-referrer`. `Strict-Transport-Security` is added only when `base_url` is an
`https://` URL, so a plain-HTTP development server is not pinned to HTTPS.

CORS: only the registry's own origin is allowed by default. `CORS_ALLOWED_ORIGINS` adds exact
origins (`https://host[:port]`; wildcards are rejected at start-up). An allowed origin may use GET, POST,
PUT, PATCH, DELETE and OPTIONS and may read the `Retry-After` and `X-Request-ID` response headers.

## Sessions and accounts

A login creates a session row; logging out, `logout-all` and a password change end sessions on the
server, so a stolen cookie stops working. API tokens (`vtk_...`) are separate and survive all three.
Failed logins and failed 2FA codes are counted per account over 15 minutes; a lockout is answered
with 429 and shows in the request log as a 429 line (it is logged, not audited).

Registration answers reveal whether an email address or username is already taken (a 409
conflict). This is a known trade-off: the sign-up limit per address bounds probing, and the
answer is what lets a person pick a free name.

Registration mode `domain` needs email set up (`SMTP_HOST` and `SMTP_FROM`); without it the
server refuses to start, because the address must be proven. The sign-up checks the domain of the
address the person types, and the account is **read-only until the address is verified**: it can sign
in, read, resend the verification email, change its password and log out (also everywhere), but
every other write (create an organization or a token, publish, change visibility, yank, add a
member, set up two-factor, accept an invitation) answers 403 with "verify your email address first".
The rule covers API tokens too. Modes `open` and `closed` are unchanged; an account made by an
administrator (`admin create-user`) is verified already. Switching an existing registry to `domain`
makes its unverified accounts read-only until they verify.

A session cookie that has ended (expired, or ended by logout, `logout-all` or a password change) on a
route where a login is optional is treated as a visitor who is not signed in, and the response clears
the cookie (`Set-Cookie` with `Max-Age=0`, same attributes as logout). Routes that need a login still
answer 401, and API tokens are not affected.

## Two-factor secrets

Two-factor (TOTP) secrets are encrypted in the database with AES-256-GCM when a key is set
(`--totp-key`, `VELD_TOTP_KEY` or `totp_key`: 32 random bytes as base64 or 64 hexadecimal
characters; `openssl rand -base64 32`). A malformed key stops start-up.

- Key set: new secrets are stored encrypted (the value starts with `enc:v1:`), and at start-up the
  plain secrets already in the database are encrypted in one transaction. Each value is bound to its
  account, so a copy in another row does not open.
- Key unset: secrets stay plain and the server prints a warning at start.
- A stored encrypted secret with no key, or the wrong key, stops start-up with a message. Two-factor
  is never switched off silently.
- Key lost: the secrets cannot be recovered. An operator clears them, and each user sets up
  two-factor again:
  `UPDATE users SET totp_enabled=false, totp_secret='', pending_totp_secret='';`
  (add `WHERE id = ...` to clear one account). Keep the key with the database backups.

## Audit log

An org owner reads the org's audit log at `GET /orgs/{org}/audit`. A row is written in the same
transaction as the change it records, so a failed or refused change leaves no row, and a change that
does not alter anything (setting a visibility to the value it has) records nothing. Rows are never
updated or deleted and never hold a password, a password hash, a token or an email address.

| Action | When | Target | Detail |
|---|---|---|---|
| `org.create` | org created | org name | |
| `member.add`, `member.role`, `member.remove` | membership changes | username | `role`, `previous_role` |
| `org.transfer` | ownership transferred | new owner's username | `previous_role` (the new owner's), `actor_previous_role`, `actor_new_role`, `target_new_role` |
| `org.default_visibility` | org default visibility changed | org name | `visibility`, `previous` |
| `package.publish` | version published | `@org/name@version` | `size`, `sha256` |
| `package.visibility` | package visibility changed | `@org/name` | `visibility`, `previous` |
| `version.deprecate` | version deprecated or cleared (single or range) | `@org/name@version` | `message`, and for a range `range` and `sunset` |
| `version.yank`, `version.unyank` | version yanked or restored | `@org/name@version` | `reason` (yank only) |
| `version.delete` | version unpublished | `@org/name@version` | |
| `deployment.record` | deployment recorded | `@org/name` | `environment`, `version`, `previous` |
| `token.create`, `token.delete` | API token created or deleted (on the token's org, if it has one; otherwise account-level) | token id | `name`, and for create `scopes`, `parent_token_id` |

Account-level events have no org, so they are not on any org's page; they are stored with the user as
the actor: `totp.enable`, `totp.disable`, `password.change` and `session.logout_all` (detail
`sessions_ended`), and `user.create` (made by `admin create-user`, no actor, detail the new user's id).

## Invitations

Nobody joins an organization without agreeing. An owner or admin invites a registered user
(`POST /orgs/{org}/invitations`, or the older `POST /orgs/{org}/members`, which now answers 202 with the
invitation for a person who is not a member yet). The invitation holds the org, the invitee, the role, who
invited and when; it expires after 14 days. The invitee lists theirs at `GET /invitations` and accepts or
declines; accepting makes them a member with the invited role in one transaction. Declining, cancelling and
expiry delete the invitation. Pending invitees are not members: the org page does not list them, and
member e-mail addresses are shown only to members. If the inviter has lost the right to grant the role
by the time the invitee accepts (removed, or demoted below admin), the invitation is void (409). When
e-mail is set up the invitee gets one notice; without e-mail nothing is sent and the invitee finds the
invitation under `GET /invitations`. Creating invitations is limited per account (`RATE_INVITATIONS_PER_ACCOUNT`,
default 20 per hour). The schema is migration `0850`.

## Upgrading

The schema is created and migrated on start from numbered files in `internal/server/db/migrations`.
Migrations are one-way, so back up first (`deploy/README.md`, Backup). A database that has
tables but no migration ledger (one made by the last server before migrations) is adopted: the
baseline `0001` is recorded as applied without being run, and `0002` then adds what that old schema
lacks (`tokens.parent_token_id`, `package_versions.deleted_at` and the case-insensitive unique
indexes on users), so an adopted database ends with the same schema as a fresh one. If two accounts
differ only by letter case, `0002` stops start-up with a message and changes nothing; merge or
rename them, then start again. After the upgrade:

1. Start the server once so the schema is migrated, then run `veld-registry verify` (it never migrates).
2. Registration is `closed` by default: an upgraded registry that let anyone sign up stops doing so
   unless `REGISTRATION_MODE=open` (or `domain`) is set.
3. Tarballs published before content-addressed storage keep their old keys and keep working. Move them
   with `veld-registry migrate-storage --dry-run`, then `veld-registry migrate-storage` (see Operator
   commands). It is optional, safe to repeat, and can run while the server is up.
4. Migrations 0202 to 0204 run on this upgrade. 0202 deletes the outstanding e-mail verification links (tokens are now stored as a SHA-256 hash, so a user asks for a new one with `resend-verification`). 0203 adds `users.credentials_changed_at`: a pending 2FA sign-in started before a password change or logout-all is refused. 0204 adds an index for the sweep that deletes sessions that ended more than a week ago, run at login.
5. The Rust client and the `veld` CLI need no change: every new response field is optional and
   `deprecated` stays a string.

## Operator commands

`veld-registry` with no arguments, or with flags, runs the server (`serve`). The other commands
take the same `--config`, `--dsn`, `--storage` and `--secret` settings as the server. Settings that only the running server uses (registration, limits, CORS, proxies, SMTP) are not read by them:

```bash
veld-registry admin create-user --email you@example.com --username admin < password-file
veld-registry verify --dsn "$VELD_DSN" --storage /data/packages
veld-registry migrate-storage --dry-run --dsn "$VELD_DSN" --storage /data/packages
veld-registry migrate-storage --dsn "$VELD_DSN" --storage /data/packages
veld-registry admin seed-demo --yes-load-demo-data --dsn "$VELD_DSN" --storage /data/packages
```

- `admin create-user` makes an account without the HTTP API, so it works while registration is
  closed. The password is read from stdin (first line, its line ending removed), never from
  argv. The command prints the username, never the email. The account is created as email-verified.
- `verify` checks every stored tarball that is not deleted against the sha256 and size recorded at
  publish. It prints each `missing:` or `corrupt:` problem and exits 1 if there is any.
- `verify` never creates or migrates the schema: a database that has no schema, or is behind this
  binary, is an error. Start the server once (`serve`) to migrate it first.
- `admin orphan-blobs` finds stored tarballs that no version row refers to (live, yanked or deleted),
  left behind when a crash hit between writing a file and recording its version. By default it only
  lists them (one line each, then the count and total size) and changes nothing. With `--delete` it
  removes them, one at a time under the same per-blob lock a publish takes, re-checking under the lock
  that no version row has claimed the file meanwhile, so it cannot race a publish. `--min-age`
  (default `1h`) skips files written more recently, so a file being written right now is never
  listed. It opens the database read-only and never migrates the schema. Only `*.tar.gz` files and
  leftover `.tmp-*` files in the storage folder are considered; nothing else is touched.
- `migrate-storage` moves tarballs stored under their old path keys to content-addressed blob keys
  (see Tarball storage). Each file is checked against its recorded sha256 first; a missing or
  mismatched file stays on its old key, keeps serving, and is counted as left. `--dry-run` reports what
  would move and changes nothing: it opens the database read-only and does not migrate the schema. A
  real run applies pending schema migrations first, like the server. It is safe to run again (it
  finds only what is left) and exits 1 when any version is left. In the container:
  `docker compose exec -T registry veld-registry migrate-storage --dry-run`.
- `admin seed-demo` loads demo data for the graduation demo, only when given `--yes-load-demo-data`;
  without the flag it refuses and does nothing. The server never runs it at start-up. It creates three
  accounts (`demo-owner`, `demo-dev`, `demo-partner`, e-mails `owner@demo.invalid`, `dev@demo.invalid`,
  `partner@demo.invalid`, all with the password `demo-password-2024`), the organizations `demo-platform`
  and `demo-partner`, the library `@demo-platform/common-types` (1.0.0, 1.1.0, 2.0.0), the services
  `orders-service` and `payments-service` (1.0.0 and 1.1.0) and the partner's `storefront-service`,
  with their dependencies and `consumes`. It deprecates `common-types` below 2.0.0, yanks
  `payments-service` 1.0.0 and records deployments in `staging` and `production`. It works through
  the registry's own HTTP API (on a loopback port, for the length of the command), so every rule
  applies. Running it again keeps what exists and prints `already there` for it. The shared password
  is public: use a throw-away registry, never a real one. It sends no e-mail.
- Exit status: 0 on success and for `-h`, 2 for a bad command-line flag (as before), 1 for any other error.

In the container: `docker compose exec -T registry veld-registry verify`.

## Health probes

- `GET /healthz`: 200 while the process serves HTTP.
- `GET /readyz`: 200 when the database answers within 2 seconds, otherwise 503 with no detail.

Neither needs credentials. The Docker image's HEALTHCHECK uses `/readyz`. Operations for backup,
restore and the Compose stack are in `deploy/README.md`.

## Tarball storage

Tarballs are content-addressed. An upload is stored once at
`blobs/sha256/<first two hex digits>/<sha256>.tar.gz` under the tarball directory, and
the version row points at that key. Identical bytes share one file. The upload is
checked against its sha256 before anything is written, and the write itself is atomic
(temporary file, then rename). A download that finds its file moved by a migration is
retried once under the new key. A download reads the whole file and checks its size and
sha256 against the database before any byte is sent: a mismatch is a logged 500, never
the corrupt bytes. Versions published before this layout keep their old keys and keep
working.

A file is removed only when no live (not deleted) version references it. Deleting a
version, and the cleanup after a lost publish race, run under a per-key PostgreSQL
advisory lock, so a publish and a delete of the last reference cannot interleave.

Legacy files are moved to their blob keys by `veld-registry migrate-storage` (it calls
`blobs.Store.MigrateLegacy`, package `internal/server/blobs`). It verifies each file against its
recorded sha256 first, skips (and counts as failed) any file that does not match, and is safe to
run again. It is not run at start-up. A yanked version shares its blob like any other: the file
stays until the last live version that uses it is deleted, and a yanked version still downloads.

## Yanking a version

`POST /api/v1/packages/{org}/{name}/{version}/yank` with `{"reason": "..."}` (owner or admin;
the reason is required) yanks a version. `DELETE .../{version}/yank` (owner or admin) restores it.

- A yanked version stays downloadable by its exact number, so existing lockfiles keep working.
- It is hidden from new resolution: its listing entry has `"yanked": true`, `yank_reason`, and
  `deprecated` set to `yanked: <reason>` when the version has no deprecation message of its own.
- It is never the package's `latest_version`.
- Yanking a version that is yanked, or unyanking one that is not, answers 409.

## Deprecating versions

`POST /api/v1/packages/{org}/{name}/deprecate` (owner or admin) deprecates every live version
in a range: `{"range": "<2.0.0", "message": "use 2.x", "sunset": "2027-06-01T00:00:00Z"}`.
The range uses Cargo's syntax (`^1.2`, `~1.2.3`, `1.*`, `>=1, <2`). `message` is required;
`sunset` is an optional RFC 3339 date. An empty message is refused with 400: the range route only
deprecates. The response lists the versions it changed.

`POST .../{version}/deprecate` sets or clears one version: `{"message": "use 2.x"}` deprecates it
(trimmed, at most 500 characters), and an empty or blank message clears the deprecation and its
sunset. That is the only way to undo a deprecation. The answer says `deprecation cleared`, or
`version is not deprecated; nothing to clear` (200, no audit row) when there was nothing to clear.

Nothing is deprecated automatically. Publishing a new major version answers with a
`suggestion` that gives the one command to deprecate the older majors.

### Notice to dependents

When e-mail is configured, a deprecation (one version or a range) sends one e-mail to the owners
of each organization that has a live package version depending on a deprecated version, found
through the dependents index. A dependency range that does not accept the deprecated version
(`^2.0` against a deprecated 1.0.0) is not told; a range the registry cannot read is.

- The deprecating organization itself is never mailed.
- Only owners with a verified e-mail address are mailed.
- A person who owns several affected organizations gets one e-mail for the deprecation.
- The same versions with the same message are never mailed to a person twice (the table
  `deprecation_notices` remembers them); a changed message is a new deprecation. A mail that
  fails to send gives its claim back, so a repeat of the deprecation mails again.
- Without SMTP settings nothing is sent and nothing is recorded. Clearing a deprecation sends nothing.
- Mail goes out in the background; it never changes the answer to the deprecation request.

- A deprecated version's download carries `Deprecation: true`, `Sunset` (when a sunset is set)
  and `Link: <...>; rel="successor-version"` (the newest stable version).
- Every download and version listing carries `X-Veld-Latest`: the newest version that is
  not yanked, not deprecated and not a pre-release.
- A version listing entry has `sunset_at` and `sunset_passed`. A passed sunset is advice only:
  the registry never refuses a download because of it.

## Service metadata

A package is a service when its `veld-package.toml` has a `[service]` table:

```toml
[service]
consumes = ["@acme/users", "@acme/billing"]
```

`consumes` is optional and lists the `@org/name` services this service calls; each must be
valid, not the service itself, and listed once (otherwise publish answers 422). Every version
listing entry has `kind` (`service`, or `unknown` when there is no `[service]` table) and
`consumes`. Versions published before this metadata existed read as `unknown`.

## Breaking-change check on publish

A service writes the publish tool's breaking-change check (`veld diff` against the last published
contract) into `veld-package.toml`:

```toml
[check]
breaking = true

[signatures]
"Users.get" = "<signature>"
```

The registry reads both tables from the validated manifest, stores the verdict and the signatures
verbatim, and never computes them. A malformed `[signatures]` table (an empty name, or a value that is
too long) is a 422 like any invalid manifest.

- Only a service (a package with a `[service]` table) is checked. For any other package, or a manifest
  without `[check]`, the status is `not_checked`.
- `check_status` is `passed`, `breaking` (a breaking change with a major version bump), or
  `bump_required` (a breaking change without one). The publish response carries `check_status`
  and, for `bump_required`, a `warnings` list.
- `bump_required` is only a warning while `VERSION_CHECK_ENFORCE` (or `version_check_enforce` in the config file) is off. When it is on, the
  publish answers 422 and stores nothing.
- The `[signatures]` table of a service is kept even without `[check]`: it is the baseline for the next check.
- Versions published before the check existed read as `not_checked`.

## Dependents

`GET /api/v1/packages/{org}/{name}/dependents` lists the live versions of other packages whose
`[dependencies]` name this package: `{"package", "version", "range", "yanked"}`. The registry
indexes each published version's dependencies when it is published. A dependent the caller
cannot see (a private package) is left out, as if it did not exist.

## Deployments

CI records the version of a package that runs in an environment:
`POST /api/v1/packages/{org}/{name}/deployments` with `{"environment": "prod", "version": "1.2.0"}`
(owner or admin). Recording an environment again replaces its version. The version must exist and not
be deleted; a yanked version may be recorded. `GET` on the same path lists `{environment, version,
recorded_at}` for each environment, and follows the package's visibility.

## Tests

```bash
go vet ./... && go test ./...
```

The database tests (`internal/server/*_db_test.go`) run the server in-process against PostgreSQL.
They skip unless `VELD_TEST_DSN` names a server whose role can create databases. Each test creates
its own database (name prefix `VELD_TEST_DB_PREFIX`, default `veld_test_`) and drops it afterwards:

```bash
VELD_TEST_DSN='postgres://veld:veld@127.0.0.1:45432/veld?sslmode=disable' go test ./...
```

The schema is applied from numbered files in `internal/server/db/migrations` (see the README
there for the file rules and the number ranges reserved per workstream).

The end-to-end test (`apps/veld/tests/registry_e2e.rs`, the tests named `*_against_the_real_registry`)
builds this server and drives the real `veld` binary against it. It needs `go` and PostgreSQL, in
one of two ways:

```bash
# 1. A running server, for example a container. The test needs `psql` on the PATH. It creates a
#    database of its own with a random name for each test and drops it afterwards.
docker run -d --name veld-postgres -p 55432:5432 \
  -e POSTGRES_USER=veld -e POSTGRES_PASSWORD=veld -e POSTGRES_DB=veld postgres:17-alpine
VELD_PG_URL='postgres://veld:veld@127.0.0.1:55432/veld?sslmode=disable' \
  cargo test -p veld --test registry_e2e

# 2. The server binaries (initdb, pg_ctl): the test starts a throwaway cluster itself.
VELD_PG_BIN=/usr/lib/postgresql/17/bin cargo test -p veld --test registry_e2e
```

With neither, the tests skip with a message; with `VELD_REQUIRE_TOOLCHAINS=1` they fail instead.
The admin role needs `CREATEDB`.

### Against a running registry

One of these tests also runs against a registry that is already there, such as staging. It needs no `go` and no PostgreSQL:

```bash
VELD_STAGING_URL=https://registry.example.com VELD_STAGING_ORG=team VELD_STAGING_TOKEN=vtk_... \
  cargo test -p veld --test registry_e2e publishing
```

It logs in, publishes `@team/veldit_money` and `@team/veldit_billing`, which depends on it, and asks `veld impact` who depends on the first. Each run publishes a new version and yanks it at the end. The token needs the scopes `read` and `write` and belongs to a member of the organisation. The name of the organisation must be one that a contract can write after `use @`: no `-`.
