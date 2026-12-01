#!/usr/bin/env python3
# SPDX-FileCopyrightText: Portitor contributors
#
# SPDX-License-Identifier: Apache-2.0
"""Draw the picture of a .drawio.svg file again from its draw.io model.

A .drawio.svg file holds two things: the draw.io model (the `content`
attribute), which draw.io opens and edits, and the SVG picture, which
GitHub shows. draw.io writes both when it saves. This script writes the
picture from the model, in the style of docs/diagrams (C4 colours,
Helvetica, dashed yellow ports), for a model edited without draw.io: a
script, or a text editor on the extracted model.

    python3 scripts/drawio_svg.py extract FILE.drawio.svg > model.xml
    python3 scripts/drawio_svg.py render FILE.drawio.svg [MODEL.xml]

`render` with a model file puts that model (an <mxfile> or an
<mxGraphModel>) into FILE and draws it; without one it draws FILE's own
model again. It draws the shapes docs/diagrams uses: text, boxes
(rounded or not, dashed or not), cylinders, ellipses, and edges with
their waypoints, exit and entry points and labels. Text is wrapped with
Helvetica's character widths; a browser may wrap a little differently,
which is why the picture keeps every line it measured.
"""
import html
import re
import sys
import xml.etree.ElementTree as ET
from pathlib import Path

FONT = 'font-family="Helvetica, Arial, sans-serif"'

# Helvetica character widths (Adobe font metrics, 1/1000 em), ASCII 32-126.
WIDTHS = [
    278, 278, 355, 556, 556, 889, 667, 191, 333, 333, 389, 584, 278, 333, 278, 278,
    556, 556, 556, 556, 556, 556, 556, 556, 556, 556, 278, 278, 584, 584, 584, 556,
    1015, 667, 667, 722, 722, 667, 611, 778, 722, 278, 500, 667, 556, 833, 722, 778,
    667, 778, 722, 667, 611, 722, 667, 944, 667, 667, 611, 278, 278, 278, 469, 556,
    333, 556, 556, 500, 556, 556, 278, 556, 556, 222, 222, 500, 222, 833, 556, 556,
    556, 556, 333, 500, 278, 556, 500, 722, 500, 500, 500, 334, 260, 334, 584,
]


def text_width(text, size, bold=False):
    """The width of `text` in Helvetica at `size` px."""
    total = 0
    for char in text:
        code = ord(char)
        total += WIDTHS[code - 32] if 32 <= code <= 126 else 556
    return total * size / 1000 * (1.07 if bold else 1.0)


def wrap(text, size, bold, width):
    """`text` cut into lines no wider than `width`, at spaces."""
    if width <= 0:
        return [text]
    lines = []
    line = ""
    for word in text.split(" "):
        candidate = word if not line else line + " " + word
        if line and text_width(candidate, size, bold) > width:
            lines.append(line)
            line = word
        else:
            line = candidate
    lines.append(line)
    return lines


def parse_style(style):
    """A draw.io style string as a dict; a bare first word is `shape`."""
    out = {}
    for part in (style or "").split(";"):
        part = part.strip()
        if not part:
            continue
        if "=" in part:
            key, value = part.split("=", 1)
            out[key] = value
        else:
            out.setdefault("shape", part)
    return out


def num(value, default=0.0):
    try:
        return float(value)
    except (TypeError, ValueError):
        return default


def label_runs(value, size, bold):
    """The label's paragraphs as (text, size, bold) runs, from draw.io's HTML.

    A <br> or a line end starts a new paragraph; <b> is bold; a <font>
    with font-size sets the size; an empty paragraph is a short gap."""
    value = value or ""
    paragraphs = re.split(r"<br\s*/?>|\n", value)
    runs = []
    for paragraph in paragraphs:
        is_bold = bold or "<b>" in paragraph
        match = re.search(r"font-size:\s*(\d+(?:\.\d+)?)px", paragraph)
        run_size = float(match.group(1)) if match else size
        # only draw.io's formatting tags: "<IssuerService>" in a label is text
        text = html.unescape(re.sub(r"</?(?:b|i|u|font|span|div)\b[^>]*>", "", paragraph))
        runs.append((text, run_size, is_bold))
    return runs


def fmt(value):
    """A coordinate as the pictures write it: no '.0' on whole numbers."""
    return f"{value:g}" if float(value).is_integer() else f"{value:.1f}"


class Picture:
    def __init__(self):
        self.back = []  # frames and lifelines, below everything
        self.lines = []  # edges
        self.shapes = []  # boxes
        self.labels = []  # edge labels and free text, on top

    def text(self, out, x, y, text, size, bold, color, anchor):
        weight = "bold" if bold else "normal"
        out.append(
            f'<text x="{x:.1f}" y="{y:.1f}" font-size="{fmt(size)}" font-weight="{weight}" fill="{color}" '
            f'text-anchor="{anchor}" dominant-baseline="middle" {FONT}>{html.escape(text, quote=False)}</text>'
        )


def line_height(size, empty):
    return 6.0 if empty else round(size * 1.25 + 1, 1)


def lay_out(runs, width):
    """Wrapped lines (text, size, bold, height) of the label runs."""
    out = []
    for text, size, bold in runs:
        if not text.strip():
            out.append(("", size, bold, line_height(size, True)))
            continue
        for line in wrap(text, size, bold, width):
            out.append((line, size, bold, line_height(size, False)))
    return out


def draw_text_block(pic, out, cell, style, x, y, w, h, color):
    """The label of a vertex inside its box (x, y, w, h)."""
    size = num(style.get("fontSize"), 12)
    bold = style.get("fontStyle") in ("1", "3")
    align = style.get("align", "center")
    valign = style.get("verticalAlign", "middle")
    left = num(style.get("spacingLeft"), 0)
    right = num(style.get("spacingRight"), 0)
    top = num(style.get("spacingTop"), 0)
    bottom = num(style.get("spacingBottom"), 0)
    is_text = style.get("shape") == "text"
    padding = 0 if is_text or style.get("fillColor") == "none" else (18 if h >= 40 else 4)
    lines = lay_out(label_runs(cell.get("value"), size, bold), w - left - right - 2 * padding)
    total = sum(line[3] for line in lines)
    if valign == "top":
        cursor = y + top + (4 if not is_text else 0)
    elif valign == "bottom":
        cursor = y + h - bottom - total - (2 if not is_text else 0)
    else:
        cursor = y + top + (h - top - bottom - total) / 2
    if align == "left":
        tx, anchor = x + left, "start"
    elif align == "right":
        tx, anchor = x + w - right, "end"
    else:
        tx, anchor = x + w / 2, "middle"
    for text, line_size, line_bold, height in lines:
        if text:
            pic.text(out, tx, cursor + height / 2, text, line_size, line_bold, color, anchor)
        cursor += height


def draw_vertex(pic, cell, geo):
    style = parse_style(cell.get("style"))
    x, y, w, h = (num(geo.get(k)) for k in ("x", "y", "width", "height"))
    shape = style.get("shape", "")
    color = style.get("fontColor", "#000000")
    fill = style.get("fillColor", "#FFFFFF")
    stroke = style.get("strokeColor", "#000000")
    width = num(style.get("strokeWidth"), 1)
    dash = ""
    if style.get("dashed") == "1":
        dash = f' stroke-dasharray="{style.get("dashPattern", "5 3")}"'
    stroke_width = f' stroke-width="{fmt(width)}"' if width != 1 else ""
    if shape == "text":
        draw_text_block(pic, pic.labels, cell, style, x, y, w, h, color)
        return
    out = pic.back if fill == "none" else pic.shapes
    if shape == "cylinder3":
        # a low cylinder (a legend's) gets flatter ends
        size = min(num(style.get("size"), 12), h / 4)
        rx = w / 2
        out.append(
            f'<path d="M{fmt(x)},{fmt(y + size)} a{rx:.1f},{fmt(size)} 0 0 1 {fmt(w)},0 v{fmt(h - 2 * size)} '
            f'a{rx:.1f},{fmt(size)} 0 0 1 -{fmt(w)},0 z" fill="{fill}" stroke="{stroke}"{dash}/>'
        )
        out.append(f'<path d="M{fmt(x)},{fmt(y + size)} a{rx:.1f},{fmt(size)} 0 0 0 {fmt(w)},0" fill="none" stroke="{stroke}"/>')
        # the label sits below the top ellipse
        draw_text_block(pic, out, cell, style, x, y + size, w, h - size, color)
        return
    if shape in ("ellipse", "endState"):
        out.append(
            f'<ellipse cx="{x + w / 2:.1f}" cy="{y + h / 2:.1f}" rx="{w / 2:.1f}" ry="{h / 2:.1f}" '
            f'fill="{fill}" stroke="{stroke}"/>'
        )
        return
    rounded = style.get("rounded") == "1"
    rx = f' rx="{fmt(num(style.get("arcSize"), 10))}"' if rounded else ""
    out.append(
        f'<rect x="{fmt(x)}" y="{fmt(y)}" width="{fmt(w)}" height="{fmt(h)}"{rx} fill="{fill}" '
        f'stroke="{stroke}"{stroke_width}{dash}/>'
    )
    draw_text_block(pic, out if fill != "none" else pic.labels, cell, style, x, y, w, h, color)


def box_of(cells, cell_id):
    cell = cells.get(cell_id)
    if cell is None:
        return None
    geo = cell.find("mxGeometry")
    return tuple(num(geo.get(k)) for k in ("x", "y", "width", "height"))


def attach(box, style, prefix, toward):
    """Where an edge leaves or enters `box`: its exit/entry point, or the
    side that faces `toward`."""
    x, y, w, h = box
    if prefix + "X" in style:
        return (x + w * num(style[prefix + "X"]), y + h * num(style[prefix + "Y"]))
    cx, cy = x + w / 2, y + h / 2
    tx, ty = toward
    dx, dy = tx - cx, ty - cy
    if dx == 0 and dy == 0:
        return (cx, cy)
    if abs(dx) * h > abs(dy) * w:
        return (x + w if dx > 0 else x, cy + dy * (w / 2) / abs(dx))
    return (cx + dx * (h / 2) / abs(dy), y + h if dy > 0 else y)


def edge_points(cells, cell, style):
    geo = cell.find("mxGeometry")
    waypoints = []
    source_point = target_point = None
    offset = (0.0, 0.0)
    if geo is not None:
        array = geo.find("Array")
        if array is not None:
            waypoints = [(num(p.get("x")), num(p.get("y"))) for p in array.findall("mxPoint")]
        for point in geo.findall("mxPoint"):
            role = point.get("as")
            xy = (num(point.get("x")), num(point.get("y")))
            if role == "sourcePoint":
                source_point = xy
            elif role == "targetPoint":
                target_point = xy
            elif role == "offset":
                offset = xy
    source = box_of(cells, cell.get("source"))
    target = box_of(cells, cell.get("target"))
    target_center = None
    if target is not None:
        target_center = (target[0] + target[2] / 2, target[1] + target[3] / 2)
    source_center = None
    if source is not None:
        source_center = (source[0] + source[2] / 2, source[1] + source[3] / 2)
    first_toward = waypoints[0] if waypoints else (target_point or target_center or (0, 0))
    last_toward = waypoints[-1] if waypoints else (source_point or source_center or (0, 0))
    start = attach(source, style, "exit", first_toward) if source else source_point
    end = attach(target, style, "entry", last_toward) if target else target_point
    return [start] + waypoints + [end], offset


def flat(a, b):
    """Whether the segment from a to b is more across than down."""
    return abs(b[1] - a[1]) < abs(b[0] - a[0])


def label_anchor(points, relative_x):
    """The point of the edge that carries its label: draw.io's relative
    position along the whole edge when the model sets one, else the
    middle of the longest segment."""
    segments = list(zip(points, points[1:]))
    lengths = [abs(b[0] - a[0]) + abs(b[1] - a[1]) for a, b in segments]
    if relative_x is None:
        index = max(range(len(lengths)), key=lambda i: lengths[i])
        a, b = segments[index]
        return ((a[0] + b[0]) / 2, (a[1] + b[1]) / 2), flat(a, b), lengths[index]
    distance = (relative_x + 1) / 2 * sum(lengths)
    for (a, b), length in zip(segments, lengths):
        if distance <= length:
            share = distance / length if length else 0
            return (a[0] + (b[0] - a[0]) * share, a[1] + (b[1] - a[1]) * share), flat(a, b), length
        distance -= length
    a, b = segments[-1]
    return b, flat(a, b), lengths[-1]


def draw_edge(pic, cells, cell):
    style = parse_style(cell.get("style"))
    points, offset = edge_points(cells, cell, style)
    if None in points:
        return
    stroke = style.get("strokeColor", "#707070")
    dashed = style.get("dashed") == "1"
    plain = style.get("endArrow") == "none"
    if plain:
        dash = f' stroke-dasharray="{style.get("dashPattern", "5 4")}"' if dashed else ""
        (x1, y1), (x2, y2) = points[0], points[-1]
        pic.back.append(
            f'<line x1="{fmt(x1)}" y1="{fmt(y1)}" x2="{fmt(x2)}" y2="{fmt(y2)}" stroke="{stroke}" stroke-width="1.2"{dash}/>'
        )
        return
    dash = f' stroke-dasharray="{style.get("dashPattern", "6 4")}"' if dashed else ""
    marker = "open" if style.get("endArrow") == "open" else "arrow"
    start_marker = ' marker-start="url(#arrow)"' if style.get("startArrow") == "blockThin" else ""
    coords = " ".join(f"{x:.1f},{y:.1f}" for x, y in points)
    pic.lines.append(
        f'<polyline points="{coords}" fill="none" stroke="{stroke}" stroke-width="1.4"{dash}{start_marker} '
        f'marker-end="url(#{marker})"/>'
    )
    value = cell.get("value") or ""
    if not value.strip():
        return
    geo = cell.find("mxGeometry")
    relative_x = num(geo.get("x")) if geo is not None and geo.get("x") is not None else None
    size = num(style.get("fontSize"), 11)
    color = style.get("fontColor", "#404040")
    above = style.get("verticalAlign") == "bottom"
    if above:
        (x1, y1), (x2, y2) = points[0], points[-1]
        anchor, horizontal, length = ((x1 + x2) / 2, (y1 + y2) / 2), True, 0
    else:
        anchor, horizontal, length = label_anchor(points, relative_x)
    if above or "\n" in value or re.search(r"<br\s*/?>", value):
        width = 0  # the model's own line ends only
    elif horizontal:
        width = max(60.0, min(240.0, length - 16))
    elif length < 60:
        width = 240.0  # across a short gap between two boxes
    else:
        width = 90.0
    lines = []
    for paragraph, run_size, run_bold in label_runs(value, size, False):
        lines.extend(wrap(paragraph, run_size, run_bold, width))
    step = round(size * 1.25, 1)
    box_w = max(text_width(line, size) for line in lines) + 8
    box_h = step * len(lines) + 4
    cx = anchor[0] + offset[0]
    if above:
        top = anchor[1] + offset[1] - box_h
    else:
        top = anchor[1] + offset[1] - box_h / 2
    pic.labels.append(
        f'<rect x="{cx - box_w / 2:.1f}" y="{top:.1f}" width="{box_w:.1f}" height="{box_h:.1f}" '
        f'fill="#FFFFFF" fill-opacity="0.92"/>'
    )
    for i, line in enumerate(lines):
        pic.text(pic.labels, cx, top + 2 + step * i + step / 2, line, size, False, color, "middle")


def model_of(content):
    """The <mxfile> tree and its <mxGraphModel> from a content attribute."""
    mxfile = ET.fromstring(content)
    if mxfile.tag == "mxGraphModel":
        wrapper = ET.Element("mxfile", {"host": "Portitor", "type": "device"})
        diagram = ET.SubElement(wrapper, "diagram", {"id": "c4", "name": "Diagram"})
        diagram.append(mxfile)
        return wrapper, mxfile
    model = mxfile.find("diagram/mxGraphModel")
    if model is None:
        raise SystemExit("no uncompressed <mxGraphModel> in the model; save it from draw.io uncompressed")
    return mxfile, model


def render(mxfile, model, size=None):
    """The whole .drawio.svg text for this model."""
    cells = {}
    for cell in model.iter("mxCell"):
        if cell.get("vertex") == "1":
            cells[cell.get("id")] = cell
    pic = Picture()
    right = bottom = 0.0
    for cell in model.iter("mxCell"):
        geo = cell.find("mxGeometry")
        if cell.get("vertex") == "1" and geo is not None:
            draw_vertex(pic, cell, geo)
            right = max(right, num(geo.get("x")) + num(geo.get("width")))
            bottom = max(bottom, num(geo.get("y")) + num(geo.get("height")))
        elif cell.get("edge") == "1":
            draw_edge(pic, cells, cell)
    # the page holds every shape with a margin, and keeps a size it had
    needed = (int(right + 20 + 9) // 10 * 10, int(bottom + 12 + 9) // 10 * 10)
    if size is None:
        size = needed
    width, height = max(size[0], needed[0]), max(size[1], needed[1])
    content = html.escape(ET.tostring(mxfile, encoding="unicode"), quote=True)
    head = (
        f'<svg xmlns="http://www.w3.org/2000/svg" version="1.1" width="{width}px" height="{height}px" '
        f'viewBox="0 0 {width} {height}" content="{content}">'
        '<defs><marker id="arrow" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="8" markerHeight="8" '
        'orient="auto-start-reverse"><path d="M0,0 L10,5 L0,10 z" fill="#707070"/></marker>'
        '<marker id="open" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="10" markerHeight="10" '
        'orient="auto"><path d="M0,0 L10,5 L0,10" fill="none" stroke="#505050"/></marker></defs>'
        f'<rect x="0" y="0" width="{width}" height="{height}" fill="#FFFFFF"/>'
    )
    return head + "".join(pic.back + pic.lines + pic.shapes + pic.labels) + "</svg>\n"


ROOT = Path(__file__).resolve().parent.parent


def inside_repo(name):
    """The path `name`, refused when it points outside this repository."""
    path = Path(name).resolve()
    if not path.is_relative_to(ROOT):
        raise SystemExit(f"{name}: not inside the repository ({ROOT})")
    return path


def main(argv):
    if len(argv) >= 2 and argv[0] == "extract":
        root = ET.parse(inside_repo(argv[1])).getroot()
        sys.stdout.write(root.get("content") + "\n")
        return 0
    if len(argv) in (2, 3) and argv[0] == "render":
        path = inside_repo(argv[1])
        size = None
        if path.exists():
            root = ET.parse(path).getroot()
            content = root.get("content")
            size = (int(num(root.get("width", "0").removesuffix("px"))), int(num(root.get("height", "0").removesuffix("px"))))
        if len(argv) == 3:
            content = inside_repo(argv[2]).read_text(encoding="utf-8")
        mxfile, model = model_of(content)
        path.write_text(render(mxfile, model, size), encoding="utf-8")
        return 0
    sys.stderr.write(__doc__)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
