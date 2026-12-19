# intuos-driver-rs

Driver de usuario experimental, escrito en Rust, para la **Wacom Intuos PT S (CTH-480, USB `056A:0302`)** en macOS.

Wacom dejó de dar soporte a este modelo en macOS (driver 6.4.0). Sin driver, macOS la trata como un ratón genérico: sin presión y sin gestos. Este proyecto busca recuperar esas funciones con un programa normal, sin extensiones de kernel.

## Estado

- [x] Detectar la tableta y sus interfaces HID (lápiz, táctil, ratón)
- [x] Pasar la interfaz del lápiz a "modo Wacom" (feature report `[2, 2]`)
- [x] Leer paquetes crudos y descodificar el lápiz (X, Y, presión, botones, goma)
- [ ] Verificar el formato de los paquetes con capturas reales
- [ ] Mover el cursor con presión (`CGEvent` de tipo tablet)
- [ ] Táctil y botones ExpressKeys
- [ ] Configuración (área activa, curva de presión, botones)

## Uso

```bash
cargo run -- list   # lista las interfaces HID de la tableta
cargo run           # muestra los paquetes del lápiz y del táctil
cargo test          # pruebas del descodificador
```

macOS puede pedir permiso de **Monitorización de entrada** para tu terminal en *Ajustes → Privacidad y seguridad*.

## Pizarra en Windows

La app de pizarra (`pizarra/`) también se compila para Windows 10/11:
`cargo build --release -p pizarra` (o `scripts\bundle-pizarra.ps1`). Cada push
se compila y se prueba en Windows y macOS con GitHub Actions, que deja
`pizarra.exe` como *artifact*. El soporte de la tableta en Windows está **sin
probar con el hardware real**: ver [`docs/windows.md`](docs/windows.md).

## Cómo funciona

| Interfaz | Usage page | Contenido |
|---|---|---|
| 0 | `0xFF0D` | Lápiz |
| 1 | `0xFF00` | Táctil y botones |
| 2 | `0x0001` | Ratón genérico (modo por defecto) |

El formato de los paquetes está en [`src/protocol.rs`](src/protocol.rs).

## Referencias

- [linuxwacom: Wacom Protocols](https://github.com/linuxwacom/input-wacom/wiki/Wacom-Protocols)
- [linuxwacom: How Wacom tablets work](https://github.com/linuxwacom/input-wacom/wiki/How-Wacom-tablets-work)
- [OpenTabletDriver](https://github.com/OpenTabletDriver/OpenTabletDriver)

Este proyecto no está afiliado a Wacom. "Wacom" e "Intuos" son marcas de sus propietarios.

## Licencia

MIT
