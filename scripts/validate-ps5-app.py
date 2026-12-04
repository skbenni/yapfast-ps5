import struct
import sys
from pathlib import Path


path = Path(sys.argv[1])
data = path.read_bytes()
if len(data) < 0x20 or struct.unpack_from("<I", data, 0)[0] != 0x1D3D154F:
    raise SystemExit(f"{path}: not a supported PS5 FSELF")

segment_count = struct.unpack_from("<H", data, 0x18)[0]
elf_offset = 0x20 + segment_count * 0x20
if elf_offset + 0x40 > len(data) or data[elf_offset : elf_offset + 4] != b"\x7fELF":
    raise SystemExit(f"{path}: FSELF does not contain an ELF header")

program_offset = struct.unpack_from("<Q", data, elf_offset + 0x20)[0]
program_size = struct.unpack_from("<H", data, elf_offset + 0x36)[0]
program_count = struct.unpack_from("<H", data, elf_offset + 0x38)[0]
if program_size != 0x38 or elf_offset + program_offset + program_size * program_count > len(data):
    raise SystemExit(f"{path}: invalid ELF program-header table")

page_size = 0x4000
has_process_parameters = False
mapped_segments = 0
for index in range(program_count):
    header = elf_offset + program_offset + index * program_size
    segment_type, flags = struct.unpack_from("<II", data, header)
    file_offset, virtual_address = struct.unpack_from("<QQ", data, header + 8)
    alignment = struct.unpack_from("<Q", data, header + 48)[0]
    if segment_type == 0x61000001:
        has_process_parameters = True
    if segment_type != 1 or flags == 0:
        continue
    mapped_segments += 1
    if alignment != page_size:
        raise SystemExit(f"{path}: LOAD segment {index} alignment is {alignment:#x}, expected {page_size:#x}")
    if file_offset % page_size or virtual_address % page_size:
        raise SystemExit(
            f"{path}: LOAD segment {index} is not page aligned "
            f"(offset={file_offset:#x}, address={virtual_address:#x})"
        )
    if file_offset % alignment != virtual_address % alignment:
        raise SystemExit(f"{path}: LOAD segment {index} offset/address are incongruent")

if not has_process_parameters:
    raise SystemExit(f"{path}: PT_SCE_PROCPARAM is missing")
if mapped_segments == 0:
    raise SystemExit(f"{path}: no mapped LOAD segments")

print(f"Validated {mapped_segments} mapped LOAD segments and PT_SCE_PROCPARAM in {path}")
