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

Desde el panel «Figuras» se elige el `.zip` tal cual (no hace falta
descomprimirlo) o una carpeta ya descomprimida. Pizarra:

1. Busca todos los `.svg` que haya dentro, en cualquier subcarpeta. Los `.png`
   solo se copian si no existe el mismo icono en SVG.
2. Los copia a `~/Documents/Pizarra/Iconos/<paquete>/`. Los paquetes oficiales
   reciben un nombre fijo (`AWS`, `Azure`, `Microsoft 365`, `Dynamics 365`,
   `Power Platform`); cualquier otro toma el nombre del `.zip` o de la carpeta.
3. **Reimportar sustituye** el paquete anterior: sirve para actualizar a una
   versión más reciente sin que los diagramas existentes pierdan sus iconos.

También vale cualquier otra colección de SVG (Kubernetes, GCP, iconos
propios…): cada carpeta que se importa es un paquete.

Para borrar un paquete basta con eliminar su carpeta dentro de
`~/Documents/Pizarra/Iconos/`.

## 4. Cómo se organizan y se buscan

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

## 5. Al exportar a PDF

Los iconos se exportan como **vectores**, igual que el resto del lienzo. Hay
una simplificación: los degradados (muy habituales en los iconos de Azure) se
sustituyen por su color medio, porque el PDF que escribe Pizarra solo usa
colores planos. Los iconos de AWS, que son de colores planos, salen idénticos.
Los pocos iconos que solo existen en PNG no tienen versión vectorial.

## Nota para quien desarrolle

Todo está en `pizarra/src/iconpacks.rs`. Los tests fabrican SVG de mentira con
los mismos nombres y carpetas que los paquetes oficiales: **no añadas iconos
reales al repositorio**, ni siquiera como datos de prueba.
