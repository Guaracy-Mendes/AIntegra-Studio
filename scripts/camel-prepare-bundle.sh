#!/usr/bin/env bash
# Starts a throwaway API on :18090, creates and deploys a sample workflow, and writes its Camel bundle to $TMPDIR/aintegra-e2e/bundle
# for `java -jar camel-runtime/target/aintegra-camel-runtime-0.1.0.jar <bundle dir>`.
set -e
mkdir -p ${TMPDIR:-/tmp}/aintegra-e2e
cd "$(dirname "$0")/.."
AINTEGRA_ADDR=127.0.0.1:18090 ./target/debug/aintegra-api >${TMPDIR:-/tmp}/aintegra-e2e/api.log 2>&1 &
echo $! > ${TMPDIR:-/tmp}/aintegra-e2e/api.pid
sleep 2
B=http://127.0.0.1:18090
curl -s -XPOST $B/v1/variables -H 'content-type: application/json' -d '{"id":"","name":"greet","scope":"global","secure":false,"value":"hello"}' >/dev/null
W=$(curl -s -XPOST $B/v1/workflows -H 'content-type: application/json' -d '{"name":"Hello","nodes":[{"id":"t","type":"trigger.webhook","config":{"path":"/hello","method":"POST"}},{"id":"m","type":"data.map","config":{"mapping":{"msg":"hi ${body.name}","len":"${body.name}"}}},{"id":"r","type":"flow.respond","config":{"status":200,"body":"${body}"}}],"edges":[["t","m"],["m","r"]]}')
ID=$(echo $W | python3 -c 'import sys,json;print(json.load(sys.stdin)["summary"]["id"])')
curl -s -XPOST $B/v1/workflows/$ID/publish -H 'content-type: application/json' -d '{}' >/dev/null
D=$(curl -s -XPOST $B/v1/workflows/$ID/deploy -H 'content-type: application/json' -d '{"version":1,"env":"prod"}')
DID=$(echo $D | python3 -c 'import sys,json;d=json.load(sys.stdin);print(d.get("id") or d["deployment"]["id"])')
mkdir -p ${TMPDIR:-/tmp}/aintegra-e2e/bundle && rm -f ${TMPDIR:-/tmp}/aintegra-e2e/bundle/*
curl -s $B/v1/deployments/$DID/bundle | python3 -c '
import sys,json
b=json.load(sys.stdin)
for f in b["files"]:
    open(sys.argv[1]+"/"+f["path"].split("/")[-1],"w").write(f["content"])
    print(f["path"])
' "${TMPDIR:-/tmp}/aintegra-e2e/bundle"
cat ${TMPDIR:-/tmp}/aintegra-e2e/bundle/*.yaml
