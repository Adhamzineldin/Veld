#!/usr/bin/env bash
# Tests restore.sh against a fake `docker`: nothing real is started or changed.
# A bad dump or archive must be refused before the registry is stopped or any live
# data is touched, and a good restore must stop the registry before the swap.
#
#   ./test-restore.sh
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
fails=0

mkdir -p "$work/bin"
cat > "$work/bin/docker" <<'FAKE'
#!/usr/bin/env bash
echo "docker $*" >> "$FAKE_LOG"
case "$*" in
  *"inspect -f {{.State.Running}}"*) [ -f "$FAKE_STATE/stopped" ] && echo false || echo true ;;
  *"inspect -f {{.State.Health.Status}}"*) echo healthy ;;
  *"ps -q"*) echo cid ;;
  *"stop registry"*) touch "$FAKE_STATE/stopped" ;;
  *"pg_restore -l"*) cat >/dev/null; [ -z "${FAKE_LIST_FAIL:-}" ] || exit 1 ;;
  *"pg_restore"*) cat >/dev/null; [ -z "${FAKE_RESTORE_FAIL:-}" ] || exit 1 ;;
esac
exit 0
FAKE
chmod +x "$work/bin/docker"

# new_case NAME: a data folder with a live package and a backup folder with a good pair.
new_case() {
  c="$work/$1"
  mkdir -p "$c/data/packages" "$c/backup" "$c/pkg"
  echo live > "$c/data/packages/live.tgz"
  echo new > "$c/pkg/new.tgz"
  tar -C "$c/pkg" -cf "$c/backup/packages.tar" .
  echo "a dump" > "$c/backup/db.dump"
  printf 'POSTGRES_PASSWORD=x\nVELD_DATA_DIR=%s\n' "$c/data" > "$c/env"
  export FAKE_LOG="$c/log" FAKE_STATE="$c/state"
  mkdir -p "$FAKE_STATE"; : > "$FAKE_LOG"
  seal "$c"
}
seal() { (cd "$1/backup" && sha256sum db.dump packages.tar > manifest.sha256); }

run_restore() {
  PATH="$work/bin:$PATH" VELD_ENV_FILE="$c/env" bash "$here/restore.sh" "$c/backup" --yes > "$c/out" 2>&1
}
check() { # check DESCRIPTION CONDITION-EXIT-CODE
  if [ "$2" -eq 0 ]; then echo "ok   $1"; else echo "FAIL $1"; fails=$((fails + 1)); fi
}
untouched() { # the registry never stopped, no database dropped, live package intact
  ! grep -q "stop registry" "$c/log" && ! grep -q "DROP DATABASE IF EXISTS veld WITH" "$c/log" \
    && [ -f "$c/data/packages/live.tgz" ]
}

new_case unreadable_tar
echo "not a tar" > "$c/backup/packages.tar"; seal "$c"
run_restore; rc=$?
[ $rc -ne 0 ]; check "unreadable archive is refused" $?
untouched; check "unreadable archive changes nothing" $?

new_case unreadable_dump
FAKE_LIST_FAIL=1 run_restore; rc=$?
[ $rc -ne 0 ]; check "dump pg_restore cannot list is refused" $?
untouched; check "unreadable dump changes nothing" $?

new_case failing_restore
FAKE_RESTORE_FAIL=1 run_restore; rc=$?
[ $rc -ne 0 ]; check "a failing pg_restore fails the script" $?
untouched; check "a failing pg_restore leaves the live data" $?
[ ! -e "$c/data/packages.restore-new" ]; check "a failing pg_restore leaves no scratch folder" $?

new_case good
run_restore; rc=$?
[ $rc -eq 0 ]; check "a good restore succeeds" $?
[ -f "$c/data/packages/new.tgz" ] && [ ! -e "$c/data/packages/live.tgz" ]; check "the package folder is replaced" $?
[ ! -e "$c/data/packages.restore-new" ] && [ ! -e "$c/data/packages.restore-old" ]; check "no scratch folders remain" $?
stop_line=$(grep -n "stop registry" "$c/log" | head -1 | cut -d: -f1)
drop_line=$(grep -n "DROP DATABASE IF EXISTS veld WITH" "$c/log" | head -1 | cut -d: -f1)
[ -n "$stop_line" ] && [ -n "$drop_line" ] && [ "$stop_line" -lt "$drop_line" ]; check "the registry stops before the live database is dropped" $?
grep -q "ALTER DATABASE veld_restore RENAME TO veld" "$c/log"; check "the temporary database is renamed over the live one" $?

[ "$fails" -eq 0 ] || { echo "$fails check(s) failed"; exit 1; }
echo "all restore checks passed"
