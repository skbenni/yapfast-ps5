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
    APP_CATEGORY=game \
    CONTENT_SUFFIX=YAPFASTPS5000001
  touch .yapfast-prepared
fi

python3 - <<'PY'
import pathlib

path = pathlib.Path("tools/build.sh")
text = path.read_text()
old = '''"$tool" self --sign --in "$build/eboot.elf" --out "$app/eboot.bin" \\
    --magic "$fself_magic"'''
new = '''"$tool" self --sign --in "$build/eboot.elf" --out "$app/eboot.bin" \\
    --magic "$fself_magic" --include-procparam-segment'''
if "--include-procparam-segment" not in text:
    if old not in text:
        raise SystemExit("unexpected boilerplate FSELF command; cannot include app process parameters")
    text = text.replace(old, new, 1)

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
    new = '"$sdk_root/bin/prospero-lld" --no-dependent-libraries --exclude-libs="libc++.a,libc++abi.a,libunwind.a" -T "$native/ps5-pie.ld" --eh-frame-hdr \\\n'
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

path = pathlib.Path("tooling/native/sce_module_writer.cpp")
text = path.read_text()
if "const std::uint64_t relro_file = congruent_offset(copied_file_end, relro_start);" not in text:
    old = "const std::uint64_t relro_end = blocks_address + blocks.data.size();"
    new = old + "\n    const std::uint64_t relro_file = congruent_offset(copied_file_end, relro_start);"
    if old not in text:
        raise SystemExit("unexpected native writer RELRO layout; cannot align load segment")
    text = text.replace(old, new, 1)

    old = "const std::uint64_t dynamic_file = congruent_offset(copied_file_end, dynamic_base);"
    new = ("const std::uint64_t relro_file_end = relro_file + (relro_end - relro_start);\n"
           "    const std::uint64_t dynamic_file = congruent_offset(relro_file_end, dynamic_base);")
    if old not in text:
        raise SystemExit("unexpected native writer dynamic layout; cannot place aligned RELRO")
    text = text.replace(old, new, 1)

    old = '''        copy_bytes(output, input.file_offset, input.data);
    }
    const std::uint64_t relro_file = got.file_offset;'''
    new = '''        copy_bytes(output, input.file_offset, input.data);
        if (relro_section(input.name))
        {
            copy_bytes(output, relro_file + input.address - relro_start, input.data);
        }
    }'''
    if old not in text:
        raise SystemExit("unexpected native writer copy loop; cannot relocate RELRO data")
    text = text.replace(old, new, 1)
path.write_text(text)

path = pathlib.Path("src/demo_renderer.cpp")
text = path.read_text()
old = '''    (void)sceVideoOutWaitVblank(video);
    notify(ready_message);

    // Returning from main or calling exit crashes this launch context.
    for (;;)
        (void)sceKernelUsleep(1000000);'''
new = '''    (void)sceVideoOutWaitVblank(video);
    notify(ready_message);

    std::int32_t buffer_index = 1;
    for (;;)
    {
        if (buffer_index == 0)
        {
            draw(first);
            flush_range(mapped, frame_bytes);
        }
        else
        {
            draw(second);
            flush_range(second_frame, frame_bytes);
        }
        if (sceVideoOutSubmitFlip(video, buffer_index, 1, 1) < 0)
            halt("Yapfast: frame flip failed");
        (void)sceVideoOutWaitVblank(video);
        buffer_index ^= 1;
        (void)sceKernelUsleep(16000);
    }'''
if "buffer_index ^= 1;" not in text:
    if old not in text:
        raise SystemExit("unexpected renderer loop; cannot poll controller input continuously")
    text = text.replace(old, new, 1)
    path.write_text(text)

path = pathlib.Path("tooling/native/app-symbols.map")
text = path.read_text()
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
PY

python3 - <<'PY'
import pathlib

# The UI draws a whole frame in memory; Canvas::present copies it into the
# tiled VideoOut buffer in one pass.
path = pathlib.Path("src/demo_renderer.hpp")
text = path.read_text()
if "present(" not in text:
    old = "    void text(unsigned x, unsigned y, std::string_view value, unsigned scale, Color color) noexcept;\n"
    if old not in text:
        raise SystemExit("unexpected Canvas declaration; cannot add present()")
    text = text.replace(old, old + "    void present(const std::uint32_t *linear) noexcept;\n", 1)
    path.write_text(text)

path = pathlib.Path("src/demo_renderer.cpp")
text = path.read_text()
if "Canvas::present" not in text:
    old = "void read_asset_text(const char *path, std::span<char> destination,"
    if old not in text:
        raise SystemExit("unexpected renderer source; cannot add Canvas::present")
    present = '''void Canvas::present(const std::uint32_t *linear) noexcept
{
    static std::uint32_t x_low[frame_width];
    static std::size_t x_block[frame_width];
    static std::uint32_t y_low[frame_height];
    static std::size_t y_block[frame_height];
    static bool ready = false;
    if (!ready)
    {
        const std::uint32_t blocks_per_row = (frame_width + 127U) >> 7;
        for (unsigned x = 0; x < frame_width; ++x)
        {
            x_low[x] = ((x << 2) & 0xcU) ^ ((x << 5) & 0x380U) ^ ((x << 4) & 0x400U) ^
                       ((x << 6) & 0x800U) ^ ((x << 9) & 0xa000U);
            x_block[x] = static_cast<std::size_t>(x >> 7) << 16;
        }
        for (unsigned y = 0; y < frame_height; ++y)
        {
            y_low[y] = ((y << 4) & 0x70U) ^ ((y << 5) & 0xf00U) ^ ((y << 9) & 0x1000U) ^
                       ((y << 8) & 0x4000U);
            y_block[y] = static_cast<std::size_t>((y >> 7) * blocks_per_row) << 16;
        }
        ready = true;
    }
    auto *bytes = reinterpret_cast<std::uint8_t *>(pixels_);
    for (unsigned y = 0; y < frame_height; ++y)
    {
        const std::uint32_t *row = linear + static_cast<std::size_t>(y) * frame_width;
        const std::uint32_t low = y_low[y];
        std::uint8_t *base = bytes + y_block[y];
        for (unsigned x = 0; x < frame_width; ++x)
            *reinterpret_cast<std::uint32_t *>(base + x_block[x] + (low ^ x_low[x])) = row[x];
    }
}

'''
    text = text.replace(old, present + old, 1)
    path.write_text(text)
PY

python3 - <<'PY'
import pathlib

# The app's libc heap is too small for the UI's frame buffers; operator new
# would trap. Route every C++ allocation through app/src/yap_mem.cpp, which
# takes a block of direct memory and falls back to malloc.
path = pathlib.Path("tooling/native/app_cpp_runtime.cpp")
text = path.read_text()
if "yap_mem_alloc" not in text:
    old = "    int posix_memalign(void **address, std::size_t alignment, std::size_t size);\n}"
    if old not in text:
        raise SystemExit("unexpected allocation runtime; cannot route it to yap_mem")
    new = ("    int posix_memalign(void **address, std::size_t alignment, std::size_t size);\n"
           "    void *yap_mem_alloc(std::size_t size, std::size_t alignment);\n"
           "    void yap_mem_free(void *address);\n}")
    text = text.replace(old, new, 1)
    old = "    return malloc(size == 0 ? 1 : size);"
    if old not in text:
        raise SystemExit("unexpected allocate(); cannot route it to yap_mem")
    text = text.replace(old, "    return yap_mem_alloc(size == 0 ? 1 : size, 16);", 1)
    old = "    return posix_memalign(&address, alignment, size == 0 ? 1 : size) == 0 ? address : nullptr;"
    if old not in text:
        raise SystemExit("unexpected allocate_aligned(); cannot route it to yap_mem")
    text = text.replace(old, "    (void)address;\n    return yap_mem_alloc(size == 0 ? 1 : size, alignment);", 1)
    count = text.count("    free(address);")
    if count < 8:
        raise SystemExit("unexpected operator delete set; cannot route it to yap_mem")
    text = text.replace("    free(address);", "    yap_mem_free(address);")
    path.write_text(text)
PY

cp "$root"/app/src/*.cpp "$root"/app/src/*.hpp "$root"/app/src/*.inc src/
cp "$root"/app/sce_sys/param-games.json sce_sys/param.json
mkdir -p assets

echo "native-app prepared at $app"
echo "yapvoice-daemon.elf is a separate payload and is not bundled into the app"
