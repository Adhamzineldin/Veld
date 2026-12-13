#!/usr/bin/env bash
# Back up the registry: a PostgreSQL dump, the package tarballs and a sha256 manifest.
#
#   ./backup.sh [backup-root]     default backup root: ./backups
#
# Order matters: the database is dumped first, then the storage folder is archived.
# Every tarball a dump row points to is then in the archive (the archive may hold a
# few extra files published after the dump, never fewer). The manifest lets
# restore.sh check the files before anything is changed.
set -euo pipefail
# The dump holds password hashes, token hashes and TOTP secrets: create every file
# and folder readable by this user only, whatever the caller's umask is.
umask 077
. "$(dirname "${BASH_SOURCE[0]}")/lib.sh"

root="$(to_posix "${1:-$DEPLOY_DIR/backups}")"
stamp="$(date -u +%Y%m%dT%H%M%SZ)"
out="$root/veld-$stamp"
mkdir -p "$out"

echo "backup: dumping the database"
dc exec -T postgres pg_dump -U veld -d veld -Fc --no-owner > "$out/db.dump"

echo "backup: archiving package tarballs"
mkdir -p "$VELD_DATA_DIR/packages"
tar -C "$VELD_DATA_DIR/packages" -cf "$out/packages.tar" .

(cd "$out" && sha256sum db.dump packages.tar > manifest.sha256)
echo "backup: wrote $out"
echo "backup: $(du -h "$out/db.dump" | cut -f1) database, $(du -h "$out/packages.tar" | cut -f1) packages"
