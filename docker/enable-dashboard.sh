#!/bin/sh
# Run in the directory of the existing Blueberry Mail VPS Compose project.
set -eu
release=https://github.com/woodgh/BlueberryMail/releases/download/vps-dashboard-3
image=blueberry-dashboard-amd64.tar.gz
test -f compose.yaml || { echo 'Run in the directory containing the installed compose.yaml.' >&2; exit 1; }
service=$(docker compose ps -q mailserver)
test -n "$service" || { echo 'The current Compose project has no running mailserver.' >&2; exit 1; }
work=$(mktemp -d)
curl -fsSL --retry 2 "$release/$image" -o "$work/$image"
curl -fsSL --retry 2 "$release/$image.sha256" -o "$work/$image.sha256"
(cd "$work" && sha256sum -c "$image.sha256")
docker load -i "$work/$image"
# Keep the installed project name, data volume, port mappings and environment.
current_image=$(docker inspect -f '{{.Config.Image}}' "$service")
case "$current_image" in
    blueberry-mail:vps-test-amd64|blueberry-mail:vps-dashboard-amd64) ;;
    *) echo "Custom image $current_image: set the service image to blueberry-mail:vps-dashboard-amd64 manually." >&2; exit 1 ;;
esac
docker tag blueberry-mail:vps-dashboard-amd64 "$current_image"
docker compose up -d --no-build --pull never --wait mailserver

# Connect to the existing NPM network. An optional override keeps the alias across recreations.
proxy=$(docker ps --format '{{.ID}} {{.Image}}' | awk '$2 ~ /(^|\/)jc21\/nginx-proxy-manager([:@]|$)/ || $2 ~ /^jc21\/nginx-proxy-manager([:@]|$)/ {print $1}')
if [ "$(printf '%s\n' "$proxy" | awk 'NF{n++} END{print n+0}')" = 1 ]; then
    networks=$(docker inspect -f '{{range $n,$v := .NetworkSettings.Networks}}{{println $n}}{{end}}' "$proxy" | awk 'NF && $0!="bridge" && $0!="host" && $0!="none"')
    network=${NPM_NETWORK:-}
    if [ -z "$network" ] && [ "$(printf '%s\n' "$networks" | awk 'NF{n++} END{print n+0}')" = 1 ]; then network=$networks; fi
    if [ -n "$network" ] && printf '%s\n' "$networks" | grep -Fxq -- "$network"; then
        case "$network" in *[!a-zA-Z0-9_.-]*) exit 1;; esac
        if [ ! -e compose.override.yaml ] && [ ! -e compose.override.yml ] && [ ! -e docker-compose.override.yml ] && [ ! -e docker-compose.override.yaml ] && [ -z "${COMPOSE_FILE:-}" ]; then
            cat > "$work/proxy.yaml" <<YAML
services:
  mailserver:
    networks:
      default: {}
      dashboard_proxy:
        aliases: [blueberry-mail-dashboard]
networks:
  dashboard_proxy:
    external: true
    name: "$network"
YAML
            docker compose -f compose.yaml -f "$work/proxy.yaml" config --quiet
            (set -C; cat "$work/proxy.yaml" > compose.override.yaml)
            docker compose up -d --no-build --pull never --wait mailserver
            echo 'Nginx Proxy Manager: forward the dashboard hostname to https://blueberry-mail-dashboard:8443.'
        else
            echo 'Existing Compose overrides preserved. Check that NPM and mailserver share a Docker network.'
        fi
    else
        echo 'To configure proxy networking, rerun with NPM_NETWORK set to the NPM network name.'
    fi
else
    echo 'NPM could not be uniquely identified. Configure your proxy upstream manually.'
fi
port=$(docker compose port mailserver 8443 | head -1 | awk -F: '{print $NF}')
curl -kfsS --max-time 5 "https://127.0.0.1:$port/dashboard" -o /dev/null
echo 'Dashboard is ready locally at /dashboard. For first setup, paste the one-time token into the form.'
