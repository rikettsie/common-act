#!/usr/bin/env bash
# Redirect domains (0050): a community's own domain, easy to remember,
# redirects permanently to its subdomain, path included. The app and the
# links in emails stay on the base domain. Runs on the server, through
# `just redirect-prod`.
#
#   ops/redirect.sh add <subdomain> <domain> [<domain>...]
#   ops/redirect.sh remove <domain>
#   ops/redirect.sh list
#
# Each domain also gets its www. form. The Caddy files live in
# caddy/sites.d/, outside the repository: real domains identify a building.
# Caddy's configuration is validated before every reload, and a change that
# does not validate is undone, so a mistake never breaks the next restart.
set -euo pipefail

readonly APP_DIR=/srv/common-act
readonly SITES="$APP_DIR/caddy/sites.d"
readonly DOMAIN_RE='^([a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,63}$'
readonly SUBDOMAIN_RE='^[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?$'
cd "$APP_DIR"

set -a
# shellcheck source=/dev/null
. ./.env
set +a
: "${DOMAIN:?DOMAIN is not set in .env}"

usage() {
    echo "usage: $0 add <subdomain> <domain> [<domain>...] | remove <domain> | list" >&2
    exit 1
}

check_domain() {
    [[ "$1" =~ $DOMAIN_RE ]] || { echo "not a domain name: '$1'" >&2; exit 1; }
    [[ "$1" != "$DOMAIN" && "$1" != *".$DOMAIN" ]] || {
        echo "'$1' is the platform's own domain" >&2
        exit 1
    }
}

caddy() { ./ops/compose.sh exec -T caddy caddy "$@"; }

# Validates Caddy's whole configuration, then reloads it. On failure, runs
# the undo command given and reports the error.
apply() {
    local undo="$1"
    if caddy validate --config /etc/caddy/Caddyfile --adapter caddyfile >/dev/null 2>&1; then
        caddy reload --config /etc/caddy/Caddyfile --adapter caddyfile
        return
    fi
    eval "$undo"
    echo "Caddy's configuration did not validate: the change was undone" >&2
    exit 1
}

add() {
    [[ $# -ge 2 ]] || usage
    local subdomain="$1"
    shift
    [[ "$subdomain" =~ $SUBDOMAIN_RE ]] || { echo "not a subdomain: '$subdomain'" >&2; exit 1; }
    local hosts=() domain
    for domain in "$@"; do
        domain="${domain,,}"
        domain="${domain#www.}"
        check_domain "$domain"
        hosts+=("$domain" "www.$domain")
    done
    local first="${1,,}"
    first="${first#www.}"
    local file="$SITES/$first.caddy"
    local backup=""
    if [[ -f "$file" ]]; then
        backup="$(mktemp)"
        cp "$file" "$backup"
    fi
    local list
    list="$(printf '%s, ' "${hosts[@]}")"
    {
        echo "# Redirect domains of the community at $subdomain.$DOMAIN (ops/redirect.sh)."
        echo "${list%, } {"
        echo "	redir https://$subdomain.$DOMAIN{uri} permanent"
        echo "}"
    } > "$file"
    if [[ -n "$backup" ]]; then
        apply "cp '$backup' '$file'; rm -f '$backup'"
        rm -f "$backup"
    else
        apply "rm -f '$file'"
    fi
    echo "redirecting ${hosts[*]} to https://$subdomain.$DOMAIN"
}

remove() {
    [[ $# -eq 1 ]] || usage
    local domain="${1,,}"
    domain="${domain#www.}"
    check_domain "$domain"
    local file="$SITES/$domain.caddy"
    [[ -f "$file" ]] || { echo "no redirect file for $domain" >&2; exit 1; }
    local backup
    backup="$(mktemp)"
    cp "$file" "$backup"
    rm -f "$file"
    apply "cp '$backup' '$file'"
    rm -f "$backup"
    echo "redirect of $domain removed"
}

list() {
    local file found=0
    for file in "$SITES"/*.caddy; do
        [[ -e "$file" ]] || continue
        found=1
        local hosts target
        hosts="$(grep -v '^#' "$file" | head -1 | sed 's/ {$//')"
        target="$(grep -o 'https://[^{]*' "$file" | head -1)"
        echo "$hosts -> $target"
    done
    [[ $found -eq 1 ]] || echo "no redirect domain"
}

case "${1:-}" in
    add) shift; add "$@" ;;
    remove) shift; remove "$@" ;;
    list) list ;;
    *) usage ;;
esac
