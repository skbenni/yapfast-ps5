#!/usr/bin/env bash
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
app="$root/native-app"

if [[ ! -d "$app" ]]; then
  git clone --depth 1 https://github.com/drakmor/ps5-native-app-boilerplate.git "$app"
elif [[ ! -d "$app/tooling" ]]; then
  echo "native-app exists but is not the ps5-native-app-boilerplate; remove it first" >&2
  exit 1
fi

cd "$app"

if [[ ! -f .yapfast-prepared ]]; then
  make init \
    TITLE_ID=PPSA19999 \
    APP_NAME="Yapfast" \
    APP_CATEGORY=media \
    CONTENT_SUFFIX=YAPFASTPS5000001
  touch .yapfast-prepared
fi

cp "$root"/app/src/*.cpp "$root"/app/src/*.hpp src/
cp "$root"/app/sce_sys/param.json sce_sys/param.json
mkdir -p assets

echo "native-app prepared at $app"
echo "daemon ELF goes to $app/assets/yapvoice-daemon.elf before make packages"
