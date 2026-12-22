"""Draws the Blue Moon mark (a moon made of blue dots) everywhere it appears.

    python scripts/brand.py        (needs Pillow; run it from the repository root)

The dark seas and bright craters sit at their real positions on the near side,
so every size, from the 18 px notch to the share image, is the same Moon.
"""
import io
import math
import struct
from urllib.parse import quote

from PIL import Image, ImageDraw, ImageFont

# latitude, longitude, radius (degrees), darkness
SEAS = [(33, -16, 19, 1), (28, 18, 12, 1), (9, 31, 13, 1), (17, 59, 9, 1), (-8, 51, 13, .95), (-15, 34, 7, .9),
        (-21, -17, 12, .85), (-24, -39, 7, .9), (18, -55, 22, .95), (2, -48, 16, .9), (38, -45, 14, .85),
        (57, -18, 7, .8), (58, 8, 7, .8), (55, 28, 6, .6), (13, 4, 7, .75), (7, -23, 10, .8), (-10, -23, 9, .75),
        (-4, 15, 6, .5)]
# latitude, longitude, glow radius (degrees)
CRATERS = [(-43, -11, 9), (10, -20, 7), (8, -38, 5), (24, -47, 4), (-33, 61, 4)]

DARK, MID, LIGHT = (47, 98, 190), (111, 168, 255), (246, 249, 255)


def place(lat, lon):
    """Orthographic view of the near side: x right, y down, radius 1."""
    lat, lon = math.radians(lat), math.radians(lon)
    return math.cos(lat) * math.sin(lon), -math.sin(lat)


def albedo(x, y):
    """0 is a dark sea, 1 is bright highland."""
    dark = 0.0
    for lat, lon, r, k in SEAS:
        cx, cy = place(lat, lon)
        d = math.hypot(x - cx, (y - cy) * 1.05) / math.sin(math.radians(r))
        dark = max(dark, k * max(0.0, min(1.0, (1.18 - d) / .36)))
    light = .8 - .68 * dark
    for lat, lon, r in CRATERS:
        cx, cy = place(lat, lon)
        light += .45 * max(0.0, 1 - math.hypot(x - cx, y - cy) / math.sin(math.radians(r)))
    return max(0.0, min(1.0, light))


def dots(across):
    """A hex grid of (x, y, brightness, dot radius) with `across` dots over the disc."""
    step = 2 / across
    reach = across // 2 + 2
    out = []
    for row in range(-reach - 1, reach + 2):
        for col in range(-reach - 1, reach + 2):
            x = col * step + (step / 2 if row % 2 else 0)
            y = row * step * .866
            if math.hypot(x, y) > 1 - step * .3:
                continue
            # average over the cell, so a coarse grid keeps the shape of the seas
            v = sum(albedo(x + i * step / 3, y + j * step / 3) for i in (-1, 0, 1) for j in (-1, 0, 1)) / 9
            out.append((x, y, v, step * (.34 + .14 * v)))
    return out


def bold(across):
    """Fewer, fatter dots with more contrast, so seas still show at 16 to 32 pixels."""
    step = 2 / across
    out = []
    for x, y, v, _ in dots(across):
        v = max(0.0, min(1.0, (v - .55) * 1.7 + .55))
        out.append((x, y, v, step * .5 * (.85 + .3 * v)))
    return out


def colour(v):
    a, b, t = (DARK, MID, v / .55) if v < .55 else (MID, LIGHT, (v - .55) / .45)
    return tuple(round(p + (q - p) * t) for p, q in zip(a, b))


def hexed(rgb):
    return '#%02x%02x%02x' % rgb


def svg_moon(cx, cy, r, across, ring=True):
    body = ''.join(f'<circle cx="{cx + x * r:.1f}" cy="{cy + y * r:.1f}" r="{d * r:.2f}" fill="{hexed(colour(v))}"/>'
                   for x, y, v, d in dots(across))
    if ring:
        body += f'<circle cx="{cx}" cy="{cy}" r="{r * 1.07:.1f}" fill="none" stroke="#4D8DFF" stroke-width="{max(1, r * .05):.1f}"/>'
    return body


def halo(cx, cy, r):
    return (f'<circle cx="{cx}" cy="{cy}" r="{r}" fill="none" stroke="#6FA8FF" stroke-width="{r * .03:.1f}" '
            f'stroke-linecap="round" stroke-dasharray="0.1 {r * .13:.1f}"/>')


def draw_moon(size, across, backdrop=True):
    """The mark as an image, drawn 8x large and scaled down for smooth edges."""
    k = 8
    img = Image.new('RGBA', (size * k, size * k))
    d = ImageDraw.Draw(img)
    c, r = size * k / 2, size * k / 2 * .88

    def disc(x, y, rad, **kw):
        d.ellipse((x - rad, y - rad, x + rad, y + rad), **kw)

    if backdrop:
        disc(c, c, r * 1.1, fill=(5, 11, 24, 255))
    for x, y, v, dr in (bold(across) if size <= 32 else dots(across)):
        disc(c + x * r, c + y * r, dr * r, fill=colour(v) + (255,))
    disc(c, c, r * 1.1, outline=(77, 141, 255, 255), width=max(k, int(r * .07)))
    return img.resize((size, size), Image.LANCZOS)


def write(path, text):
    with open(path, 'w', encoding='utf-8', newline='\n') as f:
        f.write(text)


def icons():
    """assets/bluemoon.ico and the same icons as a .res file that MSVC link.exe takes directly."""
    images = []
    for size, across in ((16, 6), (20, 7), (24, 7), (32, 9), (40, 12), (48, 14), (64, 18), (128, 30), (256, 44)):
        png = io.BytesIO()
        draw_moon(size, across).save(png, 'PNG', optimize=True)
        images.append((size, png.getvalue()))

    offset = 6 + 16 * len(images)
    ico = struct.pack('<HHH', 0, 1, len(images))
    for size, data in images:
        ico += struct.pack('<BBBBHHII', size % 256, size % 256, 0, 0, 1, 32, len(data), offset)
        offset += len(data)
    with open('assets/bluemoon.ico', 'wb') as f:
        f.write(ico + b''.join(data for _, data in images))

    def resource(kind, name, data):
        head = struct.pack('<IIHHHHIHHII', len(data), 32, 0xFFFF, kind, 0xFFFF, name, 0, 0x1030, 0x409, 0, 0)
        return head + data + b'\0' * (-len(data) % 4)

    res = struct.pack('<IIHHHHIHHII', 0, 32, 0xFFFF, 0, 0xFFFF, 0, 0, 0, 0, 0, 0)
    group = struct.pack('<HHH', 0, 1, len(images))
    for n, (size, data) in enumerate(images, start=1):
        res += resource(3, n, data)  # RT_ICON
        group += struct.pack('<BBBBHHIH', size % 256, size % 256, 0, 0, 1, 32, len(data), n)
    res += resource(14, 1, group)  # RT_GROUP_ICON, id 1: the exe icon and the tray icon
    with open('assets/bluemoon.res', 'wb') as f:
        f.write(res)


def notch():
    rows = ''.join(f'    ({x:.3f}, {y:.3f}, {v:.2f}, {d:.3f}),\n' for x, y, v, d in bold(7))
    write('crates/bluemoon-overlay/src/moon_dots.rs',
          '//! The notch moon as dots: (x, y, brightness, radius) in moon radii.\n'
          '//! Made by `python scripts/brand.py`. Do not edit by hand.\n\n'
          '#[rustfmt::skip]\n'
          f'pub(crate) const DOTS: &[(f32, f32, f32, f32)] = &[\n{rows}];\n')


def wordmarks():
    for path, ink in (('assets/logo-dark.svg', '#F2F6FF'), ('assets/logo-light.svg', '#0B1430'),
                      ('site/assets/logo-dark.svg', '#F2F6FF')):
        write(path, '<svg xmlns="http://www.w3.org/2000/svg" width="420" height="96" viewBox="0 0 420 96" role="img" aria-label="Blue Moon">\n'
              f'  <circle cx="48" cy="48" r="37" fill="#050B18"/>{svg_moon(48, 48, 34, 22)}{halo(48, 48, 43)}\n'
              f'  <text x="104" y="62" font-family="\'Segoe UI Variable Display\',\'Segoe UI\',sans-serif" font-size="44" font-weight="700" fill="{ink}">Blue Moon</text>\n</svg>\n')


def web():
    write('site/favicon.svg', '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64" width="64" height="64">'
          f'<rect width="64" height="64" rx="14" fill="#000"/>{svg_moon(32, 32, 26, 12)}</svg>\n')
    mark = ('<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64">'
            f'<circle cx="32" cy="32" r="31" fill="#050B18"/>{svg_moon(32, 32, 28, 16)}</svg>')
    return 'data:image/svg+xml,' + quote(mark.replace('"', "'"), safe="/:=' ")


def dashboard(uri):
    """The popover and dashboard moons and favicon, between marker comments."""
    import re
    css = open('crates/bluemoon-mcp/ui/app.css', encoding='utf-8').read()
    block = ('/* brand:moon (made by scripts/brand.py) */\n.wf-skydive-orb,\n.wf-skydive-hero-orb,\n'
             '.wf-skydive-orb[data-state="listening"] {\n'
             f'  background: url("{uri}") center / contain no-repeat;\n}}\n/* brand:end */\n')
    pattern = re.compile(r'/\* brand:moon.*?/\* brand:end \*/\n', re.S)
    css = pattern.sub(lambda _: block, css) if pattern.search(css) else css.rstrip('\n') + '\n\n' + block
    write('crates/bluemoon-mcp/ui/app.css', css)
    html = open('crates/bluemoon-mcp/ui/index.html', encoding='utf-8').read()
    html = re.sub(r'(<link rel="icon" href=")[^"]*(">)', lambda m: m[1] + uri + m[2], html, count=1)
    write('crates/bluemoon-mcp/ui/index.html', html)


def social():
    """site/og.png: the picture shown when someone shares the website."""
    img = Image.new('RGB', (1200, 630), (0, 0, 0))
    moon = draw_moon(440, 46)
    img.paste(moon, (724, 48), moon)
    d = ImageDraw.Draw(img)
    font = lambda name, size: ImageFont.truetype(f'C:/Windows/Fonts/{name}', size)
    d.text((72, 150), 'Blue Moon', font=font('segoeuib.ttf', 92), fill=LIGHT)
    d.text((76, 290), 'Speak to your', font=font('segoeui.ttf', 58), fill=MID)
    d.text((76, 362), 'Windows PC.', font=font('segoeui.ttf', 58), fill=MID)
    d.text((76, 530), 'Free and open source  ·  github.com/vaibhav4046/bluemoon', font=font('segoeui.ttf', 26), fill=(150, 170, 205))
    img.save('site/og.png', optimize=True)


if __name__ == '__main__':
    icons()
    notch()
    wordmarks()
    dashboard(web())
    social()
    assert len(bold(7)) > 25 and all(math.hypot(x, y) <= 1 for x, y, _, _ in dots(44)), 'dots must stay on the disc'
    print('brand files written:', len(bold(7)), 'notch dots')
