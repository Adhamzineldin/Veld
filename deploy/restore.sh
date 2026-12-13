#!/usr/bin/env bash
# Restore a backup made by backup.sh. This replaces the database and the package
# tarballs, so it refuses to run without --yes.
#
#   ./restore.sh <backup-folder> --yes
#
# Steps: check the sha256 manifest (nothing is changed if it fails), stop the
# registry, replace the database, replace the package folder, start the registry,
# then run `verify` inside it.
set -euo pipefail
. "$(dirname "${BASH_SOURCE[0]}")/lib.sh"

[ -n "${1:-}" ] || die "usage: restore.sh <backup-folder> --yes"
src="$(to_posix "$1")"
[ -d "$src" ] || die "usage: restore.sh <backup-folder> --yes (no folder at $1)"
[ "${2:-}" = "--yes" ] || die "this replaces the database and package files; re-run with --yes"

echo "restore: checking the manifest"
(cd "$src" && sha256sum -c manifest.sha256) || die "manifest check failed; nothing was changed"

echo "restore: stopping the registry"
dc stop registry >/dev/null || die "could not stop the registry; nothing was replaced"
if service_running registry; then
  die "the registry is still running; nothing was replaced"
fi

echo "restore: starting PostgreSQL"
dc up -d postgres
wait_healthy postgres

echo "restore: replacing the database"
dc exec -T postgres psql -U veld -d postgres -v ON_ERROR_STOP=1 \
  -c "DROP DATABASE IF EXISTS veld WITH (FORCE)" \
  -c "CREATE DATABASE veld OWNER veld"
dc exec -T postgres pg_restore -U veld -d veld --no-owner --exit-on-error < "$src/db.dump"

echo "restore: replacing package tarballs"
mkdir -p "$VELD_DATA_DIR/packages"
find "$VELD_DATA_DIR/packages" -mindepth 1 -delete
tar -C "$VELD_DATA_DIR/packages" -xf "$src/packages.tar"
# The registry runs as uid 10001. Extraction keeps the owner recorded in the archive,
# so when run as root, hand the files back to that user; otherwise publishes fail.
if [ "$(id -u)" = 0 ]; then chown -R 10001:10001 "$VELD_DATA_DIR/packages"; fi

echo "restore: starting the stack"
dc up -d
wait_healthy registry

echo "restore: verifying stored files"
dc exec -T registry veld-registry verify
echo "restore: done"
