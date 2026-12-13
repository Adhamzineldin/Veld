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

It also enforces size limits (32 MB upload, 128 MB unpacked, 5000 entries), rejects non-regular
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
| SMTP | | `SMTP_HOST`, `SMTP_USERNAME`, `SMTP_PASSWORD`, `SMTP_FROM` | `smtp.*` | disabled |

`--config path` selects a config file; otherwise `registry.config.json` in the working directory is used.
The schema is created automatically on first start.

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

Legacy files are moved to their blob keys by `blobs.Store.MigrateLegacy` (package
`internal/server/blobs`). It verifies each file against its recorded sha256 first, skips
(and counts as failed) any file that does not match, and is safe to run again. It is not
run at start-up yet; the command that calls it is added separately.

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
