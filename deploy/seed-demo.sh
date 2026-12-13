#!/usr/bin/env bash
# Fill a registry with demo data through its public API: one organization, two
# users with roles, an API token and a few sample packages.
#
#   ./seed-demo.sh                          seed through the public API
#   SEED_ACCOUNTS=admin ./seed-demo.sh      make the users with `admin create-user`
#
# The public API needs open registration (REGISTRATION_MODE=open). With closed
# registration (the default) use SEED_ACCOUNTS=admin, which works through the
# operator command. Re-running is safe: names that already exist are kept.
# Needs curl, tar, sha256sum and openssl. No jq.
set -euo pipefail
. "$(dirname "${BASH_SOURCE[0]}")/lib.sh"

base="${REGISTRY_URL:-$(env_value VELD_BASE_URL)}"
base="${base%/}"
[ -n "$base" ] || die "set REGISTRY_URL (for example http://localhost) or VELD_BASE_URL in the env file"
accounts="${SEED_ACCOUNTS:-api}"
case "$accounts" in api|admin) ;; *) die "SEED_ACCOUNTS must be api or admin" ;; esac

org="demo-acme"
owner="demo-owner"
member="demo-dev"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

# json_field JSON KEY: the first string value of KEY, without a JSON parser.
json_field() { printf '%s' "$1" | grep -o "\"$2\":\"[^\"]*\"" | head -n 1 | cut -d'"' -f4; }

# api METHOD PATH [TOKEN] [curl args...]: prints the body; the HTTP status goes
# to a file, read back with api_status (a subshell cannot set a variable for its caller).
api() {
  local method="$1" path="$2" token="${3:-}"
  shift 3 || shift $#
  local auth=()
  [ -n "$token" ] && auth=(-H "Authorization: Bearer $token")
  local out
  out="$(curl -sS -o "$work/body" -w "%{http_code}" -X "$method" "$base$path" "${auth[@]}" "$@")" || die "cannot reach $base"
  printf "%s" "$out" > "$work/status"
  cat "$work/body"
}

api_status() { cat "$work/status"; }

new_password() { openssl rand -hex 12; }

# make_account USERNAME EMAIL PASSWORD
make_account() {
  local user="$1" email="$2" pw="$3" body
  if [ "$accounts" = "admin" ]; then
    local msg
    if msg="$(printf '%s' "$pw" | dc exec -T registry veld-registry admin create-user --email "$email" --username "$user" 2>&1)"; then
      echo "seed: created $user"
    elif printf '%s' "$msg" | grep -q "already taken"; then
      echo "seed: $user already exists"
    else
      die "admin create-user failed for $user: $msg"
    fi
    return
  fi
  body="$(api POST /api/v1/auth/register "" -H 'Content-Type: application/json' \
    --data "{\"email\":\"$email\",\"username\":\"$user\",\"password\":\"$pw\"}")"
  case "$(api_status)" in
    201) echo "seed: registered $user" ;;
    409) echo "seed: $user already exists" ;;
    *) die "registration of $user failed with HTTP $(api_status): $body (registration is closed? use SEED_ACCOUNTS=admin)" ;;
  esac
}

# login USERNAME PASSWORD -> session token on stdout
login() {
  local email="$1" pw="$2" body
  body="$(api POST /api/v1/auth/login "" -H 'Content-Type: application/json' \
    --data "{\"email\":\"$email\",\"password\":\"$pw\"}")"
  [ "$(api_status)" = "200" ] || die "login as $email failed with HTTP $(api_status): $body"
  json_field "$body" token
}

# publish SESSION_TOKEN ORG NAME VERSION: builds a small v2 package and uploads it.
publish() {
  local token="$1" name="$2" version="$3" dir="$work/pkg-$2-$3" sum body
  mkdir -p "$dir/contracts"
  printf 'service %s {\n  version %s\n}\n' "$name" "$version" > "$dir/contracts/$name.veld"
  sum="$(sha256sum "$dir/contracts/$name.veld" | cut -d' ' -f1)"
  cat > "$dir/veld-package.toml" <<TOML
name = "@$org/$name"
version = "$version"
language = "2"
description = "Demo $name package"

[files]
"contracts/$name.veld" = "$sum"
TOML
  tar --no-recursive -czf "$dir.tgz" -C "$dir" veld-package.toml contracts/"$name".veld
  body="$(curl -sS -o "$work/body" -w '%{http_code}' -X POST "$base/api/v1/packages" \
    -H "Authorization: Bearer $token" \
    --form-string "manifest={\"org\":\"$org\",\"name\":\"$name\",\"version\":\"$version\"}" \
    -F "tarball=@$dir.tgz")"
  case "$body" in
    201|200) echo "seed: published @$org/$name@$version" ;;
    409) echo "seed: @$org/$name@$version already published" ;;
    *) die "publish of @$org/$name@$version failed with HTTP $body: $(cat "$work/body")" ;;
  esac
}

owner_pw="$(new_password)"
member_pw="$(new_password)"
make_account "$owner" "$owner@demo.invalid" "$owner_pw"
make_account "$member" "$member@demo.invalid" "$member_pw"

session="$(login "$owner@demo.invalid" "$owner_pw")"
[ -n "$session" ] || die "no session token for $owner"

body="$(api POST /api/v1/orgs "$session" -H 'Content-Type: application/json' \
  --data "{\"name\":\"$org\",\"display_name\":\"Demo Acme\"}")"
case "$(api_status)" in
  201) echo "seed: created org $org" ;;
  409) echo "seed: org $org already exists" ;;
  *) die "creating org $org failed with HTTP $(api_status): $body" ;;
esac

body="$(api POST "/api/v1/orgs/$org/members" "$session" -H 'Content-Type: application/json' \
  --data "{\"username\":\"$member\",\"role\":\"member\"}")"
case "$(api_status)" in
  200|201|204|409) echo "seed: $member is a member of $org" ;;
  *) die "adding $member to $org failed with HTTP $(api_status): $body" ;;
esac

body="$(api POST /api/v1/tokens "$session" -H 'Content-Type: application/json' \
  --data "{\"name\":\"demo-publish\",\"scopes\":[\"write\"],\"expires_days\":30}")"
publish_token="$(json_field "$body" token)"
[ -n "$publish_token" ] || die "could not create a publish token: HTTP $(api_status) $body"

publish "$publish_token" orders 1.0.0
publish "$publish_token" orders 1.1.0
publish "$publish_token" billing 0.1.0

echo
echo "Demo accounts (shown once, store them now):"
echo "  owner:  $owner  password: $owner_pw"
echo "  member: $member  password: $member_pw"
echo "Organization: $org. Packages: @$org/orders 1.0.0 and 1.1.0, @$org/billing 0.1.0."
