# Iconos oficiales de AWS, Azure y Microsoft 365

Pizarra puede usar en los diagramas los iconos oficiales de los servicios en la
nube (EKS, S3, AKS, SharePoint…). **No vienen incluidos** y no pueden estar en
este repositorio: AWS y Microsoft permiten usarlos en diagramas, pero no
redistribuirlos. Cada persona descarga el paquete oficial y lo importa en su
equipo; son dos minutos.

## 1. Descargar los paquetes

| Proveedor | Página oficial | Qué descargar |
|---|---|---|
| AWS | **«AWS Architecture Icons»** — <https://aws.amazon.com/architecture/icons/> | El «Icon package» (un `.zip` llamado `Icon-package_<fecha>.<código>.zip`) |
| Azure | Microsoft Learn, **«Azure icons»** — <https://learn.microsoft.com/azure/architecture/icons/> | Hay que marcar la casilla de aceptación de las condiciones y pulsar «Download SVG icons» (`Azure_Public_Service_Icons_V<n>.zip`) |
| Microsoft 365 | Microsoft Learn, **«Microsoft 365 architecture templates and icons»** — <https://learn.microsoft.com/microsoft-365/solutions/architecture-icons-templates> | El `.zip` de iconos (SharePoint, Teams, OneDrive, Exchange…) |
| Otros de Microsoft | Microsoft Learn: «Dynamics 365 icons», «Power Platform icons», «Microsoft Entra architecture icons» | Sus `.zip` de SVG |

Las direcciones pueden cambiar con el tiempo: si alguna no abre, busca el
nombre de la página entre comillas.

## 2. Condiciones de uso (resumen)

Lee las condiciones en la propia página de descarga; son las que mandan. En
esencia, para los dos proveedores:

- **Sí**: usarlos en diagramas de arquitectura, documentación, material de
  formación y presentaciones.
- **No**: redistribuirlos (por eso no están en el repositorio; tampoco subas tu
  carpeta `Iconos` a un sitio público).
- **No alterarlos**: no recortarlos, deformarlos, girarlos, voltearlos ni
  cambiarles la forma o el color. Moverlos y cambiarlos de tamaño manteniendo
  la proporción sí está permitido (Pizarra los dibuja siempre sin deformar).
- **No** usarlos para representar un producto o servicio propio, ni de forma
  que sugiera patrocinio o respaldo de AWS o Microsoft.

Un diagrama exportado a PDF o PNG con estos iconos sí se puede compartir: es
justo el uso para el que existen.

## 3. Importarlos en Pizarra

1. Abre el panel **«Figuras»** (tecla `N`).
2. Arriba, pulsa **«Importar iconos (AWS, Azure…)…»**. Se despliegan dos
   opciones:
   - **«Un .zip…»**: el paquete tal como se descarga, sin descomprimir.
   - **«Una carpeta…»**: una carpeta ya descomprimida (o cualquier carpeta
     con `.svg`).
3. Mientras copia sale «Importando…» (la pizarra se puede seguir usando). Al
   acabar aparece una línea con el resultado, por ejemplo `AWS: 812 iconos`.

Mientras no haya ningún paquete, el panel enseña una tarjeta que recuerda de
dónde se descargan.

Lo que hace Pizarra al importar:

1. Busca todos los `.svg` que haya dentro, en cualquier subcarpeta. Los `.png`
   solo se copian si no existe el mismo icono en SVG.
2. Los copia a `~/Documents/Pizarra/Iconos/<paquete>/`. Los paquetes oficiales
   reciben un nombre fijo (`AWS`, `Azure`, `Microsoft 365`, `Dynamics 365`,
   `Power Platform`); cualquier otro toma el nombre del `.zip` o de la carpeta.
3. **Reimportar sustituye** el paquete anterior: sirve para actualizar a una
   versión más reciente sin que los diagramas existentes pierdan sus iconos.

También vale cualquier otra colección de SVG (Kubernetes, GCP, iconos
propios…): cada carpeta que se importa es un paquete.

**Quitar un paquete**: clic derecho sobre su nombre en el panel → «Quitar
paquete…» y confirmar. Solo borra la copia de `~/Documents/Pizarra/Iconos/`
(no tu descarga). Las figuras que lo usaban no se pierden: se ven como un
recuadro gris con un «?» y conservan su nombre; al volver a importar el
paquete recuperan el icono.

## 4. Usarlos en un diagrama

- En el panel «Figuras», debajo de las figuras propias, hay **una sección por
  paquete** y dentro una por grupo («Containers», «Storage»…). Se pliegan y
  despliegan con un clic; en los paquetes grandes los grupos nacen plegados.
- El **buscador** de arriba es el mismo para todo: busca a la vez en las
  figuras propias y en los iconos importados (enseña los 60 mejores).
- **Clic** en un icono: lo pone en el centro de la vista. **Arrastrar**: lo
  sueltas donde quieras.
- Una vez en el lienzo es una figura más: se mueve, se redimensiona, se
  duplica (⌥ arrastrando o ⌘D), se une con conectores y las zonas lo llevan
  consigo. Nace con su **nombre oficial debajo** (doble clic para cambiarlo).
- Se dibuja siempre **a todo color y sin deformar**: el color elegido en la
  barra solo afecta al nombre, y si estiras la caja el icono sigue cuadrado.
  El «Relleno» le pone una placa de fondo, sin tocar el icono.
- El proyecto guarda **qué icono es**, no el dibujo. Si abres el proyecto en
  otro equipo sin ese paquete (o lo quitas), sale el recuadro «?» con el
  nombre; importa allí el mismo paquete y vuelve a verse.

## 5. Cómo se organizan y se buscan

- **Nombre**: se limpia el nombre del fichero.
  `Arch_Amazon-Elastic-Kubernetes-Service_64.svg` → «Amazon Elastic Kubernetes
  Service»; `10023-icon-service-Kubernetes-Services.svg` → «Kubernetes Services».
- **Grupo**: sale de la carpeta. `Arch_Containers` (AWS) y `containers` (Azure)
  → «Containers».
- **Tamaños**: AWS trae cada icono en 16, 32, 48 y 64 px; se muestra solo el
  mayor (al ser vectorial se ve nítido a cualquier zoom).
- **Búsqueda por siglas**: `eks`, `ecs`, `s3`, `ec2`, `rds`, `iam`, `vpc`,
  `elb`/`alb`, `sqs`, `sns`, `kms`, `waf`, `dns` (Route 53), `aks`, `vnet`,
  `entra id`/`azure ad`, `key vault`, `blob`, `intranet` (SharePoint),
  `correo` (Exchange)… y también por palabras en español como `balanceador`,
  `base de datos` o `cortafuegos`.

## 6. Al exportar a PDF

- Los iconos de **colores planos** (los de AWS) se exportan como **vectores**,
  idénticos al original y nítidos a cualquier ampliación.
- Los que usan **degradados o recortes** (muy habituales en Azure y Microsoft
  365) no se pueden traducir con exactitud a los vectores sencillos que
  escribe Pizarra, así que se incrustan como **imagen** de 512 px con su
  transparencia: se ven fieles al original y de sobra nítidos al tamaño
  normal de un diagrama, pero no son vectoriales.
- Los pocos iconos que solo existen en PNG van también como imagen.
- Un icono que no se encuentra sale como el recuadro «?», con su nombre.

## Nota para quien desarrolle

Importar, catalogar, buscar y dibujar está en `pizarra/src/iconpacks.rs`; el
panel y las texturas, en `pizarra/src/app/packs_ui.rs`; la figura
(`NodeKind::PackIcon` + `Node::pack`), en `nodes.rs`; y la exportación, en
`pdf.rs` (`pack_art`). Los tests fabrican SVG de mentira con
los mismos nombres y carpetas que los paquetes oficiales: **no añadas iconos
reales al repositorio**, ni siquiera como datos de prueba.
