# Trazo fluido para la Intuos PT S: estado del arte y decisiones

Este documento explica **cómo** se dibuja el trazo en la `pizarra`, **por qué** se eligió cada técnica y **cuánto** mejora el rendimiento. Todo el código está en [`pizarra/src/ink.rs`](../pizarra/src/ink.rs).

## 1. El punto de partida: el hardware

| Dato | Valor | Consecuencia |
|---|---|---|
| Frecuencia del lápiz | ~133 paquetes/s (≈ 7,5 ms) | Con una pantalla a 60 Hz llegan **unas 2 muestras por frame** |
| Sondeo USB | cada 2 ms (`ReportInterval = 2000` µs) | El USB no es el cuello de botella |
| Presión | 1024 niveles | Todavía no llega: sin driver, macOS ve el lápiz como ratón |
| Resolución | 15200 × 9500 | Mucho más fina que la pantalla: el temblor es de la mano, no del sensor |

**Primer hallazgo:** antes, la app solo leía **la última** posición del ratón de cada frame y tiraba las demás. Ahora procesa **todos** los eventos `PointerMoved` de cada frame, y les reparte la hora a lo largo del frame porque egui no la incluye. Solo con esto, las curvas rápidas dejan de verse "poligonales".

## 2. La tubería (pipeline)

```text
muestra (x, y, presión?, t)  ← InkBuilder::pen_sample()
  → filtro 1€                   quita el temblor sin retraso al ir rápido
  → estabilizador de cuerda     opcional ("lazy brush")
  → presión → curva γ → grosor  real (futuro driver) o simulada por velocidad
  → puntos guardados (mundo)
  → Catmull-Rom centrípeta      curva suave que pasa por los puntos
  → muestras + normales         Geometry: se calcula una vez y se guarda en caché
  → malla con borde de 1 px     emit(): cada frame, solo multiplicar y sumar
```

### 2.1 Filtro 1€ (One Euro Filter)

Es un filtro paso bajo cuya frecuencia de corte **sube con la velocidad**. Si mueves el lápiz despacio, filtra mucho y quita el temblor. Si lo mueves deprisa, filtra poco y no añade retraso. Lo publicaron Casiez, Roussel y Vogel en CHI 2012. Su ajuste recomendado es empezar con `beta = 0` y una `mincutoff` de ~1 Hz, y luego subir `beta` hasta que desaparezca el retraso al ir rápido ([página del autor](https://cristal.univ-lille.fr/~casiez/1euro), [artículo](https://core.ac.uk/download/49919969.pdf)).

En la app, el deslizador "suavizado" controla `mincutoff` (de 8 Hz a 0,4 Hz) y "respuesta rápida" controla `beta`. El filtro trabaja en **píxeles de pantalla**, así que se comporta igual con cualquier zoom.

*Alternativas descartadas:* un **Kalman** necesita un modelo del movimiento y es más difícil de ajustar. La **media exponencial** simple siempre añade el mismo retraso, vayas rápido o despacio.

### 2.2 Estabilizador de cuerda ("lazy brush")

El pincel va "atado" al lápiz con una cuerda de *L* píxeles y solo avanza cuando la cuerda se tensa. Así se consiguen letras y curvas muy limpias, a cambio de un retraso a propósito. Es la idea del estabilizador de Krita. En Krita 3 llegó a bajar a ~20 FPS hasta que lo pintaron de forma progresiva ([bug de KDE 369349](https://bugs.kde.org/show_bug.cgi?id=369349)). Aquí el cálculo es una resta y una multiplicación por muestra, así que no cuesta nada.

### 2.3 Presión simulada por velocidad

Mientras el driver no dé presión real, se simula como hace **perfect-freehand**: cuanto más rápido, más fino, con un suavizado para que el grosor no salte. Su opción `simulatePressure` hace exactamente eso, y en cuanto hay presión real se desactiva ([README de perfect-freehand](https://cdn.jsdelivr.net/npm/perfect-freehand@1.2.3/README.md)). Las patentes de "wet ink" de Microsoft también usan la velocidad como sustituto de la presión en dispositivos sin sensor ([US 10338725](https://image-ppubs.uspto.gov/dirsearch-public/print/downloadPdf/10338725)).

Después se aplica una **curva de presión** `p^γ` y el resultado se convierte en grosor entre un mínimo y un máximo, que se pueden configurar. Cuando el driver lea los 1024 niveles, basta con llamar a `pen_sample(x, y, Some(presión), t)`.

### 2.4 Curva: Catmull-Rom centrípeta

Los puntos se unen con una spline de **Catmull-Rom centrípeta** (α = 0,5), calculada con el algoritmo de Barry-Goldman. Tiene tres ventajas:
- **pasa por los puntos reales**, a diferencia de una B-spline, que los "recorta";
- la variante **centrípeta** no forma bucles ni picos en giros cerrados;
- solo necesita 4 puntos vecinos, así que el trazo en vivo se puede ir alargando.

Referencia clásica: Yuksel, Schaefer y Keyser, *Parameterization and applications of Catmull–Rom curves* (2011). Antes de usar Bézier, la mayoría de editores convierten a Catmull-Rom o hacen un ajuste de curvas (Schneider).

### 2.5 Contorno y malla (como perfect-freehand, pero en GPU)

perfect-freehand devuelve un **polígono de contorno** alrededor de los puntos ([README](https://cdn.jsdelivr.net/npm/perfect-freehand@1.2.3/README.md); hay una versión en Rust, [`freedraw`](https://docs.rs/crate/freedraw/latest)). Aquí se hace lo mismo, pero directamente como **malla de triángulos**:
- por cada muestra, 4 vértices: borde exterior transparente, borde opaco, borde opaco y borde exterior transparente. Eso da un **antialiasing de 1 px** exacto con cualquier zoom;
- **remates redondos** en los extremos y **uniones redondas** en los giros bruscos;
- las líneas de menos de 1 px no desaparecen: se pintan más transparentes, como hace egui.

### 2.6 Rendimiento: caché, descarte y nivel de detalle

- **Caché:** la curva (`Geometry`) se calcula una vez por trazo y se guarda. Solo se recalcula si cambian sus puntos o si el zoom cambia más de ×2.
- **Descarte:** los trazos que quedan fuera de la pantalla no se procesan.
- **Nivel de detalle:** con el zoom muy lejos se saltan las muestras que caen a menos de 1 px.
- **Una sola llamada de dibujo:** los trazos seguidos se juntan en **una sola malla**.

### 2.7 Latencia

- **Predicción:** se dibujan unos milisegundos "por delante" del lápiz, siguiendo su velocidad. No se guarda: en el siguiente frame se sustituye por los puntos reales. Es la técnica "wet ink" de Microsoft ([patente EP3201740](https://data.epo.org/publication-server/rest/v1.2/patents/EP3201740NWB1/document.xml), [compensación de retraso, US 9189147](https://image-ppubs.uspto.gov/dirsearch-public/print/downloadPdf/9189147)). También la usa el [Ink Stroke Modeler de Google](https://android.googlesource.com/platform/external/ink-stroke-modeler), que recalcula la predicción en cada nueva muestra. Según esas fuentes, el retraso típico de una tubería de tinta está entre 50 y 100 ms.
- **Cola de frames = 1** (`desired_maximum_frame_latency`): la GPU no acumula frames por adelantado.
- **Modo "baja latencia" (activado por defecto):** quita la sincronía vertical (`AutoNoVsync`). Con vsync, eframe lee el lápiz al **empezar** el frame y después se queda esperando a la pantalla (`get_current_texture`). Por eso el trazo sale hasta un frame (~16 ms) más tarde que el cursor del sistema, que macOS mueve como capa de hardware. Sin vsync, cada paquete del lápiz pide su frame desde el hilo lector y se pinta en cuanto llega. Se aplica al reiniciar.
- **Sin repintado en bucle:** sin vsync nada frena los frames. Las animaciones y relojes (forma automática, inercia…) piden el siguiente con una pausa mínima (`TICK`, 7 ms) en vez de `request_repaint()`. Así el gasto queda en ~133 frames/s mientras se dibuja, que es el ritmo del lápiz.
- **3 búferes sin vsync:** en macOS la capa Metal tiene `latencia + 1` búferes. Con 2, uno lo tiene la pantalla y el otro es el que se pinta, así que cada frame (que ya ha leído el lápiz) se quedaba esperando en `nextDrawable` igual que con vsync. Sin vsync se usan 3; con vsync se siguen usando 2.
- **El hilo del lápiz no bloquea la interfaz:** saber si la ventana tiene el foco es una bandera atómica que la interfaz actualiza en cada frame (`tablet::set_focus`). Antes se le preguntaba a egui en cada paquete, y eso bloqueaba su contexto mientras la interfaz preparaba el frame. Por eso la hora de algunos paquetes salía desplazada.
- **Medido y descartado:** recalcular la curva entera del trazo en curso en cada frame cuesta 0,1 ms con un trazo de 10 s (1330 puntos). No compensa hacerlo por tramos.

## 3. Mediciones

Prueba: `cargo test --release -p pizarra bench -- --ignored --nocapture`. Usa 1500 trazos de 250 puntos (una página muy llena), con 10 frames de media en un Mac con Apple M5.

| | Tiempo por frame | Triángulos |
|---|---|---|
| **Antes** (segmentos + círculos, teselados por egui) | **59,5 ms** | 13 072 500 |
| **Ahora** (curva en caché + malla propia) | **6,6 ms** | 1 731 777 |
| Cálculo inicial de la caché (una sola vez) | 4,8 ms | — |

**Resultado: ×9 más rápido y ×7,5 menos triángulos.** Antes, una página así bajaba a unos 16 fps; ahora cabe de sobra en 60 fps, y en la práctica el descarte de lo que no se ve lo reduce aún más. En la app, *☰ → Ajustes del trazo → Mostrar rendimiento* enseña los fps, los ms de tinta, los trazos visibles y los vértices en tiempo real.

## 4. Ajustes (panel "Trazo")

Se guardan en `~/Documents/Pizarra/ajustes.json`.

| Ajuste | Qué hace | Por defecto |
|---|---|---|
| suavizado | `mincutoff` del filtro 1€ | 0,5 (≈ 4 Hz) |
| respuesta rápida | `beta` del filtro 1€ | 0,4 |
| estabilizador | longitud de la cuerda (px) | 0 (apagado) |
| curva de presión | γ | 1,0 |
| simular presión / sensibilidad | grosor según la velocidad | sí / 0,5 |
| grosor mín./máx. | factores del grosor elegido | 0,35 / 1,4 |
| predicción / adelanto | dibujo anticipado | sí / 12 ms |
| separación de muestras | densidad de la curva (px) | 1,5 |
| baja latencia sin vsync | quita la sincronía vertical | sí |

## 5. Pendiente

- **Presión real:** cuando el driver confirme el formato del paquete del lápiz, conectar `pen_sample(.., Some(p), ..)` con los 1024 niveles y la hora real de cada paquete.
- **Medir la latencia de punta a punta** con una cámara lenta o un fotodiodo (no se ha hecho).
- Que la goma borre por trozos, no el trazo entero.
