#!/usr/bin/env bash
# Restore a backup made by backup.sh. This replaces the database and the package
# tarballs, so it refuses to run without --yes.
#
#   ./restore.sh <backup-folder> --yes
#
# Steps: check the sha256 manifest and that the dump and the archive can be read (nothing is
# changed if a check fails), load the dump into a temporary database and unpack the packages
# beside the live folder (the live data is still untouched if either fails), stop the
# registry, swap both in, start the registry,
# then run `verify` inside it.
set -euo pipefail
. "$(dirname "${BASH_SOURCE[0]}")/lib.sh"

[ -n "${1:-}" ] || die "usage: restore.sh <backup-folder> --yes"
src="$(to_posix "$1")"
[ -d "$src" ] || die "usage: restore.sh <backup-folder> --yes (no folder at $1)"
[ "${2:-}" = "--yes" ] || die "this replaces the database and package files; re-run with --yes"

echo "restore: checking the manifest"
(cd "$src" && sha256sum -c manifest.sha256) || die "manifest check failed; nothing was changed"

# A hash proves the files are the ones that were written, not that they can be read:
# a failed pg_dump still hashes. Prove both archives are readable before touching
# anything, then build the new database and the new folder beside the live ones.
echo "restore: checking that the archives can be read"
tar -tf "$src/packages.tar" >/dev/null || die "packages.tar cannot be read; nothing was changed"

echo "restore: starting PostgreSQL"
dc up -d postgres
wait_healthy postgres
dc exec -T postgres pg_restore -l < "$src/db.dump" >/dev/null \
  || die "db.dump cannot be read by pg_restore; nothing was changed"

pkgs="$VELD_DATA_DIR/packages"
fresh="$VELD_DATA_DIR/packages.restore-new"
old="$VELD_DATA_DIR/packages.restore-old"

echo "restore: unpacking package tarballs beside the live folder"
rm -rf "$fresh"
mkdir -p "$fresh"
if ! tar -C "$fresh" -xf "$src/packages.tar"; then
  rm -rf "$fresh"
  die "could not unpack packages.tar; nothing was changed"
fi
# The registry runs as uid 10001. Extraction keeps the owner recorded in the archive,
# so when run as root, hand the files back to that user; otherwise publishes fail.
if [ "$(id -u)" = 0 ]; then chown -R 10001:10001 "$fresh"; fi

echo "restore: loading the database into a temporary database"
dc exec -T postgres psql -U veld -d postgres -v ON_ERROR_STOP=1 \
  -c "DROP DATABASE IF EXISTS veld_restore WITH (FORCE)" \
  -c "CREATE DATABASE veld_restore OWNER veld"
if ! dc exec -T postgres pg_restore -U veld -d veld_restore --no-owner --exit-on-error < "$src/db.dump"; then
  dc exec -T postgres psql -U veld -d postgres -c "DROP DATABASE IF EXISTS veld_restore WITH (FORCE)" || true
  rm -rf "$fresh"
  die "pg_restore failed; the live database and package folder were not changed"
fi

echo "restore: stopping the registry"
dc stop registry >/dev/null || die "could not stop the registry; nothing was replaced"
if service_running registry; then
  die "the registry is still running; nothing was replaced"
fi

echo "restore: swapping in the restored database and package folder"
dc exec -T postgres psql -U veld -d postgres -v ON_ERROR_STOP=1 \
  -c "DROP DATABASE IF EXISTS veld WITH (FORCE)" \
  -c "ALTER DATABASE veld_restore RENAME TO veld"
mkdir -p "$pkgs"
rm -rf "$old"
mv "$pkgs" "$old"
mv "$fresh" "$pkgs"
rm -rf "$old"

echo "restore: starting the stack"
dc up -d
wait_healthy registry

echo "restore: verifying stored files"
dc exec -T registry veld-registry verify
echo "restore: done"
