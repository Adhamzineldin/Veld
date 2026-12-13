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
4. Create the first account. Registration is closed by default, so the operator
   command is the way in. The password is read from stdin, never from the command line:
   ```bash
   printf '%s' "$ADMIN_PASSWORD" | docker compose exec -T registry \
     veld-registry admin create-user --email you@example.com --username admin
   ```
   The new account is not email-verified. (The command does not verify it.)
5. Check the site: `curl -s https://registry.example.com/readyz` prints `{"status":"ready"}`.

Probes: `GET /healthz` says the process is up. `GET /readyz` checks the database and
answers 503 when it cannot reach it. Both need no login and are not rate limited.

## Upgrade

1. Back up first (see Backup). Migrations run on start and are one-way.
2. Pull the new source and rebuild:
   ```bash
   docker compose up -d --build
   docker compose exec -T registry veld-registry verify
   ```
3. **Registration closes by default.** `.env.example` sets `REGISTRATION_MODE=closed`, so after
   an upgrade new accounts come from `admin create-user`, not from sign-up. To keep open sign-up,
   set `REGISTRATION_MODE=open` in `.env` and run `docker compose up -d`. This setting is enforced
   by the server only from the release that adds it (see Open items); check the release notes
   before you announce the upgrade to users.
4. A registry upgrade does not change the stored tarballs; `verify` should report zero problems.

## Backup

```bash
./backup.sh                      # writes ./backups/veld-<UTC time>/
./backup.sh /mnt/backups/veld    # or another folder
```

A backup folder holds `db.dump` (PostgreSQL custom format), `packages.tar` (all tarballs)
and `manifest.sha256`. The database is dumped first, then the files are archived, so the
files always cover every row in the dump. **A backup holds password hashes, token hashes and
TOTP secrets. Store it like the database itself: encrypted, access-controlled, off the host.**

Schedule it with cron or Task Scheduler, and copy the folders off the machine. Keep the
backups for as long as your recovery target needs.

## Restore

```bash
./restore.sh ./backups/veld-20261213T004550Z --yes
```

The script checks `manifest.sha256` first, and stops before it changes anything if the check
fails. It then stops the registry, replaces the database and the package folder, starts the
stack, and runs `verify`. `--yes` is required because the current data is replaced.

Restore into a new host: copy the `.env` (same `POSTGRES_PASSWORD` and `VELD_SECRET`, see
Rotate secrets), copy the backup folder, run `docker compose up -d --build`, then `restore.sh`.

## Verify

```bash
docker compose exec -T registry veld-registry verify
```

It checks every stored tarball that has not been deleted against the sha256 and size recorded
at publish. It prints each problem (`missing:` or `corrupt:`) and exits non-zero if there is
any. Run it after a restore, after a disk problem, and from cron as a health check.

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
- **POSTGRES_PASSWORD**: change the password inside PostgreSQL first
  (`docker compose exec postgres psql -U veld -c "ALTER USER veld PASSWORD '...'"`), then
  change `.env` and run `docker compose up -d`. The registry reads it from `VELD_DSN`.
- **SMTP_PASSWORD**: change it at the mail provider and in `.env`, then `docker compose up -d`.
- **An API token**: delete it through the API (`DELETE /api/v1/tokens/{id}`) and create a new one.

## Trust and limits

- `TRUSTED_PROXIES` is the Caddy container's fixed address (`172.30.10.10/32`, see the subnet in
  `docker-compose.yml`). Only that address may set `X-Forwarded-For`. Change the subnet and this
  value together.
- Caddy serves the site. The registry port is not published to the host.

## Measured in the local restore drill

Run on Docker Desktop (Windows 11), with the stack on bind mounts on D:, three demo packages,
and a 20 KB database dump. Times are wall clock, from `date +%s`.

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

## Open items

- `REGISTRATION_MODE` and `TRUSTED_PROXIES` are written into the stack now. The registry reads
  them once the matching server changes land. Until then, the API accepts sign-ups whatever
  `.env` says, so treat `REGISTRATION_MODE=closed` as the target, not yet the enforced state.
- Admin-created accounts start unverified, as `CreateUser` has always done. Whether they count as
  verified is an open default; see the team decision list.
