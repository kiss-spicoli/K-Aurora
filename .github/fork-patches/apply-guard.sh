#!/usr/bin/env bash
# Makes sure that the checkout in the current folder carries the whole of
# no-upstream-reports.patch, and stops the build if it cannot.
#
#   UPSTREAM=<repository> bash apply-guard.sh
#
# - check_guard.py decides, by content and not by place: every guarded line
#   is in the tree, every line the guard takes away is gone. A ref that
#   carries the guard already passes here and is left as it is.
# - Otherwise the patch is merged in (three-way), so that it goes on where
#   the lines around it have moved or changed. A conflict stops the build.
#   Then check_guard.py decides again.
# - On the index (the repository's own line endings), then checked out, so
#   that a Windows checkout's CRLF files take it too.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
patch=$here/no-upstream-reports.patch
python=$(command -v python || command -v python3)

if "$python" "$here/check_guard.py" "$patch" > /dev/null; then
  echo "The ref already carries the fork guard, line by line."
  exit 0
fi

# The merge reads the files the patch was made from. Fetched by their names
# into a repository of its own: the checkout's history stays as it is.
bases=$(sed -n 's/^index \([0-9a-f]\{40\}\)\.\..*/\1/p' "$patch")
objects=$here/bases.git
git init -q --bare "$objects"
fetched=
for try in 1 2 3; do
  # shellcheck disable=SC2086
  if git -C "$objects" fetch -q --no-tags --depth=1 "$UPSTREAM" $bases; then fetched=yes; break; fi
  echo "The files the guard was made from did not come (try $try of 3)."
  [ "$try" = 3 ] || sleep 5
done
GIT_ALTERNATE_OBJECT_DIRECTORIES="$(git -C "$objects" rev-parse --absolute-git-dir)/objects"
export GIT_ALTERNATE_OBJECT_DIRECTORIES

if ! git apply --cached --3way "$patch"; then
  if [ -n "$fetched" ]; then
    echo "::error::fork guard: it does not go on this ref, a guarded line or one beside it was changed. No build without it."
  else
    echo "::error::fork guard: the files it was made from could not be fetched from $UPSTREAM, and it does not go on without them. Start the build again. No build without the guard."
  fi
  exit 1
fi
git diff --cached --name-only -z | xargs -0 git checkout --
"$python" "$here/check_guard.py" "$patch"
echo "Applied the fork guard: crash reports stay on the PC, no Report a bug."
