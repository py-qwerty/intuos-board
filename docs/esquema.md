# Lenguaje de esquemas de Pizarra

## Elegir el resultado

En los ajustes de inteligencia artificial (IA), «Pasar a limpio» ofrece dos modos.

- **SVG · una imagen vectorial** es el predeterminado. SVG significa *Scalable Vector Graphics* (gráficos vectoriales escalables). Conserva la composición como una pieza independiente. Arrastra para moverla y usa la esquina inferior derecha para cambiar su tamaño. El archivo queda incrustado en el proyecto. Puedes deshacer la sustitución en un paso.
- **Esquema · elementos editables** crea figuras, relaciones y textos que se pueden modificar por separado.

Las figuras sencillas reconocidas en el dispositivo funcionan en ambos modos sin enviar imágenes. En modo SVG, los otros dibujos requieren una sola imagen limpia. Claude devuelve un SVG completo y Pizarra comprueba su estructura, dimensiones, contenido visible y límites. Antes de sustituir la tinta, comprueba que los trazos siguen en el documento. El validador geométrico no puede determinar si una palabra se transcribió bien o si una flecha apunta en el sentido correcto.

Se admiten grupos, curvas, líneas, polígonos, rectángulos, círculos, elipses y texto sencillo. Los scripts, las referencias externas y las imágenes incrustadas quedan fuera del formato admitido. Se usan las fuentes de la aplicación para dibujar las letras. El registro de cada conversión remota correcta en modo SVG guarda además `dibujo.svg`. Para probar la inserción manual hay un [ejemplo de secuencia](../pizarra/tests/data/secuencia-tcp.svg).

## Cómo funciona el modo Esquema

Claude escribe un programa en el lenguaje de la pizarra. La herramienta `compilar` lo comprueba en el dispositivo y devuelve errores y avisos. Cada elemento cita los trazos a los que sustituye, de los que se calculan su tamaño y posición.

## Sentencias

Va una sentencia por línea. `#` empieza un comentario, y `;` separa dos
sentencias en la misma línea.

| Sentencia | Qué crea |
|---|---|
| `web = caja("Servidor web") @ s0 s1` | Una figura con su etiqueta |
| `bd = icono("Base de datos", "Clientes") @ s2` | Un icono de la biblioteca con una etiqueta descriptiva |
| `web -> bd : "guarda pedidos" @ s3` | Una relación entre dos figuras, con etiqueta |
| `usr -> web : "compra"` | Una relación que deduce la IA (no está dibujada, así que no lleva `@`) |
| `texto("…") @ s4-s9` | Un texto suelto, que se coloca donde estaban esos trazos |
| `triangulo() @ s10` | Una forma suelta: `triangulo`, `hexagono` o `estrella` |
| `tinta s11 s12` | Trazos que se quedan tal cual (garabatos, dibujos) |

- **Formas de figura:** `caja`, `redondeada`, `elipse`, `rombo`, `cilindro`,
  `documento`, `nota`, `nube`, `zona` e `icono`. También se aceptan
  sinónimos: `rect`, `circulo`, `decision`…
- **Iconos:** se buscan por nombre o por palabra clave, sin distinguir
  mayúsculas ni tildes. `"BD"`, `"DataBase"`, `"database"` y
  `"Base de datos"` dan el mismo icono.
- **Trazos:** se escriben `s3`, `s3 s4 s7` o `s3-s9` (un rango). Pueden ir
  separados por espacios o por comas.
- **Flechas:**
  - Línea continua: `->`, `<-`, `<->` y `--` (sin puntas).
  - Línea discontinua: `-.->`, `<-.-`, `<-.->` y `-.-`.
  - Detrás puede ir el estilo de la línea: `recta` (por defecto), `codo` o
    `curva`.
- **Extremos de una relación:** el nombre de una figura del programa, o
  `n12` para una figura que ya estaba en la pizarra.
- **Comillas:** dentro de un texto entre comillas, `\"` es una comilla y
  `\n` es un salto de línea.

## Qué comprueba el compilador

Si hay un error, no se aplica nada. Cada error dice la línea, el motivo y
cómo arreglarlo.

| Comprobación | Ejemplo del mensaje |
|---|---|
| Sintaxis | `línea 1: se esperaba «,» entre argumentos, pero hay «@»` |
| Nombres repetidos o reservados | `el nombre «a» ya se usó en la línea 1` |
| Relación con un nombre que no existe | `la relación usa «wb», que no está definido. ¿Querías decir «web»?` |
| Relación de una figura consigo misma | `«a» se relaciona consigo mismo` |
| Icono que no está en la biblioteca | `no hay ningún icono «Databse» en la biblioteca. Parecidos: Base de datos, …` |
| Trazo que no existe | `el trazo s99 no existe (hay s0…s7)` |
| Trazo usado dos veces | `el trazo s1 ya lo usa la línea 1` |
| La etiqueta no cabe en la figura | Primero se prueba a reducir la letra; si aun así no cabe: `acórtala a unos 40` |
| Etiqueta de relación demasiado larga | Más de 40 caracteres: `resume o pon la explicación en un texto(…)` |
| Un texto no cabe | `ocupa 7 líneas y solo hay sitio para 2 antes de <lo que haya debajo>; acórtalo a unos 90 caracteres` |
| Un texto empezaría encima de otra cosa | `el texto empezaría encima de bd` |
| Una zona sin borde dibujado | `la zona «z» necesita el trazo de su borde` |

Los **avisos** no bloquean la aplicación: trazos sin usar, figuras o
relaciones sin etiqueta, dos figuras que se pisan, relaciones repetidas y
figuras que se salen de la zona elegida.

El **informe** describe el resultado. Si hay errores o avisos, se puede devolver a Claude para que revise su propuesta.

```text
Figuras (2):
  web: rect «Servidor web» en [0,0 200×100] (letra 18)
  bd: icono Base de datos «Base de datos de clientes» en [384,16 72×72] (letra 13)
Relaciones (1):
  web → bd: «guarda pedidos» (une web «Servidor web» con bd «Base de datos de clientes»)
Textos (1):
  texto línea 4: 3 líneas, 93 caracteres, letra 26, en [0,300 572×101] — cabe
Trazos que se dejan como tinta: s7
```

## Cuántas imágenes hacen falta en modo Esquema

Antes de consultar a Claude, Pizarra intenta resolver un único trazo en
el dispositivo. Reconoce rectángulos y elipses grandes, cerrados y casi
alineados con los ejes, o una flecha cuyos extremos se acercan sin
ambigüedad al borde de dos figuras existentes seleccionadas. Crea elementos
editables y permite deshacer. Esta ruta no necesita clave ni genera imágenes.

Para los demás dibujos se usa el siguiente criterio inicial, ajustable en
`needs_numbers` de `cleanup.rs`.

| Selección | Imágenes enviadas | Motivo |
|---|---|---|
| Hasta seis trazos con cajas separadas por más de ocho píxeles en al menos un eje | Dibujo limpio | Las coordenadas distinguen cada trazo sin tapar la escritura. |
| Más de seis trazos o cajas próximas, anidadas o superpuestas | Dibujo limpio y copia numerada | La primera permite leer el texto. La segunda vincula los identificadores con los trazos concretos. |

Las imágenes tienen como máximo 1.400 píxeles de lado mayor. El dibujo
limpio muestra la tinta en negro y las figuras existentes en gris. La copia
numerada colorea los trazos y señala dónde empieza cada uno. El mensaje
incluye las cajas, los extremos y las figuras existentes. Las instrucciones
y los nombres de iconos forman un prefijo fijo con solicitud de caché efímera.
Se puede comprobar si el proveedor lo ha reutilizado en el registro.

## Cuándo termina la revisión

- Una propuesta sin errores ni avisos se aplica de inmediato. Si hay avisos,
  se conserva la solución válida con menos avisos. Un empate conserva la primera.
- Una repetición, dos correcciones sin reducir errores o una revisión que
  empeora o iguala una solución válida detienen esa revisión.
- El modo **Automático** empieza con Haiku y puede pasar a Sonnet si se
  atasca sin solución válida. Se activa expresamente en el selector de
  modelo. Se mantienen las elecciones manuales y Haiku por defecto.
- Se permiten hasta seis compilaciones y ocho peticiones por dibujo, con
  90 segundos por petición y 120 segundos de espera total. El máximo de
  salida por petición es 4.096 unidades de texto (tokens) más 128 por trazo,
  con un tope de 32.000. El presupuesto total es el triple, hasta 48.000.
- El botón **Cancelar** descarta la respuesta e interrumpe la espera.
  Cambiar de documento, deshacer o rehacer también invalida la tarea.
  El proveedor puede cobrar el trabajo ya procesado.

La sintaxis `a -> b : "texto" @ s3` protege una etiqueta transcrita.
Con `a -> b :? "consulta" @ s3`, Claude indica que ha propuesto la
etiqueta. Si no cabe en ninguna posición, el compilador puede quitarla
y conservar la relación. La marca depende de la interpretación del modelo.

Para ver un ejemplo de lo que recibe:

```bash
cargo test -p pizarra ejemplo_ia -- --ignored
```

El resultado queda en `target/ejemplo-ia/`.

## Registro

Cada conversión que consulta a Claude se guarda en `Documentos/Pizarra/ia/<fecha>/`:

- Las imágenes enviadas y el texto de la petición.
- `contexto.json` con los datos para reproducir la compilación local.
- `registro.md` con los intentos, el programa elegido, el resultado, los tiempos,
  los tokens de entrada, salida y caché y el coste estimado según las tarifas
  configuradas. La estimación usa factores de 1,25 para escribir caché y
  0,1 para leerla. Puede diferir de la factura, especialmente si interviene
  otro modelo en el servidor o falta la respuesta de una petición cancelada.

Es lo primero que hay que mirar cuando reconoce mal algo.

## Terminal de la IA

Mientras Claude trabaja, abajo a la derecha, pegada al borde, sale una píldora pequeña con el tiempo y lo último que ha pasado. Al terminar se cierra sola a los 3 s. Con ▸ se despliega el terminal, que muestra:

- `∴` el resumen de lo que va pensando;
- `$ compilar` cada programa que escribe;
- `✓` / `✗` lo que le contesta el compilador;
- `›` el tiempo y los tokens de cada petición.

Desplegado se queda abierto hasta que se cierra con ×. Para
verlo con un ejemplo, sin gastar saldo, abre la app con
`PIZARRA_DEMO_TERMINAL=1`.

Para volver a compilar un caso guardado sin llamar a la IA:

```bash
REGISTRO=~/Documents/Pizarra/ia/<fecha> cargo test -p pizarra recompila_registro -- --ignored --nocapture
```

## Tamaños

- **Figuras:** solo sus trazos de borde dan la caja. Lo escrito debajo o al
  lado no la agranda.
- **Etiqueta de una figura:** sale con el tamaño de la letra con la que se
  escribió; si no cabe, se reduce.
- **Iconos:** si se dibujaron, tienen el tamaño del dibujo. Si solo se
  escribió el nombre («BD»), crecen con la letra (como mínimo 56).
- **Textos:** tienen el tamaño de lo escrito, sin tope de 28 px.

## Cómo se colocan las cosas

- **Figuras:** si sus trazos dibujan un contorno (un trazo cerrado, cuatro
  rayas, un cilindro por partes), la figura ocupa exactamente lo dibujado. Si
  solo se escribió el nombre («BD»), se crea con su tamaño estándar donde
  estaba escrito. Los iconos son cuadrados, con la etiqueta debajo.
- **Textos:** empiezan donde estaba lo escrito a mano, con una letra de un
  tamaño parecido. Se parten en renglones y crecen hacia abajo hasta lo
  primero que encuentren (otra figura, otro texto o el borde de la zona). Si
  no caben, es un error y Claude tiene que acortarlos.
- **Instrucciones escritas a mano**, como «Aquí una descripción breve»: Claude
  no las copia. Escribe el contenido (1 o 2 frases si es breve, de 4 a 6 si
  es larga) y lo pone donde estaba la instrucción.

## La goma

- Al tocar un **texto** con la goma, se borra el texto entero.
- Al tocar la **etiqueta de una relación**, se borra solo la etiqueta y la
  relación se queda. Para borrar la relación, hay que pasar la goma por su
  línea en otro gesto.
- Las **figuras** se borran al tocarlas. Las **notas adhesivas** solo se
  borran con un toque suelto (pasar la goma por encima solo borra lo
  escrito en ellas).

## Cómo comprobarlo

```bash
cargo test -p pizarra esquema::   # el compilador
cargo test -p pizarra cleanup::   # preparar, herramienta y aplicar
cargo test -p pizarra erase::     # la goma
```

La prueba `invariantes_de_un_diagrama_completo` comprueba de una vez:

- que las relaciones unen las figuras pedidas;
- que los iconos salen por nombre o por palabra clave;
- que las etiquetas caben en su figura;
- que ningún texto se sale de la zona ni pisa figuras u otros textos;
- que la descripción larga se parte en renglones;
- que cada trazo se usa una sola vez.

## Modo SVG: el significado, no el calco

En modo SVG, Claude interpreta el boceto y lo dibuja de nuevo como un diagrama limpio, con sus propios tamaños y su propia composición. Por ejemplo, un monigote se convierte en un actor UML, lo escrito en `<text>` y una flecha en una flecha recta con su punta. El SVG mide lo que Claude elija, y la app lo coloca centrado donde estaba el boceto, sin hacerlo más grande que el boceto. Si dos textos se pisan, Claude recibe un error.

Para probarlo con los trazos de un registro (gasta saldo):

```bash
REGISTRO=~/Documents/Pizarra/ia/<fecha> cargo test -p pizarra svg_real -- --ignored --nocapture
```
