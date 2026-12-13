# Veld Registry: operator runbook

The stack is PostgreSQL 17, the registry, and Caddy in front for HTTPS. Everything runs
from `docker-compose.yml` in this folder. Data lives in one folder on the host
(`VELD_DATA_DIR`, default `./data`), so backups and moves are one copy.

Requirements: Docker with Compose v2, and for a domain, ports 80 and 443 reaching this host.
The scripts need bash, curl, tar and sha256sum (Git Bash on Windows works).

## Install

1. Copy the env file and fill it in. Never commit `.env`.
   ```bash
   cp .env.example .env
   # set POSTGRES_PASSWORD and VELD_SECRET: openssl rand -hex 24 / openssl rand -hex 32
   # set SITE_ADDRESS and VELD_BASE_URL: https://registry.example.com for production
   ```
   For a local try-out use `SITE_ADDRESS=http://localhost`, `VELD_BASE_URL=http://localhost`.
2. Make the data folder writable by the registry (it runs as uid 10001 on Linux):
   ```bash
   mkdir -p data/packages && sudo chown -R 10001:10001 data/packages
   ```
   On Docker Desktop (Windows, macOS) the bind mount needs no chown.
3. Start the stack and wait for it to be healthy:
   ```bash
   docker compose up -d --build
   docker compose ps          # registry should show "healthy" after about 30 s
   ```
4. Create the first account. The operator command is the way in, and it works whatever
   `REGISTRATION_MODE` says (closed is the default, so sign-up is refused until you change it). The
   password is read from stdin, never from the command line.
   ```bash
   printf '%s' "$ADMIN_PASSWORD" | docker compose exec -T registry \
     veld-registry admin create-user --email you@example.com --username admin
   ```
   The new account is created as email-verified.
5. Check the site: `curl -s https://registry.example.com/readyz` prints `{"status":"ready"}`.

Probes: `GET /healthz` says the process is up. `GET /readyz` checks the database and
answers 503 when it cannot reach it. Both need no login and are not rate limited.
The image's healthcheck runs `veld-registry healthcheck`, which resolves the listen address from
`VELD_ADDR` or the config file (a wildcard host is probed on 127.0.0.1). A `--addr` flag on the
container command is not seen by the probe, so set the address with `VELD_ADDR` or the file.

## Upgrade

1. Back up first (see Backup). Migrations run on start and are one-way.
2. Pull the new source and rebuild:
   ```bash
   docker compose up -d --build
   docker compose ps          # wait until the registry shows "healthy" (the schema is migrated by then)
   docker compose exec -T registry veld-registry verify
   ```
   `verify` never migrates: if the schema is not up to date it fails, so run it after the start.
3. **Registration is closed by default.** `REGISTRATION_MODE` is read by the registry: `closed`
   (the default) refuses sign-up and accounts come from `admin create-user`, `open` lets anyone
   sign up, `domain` lets only addresses at `REGISTRATION_DOMAINS` sign up. An existing registry
   that was open closes sign-up on this upgrade unless `.env` sets `REGISTRATION_MODE=open`.
4. A registry upgrade does not change the stored tarballs; `verify` should report zero problems.
5. **Move old tarballs to content-addressed keys (optional, once).** Packages published before
   this layout keep working under their old keys. To move them, preview and then run:
   ```bash
   docker compose exec -T registry veld-registry migrate-storage --dry-run
   docker compose exec -T registry veld-registry migrate-storage
   docker compose exec -T registry veld-registry verify
   ```
   Back up first. A file that does not match its recorded sha256 is left where it is, still serves,
   and makes the command exit 1; fix or restore it and run the command again. It is safe to repeat.

## Backup

```bash
./backup.sh                      # writes ./backups/veld-<UTC time>/
./backup.sh /mnt/backups/veld    # or another folder
```

A backup folder holds `db.dump` (PostgreSQL custom format), `packages.tar` (all tarballs)
and `manifest.sha256`. By default (`BACKUP_STOP_REGISTRY=1`) the script stops the registry, dumps
the database, archives the files, and starts the registry again, even if a step fails. Stopping
it means no publish or delete can change the folder between the dump and the archive, so the files
cover every row in the dump. The registry is down for that window (seconds for a small registry).
`BACKUP_STOP_REGISTRY=0` keeps it up; then a version deleted between the dump and the archive is
listed in the dump but missing from the archive, and `verify` reports it. The folder and its files
are created readable by the operator only (umask 077).
**A backup holds password hashes, token hashes and TOTP secrets. Store it like the database
itself: encrypted, access-controlled, off the host.**

On Linux, run the scripts as root (`sudo ./backup.sh`). The registry writes its tarballs as uid
10001 with mode 0600, so a normal host user cannot read them and the archive step fails. This is
not tested on Linux yet; the drill below ran on Docker Desktop only.

Schedule it with cron or Task Scheduler, and copy the folders off the machine. Keep the
backups for as long as your recovery target needs.

## Restore

```bash
./restore.sh ./backups/veld-20261213T004550Z --yes
```

The script checks `manifest.sha256` first, and stops before it changes anything if the check
fails. It then stops the registry and refuses to go on if the stop fails or the registry is still
running, replaces the database and the package folder, starts the stack, and runs `verify`.
`--yes` is required because the current data is replaced. On Linux, run it as root: it hands the
restored package files back to uid 10001 (untested on Linux, see Backup).

Restore into a new host: copy the `.env` (same `POSTGRES_PASSWORD`, `VELD_SECRET` and `VELD_TOTP_KEY`, see
Rotate secrets), copy the backup folder, run `docker compose up -d --build`, then `restore.sh`.

## Verify

```bash
docker compose exec -T registry veld-registry verify
```

It checks every stored tarball that has not been deleted against the sha256 and size recorded
at publish. It prints each problem (`missing:` or `corrupt:`) and exits non-zero if there is
any. Run it after a restore, after a disk problem, and from cron as a health check.

## Clean up orphaned package files

A crash between writing a tarball and recording its version can leave a file in the package
folder that no version refers to. It costs disk space and harms nothing else. The command lists
such files by default and deletes only when told to:

```bash
docker compose exec -T registry veld-registry admin orphan-blobs            # list: count and size, changes nothing
docker compose exec -T registry veld-registry admin orphan-blobs --delete   # delete what the listing showed
```

A file counts as an orphan only when no version row holds its key (live, yanked or deleted) and it
was last written more than `--min-age` ago (default `1h`), so a publish in progress is never
touched. Deleting takes the same per-file lock a publish takes and re-checks it, so it is safe
while the registry is serving. Look at the list first; run `verify` afterwards.

## Seed a demo

```bash
REGISTRY_URL=https://registry.example.com ./seed-demo.sh          # public API
SEED_ACCOUNTS=admin ./seed-demo.sh                                  # closed registration
```

It creates `demo-owner` and `demo-dev`, the organization `demo-acme`, a publish token, and
three sample packages. The generated passwords are printed once. Re-running keeps existing
names; to re-run against accounts that already exist, pass their passwords in
`SEED_OWNER_PASSWORD` and `SEED_MEMBER_PASSWORD`. The public API needs `REGISTRATION_MODE=open`;
with closed registration use `SEED_ACCOUNTS=admin`. Do not seed a production registry.

## Rotate secrets

- **VELD_SECRET** (signs login sessions): change it in `.env`, then `docker compose up -d`.
  Every browser or CLI login session ends, and users sign in again. API tokens (`vtk_...`) and
  TOTP secrets are not affected, because they are stored as hashes or in the database, not signed
  with this key.
- **VELD_TOTP_KEY** (encrypts two-factor secrets in the database): keep it with your backups. With
  the key set, the registry encrypts the plain secrets at its next start. Start with a wrong or
  missing key while encrypted secrets exist and the registry refuses to start. A lost key cannot be
  recovered: clear the secrets (`UPDATE users SET totp_enabled=false, totp_secret='',
  pending_totp_secret='';`) and every user sets up two-factor again. Do not change the key to rotate
  it; clear the secrets first, or keep the old key.
- **POSTGRES_PASSWORD**: change the password inside PostgreSQL first
  (`docker compose exec postgres psql -U veld -c "ALTER USER veld PASSWORD '...'"`), then
  change `.env` and run `docker compose up -d`. The registry reads it from `VELD_DSN`.
- **SMTP_PASSWORD**: change it at the mail provider and in `.env`, then `docker compose up -d`.
- **An API token**: delete it through the API (`DELETE /api/v1/tokens/{id}`) and create a new one.

## Trust and limits

- `TRUSTED_PROXIES` is the Caddy container's fixed address (`172.30.10.10/32`, see the subnet in
  `docker-compose.yml`). When the registry reads it, only that address may set `X-Forwarded-For`.
  Change the subnet and this value together.
- Caddy serves the site. The registry port is not published to the host.

## Restore drill (unlogged estimates)

Run once on Docker Desktop (Windows 11), with the stack on bind mounts on D:, three demo packages,
and a 20 KB database dump. **No log was kept for these numbers. No drill script, timing log or command list is committed,
so they cannot be reproduced.** The download and login rows have no record at all. Replace this
table with the output of a logged drill before relying on it.

| Step | Time |
|---|---|
| First `docker compose up -d --build` (cold image build, Go module download) | 1 min 44 s |
| Stack healthy after a fresh start (PostgreSQL initialises, registry starts) | 39 to 46 s |
| `backup.sh` (dump plus archive) | 3 s |
| Wipe (`down -v` and data folders removed) | 5 s |
| `restore.sh --yes` (fresh PostgreSQL, restore, start, verify) | 1 min 45 s |
| `verify` after restore | 3 of 3 tarballs OK |
| Downloads after restore, sha256 against the values before the wipe | 3 of 3 identical |
| Login with a restored account | 200 |

Restore time grows with the size of the dump and of `packages.tar`. Re-measure on the real host
and update this table after the first real restore.

## Settings in .env

Every setting of the registry is passed through `docker-compose.yml`; the names, defaults and
meaning are in `.env.example` and in `registry/README.md`. `TRUSTED_PROXIES` defaults to the Caddy
container's fixed address, so the registry reads the client address from the `X-Forwarded-For`
header that Caddy sets and from nobody else.
