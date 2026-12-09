#!/usr/bin/env python3
"""
Dado Icon & Timber Palette Studio (zero third-party dependencies).

Examples:
  python render.py --list
  python render.py --wood cherry --expr happy --out cherry-happy.svg
  python render.py --joinery hinoki cherry verawood --out trio.svg
  python render.py --export-all
"""

import argparse
import json
import shutil
import struct
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
PALETTES_PATH = HERE / "palettes.json"

# 12 playful expressions on the canonical 14x14 Dado face (notches occupy outer 2px at center 5..8)
# Coordinates are (x, y) within 0..13.
# Optional highlight pixels ('H') use body color or bright tint — keep strictly pure 2-color ('E')
# except 'cool' which keeps pure crisp pixel silhouette with 1px inner shine (body color cutout)!
EXPRESSIONS: dict[str, dict] = {
    "idle": {
        "label": "Idle · 默认",
        "pixels": [(4, 5), (4, 6), (9, 5), (9, 6)],
    },
    "happy": {
        "label": "Happy · 开心",
        # Two crisp ^ ^ pixel arches at x=3..5 and x=8..10, y=5..6
        "pixels": [(4, 5), (3, 6), (5, 6), (9, 5), (8, 6), (10, 6)],
    },
    "wink": {
        "label": "Wink · 眨眼",
        # Left 1x2 eye + right 2x1 closed wink
        "pixels": [(4, 5), (4, 6), (8, 6), (9, 6)],
    },
    "blink": {
        "label": "Blink · 闭眼",
        # Calm 2x1 horizontal closed eyes
        "pixels": [(3, 6), (4, 6), (9, 6), (10, 6)],
    },
    "look-right": {
        "label": "Look R · 右看",
        "pixels": [(5, 5), (5, 6), (10, 5), (10, 6)],
    },
    "look-left": {
        "label": "Look L · 左看",
        "pixels": [(3, 5), (3, 6), (8, 5), (8, 6)],
    },
    "look-up": {
        "label": "Look Up · 灵光",
        "pixels": [(4, 4), (4, 5), (9, 4), (9, 5)],
    },
    "error": {
        "label": "Error · 拦截",
        # Crisp 3x3 x x eyes at x=3..5 and x=8..10, y=5..7
        "pixels": [
            (3, 5), (5, 5), (4, 6), (3, 7), (5, 7),
            (8, 5), (10, 5), (9, 6), (8, 7), (10, 7),
        ],
    },
}


def load_config() -> dict:
    return json.loads(PALETTES_PATH.read_text(encoding="utf-8"))


def make_dado_14(expr_name: str = "idle") -> list[str]:
    if expr_name not in EXPRESSIONS:
        raise ValueError(f"Unknown expression '{expr_name}'. Available: {', '.join(EXPRESSIONS)}")
    eye_set = set(EXPRESSIONS[expr_name]["pixels"])
    size, notch_w, notch_d = 14, 4, 2
    n0 = (size - notch_w) // 2
    n1 = n0 + notch_w
    grid = [["." for _ in range(size)] for _ in range(size)]
    for sy in range(size):
        for sx in range(size):
            in_top = (sy < notch_d) and (n0 <= sx < n1)
            in_bot = (sy >= size - notch_d) and (n0 <= sx < n1)
            in_left = (sx < notch_d) and (n0 <= sy < n1)
            in_right = (sx >= size - notch_d) and (n0 <= sy < n1)
            if in_top or in_bot or in_left or in_right:
                continue
            grid[sy][sx] = "E" if (sx, sy) in eye_set else "X"
    return ["".join(r) for r in grid]


def grid_to_path_d(grid: list[str], ch: str, ox: int = 0, oy: int = 0, sc: int = 1) -> str:
    cmds = []
    for y, row in enumerate(grid):
        x = 0
        while x < len(row):
            if row[x] != ch:
                x += 1
                continue
            x0 = x
            while x < len(row) and row[x] == ch:
                x += 1
            cmds.append(f"M{ox + x0 * sc} {oy + y * sc}h{(x - x0) * sc}v{sc}h-{(x - x0) * sc}z")
    return "".join(cmds)


def build_icon_svg(wood_cfg: dict, expr_name: str = "idle", size_px: int = 512) -> str:
    grid14 = make_dado_14(expr_name)
    d_x = grid_to_path_d(grid14, "X", ox=1, oy=1, sc=1)
    d_e = grid_to_path_d(grid14, "E", ox=1, oy=1, sc=1)
    return (
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" '
        f'width="{size_px}" height="{size_px}" shape-rendering="crispEdges">\n'
        f'  <path d="{d_x}" fill="{wood_cfg["body"]}"/>\n'
        f'  <path d="{d_e}" fill="{wood_cfg["eye"]}"/>\n'
        '</svg>\n'
    )


def build_joinery_svg(
    woods: list[dict],
    exprs: list[str],
    pin_color: str = "#F5C223",
    gap: int = 2,
    scale_px: int = 24,
) -> str:
    """
    Airy Dado Joinery (canonical top-left style):
      - gap = 2px between Dado blocks
      - Floating pin = (gap + 2) x 2 = 4x2 with exact 1px air halo inside both notches
      - 1px transparent padding all around
    """
    n = len(woods)
    vw = 2 + n * 14 + (n - 1) * gap
    vh = 16
    step = 14 + gap

    elements = []
    d_pins = []
    for k, (wcfg, ename) in enumerate(zip(woods, exprs)):
        bx = 1 + k * step
        g = make_dado_14(ename)
        elements.append(f'  <path d="{grid_to_path_d(g, "X", ox=bx, oy=1, sc=1)}" fill="{wcfg["body"]}"/>')
        elements.append(f'  <path d="{grid_to_path_d(g, "E", ox=bx, oy=1, sc=1)}" fill="{wcfg["eye"]}"/>')
        if k < n - 1:
            px = bx + 13
            py = 1 + 6
            pw = gap + 2
            d_pins.append(f"M{px} {py}h{pw}v2h-{pw}z")
    if d_pins:
        elements.append(f'  <path d="{"".join(d_pins)}" fill="{pin_color}"/>')

    return (
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {vw} {vh}" '
        f'width="{vw * scale_px}" height="{vh * scale_px}" shape-rendering="crispEdges">\n'
        + "\n".join(elements)
        + "\n</svg>\n"
    )


def resvg_render(svg_path: Path, png_path: Path, width: int | None = None):
    cmd = ["resvg", str(svg_path), str(png_path)]
    if width is not None:
        cmd.extend(["--width", str(width)])
    subprocess.run(cmd, check=True)


def build_ico(ico_path: Path, png_entries: list[tuple[int, bytes]]):
    count = len(png_entries)
    header = struct.pack("<HHH", 0, 1, count)
    offset = 6 + 16 * count
    dirs, blobs = [], []
    for size, data in png_entries:
        dim = 0 if size >= 256 else size
        dirs.append(struct.pack("<BBBBHHII", dim, dim, 0, 0, 1, 32, len(data), offset))
        blobs.append(data)
        offset += len(data)
    ico_path.write_bytes(header + b"".join(dirs) + b"".join(blobs))


def export_all(cfg: dict):
    woods = cfg["woods"]
    def_wood = woods[cfg["default_wood"]]
    pin_color = cfg["pin_color"]
    gap = cfg["joinery_gap"]

    woods_dir = HERE / "woods"
    expr_dir = HERE / "expressions"
    if woods_dir.exists():
        shutil.rmtree(woods_dir)
    if expr_dir.exists():
        shutil.rmtree(expr_dir)
    woods_dir.mkdir(parents=True, exist_ok=True)
    expr_dir.mkdir(parents=True, exist_ok=True)

    # 1. Default primary icon + PNGs + favicon.ico
    main_svg = HERE / "dado.svg"
    main_svg.write_text(build_icon_svg(def_wood, "idle", 512), encoding="utf-8")
    has_resvg = shutil.which("resvg") is not None
    if has_resvg:
        resvg_render(main_svg, HERE / "dado-512.png", width=512)
        resvg_render(main_svg, HERE / "dado-128.png", width=128)
        resvg_render(main_svg, HERE / "dado-32.png", width=32)

        ico_entries = []
        for sz in (16, 32, 48):
            tmp = HERE / f".tmp_fav_{sz}.png"
            try:
                resvg_render(main_svg, tmp, width=sz)
                ico_entries.append((sz, tmp.read_bytes()))
            finally:
                if tmp.exists():
                    tmp.unlink()
        build_ico(HERE / "favicon.ico", ico_entries)

    # 2. Updated gap=2 joinery banners (each Dado gets its own playful expression!)
    j2 = HERE / "dado-joinery.svg"
    j2.write_text(build_joinery_svg([def_wood, def_wood], ["look-right", "wink"], pin_color, gap, 24), encoding="utf-8")
    j3 = HERE / "dado-joinery-3.svg"
    j3.write_text(build_joinery_svg([def_wood, def_wood, def_wood], ["look-right", "happy", "wink"], pin_color, gap, 20), encoding="utf-8")
    if has_resvg:
        resvg_render(j2, HERE / "dado-joinery.png")
        resvg_render(j3, HERE / "dado-joinery-3.png")

    # 3. All 12 real-world timber species SVGs
    for wid, wcfg in woods.items():
        (woods_dir / f"dado-{wid}.svg").write_text(build_icon_svg(wcfg, "idle", 512), encoding="utf-8")

    # 4. All 12 expressions SVGs (in default Hinoki wood)
    for eid in EXPRESSIONS:
        (expr_dir / f"dado-{eid}.svg").write_text(build_icon_svg(def_wood, eid, 512), encoding="utf-8")

    print(f"Exported: primary icon, favicon.ico, gap={gap} joinery, {len(woods)} woods, {len(EXPRESSIONS)} expressions.")


def main():
    cfg = load_config()
    p = argparse.ArgumentParser(description="Dado Timber Palette & Expression SVG Generator")
    p.add_argument("--list", action="store_true", help="List all available woods and expressions")
    p.add_argument("--wood", default=cfg["default_wood"], help="Wood species ID")
    p.add_argument("--expr", default=cfg["default_expression"], help="Expression ID")
    p.add_argument("--joinery", nargs="+", help="Render a multi-block joinery chain of wood IDs (e.g. hinoki cherry verawood)")
    p.add_argument("--exprs", nargs="+", help="Optional per-block expressions for --joinery")
    p.add_argument("--gap", type=int, default=cfg["joinery_gap"], help="Pixel gap between blocks in joinery")
    p.add_argument("--pin", default=cfg["pin_color"], help="Hex color for joinery dowel pin")
    p.add_argument("--out", help="Output SVG path")
    p.add_argument("--export-all", action="store_true", help="Rebuild the full standard asset pack in this folder")
    args = p.parse_args()

    if args.list:
        print("Woods:")
        for k, v in cfg["woods"].items():
            mark = " (default)" if k == cfg["default_wood"] else ""
            print(f"  {k:<12} {v['name_zh']:<8} {v['body']} / {v['eye']}{mark}")
        print("\nExpressions:")
        for k, v in EXPRESSIONS.items():
            print(f"  {k:<12} {v['label']}")
        return

    if args.export_all:
        export_all(cfg)
        return

    woods_map = cfg["woods"]
    if args.joinery:
        wlist = [woods_map[w] for w in args.joinery]
        default_cycle = ["look-right", "happy", "wink", "look-up", "blink", "look-left", "idle"]
        elist = args.exprs if args.exprs else [default_cycle[i % len(default_cycle)] for i in range(len(wlist))]
        if len(elist) != len(wlist):
            sys.exit("--exprs count must match --joinery count")
        svg = build_joinery_svg(wlist, elist, pin_color=args.pin, gap=args.gap)
    else:
        if args.wood not in woods_map:
            sys.exit(f"Unknown wood '{args.wood}'. Run --list to see options.")
        svg = build_icon_svg(woods_map[args.wood], args.expr)

    if args.out:
        out_p = Path(args.out)
        out_p.write_text(svg, encoding="utf-8")
        print("Wrote:", out_p)
    else:
        print(svg, end="")


if __name__ == "__main__":
    main()
