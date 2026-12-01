#!/bin/sh
set -eu

# Resolve runtime configuration from environment variables with secure defaults.
AEROTAB_WEB_BIN="${AEROTAB_WEB_BIN:-/usr/local/bin/aerotab-web}"
AEROTAB_DATA_DIR="${AEROTAB_DATA_DIR:-/data}"
AEROTAB_WEB_UI_DIR="${AEROTAB_WEB_UI_DIR:-/app/ui/dist}"
AEROTAB_WEB_BIND="${AEROTAB_WEB_BIND:-0.0.0.0:7443}"
AEROTAB_WEB_TLS_CERT="${AEROTAB_WEB_TLS_CERT:-}"
AEROTAB_WEB_TLS_KEY="${AEROTAB_WEB_TLS_KEY:-}"
AEROTAB_WEB_TLS_SAN="${AEROTAB_WEB_TLS_SAN:-DNS:localhost,IP:127.0.0.1}"
AEROTAB_WEB_ALLOW_LOCAL_SHELL="${AEROTAB_WEB_ALLOW_LOCAL_SHELL:-false}"
AEROTAB_WEB_ALLOW_SERIAL="${AEROTAB_WEB_ALLOW_SERIAL:-false}"
AEROTAB_WEB_ALLOW_TUNNELS="${AEROTAB_WEB_ALLOW_TUNNELS:-false}"
AEROTAB_WEB_ALLOW_MCP="${AEROTAB_WEB_ALLOW_MCP:-true}"

log_info() {
  printf '[aerotab-entrypoint] %s\n' "$1" >&2
}

die() {
  printf '[aerotab-entrypoint] ERROR: %s\n' "$1" >&2
  exit 1
}

is_true() {
  case "$1" in
    1|true|TRUE|yes|YES|on|ON) return 0 ;;
    *) return 1 ;;
  esac
}

ensure_tls_pair() {
  if [ -n "$AEROTAB_WEB_TLS_CERT" ] && [ -z "$AEROTAB_WEB_TLS_KEY" ]; then
    die "AEROTAB_WEB_TLS_CERT is set without AEROTAB_WEB_TLS_KEY"
  fi
  if [ -z "$AEROTAB_WEB_TLS_CERT" ] && [ -n "$AEROTAB_WEB_TLS_KEY" ]; then
    die "AEROTAB_WEB_TLS_KEY is set without AEROTAB_WEB_TLS_CERT"
  fi

  if [ -n "$AEROTAB_WEB_TLS_CERT" ] && [ -n "$AEROTAB_WEB_TLS_KEY" ]; then
    [ -r "$AEROTAB_WEB_TLS_CERT" ] || die "TLS certificate not readable: $AEROTAB_WEB_TLS_CERT"
    [ -r "$AEROTAB_WEB_TLS_KEY" ] || die "TLS private key not readable: $AEROTAB_WEB_TLS_KEY"
    return 0
  fi

  tls_dir="${AEROTAB_DATA_DIR%/}/tls"
  AEROTAB_WEB_TLS_CERT="${tls_dir}/cert.pem"
  AEROTAB_WEB_TLS_KEY="${tls_dir}/key.pem"

  if [ ! -f "$AEROTAB_WEB_TLS_CERT" ] || [ ! -f "$AEROTAB_WEB_TLS_KEY" ]; then
    command -v openssl >/dev/null 2>&1 || die "openssl is required to generate self-signed TLS certificates"
    mkdir -p "$tls_dir"
    umask 077
    openssl req -x509 -newkey ec \
      -pkeyopt ec_paramgen_curve:prime256v1 \
      -nodes -days 365 \
      -subj "/CN=aerotab-web" \
      -addext "subjectAltName=${AEROTAB_WEB_TLS_SAN}" \
      -keyout "$AEROTAB_WEB_TLS_KEY" \
      -out "$AEROTAB_WEB_TLS_CERT" >/dev/null 2>&1
    chmod 0600 "$AEROTAB_WEB_TLS_KEY"
    chmod 0644 "$AEROTAB_WEB_TLS_CERT"
    log_info "Generated self-signed TLS certificate in ${tls_dir} (SAN: ${AEROTAB_WEB_TLS_SAN})."
    log_info "For public deployments, mount CA-signed certificates via AEROTAB_WEB_TLS_CERT and AEROTAB_WEB_TLS_KEY."
  fi
}

main() {
  [ -x "$AEROTAB_WEB_BIN" ] || die "aerotab-web binary not found or not executable: $AEROTAB_WEB_BIN"
  mkdir -p "$AEROTAB_DATA_DIR"
  ensure_tls_pair

  export AEROTAB_DATA_DIR
  export AEROTAB_WEB_UI_DIR

  # Never pass AEROTAB_WEB_PASSWORD as CLI argument; aerotab-web reads it from env safely.
  set -- \
    --bind "$AEROTAB_WEB_BIND" \
    --data-dir "$AEROTAB_DATA_DIR" \
    --ui-dir "$AEROTAB_WEB_UI_DIR" \
    --tls-cert "$AEROTAB_WEB_TLS_CERT" \
    --tls-key "$AEROTAB_WEB_TLS_KEY"

  bind_host="${AEROTAB_WEB_BIND%:*}"
  case "$bind_host" in
    127.0.0.1|localhost|"[::1]") ;;
    *) set -- "$@" --allow-remote-bind ;;
  esac

  if is_true "$AEROTAB_WEB_ALLOW_LOCAL_SHELL"; then
    set -- "$@" --allow-local-shell
  fi
  if is_true "$AEROTAB_WEB_ALLOW_SERIAL"; then
    set -- "$@" --allow-serial
  fi
  if is_true "$AEROTAB_WEB_ALLOW_TUNNELS"; then
    set -- "$@" --allow-tunnels
  fi
  if is_true "$AEROTAB_WEB_ALLOW_MCP"; then
    set -- "$@" --allow-mcp
  else
    set -- "$@" --disable-mcp
  fi

  exec "$AEROTAB_WEB_BIN" "$@"
}

main "$@"
