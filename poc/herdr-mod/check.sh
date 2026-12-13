#!/usr/bin/env bash
# Type-checks the mod against a herdr-app checkout's API (master and the released floor),
# then runs the logic tests. Usage: ./check.sh /path/to/herdr-app
set -euo pipefail
app=${1:?path to a herdr-app checkout}
cd "$(dirname "$0")"
mkdir -p types
cp "$app/api/herdr.d.ts" "$app/api/gpui-kit.d.ts" types/
cp "$app/api/released/herdr.d.ts" types/herdr.released.d.ts
# Theme colours are typed `#${string}` but theme() returns string: the shipped agents
# mod trips the same 29 times, so those lines are filtered out.
for cfg in jsconfig.json jsconfig.released.json; do
  echo "== $cfg"
  out=$(tsc -p "$cfg" || true)
  if grep -v '#\${string}' <<<"$out" | grep .; then exit 1; fi
done
bun test test/
