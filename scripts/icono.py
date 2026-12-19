#!/usr/bin/env python3
"""Dibuja el icono de Pizarra (original, sin recursos de terceros).

Genera pizarra/assets/icono-1024.png. Uso: python3 scripts/icono.py
Se dibuja a 4096 px y se reduce a 1024 para que los bordes queden suaves.
"""
import math, os
from PIL import Image, ImageDraw, ImageFilter

S = 4096                      # lienzo de trabajo
K = S / 1024                  # escala respecto a la rejilla de 1024
OUT = os.path.join(os.path.dirname(__file__), "..", "pizarra", "assets", "icono-1024.png")

def squircle_mask(size, box, radius):
    m = Image.new("L", (size, size), 0)
    ImageDraw.Draw(m).rounded_rectangle(box, radius=radius, fill=255)
    return m

img = Image.new("RGBA", (S, S), (0, 0, 0, 0))
# Caja del icono según la rejilla de macOS: 824 de 1024, centrada.
m0, m1 = 100 * K, 924 * K
box = (m0, m0, m1, m1)
rad = 186 * K

# Sombra suave debajo de la placa.
sh = Image.new("RGBA", (S, S), (0, 0, 0, 0))
ImageDraw.Draw(sh).rounded_rectangle((m0, m0 + 14 * K, m1, m1 + 14 * K), radius=rad, fill=(0, 0, 0, 110))
sh = sh.filter(ImageFilter.GaussianBlur(22 * K))
img.alpha_composite(sh)

# Placa: degradado vertical de pizarra oscura (como el tema oscuro de la app).
grad = Image.new("RGBA", (S, S))
top, bot = (52, 60, 80), (20, 24, 33)
gd = ImageDraw.Draw(grad)
for y in range(S):
    t = min(max((y - m0) / (m1 - m0), 0), 1)
    gd.line([(0, y), (S, y)], fill=tuple(round(a + (b - a) * t) for a, b in zip(top, bot)) + (255,))
mask = squircle_mask(S, box, rad)
plate = Image.new("RGBA", (S, S), (0, 0, 0, 0))
plate.paste(grad, (0, 0), mask)

# Puntos de la cuadrícula, muy tenues.
dots = Image.new("RGBA", (S, S), (0, 0, 0, 0))
dd = ImageDraw.Draw(dots)
step = 74 * K
r = 5.5 * K
y = m0 + step * 0.75
while y < m1:
    x = m0 + step * 0.75
    while x < m1:
        dd.ellipse((x - r, y - r, x + r, y + r), fill=(255, 255, 255, 34))
        x += step
    y += step
plate.alpha_composite(Image.composite(dots, Image.new("RGBA", (S, S), (0, 0, 0, 0)), mask))

# Brillo de cristal arriba y filo claro.
gl = Image.new("RGBA", (S, S), (0, 0, 0, 0))
ImageDraw.Draw(gl).rounded_rectangle(box, radius=rad, outline=(255, 255, 255, 46), width=int(5 * K))
plate.alpha_composite(gl)
img.alpha_composite(plate)

# Trazo azul a mano: una onda que se ensancha (como con presión).
def stroke(points, w0, w1, c0, c1):
    layer = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    d = ImageDraw.Draw(layer)
    n = len(points)
    for i, (x, y) in enumerate(points):
        t = i / (n - 1)
        # Se ensancha con la "presión" y al final se afina un poco, sin saltos.
        w = (w0 + (w1 - w0) * t ** 0.7) * (1 - 0.45 * max(t - 0.8, 0) / 0.2)
        c = tuple(round(a + (b - a) * t) for a, b in zip(c0, c1)) + (255,)
        d.ellipse((x - w / 2, y - w / 2, x + w / 2, y + w / 2), fill=c)
    return layer

pts = []
for i in range(1400):
    t = i / 1399
    x = (220 + 500 * t) * K
    y = (575 - 125 * math.sin(t * math.pi * 1.55 + 0.35) * (1 - 0.25 * t) + 40 * t) * K
    pts.append((x, y))
glow = stroke(pts, 40 * K, 120 * K, (10, 132, 255), (90, 200, 255)).filter(ImageFilter.GaussianBlur(26 * K))
glow.putalpha(glow.getchannel("A").point(lambda a: a * 0.45))
img.alpha_composite(glow)
img.alpha_composite(stroke(pts, 26 * K, 70 * K, (52, 140, 255), (100, 210, 255)))

# Lápiz en diagonal, con la punta al final del trazo.
tip = pts[-1]
ang = math.radians(-52)          # hacia arriba a la derecha
ux, uy = math.cos(ang), math.sin(ang)
px, py = -uy, ux                 # perpendicular
def P(a, b):  # a lo largo del lápiz, b a lo ancho
    return (tip[0] + ux * a * K + px * b * K, tip[1] + uy * a * K + py * b * K)
pen = Image.new("RGBA", (S, S), (0, 0, 0, 0))
pd = ImageDraw.Draw(pen)
half = 34
cone, body_end = 84, 236
pd.polygon([P(0, 0), P(cone, -half), P(cone, half)], fill=(236, 222, 200, 255))      # madera de la punta
pd.polygon([P(0, 0), P(30, -half * 30 / cone), P(30, half * 30 / cone)], fill=(30, 34, 44, 255))  # mina
pd.polygon([P(cone, -half), P(body_end, -half), P(body_end, half), P(cone, half)], fill=(245, 247, 252, 255))
pd.polygon([P(cone, 0), P(body_end, 0), P(body_end, half), P(cone, half)], fill=(214, 220, 232, 255))  # sombra del cuerpo
pd.polygon([P(body_end, -half), P(body_end + 44, -half), P(body_end + 44, half), P(body_end, half)], fill=(10, 132, 255, 255))  # anilla
cap_c = P(body_end + 44, 0)
pd.ellipse((cap_c[0] - half * K, cap_c[1] - half * K, cap_c[0] + half * K, cap_c[1] + half * K), fill=(10, 132, 255, 255))
pshadow = pen.copy().filter(ImageFilter.GaussianBlur(14 * K))
pshadow.putalpha(pshadow.getchannel("A").point(lambda a: a * 0.5))
img.alpha_composite(pshadow, (int(8 * K), int(14 * K)))
img.alpha_composite(pen)

img.resize((1024, 1024), Image.LANCZOS).save(OUT)
print("Listo:", os.path.normpath(OUT))

# Versiones derivadas que se guardan en el repositorio:
# - icono-256.png: el icono de la ventana (lo carga la app al arrancar).
# - icono.ico: el del .exe de Windows (varios tamaños dentro del mismo archivo).
# El .icns de macOS lo crea scripts/bundle-pizarra.sh con sips + iconutil.
base = Image.open(OUT)
assets = os.path.dirname(OUT)
base.resize((256, 256), Image.LANCZOS).save(os.path.join(assets, "icono-256.png"))
base.save(os.path.join(assets, "icono.ico"), sizes=[(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)])
print("Listo: icono-256.png e icono.ico")
