#!/usr/bin/env bash
set -euo pipefail

if [[ $# -gt 1 ]]; then
  printf 'Usage: %s [destination]\n' "$0" >&2
  exit 2
fi

script_dir=$(cd -- "$(dirname -- "$0")" && pwd -P)
destination=${1:-"$script_dir/../../rejudge-fixture"}
if ! mkdir -- "$destination"; then
  printf 'Choose a new fixture directory with an existing parent.\n' >&2
  exit 1
fi
cd -- "$destination"

git init --quiet --initial-branch=main
git config --local user.name 'Rejudge Demo'
git config --local user.email 'rejudge-demo@example.invalid'
mkdir src test

cat > src/item-at.mjs <<'EOF'
export function itemAt(items, index) {
  if (index < 0 || index >= items.length) {
    return null;
  }

  return items[index];
}
EOF

cat > test/item-at.test.mjs <<'EOF'
import assert from "node:assert/strict";
import { test } from "node:test";
import { itemAt } from "../src/item-at.mjs";

const items = ["first", "last"];

test("returns the last item for a valid index", () => {
  assert.equal(itemAt(items, 1), "last");
});

test("returns null for a negative index", () => {
  assert.equal(itemAt(items, -1), null);
});

test("returns null for the index immediately after the last item", () => {
  assert.equal(itemAt(items, items.length), null);
});
EOF

git add src/item-at.mjs test/item-at.test.mjs
git -c core.hooksPath=/dev/null -c commit.gpgsign=false commit --quiet -m 'Add indexed lookup and boundary tests'

git apply <<'EOF'
diff --git a/src/item-at.mjs b/src/item-at.mjs
--- a/src/item-at.mjs
+++ b/src/item-at.mjs
@@ -1,4 +1,4 @@
 export function itemAt(items, index) {
-  if (index < 0 || index >= items.length) {
+  if (index < 0 || index > items.length) {
     return null;
   }
EOF

printf 'Fixture created at %s\n' "$(pwd -P)"
