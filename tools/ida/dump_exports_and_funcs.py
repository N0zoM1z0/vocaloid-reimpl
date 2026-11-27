"""Headless IDAPython script: dump exports and function table to JSON."""

import json
import os
import traceback

import ida_auto
import ida_entry
import ida_funcs
import ida_nalt
import ida_name
import ida_pro
import idautils
import idc


def demangle(name: str) -> str:
    if not name:
        return ""
    res = ida_name.demangle_name(name, 0)
    return res if res else name


def run() -> int:
    ida_auto.auto_wait()

    out_path = idc.ARGV[1] if len(idc.ARGV) > 1 else "ida_inventory.json"
    out_dir = os.path.dirname(out_path)
    if out_dir and not os.path.exists(out_dir):
        os.makedirs(out_dir, exist_ok=True)

    exports = []
    for idx in range(ida_entry.get_entry_qty()):
        ordinal = ida_entry.get_entry_ordinal(idx)
        ea = ida_entry.get_entry(ordinal)
        name = ida_entry.get_entry_name(ordinal) or ""
        exports.append(
            {
                "ordinal": ordinal,
                "ea": f"0x{ea:08x}",
                "name": name,
                "demangled": demangle(name),
            }
        )

    functions = []
    for ea in idautils.Functions():
        func = ida_funcs.get_func(ea)
        name = ida_funcs.get_func_name(ea) or ""
        functions.append(
            {
                "ea": f"0x{ea:08x}",
                "size": (func.end_ea - func.start_ea) if func else 0,
                "name": name,
                "demangled": demangle(name),
            }
        )

    payload = {
        "input_file": ida_nalt.get_root_filename(),
        "image_base": f"0x{ida_nalt.get_imagebase():08x}",
        "export_count": len(exports),
        "function_count": len(functions),
        "exports": exports,
        "functions": functions,
    }

    with open(out_path, "w", encoding="utf-8") as fh:
        json.dump(payload, fh, indent=2)

    return 0


def main() -> None:
    rc = 1
    try:
        rc = run()
    except Exception:  # noqa: BLE001
        traceback.print_exc()
        rc = 1
    finally:
        ida_pro.qexit(rc)


if __name__ == "__main__":
    main()
