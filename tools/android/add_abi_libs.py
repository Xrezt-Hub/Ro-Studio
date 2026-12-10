#!/usr/bin/env python3
"""Inject one or more ABI native libraries into an Android APK archive.

Usage:
    add_abi_libs.py <input_apk> <output_apk> <abi>=<so_path> [<abi>=<so_path> ...]

Existing JAR signature files under META-INF/ are stripped so the output APK can
be zipaligned and re-signed cleanly. Entries ending in .so, .arsc, or .dex
(including classes.dex) are written uncompressed (ZIP_STORED).
"""

import os
import sys
import zipfile
from pathlib import Path
from typing import Dict, List, Tuple

UNCOMPRESSED_SUFFIXES = (".so", ".arsc", ".dex")
SIGNATURE_SUFFIXES = (".SF", ".RSA", ".DSA", ".EC")
DETERMINISTIC_DATE_TIME = (2026, 1, 1, 0, 0, 0)


def is_signature_entry(name: str) -> bool:
    if not name.startswith("META-INF/"):
        return False
    if name == "META-INF/MANIFEST.MF":
        return True
    upper = name.upper()
    return any(upper.endswith(ext) for ext in SIGNATURE_SUFFIXES)


def compress_type_for(name: str) -> int:
    if name.endswith(UNCOMPRESSED_SUFFIXES):
        return zipfile.ZIP_STORED
    return zipfile.ZIP_DEFLATED


def parse_abi_specs(raw_specs: List[str]) -> Dict[str, Path]:
    mapping: Dict[str, Path] = {}
    for spec in raw_specs:
        if "=" not in spec:
            raise ValueError(f"Expected <abi>=<so_path>, got: {spec!r}")
        abi, so_str = spec.split("=", 1)
        abi = abi.strip()
        so_path = Path(so_str.strip())
        if not abi or "/" in abi or "\\" in abi:
            raise ValueError(f"Invalid ABI name: {abi!r}")
        if not so_path.is_file():
            raise FileNotFoundError(f"Native library for ABI {abi!r} not found: {so_path}")
        mapping[abi] = so_path
    return mapping


def inject_abi_libs(input_apk: Path, output_apk: Path, abi_libs: Dict[str, Path]) -> None:
    replaced_entries = {f"lib/{abi}/librostudio_android.so" for abi in abi_libs}
    output_apk.parent.mkdir(parents=True, exist_ok=True)

    with zipfile.ZipFile(input_apk, "r") as zin, zipfile.ZipFile(output_apk, "w") as zout:
        for info in zin.infolist():
            name = info.filename
            if is_signature_entry(name) or name in replaced_entries:
                continue
            out_info = zipfile.ZipInfo(name, date_time=DETERMINISTIC_DATE_TIME)
            out_info.compress_type = compress_type_for(name)
            out_info.external_attr = info.external_attr
            zout.writestr(out_info, zin.read(name))

        for abi in sorted(abi_libs):
            entry_name = f"lib/{abi}/librostudio_android.so"
            out_info = zipfile.ZipInfo(entry_name, date_time=DETERMINISTIC_DATE_TIME)
            out_info.compress_type = zipfile.ZIP_STORED
            out_info.external_attr = 0o100644 << 16
            zout.writestr(out_info, abi_libs[abi].read_bytes())


def main(argv: List[str]) -> int:
    if len(argv) < 4:
        sys.stderr.write(
            f"Usage: {os.path.basename(argv[0])} <input_apk> <output_apk> <abi>=<so_path> [...]\n"
        )
        return 2

    input_apk = Path(argv[1])
    output_apk = Path(argv[2])
    if not input_apk.is_file():
        sys.stderr.write(f"error: input APK not found: {input_apk}\n")
        return 1

    try:
        abi_libs = parse_abi_specs(argv[3:])
        inject_abi_libs(input_apk, output_apk, abi_libs)
    except (ValueError, FileNotFoundError, zipfile.BadZipFile) as exc:
        sys.stderr.write(f"error: {exc}\n")
        return 1

    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
