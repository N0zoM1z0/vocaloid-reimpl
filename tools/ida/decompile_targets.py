"""Headless IDAPython script: batch Hex-Rays decompilation for named targets."""

import os
import traceback

import ida_auto
import ida_hexrays
import ida_name
import ida_pro
import idc


def resolve_ea(token: str) -> int:
    token = token.strip()
    if token.lower().startswith("0x"):
        return int(token, 16)
    return ida_name.get_name_ea(idc.BADADDR, token)


def run() -> int:
    ida_auto.auto_wait()

    if len(idc.ARGV) < 3:
        return 2

    out_path = idc.ARGV[1]
    targets = [t.strip() for t in idc.ARGV[2].split(",") if t.strip()]

    out_dir = os.path.dirname(out_path)
    if out_dir and not os.path.exists(out_dir):
        os.makedirs(out_dir, exist_ok=True)

    has_hexrays = ida_hexrays.init_hexrays_plugin()
    lines = []

    for token in targets:
        ea = resolve_ea(token)
        if ea == idc.BADADDR:
            lines.append(f"// [NOT FOUND] {token}\n")
            continue
        lines.append("// ============================================================\n")
        lines.append(f"// TARGET: {token} @ 0x{ea:08x}\n")
        lines.append("// ============================================================\n")
        if has_hexrays:
            try:
                cfunc = ida_hexrays.decompile(ea)
                lines.append(str(cfunc) + "\n\n")
            except Exception as exc:  # noqa: BLE001
                lines.append(f"// [DECOMPILE ERROR] {exc}\n\n")
        else:
            lines.append("// [ERROR] Hex-Rays decompiler plugin not available.\n\n")

    with open(out_path, "w", encoding="utf-8") as fh:
        fh.writelines(lines)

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
