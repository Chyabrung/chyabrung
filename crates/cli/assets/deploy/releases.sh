current=$(live_release)
for r in $(list_releases); do
  if [ "$r" = "$current" ]; then echo "live $r"; else echo "kept $r"; fi
done
