#!/usr/bin/env bash
# Copies the files that every GTT repository carries (ADR 0057) from this checkout to its siblings:
# docs/ and .claude/skills/. The three checkouts sit side by side in one folder:
#   <parent>/GameplayTimeTracker  <parent>/gtt-server  <parent>/gtt-common
#
#   scripts/sync-shared.sh           copy this checkout's shared files to the siblings
#   scripts/sync-shared.sh --check   only list the differences; exit 1 if there are any
#
# The copy deletes files in a sibling that this checkout does not have. Commit the result in each repository.
set -euo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
parent=$(dirname "$here")
shared=(docs .claude/skills)
repos=(GameplayTimeTracker gtt-server gtt-common)

check=false
case "${1:-}" in
  --check) check=true ;;
  '') ;;
  *) echo "usage: $0 [--check]" >&2; exit 2 ;;
esac

status=0
for repo in "${repos[@]}"; do
  target="$parent/$repo"
  [ "$target" = "$here" ] && continue
  if [ ! -d "$target/.git" ]; then
    echo "skip $repo: no checkout at $target"
    continue
  fi
  for dir in "${shared[@]}"; do
    if $check; then
      if ! diff -rq "$here/$dir" "$target/$dir" >/dev/null 2>&1; then
        echo "differs: $repo/$dir"
        diff -rq "$here/$dir" "$target/$dir" || true
        status=1
      fi
    else
      mkdir -p "$target/$dir"
      rsync -a --delete "$here/$dir/" "$target/$dir/"
      echo "copied $dir -> $repo"
    fi
  done
done
exit $status
