#!/bin/sh
# Build the FrontX widget bundles with the template's own harness.
# Usage: scripts/build-frontx-widgets.sh <out-dir>
set -eu

frontend=$(cd "$(dirname "$0")/.." && pwd)
mkdir -p "$1"
out=$(cd "$1" && pwd)
# SAFETY: The script removes the out dir. Accept only a folder in dist/ or node_modules/.
case $out in
  "$frontend"/dist/?* | "$frontend"/node_modules/?*) ;;
  *)
    echo "The out dir must be in dist/ or node_modules/: $1" >&2
    exit 2
    ;;
esac
rm -rf "$out"

# INVARIANT: Do not run npm in the copy. npm ci there removes the pnpm links of the dashboard package.
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
tar -C "$frontend/vendor/gears-frontx-templates" --exclude=node_modules -cf - . | tar -C "$stage" -xf -

cd "$stage/template-dashboard"
# WORKAROUND: The template harness links the build plugin and unit-producer to template-mfe/ and
# template-shell/. The copy leaves those out, so npm installs the versions that the widgets package pins.
npm pkg delete \
  'devDependencies.@gears-frontx/vite-plugin-mfe-gts' 'devDependencies.@gears-frontx/unit-producer' \
  'overrides.@gears-frontx/vite-plugin-mfe-gts' 'overrides.@gears-frontx/unit-producer'
node -e '
const fs = require("fs");
const lock = JSON.parse(fs.readFileSync("package-lock.json"));
for (const key of Object.keys(lock.packages)) if (/(vite-plugin-mfe-gts|unit-producer)$/.test(key)) delete lock.packages[key];
for (const name of ["@gears-frontx/vite-plugin-mfe-gts", "@gears-frontx/unit-producer"]) delete lock.packages[""].devDependencies?.[name];
fs.writeFileSync("package-lock.json", JSON.stringify(lock, null, 2));
'
npm install --ignore-scripts --no-audit --no-fund
# INVARIANT: The list names each widget type that src/lib/custom/frontx-board.ts writes.
WIDGET_BUNDLES_OUT="$out" npm run build:widgets -- grid cartesian_chart metric_card pie_chart markdown_card heatmap funnel_chart treemap_chart
