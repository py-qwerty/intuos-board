# Protocolo USB de la Wacom Intuos PT S (CTH-480, `056A:0302`)

Notas verificadas con capturas reales (19/12/2026).

## Interfaces

| Interfaz | Usage page | Contenido |
|---|---|---|
| 0 | `0xFF0D` | Lápiz (modo Wacom) |
| 1 | `0xFF00` | Táctil y botones de la tableta |
| 2 | `0x0001` | Ratón genérico (modo por defecto, el que usa macOS) |

**En Windows** cada interfaz se divide además en colecciones HID
(`…&MI_00&Col01`, `…&Col02`…), cada una con su página de uso, y las de ratón y
teclado no se pueden leer. La app elige la colección por interfaz **y** por uso
(`pizarra/src/tablet.rs`). Los usos de esta tabla se midieron en macOS; en
Windows están pendientes de confirmar con la tableta (ver [windows.md](windows.md)).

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

- `id 0x02..0x07` → dedo (slot = id − 2). ✅ Verificado **con 1 a 5 dedos** (hasta 6 contactos a la vez; con la mano abierta aparece uno extra en el borde, probablemente la palma).
  Ejemplo real con 3 dedos: `02 03 | 02 90 af 19 02 04 04 00 | 03 90 6b 38 ed 05 04 00 | 04 90 5f e9 96 04 04 00`.
- Coordenadas: x = `x_hi<<4 | xy_lo>>4`, y = `y_hi<<4 | xy_lo&0x0f`, **ambas de 0 a 4095**. Como la superficie mide 1,6:1, un paso en Y es más corto que en X; la app lo corrige en los gestos.
- Estado: bit `0x80` = tocando (se ven `80`, `90`, `98` y `c0`); `0x20` = dedo levantado.
- `ancho` y `alto`: tamaño del contacto (2 a 5 en las capturas).
- `id 0x81` → **máscara de dedos apoyados** (bit n = slot n). Crece `01 → 03 → 07 → 0f → 1f → 3f` al añadir dedos; `81 00` (sin dedos) llega unas 5 veces por segundo en reposo. La app la usa para dar por levantados los dedos que desaparecen.
- **Pendiente:** los 4 botones de la tableta (no aparecieron en esta captura).

## Gestos de la app

- 1 dedo: mover el lienzo.
- 2 o 3 dedos: mover y pellizcar para el zoom (centro y separación media de los dedos activos).
- Toques de 2 y 4 dedos y deslizar/pellizcar con 4 dedos, cada uno con una acción configurable en ☰ → Ajustes del trazo → Gestos del táctil. Por defecto: toque de 2 dedos = deshacer, toque de 4 dedos = rehacer.
- Un toque cuenta dedos distintos (la tableta a veces pierde y recupera un dedo 30 ms), no cuenta un contacto que pasa a ser palma, ni los que están a menos de ~2,5 cm de una palma.
- `id 0x80` en la interfaz táctil: botones de la tableta (`02 01 80 00` en reposo); pendiente de ver qué bit es cada botón.
- Mano apoyada (medido en captura real con zooms y la mano derecha apoyada):
  - Un dedo mide 4×4 o 5×5 (bytes de ancho/alto); la palma, 7×9, 7×10, 5×8, 9×7…
  - El canto de la mano y la muñeca entran pegados al borde inferior/derecho (x o y ≈ 4095) y pequeños (2×2, 3×3).
  - Además puede apoyarse la yema de un dedo de la mano que descansa (4×4, como un dedo normal), que llega a la vez que los del zoom pero apenas se mueve.
  - Filtro: palma = grande, o empieza en la franja del borde del lado de la mano (configurable). Para mover/zoom mandan los dedos que más recorren (≥ 40 % del que más se mueve). Un toque cuenta solo los dedos que se apoyan y se levantan en menos de 0,35 s sin moverse.
- Rechazo de palma con el lápiz: con el lápiz cerca o dibujando, y hasta 0,4 s después, el táctil se ignora.
