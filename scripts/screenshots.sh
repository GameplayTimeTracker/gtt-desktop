#!/usr/bin/env bash
# Runs the desktop's screenshot tests (apps/desktop/e2e) in the Playwright container, and compares every page with
# the picture in apps/desktop/e2e/__screenshots__ (ADR 0094). That folder is ignored by git: the pictures stay on
# this machine. Needs Docker and an installed workspace (pnpm install).
#
#   scripts/screenshots.sh --update        take the pictures: the first time, and after a change you mean
#   scripts/screenshots.sh                 compare every page with the pictures; a failure keeps the actual picture
#                                          and the difference in apps/desktop/test-results/
#   scripts/screenshots.sh -- <args>       pass other arguments to `playwright test`, such as -g "stats"
set -euo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
version=$(node -p "require('$here/apps/desktop/package.json').devDependencies['@playwright/test']")

args=()
case "${1:-}" in
  --update) args+=(--update-snapshots); shift ;;
  --) shift ;;
esac
[[ "${1:-}" == -- ]] && shift
args+=("$@")

docker run --rm --init --ipc=host \
  --user "$(id -u):$(id -g)" -e HOME=/tmp -e CI=1 -e SCREENSHOTS_COMPARE=1 \
  -v "$here:/repo" -w /repo/apps/desktop \
  "mcr.microsoft.com/playwright:v$version-noble" \
  node_modules/.bin/playwright test "${args[@]}"
