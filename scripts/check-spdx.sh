#!/usr/bin/env bash
# SPDX header check. Every Rust source file must start with:
#   // SPDX-License-Identifier: MIT OR Apache-2.0
# Usage: scripts/check-spdx.sh          (checks all *.rs files in the repo)
#        scripts/check-spdx.sh --fix    (adds the header where it is missing)
set -euo pipefail

HEADER='// SPDX-License-Identifier: MIT OR Apache-2.0'
fix=0
[[ "${1:-}" == "--fix" ]] && fix=1

cd "$(dirname "$0")/.."

missing=0
while IFS= read -r -d '' file; do
    if ! head -n 3 "$file" | grep -qxF "$HEADER"; then
        if [[ $fix -eq 1 ]]; then
            tmp="$(mktemp)"
            { printf '%s\n' "$HEADER"; cat "$file"; } > "$tmp"
            mv "$tmp" "$file"
            echo "fixed: $file"
        else
            echo "missing SPDX header: $file" >&2
            missing=$((missing + 1))
        fi
    fi
done < <(find . -name '*.rs' -not -path './target/*' -print0)

if [[ $missing -gt 0 ]]; then
    echo "$missing file(s) lack the SPDX header" >&2
    exit 1
fi
echo "SPDX headers OK"
