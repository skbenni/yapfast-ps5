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

python3 - <<'PY'
import pathlib

path = pathlib.Path("tools/build.sh")
text = path.read_text()
old = '''    -e _start -o "$build/llvm-pie.elf" "${link_inputs[@]}" \\
    --as-needed "$sdk_root"/target/lib/*.so'''
new = '''    -e _start -o "$build/llvm-pie.elf" "${link_inputs[@]}" \\
    "$sdk_root/target/lib/libc++.a" "$sdk_root/target/lib/libc++abi.a" \\
    "$sdk_root/target/lib/libunwind.a" \\
    --as-needed "$sdk_root"/target/lib/*.so'''
if "libc++.a" not in text:
    if old not in text:
        raise SystemExit("unexpected boilerplate link command; cannot add libc++ archives")
    text = text.replace(old, new, 1)
old = '"$sdk_root/bin/prospero-lld" -T "$native/ps5-pie.ld" --eh-frame-hdr \\\n'
new = '"$sdk_root/bin/prospero-lld" --no-dependent-libraries -T "$native/ps5-pie.ld" --eh-frame-hdr \\\n'
if "--no-dependent-libraries" not in text:
    if old not in text:
        raise SystemExit("unexpected boilerplate linker invocation; cannot disable deplibs")
    text = text.replace(old, new, 1)
path.write_text(text)

path = pathlib.Path("tooling/native/ps5-pie.ld")
text = path.read_text()
if "__eh_frame_start" not in text:
    old = "    .eh_frame_hdr : ALIGN(CONSTANT(MAXPAGESIZE)) {\n        KEEP(*(.eh_frame_hdr))\n    } : ro"
    new = ("    .eh_frame_hdr : ALIGN(CONSTANT(MAXPAGESIZE)) {\n"
           "        PROVIDE_HIDDEN(__eh_frame_hdr_start = .);\n"
           "        KEEP(*(.eh_frame_hdr))\n"
           "        PROVIDE_HIDDEN(__eh_frame_hdr_end = .);\n"
           "    } : ro")
    if old not in text:
        raise SystemExit("unexpected .eh_frame_hdr rule in linker script")
    text = text.replace(old, new, 1)
    old = "    .eh_frame : { KEEP(*(.eh_frame)) } : ro"
    new = ("    .eh_frame : {\n"
           "        PROVIDE_HIDDEN(__eh_frame_start = .);\n"
           "        KEEP(*(.eh_frame))\n"
           "        PROVIDE_HIDDEN(__eh_frame_end = .);\n"
           "    } : ro")
    if old not in text:
        raise SystemExit("unexpected .eh_frame rule in linker script")
    text = text.replace(old, new, 1)
    path.write_text(text)

path = pathlib.Path("tooling/native/app-symbols.map")
text = path.read_text()
echo "app-symbols.map BEFORE:"
cat "$path"
if "*;" not in text:
    import re
    # Insert a catch-all local rule just before the closing `};` of the version script.
    pattern = r"(?<!\S);?\s*\n\s*\}"
    def repl(m):
        return "\n        *;\n" + m.group(0)
    new_text = re.sub(pattern, repl, text, count=1)
    if new_text == text:
        raise SystemExit("could not update app-symbols.map (pattern not matched)")
    path.write_text(new_text)
echo "app-symbols.map AFTER:"
cat "$path"
PY

cp "$root"/app/src/*.cpp "$root"/app/src/*.hpp src/
cp "$root"/app/sce_sys/param.json sce_sys/param.json
mkdir -p assets

echo "native-app prepared at $app"
echo "daemon ELF goes to $app/assets/yapvoice-daemon.elf before make packages"
