#!/usr/bin/env python3
"""Makes every picture of the Moustache brand from the shapes in this file.

  python3 -m venv venv && venv/bin/pip install fonttools==4.60.1 pillow skia-pathops
  venv/bin/python scripts/brand/make_brand.py

It writes the font with the logo and the icons of the app, the program icons, the pictures of the installer and the
banner of the GitHub page. Change a shape or a color here, and never in the results.
"""
import io, math, struct
from pathlib import Path
import pathops
from fontTools.fontBuilder import FontBuilder
from fontTools.pens.cu2quPen import Cu2QuPen
from fontTools.pens.svgPathPen import SVGPathPen
from fontTools.pens.transformPen import TransformPen
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.svgLib.path import parse_path
from fontTools.ttLib import TTFont
from PIL import Image, ImageDraw, ImageFont

ROOT = Path(__file__).resolve().parents[2]
LOOK = ROOT / "pkg/app/look"
V2 = ROOT / "apps/desktop"
VIOLET, LIME, INK, WHITE, LILAC = "#5b2bd9", "#c9f24b", "#23123f", "#ffffff", "#efe8ff"

# The two shapes of the logo. The moustache is one half, and its mirror.
HALF = "M0-7C9-25 31-33 49-21C63-11 77-7 95-28C99 5 72 31 43 29C23 28 7 19 0 7Z"
BUBBLE = "M-68-84H68C98-84 114-66 114-38V20C114 48 98 64 68 64H-14L-52 102L-48 64H-68C-98 64-114 48-114 20V-38C-114-66-98-84-68-84Z"

# Icons on a grid of 24, drawn with one round pen. "fill:" is a closed shape without a pen.
ICONS = {
    "home": ["M3.5 11.6L11.2 4.4Q12 3.7 12.8 4.4L20.5 11.6", "M5.8 10V18.4Q5.8 20 7.4 20H16.7Q18.2 20 18.2 18.4V10", "M10 19.8V15.6Q10 14 12 14T14 15.6V19.8"],
    "history": ["M4.2 12.4A8 8 0 1 0 6.6 6.2", "M3.8 4.4L4.6 8.4L8.6 7.8", "M12 8V12.4L15 14.3"],
    "meetings": ["M4 5.2H13.6Q15.4 5.2 15.4 7V11Q15.4 12.8 13.6 12.8H8.6L5.4 15.6V12.8H4Q2.4 12.8 2.4 11V7Q2.4 5.2 4 5.2Z", "M18.4 9H19.8Q21.6 9 21.6 10.8V14.8Q21.6 16.6 19.8 16.6H18.8V19.4L15.6 16.6H12Q10.6 16.6 10.2 15.6"],
    "settings": ["M4 7.2H12.2", "M17.8 7.2H20", "M4 16.8H6.2", "M11.8 16.8H20", "M15 4.6A2.6 2.6 0 1 0 15.01 4.6Z", "M9 14.2A2.6 2.6 0 1 0 9.01 14.2Z"],
    "quit": ["M12 3.8V11.4", "M7.4 6.6A7.6 7.6 0 1 0 16.6 6.6"],
    "update": ["M12 4V14.4", "M7.4 10.2L12 14.8L16.6 10.2", "M5 19.8H19"],
    "dictionary": ["M12 6.6Q9 4.4 4.4 4.8V17.8Q9 17.4 12 19.6Q15 17.4 19.6 17.8V4.8Q15 4.4 12 6.6Z", "M12 7V19"],
    "snippets": ["M6.4 4.2L16.4 16", "M17.6 4.2L7.6 16", "M5.6 15.6A2.7 2.7 0 1 0 5.61 15.6Z", "M18.4 15.6A2.7 2.7 0 1 0 18.41 15.6Z"],
    "style": ["M4.6 19.4L5.6 15.2L15.6 5.2Q17 3.8 18.6 5.4T18.8 8.4L8.8 18.4L4.6 19.4Z", "M14 7L17 10"],
    "insights": ["M5 19.6V13", "M12 19.6V4.6", "M19 19.6V9"],
    "search": ["M10.6 4.2A6.4 6.4 0 1 0 10.61 4.2Z", "M15.4 15.4L20 20"],
    "check": ["M4.6 12.8L9.8 18L19.6 6.6"],
    "next": ["M9 5L16 12L9 19"],
    "back": ["M15 5L8 12L15 19"],
    "down": ["M5 9L12 16L19 9"],
    "up": ["M5 15L12 8L19 15"],
    "file": ["M6 4H13.6L18.6 9V18.4Q18.6 20 17 20H7.4Q5.8 20 5.8 18.4V4.2", "M13.2 4.4V9.4H18.4"],
    "barber": ["M8 6.4H16V17.6H8Z", "M6.4 4H17.6", "M6.4 20H17.6", "M8.4 11.4L15.6 7", "M8.4 16.4L15.6 12"],
    "play": ["fill:M8 5.4Q8 3.8 9.4 4.6L19 11Q20.4 12 19 13L9.4 19.4Q8 20.2 8 18.6Z"],
    "alert": ["M12 4.6V13.4", "M12 18.6V18.7"],
}
PEN = 2.5
FRAMES = 16      # The moustache from still to loud.
TILTS = 8        # The moustache while Moustache writes: it goes from left to right.


def svg(path, matrix=(1, 0, 0, 1, 0, 0)):
    out = pathops.Path()
    parse_path(path, TransformPen(out.getPen(), matrix))
    return out


def joined(*paths):
    """One outline. A mirrored shape runs the other way, so each step is a real union."""
    out = pathops.Path()
    for p in paths:
        one = pathops.Path()
        one.addPath(p)
        one.simplify(fix_winding=True)
        out = pathops.op(out, one, pathops.PathOp.UNION)
    out.simplify(fix_winding=True)
    return out


def moustache(loud=0.0, tilt=0.0, stretch=1.0):
    a, s = math.radians(-17 * loud), (1 + 0.25 * loud) * stretch
    c, n = math.cos(a), math.sin(a)
    right = (c, n, -n * s, c * s, 0, 0)
    left = (-c, n, n * s, c * s, 0, 0)
    # The bridge keeps the halves together when they turn.
    y, r = 1 + 7 * loud, (8 + 6 * loud) * stretch
    # Its lower corners are inside the halves, so that the lower edge is one smooth arch.
    w, low = 9 + 9 * loud, y + r * (0.8 + 0.06 * loud)
    bridge = f"M-9 {y - r * 0.6}Q0 {y - r * (0.25 + 0.6 * loud)} 9 {y - r * 0.6}L{w} {low}Q0 {y + r * (0.95 - 0.75 * loud)} {-w} {low}Z"
    both = joined(svg(HALF, right), svg(HALF, left), svg(bridge))
    t = math.radians(tilt)
    turned = pathops.Path()
    both.draw(TransformPen(turned.getPen(), (math.cos(t), math.sin(t), -math.sin(t), math.cos(t), 0, 0)))
    return turned


def icon(parts):
    done = []
    for part in parts:
        if part.startswith("fill:"):
            done.append(svg(part[5:]))
            continue
        line = svg(part)
        line.stroke(PEN, pathops.LineCap.ROUND_CAP, pathops.LineJoin.ROUND_JOIN, 4)
        line.convertConicsToQuads()
        done.append(line)
    return joined(*done)


def placed(shape, height, width):
    """The shape in the middle of a box of `width` by 1000 units, with y up. `height` is the box in its own units."""
    x0, y0, x1, y1 = shape.bounds
    k = 1000 / height
    out = pathops.Path()
    shape.draw(TransformPen(out.getPen(), (k, 0, 0, -k, width / 2 - k * (x0 + x1) / 2, 500 + k * (y0 + y1) / 2)))
    return out


def half(shape, side):
    """One side of the moustache, in a box of 1050 by 1000 units that touches the middle."""
    whole = placed(shape, 100, 2100)
    x0, x1, move = (-100, 1056, 0) if side == "left" else (1044, 2200, -1050)
    box = svg(f"M{x0}-500H{x1}V1500H{x0}Z")
    cut = pathops.op(whole, box, pathops.PathOp.INTERSECTION)
    out = pathops.Path()
    cut.draw(TransformPen(out.getPen(), (1, 0, 0, 1, move, 0)))
    return out


def tail():
    """The tail of the bubble, in a box as high as the complete bubble."""
    k = 1000 / 186
    out = pathops.Path()
    svg("M-48 56H-6L-14 64L-52 102Z").draw(TransformPen(out.getPen(), (k, 0, 0, -k, 114 * k, 102 * k)))
    return out


def fixed(shape, size):
    """An icon keeps its place on its grid."""
    k = 1000 / size
    out = pathops.Path()
    shape.draw(TransformPen(out.getPen(), (k, 0, 0, -k, 0, 1000)))
    return out


def make_font():
    # The toolkit draws a glyph of at most 256 pixels. So the bubble is a rounded box with this tail, and the moustache has
    # two glyphs. They overlap a little, so that no line shows between them.
    glyphs = {"tail": (0xE000, 1000, tail())}
    for i in range(FRAMES):
        for side, code in ("left", 0xE010), ("right", 0xE020):
            glyphs[f"loud{i}{side}"] = (code + i, 1050, half(moustache(i / (FRAMES - 1)), side))
    for i in range(TILTS):
        for side, code in ("left", 0xE030), ("right", 0xE038):
            glyphs[f"tilt{i}{side}"] = (code + i, 1050, half(moustache(0.12, 9 * math.sin(2 * math.pi * i / TILTS)), side))
    for i, (name, parts) in enumerate(ICONS.items()):
        glyphs[name] = (0xE040 + i, 1000, fixed(icon(parts), 24))
    order = [".notdef", "space", *glyphs]
    outlines, widths = {".notdef": TTGlyphPen(None).glyph(), "space": TTGlyphPen(None).glyph()}, {".notdef": (1000, 0), "space": (300, 0)}
    for name, (_, width, shape) in glyphs.items():
        pen = TTGlyphPen(None)
        shape.draw(Cu2QuPen(pen, 0.6, reverse_direction=True))
        outlines[name] = pen.glyph()
        widths[name] = (width, 0)
    fb = FontBuilder(1000, isTTF=True)
    fb.setupGlyphOrder(order)
    fb.setupCharacterMap({32: "space", **{code: name for name, (code, _, _) in glyphs.items()}})
    fb.setupGlyf(outlines)
    fb.setupHorizontalMetrics({n: (w, fb.font["glyf"][n].xMin if fb.font["glyf"][n].numberOfContours else 0) for n, (w, _) in widths.items()})
    fb.setupHorizontalHeader(ascent=1000, descent=0)
    fb.setupNameTable({"familyName": "Moustache Marks", "styleName": "Regular"})
    fb.setupOS2(sTypoAscender=1000, sTypoDescender=0, sTypoLineGap=0, usWinAscent=1000, usWinDescent=0, usWeightClass=400)
    fb.setupPost()
    fb.font["head"].created = fb.font["head"].modified = 3880000000  # The same shapes give the same file.
    fb.font.recalcTimestamp = False
    fb.save(LOOK / "MoustacheMarks.ttf")
    lines = [f"    ({name!r}, 0x{code:x})".replace("'", '"') for name, (code, _, _) in glyphs.items() if code >= 0xE040]
    print("icons:", ",\n".join(lines))


# The pictures.

def path_of(shape, matrix=(1, 0, 0, 1, 0, 0)):
    pen = SVGPathPen(None, ntos=lambda v: f"{v:.1f}".rstrip("0").rstrip("."))
    shape.draw(TransformPen(pen, matrix))
    return pen.getCommands()


def logo_svg(size=512, sticker=True):
    m = path_of(moustache(0.1), (0.98, 0, 0, 0.98, 0, -8))
    edge = f' stroke="{WHITE}" stroke-width="16" stroke-linejoin="round" paint-order="stroke"' if sticker else ""
    return (f'<svg xmlns="http://www.w3.org/2000/svg" width="{size}" height="{size}" viewBox="-128 -119 256 256" role="img" aria-label="Moustache">'
            f'<path d="{BUBBLE}" fill="{VIOLET}"{edge}/><path d="{m}" fill="{LIME}"/></svg>\n')


def polygons(shape, matrix):
    """Flat outlines for Pillow."""
    from fontTools.pens.recordingPen import RecordingPen
    pen = RecordingPen()
    shape.draw(TransformPen(pen, matrix))
    out, at = [], (0, 0)
    for op, pts in pen.value:
        if op == "moveTo":
            out.append([pts[0]]); at = pts[0]
        elif op == "lineTo":
            out[-1].append(pts[0]); at = pts[0]
        elif op in ("curveTo", "qCurveTo"):
            p = (at, *pts)
            for i in range(1, 25):
                t = i / 24; q = list(p)
                while len(q) > 1:
                    q = [((1 - t) * a[0] + t * b[0], (1 - t) * a[1] + t * b[1]) for a, b in zip(q, q[1:])]
                out[-1].append(q[0])
            at = pts[-1]
    return out


def fill(image, shape, matrix, color):
    for p in polygons(shape, matrix):
        ImageDraw.Draw(image).polygon(p, fill=color)


def logo_png(size, big=4):
    """A small icon gets a larger moustache, because its details disappear."""
    n = size * big
    k = n / 256
    image = Image.new("RGBA", (n, n), (0, 0, 0, 0))
    at = (k, 0, 0, k, n / 2, 119 * k)
    edge = svg(BUBBLE)
    edge.stroke(16, pathops.LineCap.ROUND_CAP, pathops.LineJoin.ROUND_JOIN, 4)
    edge.convertConicsToQuads()
    fill(image, joined(edge, svg(BUBBLE)), at, WHITE)
    fill(image, svg(BUBBLE), at, VIOLET)
    m = 1.0 if size > 48 else 1.1
    tall = 1.0 if size > 48 else 1.3
    fill(image, moustache(0.1, stretch=tall), (k * m, 0, 0, k * m, n / 2, 111 * k), LIME)
    return image.resize((size, size), Image.LANCZOS)


def as_png(image):
    out = io.BytesIO()
    image.save(out, "PNG", optimize=True)
    return out.getvalue()


def make_icons():
    icons = V2 / "src-tauri/icons"
    for name, size in ("32x32", 32), ("64x64", 64), ("128x128", 128), ("128x128@2x", 256), ("icon", 512), ("tray", 32):
        logo_png(size).save(icons / f"{name}.png", optimize=True)
    # Windows chooses the picture with the nearest size. Each one is a PNG.
    sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256]
    data = [as_png(logo_png(s)) for s in sizes]
    head, at = struct.pack("<HHH", 0, 1, len(sizes)), 6 + 16 * len(sizes)
    for s, d in zip(sizes, data):
        head += struct.pack("<BBBBHHII", s % 256, s % 256, 0, 0, 1, 32, len(d), at)
        at += len(d)
    (icons / "icon.ico").write_bytes(head + b"".join(data))
    body = b"".join(k + struct.pack(">I", len(d) + 8) + d for k, d in ((k, as_png(logo_png(s))) for k, s in ((b"ic07", 128), (b"ic08", 256), (b"ic09", 512), (b"ic10", 1024))))
    (icons / "icon.icns").write_bytes(b"icns" + struct.pack(">I", len(body) + 8) + body)
    logo_png(256).save(LOOK / "window.png", optimize=True)


def make_installer():
    out = V2 / "src-tauri/windows"
    display = lambda s: ImageFont.truetype(str(LOOK / "Grandstander-Bold.ttf"), s)
    old = [Image.open(out / n).size for n in ("nsis-header.bmp", "nsis-sidebar.bmp")]
    print("installer pictures:", old)
    w, h = old[0]
    head = Image.new("RGB", (w * 4, h * 4), WHITE)
    logo = logo_png(int(h * 0.8), 8).resize((int(h * 3.2), int(h * 3.2)), Image.LANCZOS)
    head.paste(logo, (w * 4 - int(h * 3.5), int(h * 0.4)), logo)
    head.resize((w, h), Image.LANCZOS).save(out / "nsis-header.bmp")
    w, h = old[1]
    n = 3
    side = Image.new("RGB", (w * n, h * n), VIOLET)
    k = w * n / 236
    fill(side, moustache(1.0), (k * 1.0, 0, 0, k * 1.0, w * n / 2, h * n * 0.30), LIME)
    d = ImageDraw.Draw(side)
    size = int(w * n * 0.17)
    d.text((w * n / 2, h * n * 0.50), "Moustache", font=display(size), fill=WHITE, anchor="mm")
    small = ImageFont.truetype(str(LOOK / "NunitoSans-SemiBold.ttf"), int(w * n * 0.085))
    d.text((w * n / 2, h * n * 0.57), "You talk.", font=small, fill=LILAC, anchor="mm")
    d.text((w * n / 2, h * n * 0.61), "It types.", font=small, fill=LILAC, anchor="mm")
    # A row of the moving moustache at the bottom.
    for i in range(5):
        fill(side, moustache(i / 4), (k * 0.17, 0, 0, k * 0.17, w * n * (0.14 + 0.18 * i), h * n * 0.92), "#8f6bee")
    side.resize((w, h), Image.LANCZOS).save(out / "nsis-sidebar.bmp")


def words(text, font, size, x, y, color, middle=False):
    """Text as shapes, because GitHub does not load fonts for a picture."""
    f = TTFont(LOOK / font)
    k, cmap, gs = size / f["head"].unitsPerEm, f.getBestCmap(), f.getGlyphSet()
    if middle:
        x -= sum(gs[cmap[ord(c)]].width for c in text) * k / 2
    out = []
    for c in text:
        pen = SVGPathPen(gs, ntos=lambda v: f"{v:.1f}".rstrip("0").rstrip("."))
        gs[cmap[ord(c)]].draw(TransformPen(pen, (k, 0, 0, -k, x, y)))
        out.append(pen.getCommands())
        x += gs[cmap[ord(c)]].width * k
    return f'<path fill="{color}" d="{"".join(out)}"/>'


def banner(w, h):
    bold, text = "Grandstander-Bold.ttf", "NunitoSans-SemiBold.ttf"
    parts = [f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}" role="img" aria-label="Moustache. You talk, it types.">',
             f'<rect width="{w}" height="{h}" rx="36" fill="{VIOLET}"/>']
    parts.append(f'<path fill="{WHITE}" d="{path_of(svg(BUBBLE), (1.35, 0, 0, 1.35, 250, h / 2 - 8))}"/>')
    parts.append(f'<path fill="{VIOLET}" d="{path_of(moustache(0.35), (1.32, 0, 0, 1.32, 250, h / 2 - 22))}"/>')
    parts.append(words("Moustache", bold, 132, 450, h / 2 - 6, WHITE))
    parts.append(words("You talk. It types. On your own computer.", text, 34, 456, h / 2 + 54, LILAC))
    for i in range(9):
        parts.append(f'<path fill="{LIME}" d="{path_of(moustache(abs(math.sin(i * 1.15)) ), (0.3, 0, 0, 0.3, 488 + i * 76, h / 2 + 116))}"/>')
    return "\n".join(parts) + "\n</svg>\n"


def make_pictures():
    assets = ROOT / "docs/assets"
    (assets / "moustache-icon.svg").write_text(logo_svg())
    (V2 / "public/moustache-mark.svg").write_text(logo_svg())
    mark = path_of(moustache(0.1), (0.42, 0, 0, 0.42, 54, 45))
    (assets / "moustache-logo.svg").write_text(
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 446 100" role="img" aria-label="Moustache">'
        f'<path fill="{VIOLET}" d="{path_of(svg(BUBBLE), (0.43, 0, 0, 0.43, 54, 48))}"/><path fill="{LIME}" d="{mark}"/>'
        f'{words("Moustache", "Grandstander-Bold.ttf", 62, 118, 64, VIOLET)}</svg>\n')
    (assets / "banner.svg").write_text(banner(1280, 400))


if __name__ == "__main__":
    make_font()
    make_icons()
    make_installer()
    make_pictures()
