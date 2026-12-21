# Pizarra en Windows 10 / 11

Pizarra nació en macOS. Esta página explica cómo compilarla y usarla en
Windows, qué cambia por dentro y, sobre todo, **qué falta por probar**.

> **Estado: sin verificar en un PC real.** El código de Windows se escribió
> desde un Mac, sin poder compilarlo allí. Lo único que lo comprueba es la
> integración continua de GitHub (`.github/workflows/windows.yml`), que
> compila y pasa las pruebas en Windows, pero **no tiene tableta**. Todo lo
> del apartado «La tableta» está pendiente de probar con el hardware.

## Conseguir el ejecutable

**Opción A — descargarlo ya compilado.** En GitHub: pestaña *Actions* → la
última ejecución de «Pizarra (Windows y macOS)» → *Artifacts* →
`pizarra-windows` (un .zip con `pizarra.exe` y `LEEME.txt`).

**Opción B — compilarlo en tu PC.**

1. Instala [Rust](https://rustup.rs) (te pedirá las «Build Tools for Visual
   Studio» con la carga «Desarrollo para el escritorio con C++»: es el
   enlazador que usa Rust en Windows).
2. En PowerShell, dentro del repositorio:

   ```powershell
   cargo build --release -p pizarra      # deja target\release\pizarra.exe
   .\scripts\bundle-pizarra.ps1          # además lo empaqueta en dist\
   ```

No hay instalador ni icono propio todavía: `pizarra.exe` se copia donde se
quiera y se abre con doble clic. En la versión *release* no aparece ventana de
consola; en la de desarrollo (`cargo run -p pizarra`) sí, para ver errores.

## IA y chat

Funcionan igual que en macOS (ver [chat.md](chat.md) y [esquema.md](esquema.md)):

- El chat se abre con **Ctrl+J**; **Mayús+Intro** hace un salto de línea.
- El token se guarda en `%LOCALAPPDATA%\Pizarra\tokens.json`. Si una versión
  anterior lo había guardado en el Administrador de credenciales de Windows,
  la primera vez se pasa al archivo y se borra de allí, sin preguntar nada.
- La captura de la pizarra que acompaña a cada mensaje usa la misma función
  de eframe en los dos sistemas.

Sin probar en un PC real todavía: la integración continua solo comprueba que
compila y que pasan las pruebas.

## La tableta

### Antes de empezar

- **El driver oficial de Wacom no puede estar en marcha.** Si lo está, se
  queda con la tableta y Pizarra no la puede abrir (o la abre pero no recibe
  nada). Desinstálalo, o detén sus servicios («Wacom Professional Service» /
  «TabletServiceWacom» en `services.msc`) y cierra «Wacom Desktop Center».
- No hace falta instalar ningún driver (ni Zadig ni WinUSB): Pizarra usa el
  driver HID genérico que Windows pone solo.

### Qué cambia respecto a macOS

En macOS la tableta aparece como tres dispositivos, uno por interfaz USB
(0 = lápiz, 1 = táctil y botones, 2 = ratón). En Windows cada interfaz se
divide además en **colecciones** (`…&MI_00&Col01`, `…&Col02`…), y cada una es
un dispositivo distinto con su propio *uso*. Además:

- Windows se reserva las colecciones de **ratón y teclado**: se pueden abrir,
  pero no leer.
- El cambio a «modo Wacom» (feature report `[0x02, 0x02]`) solo lo acepta la
  colección que declara ese informe, y no se sabe cuál es sin probar.
- hidapi no puede abrir un dispositivo «en exclusiva» en Windows.

Por eso `pizarra/src/tablet.rs` hace lo siguiente (igual para lápiz y táctil):

1. Lista todo lo que tenga `VID 056A / PID 0302`.
2. Se queda con las colecciones de la interfaz que toca y las ordena: primero
   la página de uso propia de Wacom (`0xFF0D` lápiz, `0xFF00` táctil), luego
   otras de fabricante, luego el digitalizador estándar (`0x0D`). Las de ratón
   y teclado se descartan para leer.
3. Para el lápiz, prueba el cambio de modo en cada colección de la interfaz 0
   (también en la del ratón) hasta que una lo acepta.
4. Si quedan varias candidatas abiertas, las escucha todas y se queda con la
   primera que entregue un paquete válido.

Si algo falla no se cierra la app: el aviso de abajo a la izquierda lo dice
(«Lápiz: no se pudo abrir (cierra el driver oficial de Wacom)», «Lápiz: no se
pudo activar el modo Wacom»…) y se reintenta cada 2 segundos.

### Cómo diagnosticar

Pulsa **D** (modo debug). El apartado «Dispositivos HID» enseña cada colección
encontrada, por ejemplo:

```
lápiz: 5 entradas HID, 1 candidatas (interfaz 0)
if0 ff0d:0001 col02 → abierta · modo Wacom activado
if0 0001:0002 col01 → abierta
```

`if0` es la interfaz USB, `ff0d:0001` la página de uso y el uso, `col02` la
colección. Si abres una incidencia, copia esas líneas.

### Pendiente de probar con la tableta real

- [ ] Que las colecciones tengan los usos que se esperan (medidos en macOS).
- [ ] Qué colección acepta el cambio a modo Wacom y que la presión llega.
- [ ] **El cursor del sistema.** Mientras la tableta está en su modo por
      defecto Windows la usa como ratón. En modo Wacom debería dejar de mover
      el cursor (así ocurre en macOS), pero puede que Windows lo siga moviendo
      a la vez que Pizarra dibuja su propio puntero. Pizarra oculta la flecha
      sobre su ventana mientras se usa la tableta, así que no debería
      molestar, pero hay que verlo.
- [ ] El táctil (interfaz 1): que se pueda leer y que los gestos funcionen.
- [ ] Al cerrar Pizarra la tableta sigue en modo Wacom hasta desenchufarla
      (igual que en macOS): mientras tanto no hace de ratón.

## Un dedo = ratón

En *Ajustes → táctil*, «Un dedo mueve el ratón (el lienzo, con dos dedos)»:
con un dedo se mueve la flecha del sistema y un toque es un clic; el lienzo se
mueve y se amplía con dos dedos o más. Sirve para ir a otra ventana o pantalla,
hacer scroll allí (ya con el controlador `intuos-mac-driver`, que recupera la
tableta en cuanto Pizarra pierde el foco) y volver a la pizarra con un toque.

Solo actúa con la ventana de Pizarra al frente, para no mover la flecha a la
vez que el controlador. En macOS, Pizarra necesita el permiso de
**Accesibilidad** (Ajustes del Sistema → Privacidad y seguridad) para mover la
flecha; sin él, el dedo no hace nada. Código en `pizarra/src/syscursor.rs`.
Sin probar todavía con la tableta en ninguno de los dos sistemas.

## Resto de diferencias

| Tema | macOS | Windows |
|---|---|---|
| Atajos | ⌘ (⌘S, ⌘Z…) | Ctrl (Ctrl+S, Ctrl+Z…); los textos de la app se adaptan solos |
| Abrir PDF | Quartz (Core Graphics) | `Windows.Data.Pdf`, el motor de Edge que trae el sistema |
| Borrar proyectos | `~/.Trash` | Papelera de reciclaje |
| Letra de los pósits | Chalkboard SE | Segoe Print → Ink Free → Comic Sans (`%WINDIR%\Fonts`) |
| Proyectos | `~/Documents/Pizarra` | `Documentos\Pizarra` |
| Ventana | Lienzo hasta el borde, sin barra de título | Barra de título normal de Windows |
| Nombres de proyecto | Sin `/ : \` | Además sin `< > " ? *` ni la barra vertical, ni acabados en punto o espacio |

Notas:

- **PDF.** Windows entrega cada trozo de página como PNG, que hay que
  descodificar: al hacer zoom, las teselas pueden tardar algo más en verse
  nítidas que en macOS. El tamaño de página y el giro los da Windows; con PDF
  girados o con recorte conviene comprobar que las anotaciones caen en su
  sitio. Si a ese Windows le falta el componente, la app lo dice («Abrir PDF
  no está disponible en este Windows») en vez de cerrarse. Exportar un
  proyecto hecho sobre un PDF no depende del sistema (se reutiliza el PDF
  original); solo el plan B para PDF cifrados o dañados usa el motor.
- **Pantallas con escala (125 %, 150 %…).** La correspondencia tableta →
  ventana/pantalla se calcula en «puntos» de la interfaz, que ya llevan la
  escala aplicada, así que debería cuadrar. Con «La tableta = toda la
  pantalla» y varios monitores, se usa el monitor donde está la ventana y se
  supone que empieza en la esquina (0, 0): en un monitor secundario puede
  quedar desplazado (también pasa en macOS).
- **Sin consola.** `pizarra.exe` (release) no abre ventana de consola
  (`windows_subsystem = "windows"` en `main.rs`).

## Para quien toque el código: cómo se separan los sistemas

- `#[cfg(windows)]` / `#[cfg(target_os = "macos")]` sobre un módulo o función:
  solo se compila en ese sistema. Se usa donde el código llama a una API que
  no existe en el otro (Quartz, WinRT, la Papelera). Ojo: desde un Mac ese
  código de Windows **ni siquiera se revisa**; solo lo ve la CI.
- `cfg!(windows)`: una constante `true`/`false`. El código de las dos ramas se
  compila siempre, así que los errores se ven en cualquier sistema. Se usa
  cuando solo cambia un dato (una ruta, un texto).
- Funciones puras con el sistema como parámetro (`tablet::plan(…, windows)`,
  `keys_for(…, mac)`, `sanitize_for(…, windows)`): las reglas de Windows se
  prueban con `cargo test` también en macOS.
- En `Cargo.toml`, `[target.'cfg(windows)'.dependencies]`: dependencias que
  solo se descargan y compilan para Windows.
