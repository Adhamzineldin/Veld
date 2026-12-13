#!/usr/bin/env bash
# Back up the registry: a PostgreSQL dump, the package tarballs and a sha256 manifest.
#
#   ./backup.sh [backup-root]     default backup root: ./backups
#
# The database is dumped first, then the storage folder is archived. The registry is
# stopped for both (BACKUP_STOP_REGISTRY=1 by default), so the archive holds every
# tarball a dump row points to. With BACKUP_STOP_REGISTRY=0 the registry stays up and
# that guarantee does not hold (see below). The manifest lets restore.sh check the
# files before anything is changed.
set -euo pipefail
# The dump holds password hashes, token hashes and TOTP secrets: create every file
# and folder readable by this user only, whatever the caller's umask is.
umask 077
. "$(dirname "${BASH_SOURCE[0]}")/lib.sh"

root="$(to_posix "${1:-$DEPLOY_DIR/backups}")"
stamp="$(date -u +%Y%m%dT%H%M%SZ)"
out="$root/veld-$stamp"
mkdir -p "$out"

# By default the registry is stopped for the dump and the archive, so no publish or
# delete can change the folder between the two. It is started again on exit, even
# when a step fails, and only if it was running. BACKUP_STOP_REGISTRY=0 keeps it
# running: then a version deleted between the dump and the archive is listed as
# live in the dump but missing from the archive, and verify reports it.
restart_registry=0
resume_registry() {
  if [ "$restart_registry" = 1 ]; then
    echo "backup: starting the registry again"
    dc start registry >/dev/null || echo "warning: could not start the registry; start it by hand" >&2
    restart_registry=0
  fi
}
trap resume_registry EXIT

if [ "${BACKUP_STOP_REGISTRY:-1}" = 1 ] && service_running registry; then
  echo "backup: stopping the registry for a consistent snapshot (BACKUP_STOP_REGISTRY=0 to keep it up)"
  restart_registry=1 # set first: a failed stop still gets the start on exit
  dc stop registry >/dev/null
fi

echo "backup: dumping the database"
dc exec -T postgres pg_dump -U veld -d veld -Fc --no-owner > "$out/db.dump"

echo "backup: archiving package tarballs"
mkdir -p "$VELD_DATA_DIR/packages"
tar -C "$VELD_DATA_DIR/packages" -cf "$out/packages.tar" .
resume_registry

(cd "$out" && sha256sum db.dump packages.tar > manifest.sha256)
echo "backup: wrote $out"
echo "backup: $(du -h "$out/db.dump" | cut -f1) database, $(du -h "$out/packages.tar" | cut -f1) packages"
