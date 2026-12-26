#!/usr/bin/env bash
# Starts, provisions and stops the loopback servers of the oracle.
#
#   servers.sh up          Stalwart (JMAP, CalDAV) and Radicale (CalDAV)
#   servers.sh user NAME   a fresh Stalwart user and Radicale user NAME
#   servers.sh down        stops both containers
#
# Containers are named $ORACLE_PREFIX-stalwart and $ORACLE_PREFIX-radicale,
# never another session's. Every user's password is $ORACLE_PASS.

set -eu

PREFIX="${ORACLE_PREFIX:-wave4-calendula}"
STALWART_PORT="${ORACLE_STALWART_PORT:-18680}"
RADICALE_PORT="${ORACLE_RADICALE_PORT:-18681}"
STATE="${ORACLE_STATE:?ORACLE_STATE names a directory the servers keep their files in}"
ADMIN_PASS="oracle-admin"
PASS="${ORACLE_PASS:-P!malaya-oracle-2026}"
STALWART_IMAGE="stalwartlabs/stalwart:v0.16-alpine"
RADICALE_IMAGE="tomsquest/docker-radicale:latest"

stalwart_url="http://127.0.0.1:${STALWART_PORT}"

up() {
    mkdir -p "$STATE/radicale"
    printf '{"@type":"RocksDb","path":"/var/lib/stalwart/data"}\n' > "$STATE/stalwart.json"
    chmod 644 "$STATE/stalwart.json"
    docker rm -f "$PREFIX-stalwart" >/dev/null 2>&1 || true
    docker run -d --name "$PREFIX-stalwart" --rm \
        -e "STALWART_RECOVERY_ADMIN=admin:${ADMIN_PASS}" \
        -e "STALWART_PUBLIC_URL=${stalwart_url}" \
        -v "$STATE/stalwart.json:/etc/stalwart/config.json:ro" \
        -p "127.0.0.1:${STALWART_PORT}:8080" \
        "$STALWART_IMAGE" >/dev/null

    : > "$STATE/radicale/users"
    cat > "$STATE/radicale/config" <<'CONF'
[server]
hosts = 0.0.0.0:5232

[auth]
type = htpasswd
htpasswd_filename = /config/users
htpasswd_encryption = plain

[rights]
type = owner_only

[storage]
filesystem_folder = /data/collections
CONF
    chmod 644 "$STATE/radicale/config" "$STATE/radicale/users"
    docker rm -f "$PREFIX-radicale" >/dev/null 2>&1 || true
    docker run -d --name "$PREFIX-radicale" --rm \
        -v "$STATE/radicale:/config:ro" \
        -p "127.0.0.1:${RADICALE_PORT}:5232" \
        "$RADICALE_IMAGE" >/dev/null

    for _ in $(seq 1 60); do
        if curl -fsS -u "admin:${ADMIN_PASS}" "$stalwart_url/.well-known/jmap" >/dev/null 2>&1; then
            break
        fi
        sleep 1
    done
    acc=$(curl -fsSL -u "admin:${ADMIN_PASS}" "$stalwart_url/.well-known/jmap" | jq -r '.accounts | keys[0]')
    echo "$acc" > "$STATE/stalwart.admin"
    curl -fsS -u "admin:${ADMIN_PASS}" -H 'Content-Type: application/json' \
        -d "{\"using\":[\"urn:ietf:params:jmap:core\",\"urn:stalwart:jmap\"],\"methodCalls\":[[\"x:Domain/set\",{\"accountId\":\"$acc\",\"create\":{\"d1\":{\"name\":\"pimalaya.org\"}}},\"0\"]]}" \
        "$stalwart_url/jmap/" | jq -r '.methodResponses[0][1].created.d1.id' > "$STATE/stalwart.domain"
    for _ in $(seq 1 30); do
        code=$(curl -s -o /dev/null -w '%{http_code}' "http://127.0.0.1:${RADICALE_PORT}/" || true)
        if [ "$code" != "000" ]; then
            break
        fi
        sleep 1
    done
    echo "servers up: stalwart $stalwart_url, radicale http://127.0.0.1:${RADICALE_PORT}"
}

user() {
    name="$1"
    acc=$(cat "$STATE/stalwart.admin")
    domain=$(cat "$STATE/stalwart.domain")
    curl -fsS -u "admin:${ADMIN_PASS}" -H 'Content-Type: application/json' \
        -d "{\"using\":[\"urn:ietf:params:jmap:core\",\"urn:stalwart:jmap\"],\"methodCalls\":[[\"x:Account/set\",{\"accountId\":\"$acc\",\"create\":{\"u1\":{\"@type\":\"User\",\"name\":\"$name\",\"domainId\":\"$domain\",\"credentials\":{\"0\":{\"@type\":\"Password\",\"secret\":\"$PASS\"}}}}},\"0\"]]}" \
        "$stalwart_url/jmap/" | jq -e '.methodResponses[0][1].created.u1' >/dev/null
    printf '%s:%s\n' "$name" "$PASS" >> "$STATE/radicale/users"
}

down() {
    docker rm -f "$PREFIX-stalwart" "$PREFIX-radicale" >/dev/null 2>&1 || true
}

case "${1:-}" in
    up) up ;;
    user) user "$2" ;;
    down) down ;;
    *) echo "usage: servers.sh up | user NAME | down" >&2; exit 2 ;;
esac
