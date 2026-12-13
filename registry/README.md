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

It also enforces size limits (5 MB upload, 20 MB unpacked, 1,000 files; see the table below), rejects non-regular
entries and unsafe paths, and checks the publisher is an owner or admin of the org. When SMTP is
configured, publishing also needs a verified email address (403 until verified).

## Configuration

Precedence (highest first): flags, environment variables, `registry.config.json`, defaults.
See `registry.config.example.json`.

| Setting | Flag | Env | Config key | Default |
|---|---|---|---|---|
| Listen address | `--addr` | `VELD_ADDR` | `addr` | `:8080` |
| PostgreSQL DSN (required) | `--dsn` | `VELD_DSN` | `dsn` | |
| Tarball directory | `--storage` | `VELD_STORAGE` | `storage` | `./packages` |
| JWT secret, 16+ chars (required) | `--secret` | `VELD_SECRET` | `secret` | |
| Public URL for email links | | `VELD_BASE_URL` | `base_url` | |
| SMTP | | `SMTP_HOST`, `SMTP_USERNAME`, `SMTP_PASSWORD`, `SMTP_FROM` | `smtp.*` | disabled |
| Largest upload | `--max-upload-bytes` | `MAX_UPLOAD_BYTES` | `max_upload_bytes` | `5242880` (5 MB) |
| Largest unpacked package | `--max-unpacked-bytes` | `MAX_UNPACKED_BYTES` | `max_unpacked_bytes` | `20971520` (20 MB) |
| Most files per package | `--max-package-files` | `MAX_PACKAGE_FILES` | `max_package_files` | `1000` |

Each limit must be positive and at most 1 TiB (bytes) or 1,048,576 (files); the server refuses to start otherwise.
| Storage quota per organization (0 = none) | `--org-quota-bytes` | `ORG_QUOTA_BYTES` | `org_quota_bytes` | `1073741824` (1 GB) |
| Who may register | `--registration` | `REGISTRATION_MODE` | `registration` | `closed` (`open`, `domain` or `closed`) |
| Email domains for `domain` registration | `--registration-domains` | `REGISTRATION_DOMAINS` | `registration_domains` | none (comma-separated; required in `domain` mode) |
| Trusted reverse proxies (addresses or CIDR ranges) | | `TRUSTED_PROXIES` (comma-separated) | `trusted_proxies` | none |
| Rate limits (attempts per window) | | `RATE_LOGIN_PER_IP`, `RATE_LOGIN_FAILURES`, `RATE_REGISTER_PER_IP`, `RATE_2FA_FAILURES`, `RATE_TOKENS_PER_ACCOUNT`, `RATE_PUBLISH_PER_TOKEN` | `rate_limits.*` | see below |
| Browser origins allowed to call the API from another site (exact `https://host[:port]`, comma-separated; a default port is dropped, wildcards are rejected at startup) | `--cors-allowed-origins` | `CORS_ALLOWED_ORIGINS` | `cors_allowed_origins` | none (same-origin only) |

`--config path` selects a config file; otherwise `registry.config.json` in the working directory is used.
Registration is closed by default: after an upgrade, sign-up stays closed until `registration` is set to `open` or `domain`.
In `domain` mode only addresses at the listed domains (exact match, case-insensitive) can register.
Every request writes one JSON line to stderr: `request_id`, `method`, `path` (never the query string), `status`, `bytes` and `duration_ms`. A safe incoming `X-Request-ID` header (letters, digits, `.`, `_`, `-`; up to 64 characters) is kept, otherwise a new ID is made. The response always carries `X-Request-ID`. Tokens, passwords and email addresses are never logged.
Every response carries `Content-Security-Policy` (scripts and styles only from the registry itself, no framing), `X-Content-Type-Options: nosniff` and `Referrer-Policy: no-referrer`. `Strict-Transport-Security` is added only when `base_url` is an `https://` URL, so a plain-HTTP development server is not pinned to HTTPS.
The schema is created automatically on first start.

### Sessions and rate limits

- A login is a server-side session. Logout ends it; `POST /api/v1/auth/change-password` ends every other session of the account; `POST /api/v1/auth/logout-all` ends all of them. API tokens (`vtk_`) are not affected. A session JWT issued before this version has no session and is refused: each user logs in once again.
- Rate limits are in memory, per server instance, and answer `429` with `Retry-After`. Defaults: 10 logins a minute per client address (`login_per_ip_per_minute`); 5 failed passwords per account in 15 minutes (`login_failures_per_account`); 5 registrations an hour per address (`register_per_ip_per_hour`); 5 failed 2FA codes per account in 15 minutes (`two_factor_failures_per_account`); 20 API tokens an hour per account (`tokens_per_account_per_hour`); 30 publishes an hour per API token (`publish_per_token_per_hour`). A zero or unset count takes its default.
- The client address is the TCP peer. Only when the peer is listed in `TRUSTED_PROXIES` is the right-most `X-Forwarded-For` entry that is not itself trusted used instead. Leave the list empty unless a proxy you run sits in front of the registry.
- A TOTP code is accepted once. A code for the same or an earlier time step is refused after it was used.

## Running with PostgreSQL

```bash
createdb veld
export VELD_DSN='postgres://veld:secret@localhost:5432/veld?sslmode=disable'
export VELD_SECRET="$(openssl rand -hex 32)"
go run ./cmd/veld-registry --addr :8080 --registration open
```

Sign-up is closed by default, so the first run needs `--registration open` (or `REGISTRATION_MODE=open`) to create the first user. Set it back to `closed` once the users exist.

Terminate TLS in front of the registry (the CLI requires `https` except for localhost).
Create a user with `POST /api/v1/auth/register`, an org with `POST /api/v1/orgs`, and an API token
(`vtk_...`, scope `write` to publish) with `POST /api/v1/tokens`.

Visibility: a package is `public` or `private`. A private package is shown only to members of its
org (others get 404). An org owner or admin sets it with `PATCH /api/v1/packages/{org}/{name}`
(`{"visibility": "public"}`), and sets the default for new packages of the org with
`PATCH /api/v1/orgs/{org}` (`{"default_visibility": "private"}`). New organizations default to `public`.

## Docker

```bash
docker build -t veld-registry .
docker run -p 8080:8080 -v veld-data:/data \
  -e VELD_DSN='postgres://veld:secret@db:5432/veld?sslmode=disable' \
  -e VELD_SECRET="$(openssl rand -hex 32)" \
  -e REGISTRATION_MODE=open veld-registry
```

`REGISTRATION_MODE=open` lets the first user register; remove it once the users exist.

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
