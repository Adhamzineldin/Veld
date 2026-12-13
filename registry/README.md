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
| Refuse a service publish with a breaking change and no major bump | | `VERSION_CHECK_ENFORCE` | `version_check_enforce` | `false` (warn only) |
| Public URL for email links | | `VELD_BASE_URL` | `base_url` | |
| SMTP | | `SMTP_HOST`, `SMTP_USERNAME`, `SMTP_PASSWORD`, `SMTP_FROM` | `smtp.*` | disabled |

`--config path` selects a config file; otherwise `registry.config.json` in the working directory is used.
The schema is created automatically on first start.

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
`sunset` is an optional RFC 3339 date. The response lists the versions it changed.
`POST .../{version}/deprecate` still deprecates one version.

Nothing is deprecated automatically. Publishing a new major version answers with a
`suggestion` that gives the one command to deprecate the older majors.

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
- `bump_required` is only a warning while `VERSION_CHECK_ENFORCE` is off. When it is on, the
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
