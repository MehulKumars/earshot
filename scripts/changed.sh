#!/usr/bin/env bash
# Says what changed since BASE (default origin/main): "docs" when it is only Markdown files, otherwise "code".
# When it cannot tell, or nothing changed, it says "code". scripts/check.sh and GitHub both ask this.
set -uo pipefail
cd "$(dirname "$0")/.." || { echo code; exit 0; }
from=$(git merge-base "${1:-origin/main}" HEAD 2>/dev/null) || { echo code; exit 0; }
# Uncommitted and new files count too. A renamed file counts under both names.
files=$(git diff --name-only --no-renames "$from" && git ls-files --others --exclude-standard) || { echo code; exit 0; }
if [[ -n "$files" ]] && ! grep -qv '\.md$' <<<"$files"; then echo docs; else echo code; fi
