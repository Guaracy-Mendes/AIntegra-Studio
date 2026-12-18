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

# Control flow in Camel: decision, for-each loop with ${index}, split with aggregation, while loop, sub-workflow call.
B=http://127.0.0.1:18090
J='content-type: application/json'
curl -fsS -XPOST $B/v1/variables -H "$J" -d '{"name":"region","value":"eu"}' >/dev/null
curl -fsS -XPOST $B/v1/workflows -H "$J" -d '{"name":"Pricing","nodes":[{"id":"m","type":"data.map","config":{"mapping":{"total":"{{ body.n * body.count }}","region":"${global.region}"}}}]}' >/dev/null
CID=$(curl -fsS -XPOST $B/v1/workflows -H "$J" -d @scripts/e2e/control.workflow.json | python3 -c 'import sys,json;print(json.load(sys.stdin)["summary"]["id"])')
want='{"region":"eu","total":9}'
# the server engine and the Camel route must agree
got=$(curl -fsS -XPOST $B/v1/workflows/$CID/run -H "$J" -d '{"body":{"go":true,"items":[1,2,3]}}' | python3 -c 'import sys,json;print(json.dumps(json.load(sys.stdin)["output"],sort_keys=True,separators=(",",":")))')
[ "$got" = "$want" ] || { echo "[engine] unexpected output: $got" >&2; exit 1; }
curl -fsS -XPOST $B/v1/workflows/$CID/publish -H "$J" -d '{}' >/dev/null
DID=$(curl -fsS -XPOST $B/v1/workflows/$CID/deploy -H "$J" -d '{"version":1,"env":"dev"}' | python3 -c 'import sys,json;print(json.load(sys.stdin)["id"])')
mkdir -p "$E/bundle2" && find "$E/bundle2" -maxdepth 1 -type f -delete
curl -fsS $B/v1/deployments/$DID/bundle | python3 -c '
import sys,json
for f in json.load(sys.stdin)["files"]: open(sys.argv[1]+"/"+f["path"].split("/")[-1],"w").write(f["content"])' "$E/bundle2"
AINTEGRA_URL=$B PORT=18091 java -jar camel-runtime/target/aintegra-camel-runtime-0.1.0.jar "$E/bundle2" >"$E/runtime-control.log" 2>&1 &
RT_PID=$!
for _ in $(seq 40); do curl -fs -o /dev/null -XPOST 127.0.0.1:18091/control -d '{"go":false}' -H "$J" && break; sleep 0.5; done
norm() { python3 -c 'import sys,json;print(json.dumps(json.load(sys.stdin),sort_keys=True,separators=(",",":")))'; }
out=$(curl -fsS -XPOST 127.0.0.1:18091/control -H "$J" -d '{"go":true,"items":[1,2,3]}' | norm)
[ "$out" = "$want" ] || { echo "[control] unexpected response: $out (see $E/runtime-control.log)" >&2; exit 1; }
echo "[control] ok: $out"
out=$(curl -fsS -XPOST 127.0.0.1:18091/control -H "$J" -d '{"go":false}' | norm)
[ "$out" = '{"skipped":true}' ] || { echo "[control/false] unexpected response: $out" >&2; exit 1; }
echo "[control/false] ok: $out"

out=$(curl -fsS -XPOST 127.0.0.1:18091/control -H "$J" -d '{"go":true,"items":[]}' | norm)
[ "$out" = '{"region":"eu","total":0}' ] || { echo "[control/empty] unexpected response: $out" >&2; exit 1; }
echo "[control/empty] ok: $out"
