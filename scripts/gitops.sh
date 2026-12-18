#!/usr/bin/env bash
# Keep workflows, non-secure variables and connections (without their secret values) in a git directory.
#   scripts/gitops.sh export <dir>   writes <dir>/workflows/<id>.json, <dir>/variables.json and <dir>/connections.json
#   scripts/gitops.sh import <dir>   applies them to the server
# Environment: AINTEGRA_URL (default http://127.0.0.1:8080), AINTEGRA_API_TOKEN (admin token, optional). Needs curl and jq.
set -euo pipefail
url=${AINTEGRA_URL:-http://127.0.0.1:8080}
auth=(); [ -n "${AINTEGRA_API_TOKEN:-}" ] && auth=(-H "Authorization: Bearer $AINTEGRA_API_TOKEN")
cmd=${1:?usage: gitops.sh export|import <dir>}; dir=${2:?usage: gitops.sh export|import <dir>}
case $cmd in
  export)
    mkdir -p "$dir/workflows"
    snap=$(curl -fsS "${auth[@]}" "$url/v1/gitops/export")
    echo "$snap" | jq '.variables' > "$dir/variables.json"
    echo "$snap" | jq '.connections // []' > "$dir/connections.json"
    echo "$snap" | jq -c '.workflows[]' | while read -r w; do echo "$w" | jq . > "$dir/workflows/$(echo "$w" | jq -r .id).json"; done
    echo "exported $(ls "$dir/workflows" | wc -l) workflow(s)" ;;
  import)
    conns="$dir/connections.json"; [ -f "$conns" ] || conns=<(echo '[]')
    body=$(jq -n --slurpfile v "$dir/variables.json" --slurpfile c "$conns" '{workflows: [inputs], variables: ($v[0] // []), connections: ($c[0] // [])}' "$dir"/workflows/*.json)
    curl -fsS "${auth[@]}" -H 'content-type: application/json' -d "$body" "$url/v1/gitops/import" | jq . ;;
  *) echo "unknown command $cmd" >&2; exit 2 ;;
esac
