#!/usr/bin/env bash
# Abre a ilha (opcionalmente numa aba), tira um screenshot da tela inteira e recorta
# a área da ilha. Uso: tools/shot.sh [home|claude|music|focus|closed] [saida.png]
set -euo pipefail
cd "$(dirname "$0")/.."

tab="${1:-home}"
out="${2:-/tmp/island-shots/$tab.png}"
mkdir -p /tmp/island-shots "$(dirname "$out")"

pkill -f 'target/debug/dynamic-island' 2>/dev/null || true
cargo build --quiet

if [ "$tab" = closed ]; then
  ./target/debug/dynamic-island >/tmp/island-run.log 2>&1 &
else
  ./target/debug/dynamic-island --expand="$tab" >/tmp/island-run.log 2>&1 &
fi
pid=$!
sleep 3

before=$(ls -t /tmp/island-shots/Screenshot_* 2>/dev/null | head -1 || true)
cosmic-screenshot --interactive=false --modal=false --notify=false -s /tmp/island-shots >/dev/null
shot=$(ls -t /tmp/island-shots/Screenshot_* | head -1)
[ "$shot" != "$before" ] || { echo "screenshot falhou" >&2; exit 1; }

# A ilha fica no centro do topo de um dos monitores; ISLAND_CROP_X escolhe qual.
x="${ISLAND_CROP_X:-2500}"
ffmpeg -v error -y -i "$shot" -vf "crop=760:380:$x:0" "$out"
kill "$pid" 2>/dev/null || true
cat /tmp/island-run.log
echo "$out"
