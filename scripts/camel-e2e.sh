#!/usr/bin/env bash
# End to end: API -> deployed bundle -> Camel runtime -> bridge -> agent, once over HTTP and once over gRPC.
# Needs target/debug/aintegra-api (cargo build -p aintegra-api) and camel-runtime/target/aintegra-camel-runtime-0.1.0.jar (mvn package).
set -euo pipefail
cd "$(dirname "$0")/.."
export TMPDIR=${TMPDIR:-/tmp}
E=$TMPDIR/aintegra-e2e
export AINTEGRA_GRPC_ADDR=127.0.0.1:18092
scripts/camel-prepare-bundle.sh >/dev/null
API_PID=$(cat "$E/api.pid")
RT_PID=
cleanup() { kill "$API_PID" $RT_PID 2>/dev/null || true; }
trap cleanup EXIT
for mode in http grpc; do
  if [ $mode = http ]; then bridge=(AINTEGRA_URL=http://127.0.0.1:18090); else bridge=(AINTEGRA_URL=http://127.0.0.1:1 AINTEGRA_GRPC_URL=127.0.0.1:18092); fi
  env "${bridge[@]}" PORT=18091 java -jar camel-runtime/target/aintegra-camel-runtime-0.1.0.jar "$E/bundle" >"$E/runtime-$mode.log" 2>&1 &
  RT_PID=$!
  for _ in $(seq 40); do curl -fs -o /dev/null -XPOST 127.0.0.1:18091/hello -d '{}' -H 'content-type: application/json' && break; sleep 0.5; done
  out=$(curl -fsS -XPOST 127.0.0.1:18091/hello -H 'content-type: application/json' -d '{"name":"ana"}')
  [ "$out" = '{"msg":"hi ana","len":"ana"}' ] || { echo "[$mode] unexpected response: $out" >&2; exit 1; }
  echo "[$mode] ok: $out"
  kill $RT_PID; wait $RT_PID 2>/dev/null || true; RT_PID=
done
