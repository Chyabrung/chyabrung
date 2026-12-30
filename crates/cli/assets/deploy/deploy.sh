mkdir -p "$releases" "$base/run" "$shared/storage" "$shared/database"
lock

live=0
cleanup() {
  rm -rf "$stage"
  if [ "$live" = 0 ]; then rm -rf "${releases:?}/$release"; fi
}
trap cleanup EXIT

missing=''
need() { if ! command -v "$1" >/dev/null 2>&1; then missing="$missing $2"; fi; }
need nginx nginx
need curl curl
if [ -n "$domain" ] && [ -n "$email" ]; then need certbot 'certbot python3-certbot-nginx'; fi
if [ "$build" = remote ]; then need cc build-essential; fi
if [ -n "$missing" ]; then
  command -v apt-get >/dev/null 2>&1 || fail "install these on the server first:$missing"
  log "installing$missing"
  export DEBIAN_FRONTEND=noninteractive
  apt-get update -qq </dev/null
  apt-get install -y -qq $missing </dev/null
fi

if ! id -u "$app" >/dev/null 2>&1; then
  useradd --system --no-create-home --home-dir "$base" --shell /usr/sbin/nologin "$app"
fi
if [ -f "$stage/env" ]; then cp "$stage/env" "$shared/.env"; fi
[ -f "$shared/.env" ] || fail "there are no settings on the server"
chown "root:$app" "$shared/.env"
chmod 640 "$shared/.env"
chown -R "$app:$app" "$shared/storage" "$shared/database"

mkdir -p "$releases/$release"
if [ "$build" = remote ]; then
  rm -rf "$base/build/src"
  mkdir -p "$base/build/src"
  tar xzf "$stage/release.tgz" -C "$base/build/src"
  if ! command -v cargo >/dev/null 2>&1 && [ ! -f "$HOME/.cargo/env" ]; then
    log "installing Rust"
    curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal >/dev/null
  fi
  if [ -f "$HOME/.cargo/env" ]; then . "$HOME/.cargo/env"; fi
  log "building on the server"
  (cd "$base/build/src" && env $profile CARGO_TARGET_DIR="$base/build/target" cargo build --release $locked --bin "$app" </dev/null)
  cp "$base/build/target/release/$app" "$releases/$release/$app"
  for item in $assets; do
    if [ -e "$base/build/src/$item" ]; then
      mkdir -p "$(dirname "$releases/$release/$item")"
      cp -r "$base/build/src/$item" "$releases/$release/$item"
    fi
  done
else
  tar xzf "$stage/release.tgz" -C "$releases/$release"
fi
ln -sfn "$shared/storage" "$releases/$release/storage"
ln -sfn "$shared/database" "$releases/$release/database"
ln -sfn "$shared/.env" "$releases/$release/.env"
chown -hR root:root "$releases/$release"
chmod -R u=rwX,go=rX "$releases/$release"
chmod 755 "$releases/$release/$app"

cp "$stage/service" "/etc/systemd/system/$app@.service"
systemctl daemon-reload

if [ "$migrations" = 1 ]; then
  log "running migrations"
  migrate "$release" run
fi
activate "$release" || exit 1
live=1

changed=0
if ! cmp -s "$stage/nginx" "$base/nginx.site" || [ ! -f "$site" ]; then
  changed=1
  if [ -f "$site" ]; then cp "$site" "$base/nginx.before"; else rm -f "$base/nginx.before"; fi
  cp "$stage/nginx" "$site"
  ln -sfn "$site" "/etc/nginx/sites-enabled/$app"
  if [ -z "$domain" ]; then rm -f /etc/nginx/sites-enabled/default; fi
  if ! nginx -t; then
    if [ -f "$base/nginx.before" ]; then
      cp "$base/nginx.before" "$site"
    else
      rm -f "$site" "/etc/nginx/sites-enabled/$app"
    fi
    fail "Nginx refused the site above; the app runs, but Nginx keeps its old settings"
  fi
  systemctl reload nginx
  cp "$stage/nginx" "$base/nginx.site"
fi
if [ -n "$domain" ] && [ -n "$email" ] && { [ "$changed" = 1 ] || [ ! -d "/etc/letsencrypt/live/$domain" ]; }; then
  certbot --nginx -d "$domain" --non-interactive --agree-tos -m "$email" --redirect --keep-until-expiring </dev/null ||
    printf 'warning: no HTTPS certificate yet. Point %s at this server, then deploy again\n' "$domain" >&2
fi

for old in $(list_releases | sort -r | tail -n "+$((keep + 1))"); do
  if [ "$old" != "$(live_release)" ]; then rm -rf "${releases:?}/$old"; fi
done
