#!/usr/bin/env bash
# Writes the Camel bundle of a deployment (YAML routes + manifest.json) into a directory, ready for
#   java -jar camel-runtime/target/aintegra-camel-runtime-0.1.0.jar <dir>
# Usage: scripts/fetch-bundle.sh <deployment id> <dir>
# Env:   AINTEGRA_URL (default http://127.0.0.1:8080), AINTEGRA_API_TOKEN (when the server requires one)
set -euo pipefail
[ $# -eq 2 ] || { echo "usage: $0 <deployment id> <dir>" >&2; exit 2; }
dep=$1 dir=$2 url=${AINTEGRA_URL:-http://127.0.0.1:8080}
auth=()
[ -n "${AINTEGRA_API_TOKEN:-}" ] && auth=(-H "authorization: Bearer $AINTEGRA_API_TOKEN")
mkdir -p "$dir"
curl -fsS "${auth[@]}" "$url/v1/deployments/$dep/bundle" | python3 -c '
import json, os, sys
b = json.load(sys.stdin)
for f in b["files"]:
    path = os.path.join(sys.argv[1], os.path.basename(f["path"]))
    with open(path, "w") as out:
        out.write(f["content"])
    print(path)
print("bundle hash:", b["hash"])
' "$dir"
