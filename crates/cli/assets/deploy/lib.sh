releases="$base/releases"
shared="$base/shared"
site="/etc/nginx/sites-available/$app"
upstream="/etc/nginx/conf.d/$app-upstream.conf"

log() { printf '  %s\n' "$*"; }
fail() { printf 'error: %s\n' "$*" >&2; exit 1; }

live_port() { cat "$base/live-port" 2>/dev/null || true; }

live_release() {
  local p
  p=$(live_port)
  if [ -n "$p" ]; then basename "$(readlink "$base/run/$p")"; fi
}

list_releases() { ls -1 "$releases" 2>/dev/null | grep -E '^[0-9]{14}$' | sort || true; }

lock() {
  exec 9>"$base/.lock"
  flock -n 9 || fail "another deploy is running on this server"
}

migrate() {
  (cd "$releases/$1" && runuser -u "$app" -- env APP_ENV=production CHY_MIGRATE="$2" "./$app" </dev/null)
}

healthy() {
  local i
  for i in $(seq 1 "$health_timeout"); do
    if curl -fs -m 5 -o /dev/null "http://127.0.0.1:$1$health_path"; then return 0; fi
    sleep 1
  done
  return 1
}

write_upstream() {
  printf 'upstream %s_upstream {\n    server 127.0.0.1:%s;\n    keepalive 64;\n}\n' "$app" "$1" > "$upstream"
}

activate() {
  local old next
  old=$(live_port)
  next=$port
  if [ "$old" = "$port" ]; then next=$((port + 1)); fi
  systemctl stop "$app@$next" 2>/dev/null || true
  ln -sfn "$releases/$1" "$base/run/$next" || return 1
  log "starting $1 on port $next"
  systemctl start "$app@$next" || return 1
  if ! healthy "$next"; then
    journalctl -u "$app@$next" -n 40 --no-pager >&2 || true
    systemctl stop "$app@$next" || true
    printf 'error: %s did not become healthy; visitors still get the version from before\n' "$1" >&2
    return 1
  fi
  write_upstream "$next"
  if ! { nginx -t -q && systemctl reload nginx; }; then
    if [ -n "$old" ]; then write_upstream "$old"; else rm -f "$upstream"; fi
    systemctl stop "$app@$next" || true
    printf 'error: Nginx refused its configuration; visitors still get the version from before\n' >&2
    return 1
  fi
  echo "$next" > "$base/live-port"
  ln -sfn "$releases/$1" "$base/current"
  systemctl enable "$app@$next" >/dev/null 2>&1 || true
  if [ -n "$old" ]; then
    sleep 1
    log "stopping $app on port $old once its requests are done"
    systemctl disable "$app@$old" >/dev/null 2>&1 || true
    systemctl stop "$app@$old" || true
  fi
}
