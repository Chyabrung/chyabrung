[ -d "$base" ] || fail "$app is not deployed on this server"
lock
trap 'rm -rf "$stage"' EXIT
current=$(live_release)
[ -n "$current" ] || fail "nothing is deployed yet"
if [ -z "$to" ]; then to=$(list_releases | awk -v c="$current" '$0 < c' | tail -n 1); fi
[ -n "$to" ] || fail "there is no release before $current"
[ "$to" != "$current" ] || fail "$to is already live"
[ -d "$releases/$to" ] || fail "there is no release $to on the server (see \`chy deploy:releases\`)"
if [ "$batches" != 0 ]; then
  log "undoing migrations"
  migrate "$current" "rollback:$batches"
fi
activate "$to" || exit 1
rm -rf "${releases:?}/$current"
log "$to is live; $current was removed"
