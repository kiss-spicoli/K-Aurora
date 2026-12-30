#!/usr/bin/env bash
# Lays no-upstream-reports.patch on the checkout in the current folder, and
# stops the build unless every guarded line is then in the tree.
#
#   UPSTREAM=<repository> bash apply-guard.sh
#
# - A three-way merge: the patch goes on where the lines around it have moved
#   or changed, and changes nothing where the ref carries the guard already.
#   A conflict (a guarded line itself was changed) stops the build.
# - check_guard.py then looks at the result by content, not by place.
# - On the index (the repository's own line endings), then checked out, so
#   that a Windows checkout's CRLF files take it too.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
patch=$here/no-upstream-reports.patch

# The merge reads the files the patch was made from. Fetched by their names
# into a repository of its own: the checkout's history stays as it is.
bases=$(sed -n 's/^index \([0-9a-f]\{40\}\)\.\..*/\1/p' "$patch")
objects=$here/bases.git
git init -q --bare "$objects"
for try in 1 2 3; do
  # shellcheck disable=SC2086
  if git -C "$objects" fetch -q --no-tags --depth=1 "$UPSTREAM" $bases; then break; fi
  echo "The files the guard was made from did not come (try $try of 3)."
  if [ "$try" = 3 ]; then
    echo "::warning::fork guard: without them it goes on only where the lines around it are unchanged"
  else
    sleep 5
  fi
done
GIT_ALTERNATE_OBJECT_DIRECTORIES="$(git -C "$objects" rev-parse --absolute-git-dir)/objects"
export GIT_ALTERNATE_OBJECT_DIRECTORIES

before=$(git write-tree)
if ! git apply --cached --3way "$patch"; then
  echo "::error::fork guard: it does not go on this ref, a guarded line or one beside it was changed. No build without it."
  exit 1
fi
if [ "$(git write-tree)" = "$before" ]; then
  echo "The ref already carries the fork guard."
else
  git diff --cached --name-only -z | xargs -0 git checkout --
  echo "Applied the fork guard: crash reports stay on the PC, no Report a bug."
fi
"$(command -v python || command -v python3)" "$here/check_guard.py" "$patch"
