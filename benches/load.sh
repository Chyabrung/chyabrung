#!/usr/bin/env bash
# HTTP load test: Chyabrung (:3001) vs Axum (:3002) with oha.
# Requires: cargo install oha
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build --release -p chyabrung-benches --bin bench-servers
./target/release/bench-servers &
PID=$!
trap 'kill $PID' EXIT
sleep 1
DURATION=${DURATION:-10s}
CONNS=${CONNS:-128}
for path in / /json /users/42; do
  for port in 3001 3002; do
    name=$([ "$port" = 3001 ] && echo chyabrung || echo axum)
    echo "== $name $path =="
    oha -z "$DURATION" -c "$CONNS" --no-tui "http://127.0.0.1:$port$path" | grep -E "Requests/sec|Average|99.00%"
  done
done
