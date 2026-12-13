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
| PostgreSQL DSN (required) | `--dsn` | `VELD_DSN` | `dsn` | |
| Tarball directory | `--storage` | `VELD_STORAGE` | `storage` | `./packages` |
| JWT secret, 16+ chars (required) | `--secret` | `VELD_SECRET` | `secret` | |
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
| Rate limits (per minute, hour or 15 minutes, see the example config) | | `RATE_LOGIN_PER_IP`, `RATE_LOGIN_FAILURES`, `RATE_REGISTER_PER_IP`, `RATE_2FA_FAILURES`, `RATE_TOKENS_PER_ACCOUNT`, `RATE_PUBLISH_PER_TOKEN` | `rate_limits.*` | 10, 5, 5, 5, 20, 30 |

`--config path` selects a config file; otherwise `registry.config.json` in the working directory is used.
The schema is created automatically on first start.

## Running with PostgreSQL

```bash
createdb veld
export VELD_DSN='postgres://veld:secret@localhost:5432/veld?sslmode=disable'
export VELD_SECRET="$(openssl rand -hex 32)"
go run ./cmd/veld-registry --addr :8080
```

Terminate TLS in front of the registry (the CLI requires `https` except for localhost).
Create a user with `POST /api/v1/auth/register`, an org with `POST /api/v1/orgs`, and an API token
(`vtk_...`, scope `write` to publish) with `POST /api/v1/tokens`.

## Docker

```bash
docker build -t veld-registry .
docker run -p 8080:8080 -v veld-data:/data \
  -e VELD_DSN='postgres://veld:secret@db:5432/veld?sslmode=disable' \
  -e VELD_SECRET="$(openssl rand -hex 32)" veld-registry
```

## Operator commands

`veld-registry` with no arguments, or with flags, runs the server (`serve`). The other commands
take the same `--config`, `--dsn`, `--storage` and `--secret` settings as the server. Settings that only the running server uses (registration, limits, CORS, proxies, SMTP) are not read by them:

```bash
veld-registry admin create-user --email you@example.com --username admin < password-file
veld-registry verify --dsn "$VELD_DSN" --storage /data/packages
```

- `admin create-user` makes an account without the HTTP API, so it works while registration is
  closed. The password is read from stdin (first line, its line ending removed), never from
  argv. The command prints the username, never the email.
- `verify` checks every stored tarball that is not deleted against the sha256 and size recorded at
  publish. It prints each `missing:` or `corrupt:` problem and exits 1 if there is any.
- `verify` never creates or migrates the schema: a database that has no schema, or is behind this
  binary, is an error. Start the server once (`serve`) to migrate it first.
- Exit status: 0 on success and for `-h`, 2 for a bad command-line flag (as before), 1 for any other error.

In the container: `docker compose exec -T registry veld-registry verify`.

## Health probes

- `GET /healthz`: 200 while the process serves HTTP.
- `GET /readyz`: 200 when the database answers within 2 seconds, otherwise 503 with no detail.

Neither needs credentials. The Docker image's HEALTHCHECK uses `/readyz`. Operations for backup,
restore and the Compose stack are in `deploy/README.md`.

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
