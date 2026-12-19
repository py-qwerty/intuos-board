# Protocolo USB de la Wacom Intuos PT S (CTH-480, `056A:0302`)

Notas verificadas con capturas reales (19/12/2026).

## Interfaces

| Interfaz | Usage page | Contenido |
|---|---|---|
| 0 | `0xFF0D` | Lápiz (modo Wacom) |
| 1 | `0xFF00` | Táctil y botones de la tableta |
| 2 | `0x0001` | Ratón genérico (modo por defecto, el que usa macOS) |

## Cambio de modo

- Feature report 2 de la interfaz 0: `[0x02, modo]`.
- `modo = 2` → modo Wacom: el lápiz manda paquetes propios por la interfaz 0 y **deja de mover el ratón**.
- Se puede leer con `cargo run -- getmode` y cambiar con `cargo run -- mode <n>`.
- Al desenchufar, la tableta vuelve al modo ratón.

## Lápiz (interfaz 0, 10 bytes, ~133 paquetes/s) ✅ verificado

```
byte 0   0x02
byte 1   0x80 en rango · 0x40 proximidad · 0x20 válido · 0x08 goma · 0x04 botón 2 · 0x02 botón 1 · 0x01 punta
byte 2-3 X little endian (0..15200)
byte 4-5 Y little endian (0..9500)
byte 6-7 presión (10 bits, 0..1023)
```

Además llegan paquetes de reposo que empiezan por `0xC0` (`c0 00 00 00 00 00 00 00 40 01`), que se ignoran.

Ejemplo real: `02 e1 3b 17 40 13 b2 00 ..` → punta apoyada, x=5947, y=4928, presión=178.

## Táctil (interfaz 1, 64 bytes)

```
byte 0   0x02
byte 1   nº de mensajes de 8 bytes (bits 0-2)
mensajes desde el byte 2:
  [id][estado][x_hi][y_hi][x_lo<<4 | y_lo][ancho][alto][0]
```

- `id 0x02..0x11` → dedo (slot = id − 2). ✅ verificado con un dedo: `02 90 a6 7d 20 05 05 00` → x=2658, y=2000 (12 bits).
- Estado: `0x80` = tocando (se han visto `0x90` y `0x98`); sin `0x80` (`0x20`) = dedo levantado.
- `id 0x81` → mensaje de estado/botones: `81 00` llega ~5 veces por segundo; `81 01` aparece a veces. Pendiente de confirmar qué botón es cada bit.
- **Pendiente:** capturar dos o más dedos (aún no ha aparecido un segundo id).
