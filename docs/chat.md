# Chat con Claude en la pizarra

El botón del bocadillo (arriba a la derecha) o **⌘J** (**Ctrl+J** en Windows) abre un panel de chat a
la derecha de la pizarra. Usa el mismo modelo que «Pasar a limpio»: Haiku por
defecto, o el que esté elegido en «IA: proveedor y token…».

El aspecto imita al de Claude:
- un cuadro de escritura redondeado, con **+** a la izquierda y el botón
  naranja de enviar a la derecha, que se convierte en **parar** mientras
  responde;
- «Pensando 4 s», con la chispa naranja, que al terminar pasa a «Pensó 4 s ›»
  y despliega el razonamiento al pulsarlo;
- los mensajes del usuario, en burbujas grises.

- **Intro** envía y **⇧Intro** (**Mayús+Intro** en Windows) hace un salto de línea. **Nueva** empieza otra
  conversación.
- **Adjunto «Pizarra»** (puesto por defecto; se quita con su × y se vuelve a
  poner con **+**): cada mensaje lleva una captura de lo que se ve en la
  pizarra, sin el panel ni las barras, para que «esto» o «el diagrama de la
  izquierda» tengan sentido. La captura se reduce a 1280 px como mucho.
- La respuesta se va escribiendo en Markdown y cada una indica su coste
  estimado.

## Qué puede poner Claude en la pizarra

Tiene dos herramientas, y lo que pone entra como un dibujo SVG normal: se
mueve, se escala, se borra con la goma, se deshace con ⌘Z y se exporta al PDF
como vectores. Si en una respuesta pone varias cosas, cada una va debajo de la
anterior, y la vista baja para que se vea.

- **`insertar_nota`**: texto en Markdown (títulos, listas, tareas, tablas,
  código, citas, enlaces, tachado), dibujado con la tinta actual en una columna
  de unos 560 px. Lo maqueta `pizarra/src/markdown.rs`: mide cada trozo con la
  misma letra que usa el SVG. Los SVG no admiten `tspan` ni estilos, así que
  la negrita es el texto con un trazo fino de su color y la cursiva es el texto
  inclinado. El código usa la letra de ancho fijo de la app (Hack).
- **`insertar_svg`**: un dibujo suyo (diagramas, esquemas, gráficos…). Se
  comprueba con las mismas reglas que el modo SVG de «Pasar a limpio»:
  elementos permitidos, que nada se salga del lienzo y que los textos no se
  pisen. Si no vale, Claude recibe el error y lo corrige solo. El chat lo
  indica con «corregido 1 dibujo que no valía»; al pasar el ratón por encima
  se ve el motivo.

Debajo de cada respuesta, **A la pizarra** pone el propio texto de la
respuesta como nota.

## El token

Va en `tokens.json`, nunca en `ajustes.json` ni en los proyectos:

| Sistema | Carpeta | Protección |
|---|---|---|
| macOS | `~/Library/Application Support/Pizarra` | archivo 600 y carpeta 700: solo tu usuario |
| Windows | `%LOCALAPPDATA%\Pizarra` | la carpeta ya es solo de tu usuario; no se copia con los perfiles móviles, como pasaría en `%APPDATA%` |

Antes iba en el Llavero (macOS) o en el Administrador de credenciales
(Windows), pero macOS pedía la contraseña en cada uso: la app no está firmada
y cada compilación nueva invalida el «Permitir siempre». La primera vez que se
abre una versión nueva, lo que hubiera allí se pasa al archivo y se borra del
sitio antiguo. En macOS se pide la contraseña esa última vez; en Windows no se
pide nada.

## Cómo comprobarlo

```sh
# Markdown, nota y herramientas (sin red)
cargo test -p pizarra markdown:: chat::
# Nota de ejemplo en target/ejemplo-ia/nota.png
cargo test -p pizarra nota_de_ejemplo -- --ignored
# Panel con una conversación de ejemplo, sin gastar saldo
PIZARRA_DEMO_CHAT=1 cargo run -p pizarra
# De verdad con Claude (Haiku, gasta muy poco): una nota y un diagrama en target/ejemplo-ia/chat/
cargo test -p pizarra chat_real -- --ignored --nocapture
```
