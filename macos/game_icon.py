"""Extract the game's own Windows icon and convert it using macOS tools."""
from pathlib import Path
import mmap
import struct
import subprocess


def create_game_icon(executable: Path, work: Path) -> Path:
    with executable.open("rb") as handle, mmap.mmap(handle.fileno(), 0, access=mmap.ACCESS_READ) as data:
        if data[:2] != b"MZ":
            raise ValueError("not a Windows executable")
        pe = struct.unpack_from("<I", data, 0x3c)[0]
        if data[pe:pe + 4] != b"PE\0\0":
            raise ValueError("invalid PE header")
        count = struct.unpack_from("<H", data, pe + 6)[0]
        optional_size = struct.unpack_from("<H", data, pe + 20)[0]
        optional = pe + 24
        magic = struct.unpack_from("<H", data, optional)[0]
        if magic not in (0x10b, 0x20b):
            raise ValueError("unsupported PE format")
        resource_rva = struct.unpack_from("<I", data, optional + (112 if magic == 0x20b else 96) + 16)[0]
        sections = []
        for i in range(count):
            position = optional + optional_size + i * 40
            size, address, raw_size, raw = struct.unpack_from("<IIII", data, position + 8)
            sections.append((address, max(size, raw_size), raw))

        def offset(rva):
            for address, size, raw in sections:
                if address <= rva < address + size:
                    return raw + rva - address
            raise ValueError("resource RVA outside PE sections")

        base = offset(resource_rva)

        def entries(relative):
            named, ids = struct.unpack_from("<HH", data, base + relative + 12)
            return [struct.unpack_from("<II", data, base + relative + 16 + i * 8)
                    for i in range(named + ids)]

        def payload(entry):
            for _ in range(4):
                if not entry & 0x80000000:
                    rva, size = struct.unpack_from("<II", data, base + entry)
                    start = offset(rva)
                    if not 0 < size <= 16 * 1024 * 1024 or start + size > len(data):
                        raise ValueError("invalid icon resource size")
                    return data[start:start + size]
                children = entries(entry & 0x7fffffff)
                entry = children[0][1]
            raise ValueError("invalid icon resource tree")

        types = dict(entries(0))
        icons = dict(entries(types[3] & 0x7fffffff))
        group = payload(types[14])
        reserved, kind, count = struct.unpack_from("<HHH", group)
        if reserved or kind != 1 or not 0 < count <= 256:
            raise ValueError("invalid icon group")
        directory = bytearray(struct.pack("<HHH", 0, 1, count))
        images = bytearray()
        for i in range(count):
            position = 6 + 14 * i
            icon_id = struct.unpack_from("<H", group, position + 12)[0]
            image = payload(icons[icon_id])
            directory.extend(group[position:position + 8])
            directory.extend(struct.pack("<II", len(image), 6 + count * 16 + len(images)))
            images.extend(image)
        ico = work / "game.ico"
        ico.write_bytes(directory + images)

    png = work / "game.png"
    subprocess.run(["/usr/bin/sips", "-s", "format", "png", str(ico), "--out", str(png)], check=True)
    iconset = work / "game.iconset"
    iconset.mkdir()
    for size in (16, 32, 128, 256, 512):
        for scale in (1, 2):
            name = f"icon_{size}x{size}" + ("@2x" if scale == 2 else "") + ".png"
            subprocess.run(["/usr/bin/sips", "-z", str(size * scale), str(size * scale),
                            str(png), "--out", str(iconset / name)], check=True, capture_output=True)
    result = work / "genshin.icns"
    subprocess.run(["/usr/bin/iconutil", "-c", "icns", str(iconset), "-o", str(result)], check=True)
    return result
