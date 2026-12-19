//! Biblioteca de iconos vectoriales para diagramas de infraestructura y
//! ciberseguridad.
//!
//! Idea general (para quien llegue de nuevas):
//!
//! * Cada icono se describe dentro de una **caja unidad**: un cuadrado que va
//!   de 0 a 1 en horizontal y de 0 a 1 en vertical, con la `y` creciendo hacia
//!   abajo (igual que en pantalla). Así el icono no sabe nada de píxeles: quien
//!   lo pinte solo tiene que multiplicar por el tamaño que quiera.
//! * Un icono es una lista de **primitivas** (`Prim`): trazos, rellenos,
//!   círculos y rectángulos redondeados. No hay curvas «de verdad»: los arcos
//!   se convierten aquí mismo en muchos puntitos unidos por rectas, que es lo
//!   único que el pintor necesita entender.
//! * No hay colores: el pintor aplica el color que elija el usuario.
//! * Los grosores de trazo también son relativos a la caja (0.06 = 6 % del
//!   lado); el pintor los multiplica por `min(ancho, alto)`.
//!
//! Todos los dibujos son diseños propios y genéricos (nada de logotipos ni de
//! iconos de fabricantes).
//!
//! Este módulo no depende de la interfaz: solo expone `catalog()`, `prims()`
//! y `groups()`.

use serde::{Deserialize, Serialize};

/// Grosor normal del trazo, relativo a la caja.
const G: f32 = 0.06;
/// Grosor fino, para detalles pequeños dentro de otro dibujo.
const GF: f32 = 0.042;

/// Ficha de un icono para el buscador y la paleta.
// `dead_code`: hasta que la interfaz use la biblioteca, el compilador avisaría
// de que estos elementos públicos no se usan. El aviso se silencia solo en los
// elementos de la API (no en todo el módulo) para no tapar descuidos reales.
#[allow(dead_code)]
pub struct IconInfo {
    pub kind: IconKind,
    /// Nombre visible, en español.
    pub name: &'static str,
    /// Grupo al que pertenece (uno de los de `groups()`).
    pub group: &'static str,
    /// Sinónimos en español e inglés para que el buscador lo encuentre.
    pub keywords: &'static [&'static str],
}

/// Primitiva de dibujo dentro de la caja unidad (0..1 × 0..1, `y` hacia abajo).
/// Los grosores son relativos a la caja: el pintor los multiplica por
/// `min(ancho, alto)`.
#[allow(dead_code)] // ver la nota de `IconInfo`
#[derive(Clone, Debug)]
pub enum Prim {
    /// Línea quebrada; si `closed`, el último punto se une con el primero.
    Path { pts: Vec<[f32; 2]>, closed: bool, width: f32 },
    /// Polígono relleno (sin borde).
    Fill { pts: Vec<[f32; 2]> },
    /// Círculo: relleno (`fill`) o solo contorno con grosor `width`.
    Circle { c: [f32; 2], r: f32, fill: bool, width: f32 },
    /// Rectángulo de esquinas redondeadas, relleno o solo contorno.
    RoundRect { min: [f32; 2], max: [f32; 2], radius: f32, fill: bool, width: f32 },
}

/// Tabla única de iconos. De esta sola lista salen a la vez el `enum
/// IconKind`, el catálogo y el orden de los grupos, de modo que es imposible
/// que un icono exista en el enum y falte en el catálogo (o al revés).
macro_rules! iconos {
    ( $( $grupo:literal => {
            $( $kind:ident, $nombre:literal, [ $( $kw:literal ),* $(,)? ]; )*
       } )* ) => {
        /// Identificador de cada icono. Se guarda en los documentos (serde),
        /// así que **no hay que renombrar variantes** ya publicadas.
        #[allow(dead_code)] // ver la nota de `IconInfo`
        #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
        pub enum IconKind { $( $( $kind, )* )* }

        static CATALOGO: &[IconInfo] = &[
            $( $( IconInfo {
                kind: IconKind::$kind,
                name: $nombre,
                group: $grupo,
                keywords: &[ $( $kw ),* ],
            }, )* )*
        ];

        static GRUPOS: &[&str] = &[ $( $grupo ),* ];
    };
}

iconos! {
    "Red" => {
        Internet, "Internet", ["internet", "globo", "mundo", "wan", "web", "globe", "world"];
        Cloud, "Nube", ["nube", "cloud", "red externa", "wan"];
        Router, "Router", ["router", "enrutador", "encaminador", "gateway", "puerta de enlace"];
        Switch, "Switch", ["switch", "conmutador", "lan", "capa 2", "layer 2"];
        AccessPoint, "Punto de acceso Wi-Fi", ["wifi", "wi-fi", "punto de acceso", "ap", "access point", "wireless", "inalámbrico", "wlan"];
        LoadBalancer, "Balanceador de carga", ["balanceador", "load balancer", "lb", "reparto", "alta disponibilidad"];
        Modem, "Módem", ["módem", "modem", "ont", "adsl", "cable"];
        Hub, "Hub", ["hub", "concentrador", "estrella", "star"];
        Antenna, "Antena / enlace radio", ["antena", "radio", "radioenlace", "torre", "antenna", "tower", "4g", "5g"];
        Fiber, "Fibra / enlace", ["fibra", "enlace", "cable", "fiber", "link", "línea", "conexión"];
        Vlan, "VLAN", ["vlan", "etiqueta", "tag", "segmento", "red virtual", "802.1q"];
    }
    "Seguridad" => {
        Firewall, "Firewall", ["firewall", "cortafuegos", "muro", "filtrado", "fw"];
        Waf, "WAF", ["waf", "web application firewall", "cortafuegos web", "escudo web"];
        IdsIps, "IDS / IPS", ["ids", "ips", "sonda", "detección de intrusos", "intrusion", "ojo", "vigilancia", "nids"];
        Vpn, "VPN / túnel", ["vpn", "túnel", "tunnel", "ipsec", "cifrado", "wireguard"];
        Siem, "SIEM", ["siem", "correlación", "eventos", "soc", "lupa", "análisis", "search"];
        Honeypot, "Honeypot", ["honeypot", "señuelo", "trampa", "tarro de miel", "decoy"];
        Proxy, "Proxy", ["proxy", "intermediario", "proxy inverso", "reverse proxy", "pasarela"];
        Lock, "Candado / TLS", ["candado", "tls", "ssl", "certificado", "https", "cifrado", "lock", "certificate"];
        Key, "Llave / HSM", ["llave", "clave", "hsm", "key", "kms", "secreto", "criptografía"];
        Shield, "Escudo / antivirus", ["escudo", "antivirus", "edr", "xdr", "protección", "shield", "endpoint"];
        Bastion, "Bastión", ["bastión", "bastion", "jump host", "salto", "torre", "pam"];
        Mfa, "MFA / token", ["mfa", "2fa", "token", "otp", "doble factor", "autenticación", "authenticator"];
        Bug, "Malware", ["malware", "bug", "virus", "bicho", "gusano", "troyano", "ransomware", "vulnerabilidad"];
        Attacker, "Atacante", ["atacante", "hacker", "adversario", "amenaza", "attacker", "threat actor", "intruso"];
    }
    "Servidores y datos" => {
        Server, "Servidor", ["servidor", "server", "host", "máquina", "torre"];
        Rack, "Rack", ["rack", "armario", "bastidor", "servidores", "cluster", "clúster"];
        VirtualMachine, "Máquina virtual", ["máquina virtual", "vm", "virtual machine", "hipervisor", "instancia", "instance"];
        Container, "Contenedor", ["contenedor", "container", "docker", "imagen"];
        Orchestrator, "Orquestador", ["orquestador", "orchestrator", "kubernetes", "k8s", "cluster", "pods"];
        Database, "Base de datos", ["base de datos", "database", "db", "bd", "sql", "cilindro"];
        Storage, "Almacenamiento / NAS", ["almacenamiento", "nas", "san", "storage", "cabina", "discos"];
        Disk, "Disco", ["disco", "disk", "hdd", "ssd", "volumen", "volume"];
        Backup, "Backup", ["backup", "copia de seguridad", "respaldo", "restaurar", "restore", "snapshot"];
        Queue, "Cola de mensajes", ["cola", "mensajes", "queue", "mq", "kafka", "broker", "bus"];
        Cache, "Caché", ["caché", "cache", "memoria", "redis", "chip", "ram", "rápido"];
        Mainframe, "Mainframe", ["mainframe", "host central", "armario", "legacy", "gran sistema"];
    }
    "Clientes y usuarios" => {
        User, "Usuario", ["usuario", "user", "persona", "cliente", "empleado"];
        UserGroup, "Grupo de usuarios", ["grupo", "usuarios", "users", "equipo", "personas", "group", "team"];
        Admin, "Administrador", ["administrador", "admin", "root", "operador", "sysadmin", "privilegiado"];
        Desktop, "PC de escritorio", ["pc", "escritorio", "ordenador", "desktop", "monitor", "workstation", "puesto"];
        Laptop, "Portátil", ["portátil", "laptop", "notebook", "ordenador"];
        Mobile, "Móvil", ["móvil", "teléfono", "smartphone", "mobile", "phone", "celular"];
        Tablet, "Tablet", ["tablet", "tableta", "ipad"];
        Printer, "Impresora", ["impresora", "printer", "imprimir"];
        Iot, "IoT / sensor", ["iot", "sensor", "dispositivo", "ot", "scada", "domótica", "device"];
        IpCamera, "Cámara IP", ["cámara", "camera", "cctv", "videovigilancia", "ip camera"];
        Pos, "TPV", ["tpv", "datáfono", "pos", "terminal de pago", "tarjeta", "pago"];
    }
    "Servicios" => {
        Dns, "DNS", ["dns", "nombres", "dominio", "resolución", "domain", "árbol"];
        Mail, "Correo", ["correo", "email", "mail", "smtp", "sobre", "mensaje"];
        Web, "Web / navegador", ["web", "navegador", "browser", "http", "https", "página", "sitio", "portal"];
        Api, "API", ["api", "rest", "servicio", "endpoint", "json", "llaves"];
        App, "Aplicación", ["aplicación", "app", "software", "programa", "application"];
        Directory, "Directorio / LDAP", ["directorio", "ldap", "active directory", "ad", "identidades", "idp", "agenda"];
        FileServer, "Servidor de archivos", ["archivos", "ficheros", "carpeta", "file server", "smb", "nfs", "ftp", "folder"];
        Monitoring, "Monitorización", ["monitorización", "gráfica", "métricas", "monitoring", "dashboard", "chart", "observabilidad"];
        Logs, "Logs", ["logs", "registros", "trazas", "syslog", "documento", "auditoría"];
        Ntp, "Reloj / NTP", ["reloj", "ntp", "hora", "tiempo", "clock", "time", "sincronización"];
        Code, "Código / repositorio", ["código", "repositorio", "repo", "git", "code", "rama", "branch", "fuente"];
        CiCd, "CI/CD", ["ci", "cd", "ci/cd", "pipeline", "despliegue", "integración continua", "devops", "build"];
    }
    "Nube y CPD" => {
        PublicCloud, "Nube pública", ["nube pública", "public cloud", "iaas", "paas", "saas", "proveedor"];
        PrivateCloud, "Nube privada", ["nube privada", "private cloud", "vpc", "on-premise", "candado"];
        Region, "Región / zona", ["región", "zona", "region", "zone", "ubicación", "localización", "pin", "mapa"];
        Datacenter, "CPD", ["cpd", "centro de datos", "datacenter", "data center", "edificio", "sala"];
        Office, "Oficina / sede", ["oficina", "sede", "edificio", "office", "delegación", "sucursal", "branch"];
        CloudFunction, "Función en la nube", ["función", "serverless", "function", "faas", "lambda", "rayo"];
        Cdn, "CDN", ["cdn", "distribución de contenidos", "edge", "caché global", "content delivery"];
    }
}

/// Catálogo completo, en el orden en que debe mostrarse.
#[allow(dead_code)] // ver la nota de `IconInfo`
pub fn catalog() -> &'static [IconInfo] {
    CATALOGO
}

/// Grupos en orden de presentación.
#[allow(dead_code)] // ver la nota de `IconInfo`
pub fn groups() -> Vec<&'static str> {
    GRUPOS.to_vec()
}

/// Primitivas que dibujan el icono `kind` en la caja unidad.
#[allow(dead_code)] // ver la nota de `IconInfo`
pub fn prims(kind: IconKind) -> Vec<Prim> {
    let mut l = Lienzo { v: Vec::new() };
    dibujar(kind, &mut l);
    l.v
}

// ---------------------------------------------------------------------------
// Geometría auxiliar
// ---------------------------------------------------------------------------

/// Punto de una elipse de centro `(cx, cy)` y radios `rx`, `ry` en el ángulo
/// `grados`. Convenio: 0° apunta a la derecha y, como la `y` crece hacia
/// abajo, 90° apunta ABAJO y 270° ARRIBA (el giro positivo es el de las
/// agujas del reloj tal y como se ve en pantalla).
fn en_elipse(cx: f32, cy: f32, rx: f32, ry: f32, grados: f32) -> [f32; 2] {
    let a = grados.to_radians();
    [cx + rx * a.cos(), cy + ry * a.sin()]
}

/// Arco de elipse convertido en puntos, de `a0` a `a1` grados. Se usa un
/// punto cada ~8°, suficiente para que se vea liso incluso en grande.
fn arco_pts(cx: f32, cy: f32, rx: f32, ry: f32, a0: f32, a1: f32) -> Vec<[f32; 2]> {
    let n = (((a1 - a0).abs() / 8.0).ceil() as usize).max(2);
    (0..=n)
        .map(|i| en_elipse(cx, cy, rx, ry, a0 + (a1 - a0) * i as f32 / n as f32))
        .collect()
}

/// Curva de Bézier cuadrática: sale de `p0`, llega a `p2` y `p1` «tira» de
/// ella como un imán. Devuelve los puntos intermedios (incluidos extremos).
fn curva(p0: [f32; 2], p1: [f32; 2], p2: [f32; 2]) -> Vec<[f32; 2]> {
    const N: usize = 12;
    (0..=N)
        .map(|i| {
            let t = i as f32 / N as f32;
            let u = 1.0 - t;
            [
                u * u * p0[0] + 2.0 * u * t * p1[0] + t * t * p2[0],
                u * u * p0[1] + 2.0 * u * t * p1[1] + t * t * p2[1],
            ]
        })
        .collect()
}

/// Contorno de una nube centrada en `(cx, cy)` con escala `s` (1 = ocupa casi
/// toda la caja).
///
/// Truco: una nube es la UNIÓN de varios círculos (los «bultos») más un
/// rectángulo que rellena el hueco central, con la base cortada en recto.
/// En vez de calcular a mano dónde se cortan los círculos, se lanza un rayo
/// desde un punto interior en cada dirección y se anota hasta dónde llega la
/// figura: esos puntos, unidos, son el contorno.
fn nube_pts(cx: f32, cy: f32, s: f32) -> Vec<[f32; 2]> {
    // Diseño en la caja unidad, centrado aproximadamente en (0.5, 0.5).
    const CIRCULOS: [[f32; 3]; 4] = [
        [0.29, 0.59, 0.18], // bulto izquierdo (apoya en la base)
        [0.72, 0.60, 0.17], // bulto derecho (apoya en la base)
        [0.46, 0.42, 0.20], // bulto alto
        [0.63, 0.48, 0.16], // hombro derecho
    ];
    const CAJA: [f32; 4] = [0.29, 0.45, 0.72, 0.77]; // relleno central
    const BASE: f32 = 0.77;
    const ORIGEN: [f32; 2] = [0.5, 0.6];

    const N: usize = 120;
    (0..N)
        .map(|i| {
            let a = (i as f32 / N as f32) * std::f32::consts::TAU;
            let (dx, dy) = (a.cos(), a.sin());
            // Salida del rectángulo central (el origen está dentro).
            let tx = if dx > 0.0 {
                (CAJA[2] - ORIGEN[0]) / dx
            } else if dx < 0.0 {
                (CAJA[0] - ORIGEN[0]) / dx
            } else {
                f32::INFINITY
            };
            let ty = if dy > 0.0 {
                (CAJA[3] - ORIGEN[1]) / dy
            } else if dy < 0.0 {
                (CAJA[1] - ORIGEN[1]) / dy
            } else {
                f32::INFINITY
            };
            let mut t = tx.min(ty);
            // Salida más lejana de cada círculo (ecuación rayo-círculo).
            for [ccx, ccy, r] in CIRCULOS {
                let (ox, oy) = (ORIGEN[0] - ccx, ORIGEN[1] - ccy);
                let b = ox * dx + oy * dy;
                let disc = b * b - (ox * ox + oy * oy - r * r);
                if disc >= 0.0 {
                    t = t.max(-b + disc.sqrt());
                }
            }
            // Base plana: nada baja de BASE.
            if ORIGEN[1] + t * dy > BASE {
                t = (BASE - ORIGEN[1]) / dy;
            }
            let (x, y) = (ORIGEN[0] + t * dx, ORIGEN[1] + t * dy);
            [cx + (x - 0.5) * s, cy + (y - 0.495) * s]
        })
        .collect()
}

/// Contorno de un escudo centrado en `(cx, cy)` con escala `s`.
fn escudo_pts(cx: f32, cy: f32, s: f32) -> Vec<[f32; 2]> {
    let mut p = vec![[0.5, 0.09], [0.83, 0.21], [0.83, 0.48]];
    p.extend(curva([0.83, 0.48], [0.83, 0.78], [0.5, 0.91]));
    p.extend(curva([0.5, 0.91], [0.17, 0.78], [0.17, 0.48]));
    p.push([0.17, 0.21]);
    p.iter().map(|q| [cx + (q[0] - 0.5) * s, cy + (q[1] - 0.5) * s]).collect()
}

/// Contorno de una rueda dentada de `n` dientes.
fn engranaje_pts(cx: f32, cy: f32, r_ext: f32, r_int: f32, n: usize) -> Vec<[f32; 2]> {
    let paso = 360.0 / n as f32;
    let mut p = Vec::with_capacity(n * 4);
    for i in 0..n {
        let a = paso * i as f32;
        p.push(en_elipse(cx, cy, r_int, r_int, a - 0.30 * paso));
        p.push(en_elipse(cx, cy, r_ext, r_ext, a - 0.16 * paso));
        p.push(en_elipse(cx, cy, r_ext, r_ext, a + 0.16 * paso));
        p.push(en_elipse(cx, cy, r_int, r_int, a + 0.30 * paso));
    }
    p
}

/// «Lienzo» donde se van apuntando las primitivas de un icono. Sus métodos
/// son atajos para que cada dibujo se lea casi como una lista de órdenes.
struct Lienzo {
    v: Vec<Prim>,
}

impl Lienzo {
    /// Trazo genérico a partir de puntos ya calculados.
    fn trazo(&mut self, pts: Vec<[f32; 2]>, closed: bool, width: f32) {
        self.v.push(Prim::Path { pts, closed, width });
    }
    /// Línea quebrada abierta de grosor normal.
    fn linea(&mut self, pts: &[[f32; 2]]) {
        self.trazo(pts.to_vec(), false, G);
    }
    /// Línea quebrada abierta de grosor fino.
    fn fina(&mut self, pts: &[[f32; 2]]) {
        self.trazo(pts.to_vec(), false, GF);
    }
    /// Polígono cerrado (solo contorno).
    fn poli(&mut self, pts: &[[f32; 2]]) {
        self.trazo(pts.to_vec(), true, G);
    }
    /// Polígono relleno.
    fn relleno(&mut self, pts: &[[f32; 2]]) {
        self.v.push(Prim::Fill { pts: pts.to_vec() });
    }
    /// Círculo (contorno).
    fn circ(&mut self, cx: f32, cy: f32, r: f32) {
        self.v.push(Prim::Circle { c: [cx, cy], r, fill: false, width: G });
    }
    /// Círculo de contorno fino.
    fn circ_fino(&mut self, cx: f32, cy: f32, r: f32) {
        self.v.push(Prim::Circle { c: [cx, cy], r, fill: false, width: GF });
    }
    /// Punto macizo.
    fn punto(&mut self, cx: f32, cy: f32, r: f32) {
        self.v.push(Prim::Circle { c: [cx, cy], r, fill: true, width: 0.0 });
    }
    /// Rectángulo redondeado (contorno).
    fn rect(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, radius: f32) {
        self.v.push(Prim::RoundRect { min: [x0, y0], max: [x1, y1], radius, fill: false, width: G });
    }
    /// Rectángulo redondeado de contorno fino.
    fn rect_fino(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, radius: f32) {
        self.v.push(Prim::RoundRect { min: [x0, y0], max: [x1, y1], radius, fill: false, width: GF });
    }
    /// Rectángulo redondeado macizo.
    fn rect_lleno(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, radius: f32) {
        self.v.push(Prim::RoundRect { min: [x0, y0], max: [x1, y1], radius, fill: true, width: 0.0 });
    }
    /// Arco de elipse abierto, de grosor normal.
    fn arco(&mut self, cx: f32, cy: f32, rx: f32, ry: f32, a0: f32, a1: f32) {
        self.trazo(arco_pts(cx, cy, rx, ry, a0, a1), false, G);
    }
    /// Punta de flecha en `punta`, mirando hacia `grados` (mismo convenio de
    /// ángulos que `en_elipse`). Son dos «barbas» que salen hacia atrás.
    fn flecha(&mut self, punta: [f32; 2], grados: f32, tam: f32) {
        let a = en_elipse(punta[0], punta[1], tam, tam, grados + 180.0 - 38.0);
        let b = en_elipse(punta[0], punta[1], tam, tam, grados + 180.0 + 38.0);
        self.linea(&[a, punta, b]);
    }
    /// Nube completa (contorno).
    fn nube(&mut self, cx: f32, cy: f32, s: f32) {
        self.trazo(nube_pts(cx, cy, s), true, G);
    }
    /// Globo terráqueo sencillo: círculo, meridiano (elipse) y ecuador.
    fn globo(&mut self, cx: f32, cy: f32, r: f32, width: f32) {
        self.v.push(Prim::Circle { c: [cx, cy], r, fill: false, width });
        self.trazo(arco_pts(cx, cy, r * 0.42, r, 0.0, 360.0), true, width);
        self.trazo(vec![[cx - r, cy], [cx + r, cy]], false, width);
    }
    /// Candado pequeño macizo (para «algo protegido» dentro de otro icono).
    fn candadito(&mut self, cx: f32, cy: f32) {
        self.rect_lleno(cx - 0.1, cy - 0.02, cx + 0.1, cy + 0.14, 0.03);
        self.trazo(arco_pts(cx, cy - 0.02, 0.06, 0.085, 180.0, 360.0), false, GF);
    }
    /// Rayo macizo centrado en `(cx, cy)`.
    fn rayo(&mut self, cx: f32, cy: f32) {
        self.relleno(&[
            [cx + 0.05, cy - 0.19],
            [cx - 0.11, cy + 0.03],
            [cx - 0.01, cy + 0.03],
            [cx - 0.05, cy + 0.19],
            [cx + 0.11, cy - 0.03],
            [cx + 0.01, cy - 0.03],
        ]);
    }
}

// ---------------------------------------------------------------------------
// Los dibujos
// ---------------------------------------------------------------------------

/// Dibuja cada icono. El `match` es exhaustivo a propósito: si se añade un
/// icono a la tabla y se olvida su dibujo, el programa no compila.
fn dibujar(kind: IconKind, l: &mut Lienzo) {
    use IconKind::*;
    match kind {
        // ------------------------------ Red ------------------------------
        Internet => {
            // Globo con ecuador, meridiano y dos paralelos.
            l.globo(0.5, 0.5, 0.39, G);
            l.fina(&[[0.17, 0.3], [0.83, 0.3]]);
            l.fina(&[[0.17, 0.7], [0.83, 0.7]]);
        }
        Cloud => l.nube(0.5, 0.5, 1.0),
        Router => {
            // Caja con dos antenas y luces de estado.
            l.rect(0.1, 0.54, 0.9, 0.86, 0.08);
            l.linea(&[[0.3, 0.54], [0.22, 0.14]]);
            l.linea(&[[0.7, 0.54], [0.78, 0.14]]);
            l.punto(0.26, 0.7, 0.042);
            l.punto(0.39, 0.7, 0.042);
            l.linea(&[[0.58, 0.7], [0.76, 0.7]]);
        }
        Switch => {
            // Caja con bocas y dos flechas opuestas (tráfico en ambos sentidos).
            l.rect(0.09, 0.36, 0.91, 0.64, 0.07);
            for cx in [0.26, 0.42, 0.58, 0.74] {
                l.rect_lleno(cx - 0.045, 0.455, cx + 0.045, 0.545, 0.015);
            }
            l.linea(&[[0.24, 0.2], [0.76, 0.2]]);
            l.flecha([0.76, 0.2], 0.0, 0.1);
            l.linea(&[[0.76, 0.8], [0.24, 0.8]]);
            l.flecha([0.24, 0.8], 180.0, 0.1);
        }
        AccessPoint => {
            // Ondas Wi-Fi sobre un pequeño pie.
            for r in [0.18, 0.32, 0.46] {
                l.arco(0.5, 0.66, r, r, 225.0, 315.0);
            }
            l.punto(0.5, 0.66, 0.06);
            l.linea(&[[0.5, 0.7], [0.5, 0.88]]);
            l.linea(&[[0.34, 0.88], [0.66, 0.88]]);
        }
        LoadBalancer => {
            // Una entrada que se reparte entre tres destinos.
            l.circ(0.2, 0.5, 0.1);
            l.linea(&[[0.3, 0.5], [0.73, 0.5]]);
            l.linea(&[[0.44, 0.5], [0.56, 0.2], [0.73, 0.2]]);
            l.linea(&[[0.44, 0.5], [0.56, 0.8], [0.73, 0.8]]);
            for y in [0.2, 0.5, 0.8] {
                l.circ(0.82, y, 0.08);
            }
        }
        Modem => {
            // Caja con luces y, encima, la onda de la señal modulada.
            l.rect(0.1, 0.54, 0.9, 0.86, 0.08);
            for x in [0.26, 0.39, 0.52] {
                l.punto(x, 0.7, 0.042);
            }
            let onda: Vec<[f32; 2]> = (0..=40)
                .map(|i| {
                    let t = i as f32 / 40.0;
                    [0.14 + 0.72 * t, 0.29 - 0.12 * (t * 2.0 * std::f32::consts::TAU).sin()]
                })
                .collect();
            l.trazo(onda, false, G);
        }
        Hub => {
            // Estrella: un centro y seis radios.
            l.circ(0.5, 0.5, 0.11);
            for k in 0..6 {
                let a = 30.0 + 60.0 * k as f32;
                let p0 = en_elipse(0.5, 0.5, 0.11, 0.11, a);
                let p1 = en_elipse(0.5, 0.5, 0.36, 0.36, a);
                l.linea(&[p0, p1]);
                l.punto(p1[0], p1[1], 0.06);
            }
        }
        Antenna => {
            // Torre con ondas a ambos lados.
            l.linea(&[[0.32, 0.9], [0.5, 0.4], [0.68, 0.9]]);
            l.linea(&[[0.4, 0.7], [0.6, 0.7]]);
            l.punto(0.5, 0.34, 0.06);
            for r in [0.17, 0.31] {
                l.arco(0.5, 0.34, r, r, -42.0, 42.0);
                l.arco(0.5, 0.34, r, r, 138.0, 222.0);
            }
        }
        Fiber => {
            // Dos conectores unidos por un cable en «S».
            l.rect(0.09, 0.6, 0.27, 0.8, 0.04);
            l.rect(0.73, 0.2, 0.91, 0.4, 0.04);
            let mut p = curva([0.27, 0.7], [0.5, 0.7], [0.5, 0.5]);
            p.extend(curva([0.5, 0.5], [0.5, 0.3], [0.73, 0.3]));
            l.trazo(p, false, G);
        }
        Vlan => {
            // Etiqueta («tag») con su agujero.
            l.poli(&[[0.09, 0.5], [0.33, 0.24], [0.91, 0.24], [0.91, 0.76], [0.33, 0.76]]);
            l.punto(0.33, 0.5, 0.05);
            l.linea(&[[0.52, 0.41], [0.76, 0.41]]);
            l.linea(&[[0.52, 0.59], [0.76, 0.59]]);
        }

        // --------------------------- Seguridad ---------------------------
        Firewall => {
            // Muro de ladrillos (hiladas alternadas).
            l.rect(0.1, 0.16, 0.9, 0.84, 0.05);
            l.linea(&[[0.1, 0.387], [0.9, 0.387]]);
            l.linea(&[[0.1, 0.613], [0.9, 0.613]]);
            l.linea(&[[0.5, 0.16], [0.5, 0.387]]);
            l.linea(&[[0.32, 0.387], [0.32, 0.613]]);
            l.linea(&[[0.68, 0.387], [0.68, 0.613]]);
            l.linea(&[[0.5, 0.613], [0.5, 0.84]]);
        }
        Waf => {
            // Escudo con los corchetes angulares del código web.
            l.trazo(escudo_pts(0.5, 0.5, 1.0), true, G);
            l.linea(&[[0.43, 0.36], [0.31, 0.48], [0.43, 0.6]]);
            l.linea(&[[0.57, 0.36], [0.69, 0.48], [0.57, 0.6]]);
        }
        IdsIps => {
            // Ojo que vigila el tráfico.
            let mut p = curva([0.09, 0.5], [0.5, 0.06], [0.91, 0.5]);
            p.extend(curva([0.91, 0.5], [0.5, 0.94], [0.09, 0.5]));
            l.trazo(p, true, G);
            l.circ(0.5, 0.5, 0.12);
            l.punto(0.5, 0.5, 0.045);
        }
        Vpn => {
            // Tubo (túnel) con un candadito dentro.
            l.trazo(arco_pts(0.22, 0.5, 0.11, 0.25, 0.0, 360.0), true, G);
            l.linea(&[[0.22, 0.25], [0.78, 0.25]]);
            l.linea(&[[0.22, 0.75], [0.78, 0.75]]);
            l.arco(0.78, 0.5, 0.11, 0.25, -90.0, 90.0);
            l.candadito(0.58, 0.47);
        }
        Siem => {
            // Lupa que examina un pulso de eventos.
            l.circ(0.43, 0.43, 0.32);
            l.linea(&[[0.66, 0.66], [0.89, 0.89]]);
            l.fina(&[[0.24, 0.45], [0.34, 0.45], [0.4, 0.31], [0.48, 0.56], [0.53, 0.45], [0.62, 0.45]]);
        }
        Honeypot => {
            // Tarro de miel con una celdilla de panal.
            l.rect(0.26, 0.12, 0.74, 0.28, 0.05);
            let mut p = curva([0.3, 0.28], [0.1, 0.6], [0.34, 0.88]);
            p.extend(curva([0.66, 0.88], [0.9, 0.6], [0.7, 0.28]));
            l.trazo(p, false, G);
            let hex: Vec<[f32; 2]> =
                (0..6).map(|k| en_elipse(0.5, 0.6, 0.11, 0.11, 30.0 + 60.0 * k as f32)).collect();
            l.trazo(hex, true, GF);
        }
        Proxy => {
            // Equipo intermedio: el tráfico entra por un lado y sale por otro.
            l.rect(0.33, 0.16, 0.67, 0.84, 0.06);
            l.linea(&[[0.42, 0.32], [0.58, 0.32]]);
            l.punto(0.5, 0.68, 0.045);
            l.linea(&[[0.09, 0.5], [0.24, 0.5]]);
            l.flecha([0.24, 0.5], 0.0, 0.09);
            l.linea(&[[0.76, 0.5], [0.91, 0.5]]);
            l.flecha([0.91, 0.5], 0.0, 0.09);
        }
        Lock => {
            // Candado cerrado con su cerradura.
            l.rect(0.19, 0.44, 0.81, 0.9, 0.08);
            let mut p = vec![[0.32, 0.44]];
            p.extend(arco_pts(0.5, 0.3, 0.18, 0.19, 180.0, 360.0));
            p.push([0.68, 0.44]);
            l.trazo(p, false, G);
            l.punto(0.5, 0.62, 0.055);
            l.linea(&[[0.5, 0.62], [0.5, 0.75]]);
        }
        Key => {
            // Llave: anilla, caña y dos dientes.
            l.circ(0.27, 0.46, 0.18);
            l.linea(&[[0.45, 0.46], [0.91, 0.46]]);
            l.linea(&[[0.72, 0.46], [0.72, 0.64]]);
            l.linea(&[[0.86, 0.46], [0.86, 0.6]]);
        }
        Shield => {
            // Escudo con marca de verificación.
            l.trazo(escudo_pts(0.5, 0.5, 1.0), true, G);
            l.linea(&[[0.35, 0.49], [0.46, 0.6], [0.66, 0.37]]);
        }
        Bastion => {
            // Torre almenada con puerta: el único paso hacia dentro.
            l.poli(&[
                [0.22, 0.1], [0.36, 0.1], [0.36, 0.22], [0.43, 0.22], [0.43, 0.1], [0.57, 0.1],
                [0.57, 0.22], [0.64, 0.22], [0.64, 0.1], [0.78, 0.1], [0.78, 0.38], [0.69, 0.47],
                [0.69, 0.9], [0.31, 0.9], [0.31, 0.47], [0.22, 0.38],
            ]);
            let mut p = vec![[0.42, 0.9]];
            p.extend(arco_pts(0.5, 0.7, 0.08, 0.08, 180.0, 360.0));
            p.push([0.58, 0.9]);
            l.trazo(p, false, GF);
        }
        Mfa => {
            // Llavero generador de códigos: anilla y pantalla con dígitos ocultos.
            l.rect(0.27, 0.3, 0.91, 0.7, 0.13);
            l.circ(0.17, 0.5, 0.08);
            for x in [0.46, 0.59, 0.72] {
                l.punto(x, 0.5, 0.045);
            }
        }
        Bug => {
            // Bicho: cuerpo ovalado, antenas y seis patas.
            l.trazo(arco_pts(0.5, 0.57, 0.2, 0.27, 0.0, 360.0), true, G);
            l.linea(&[[0.5, 0.3], [0.5, 0.84]]);
            l.linea(&[[0.42, 0.32], [0.33, 0.14]]);
            l.linea(&[[0.58, 0.32], [0.67, 0.14]]);
            for s in [-1.0_f32, 1.0] {
                l.linea(&[[0.5 + s * 0.19, 0.46], [0.5 + s * 0.37, 0.36]]);
                l.linea(&[[0.5 + s * 0.2, 0.58], [0.5 + s * 0.4, 0.58]]);
                l.linea(&[[0.5 + s * 0.18, 0.7], [0.5 + s * 0.36, 0.82]]);
            }
        }
        Attacker => {
            // Figura encapuchada: capucha, hombros y dos ojos.
            let mut p = curva([0.1, 0.9], [0.1, 0.63], [0.28, 0.57]);
            p.push([0.25, 0.42]);
            p.extend(arco_pts(0.5, 0.42, 0.25, 0.32, 180.0, 360.0));
            p.extend(curva([0.72, 0.57], [0.9, 0.63], [0.9, 0.9]));
            l.trazo(p, true, G);
            l.trazo(arco_pts(0.5, 0.42, 0.14, 0.15, 0.0, 360.0), true, GF);
            l.punto(0.44, 0.42, 0.03);
            l.punto(0.56, 0.42, 0.03);
        }

        // ----------------------- Servidores y datos ----------------------
        Server => {
            // Torre con ranuras y botón de encendido.
            l.rect(0.22, 0.09, 0.78, 0.91, 0.07);
            l.linea(&[[0.35, 0.25], [0.65, 0.25]]);
            l.linea(&[[0.35, 0.39], [0.65, 0.39]]);
            l.punto(0.5, 0.73, 0.055);
        }
        Rack => {
            // Tres unidades apiladas, cada una con luz y ranura.
            for y in [0.12, 0.39, 0.66] {
                l.rect(0.1, y, 0.9, y + 0.22, 0.05);
                l.punto(0.25, y + 0.11, 0.04);
                l.linea(&[[0.5, y + 0.11], [0.75, y + 0.11]]);
            }
        }
        VirtualMachine => {
            // Dos ventanas superpuestas: una máquina «dentro» de otra.
            l.rect(0.09, 0.34, 0.72, 0.91, 0.06);
            l.linea(&[[0.09, 0.5], [0.72, 0.5]]);
            l.linea(&[
                [0.28, 0.3], [0.28, 0.15], [0.34, 0.09], [0.85, 0.09], [0.91, 0.15], [0.91, 0.6],
                [0.85, 0.66], [0.76, 0.66],
            ]);
        }
        Container => {
            // Contenedor de mercancías con sus nervios verticales.
            l.rect(0.09, 0.26, 0.91, 0.74, 0.05);
            for x in [0.26, 0.42, 0.58, 0.74] {
                l.linea(&[[x, 0.39], [x, 0.61]]);
            }
        }
        Orchestrator => {
            // Un nodo central que gobierna tres cajas.
            l.circ(0.5, 0.53, 0.1);
            l.rect(0.39, 0.09, 0.61, 0.31, 0.04);
            l.rect(0.09, 0.67, 0.31, 0.89, 0.04);
            l.rect(0.69, 0.67, 0.91, 0.89, 0.04);
            l.linea(&[[0.5, 0.31], [0.5, 0.43]]);
            l.linea(&[[0.42, 0.59], [0.31, 0.69]]);
            l.linea(&[[0.58, 0.59], [0.69, 0.69]]);
        }
        Database => {
            // Cilindro: tapa elíptica, dos paredes y dos «anillos».
            l.trazo(arco_pts(0.5, 0.24, 0.34, 0.13, 0.0, 360.0), true, G);
            l.linea(&[[0.16, 0.24], [0.16, 0.76]]);
            l.linea(&[[0.84, 0.24], [0.84, 0.76]]);
            l.arco(0.5, 0.5, 0.34, 0.13, 0.0, 180.0);
            l.arco(0.5, 0.76, 0.34, 0.13, 0.0, 180.0);
        }
        Storage => {
            // Cabina con cuatro bahías de disco y panel inferior.
            l.rect(0.1, 0.14, 0.9, 0.86, 0.06);
            l.linea(&[[0.1, 0.62], [0.9, 0.62]]);
            for x in [0.3, 0.5, 0.7] {
                l.linea(&[[x, 0.14], [x, 0.62]]);
            }
            l.punto(0.77, 0.74, 0.04);
            l.linea(&[[0.22, 0.74], [0.44, 0.74]]);
        }
        Disk => {
            // Disco duro: carcasa, plato y brazo lector.
            l.rect(0.16, 0.09, 0.84, 0.91, 0.08);
            l.circ(0.5, 0.41, 0.2);
            l.punto(0.5, 0.41, 0.04);
            l.punto(0.68, 0.77, 0.045);
            l.linea(&[[0.68, 0.77], [0.36, 0.77]]);
        }
        Backup => {
            // Flecha circular «hacia atrás en el tiempo» con manecillas.
            l.arco(0.5, 0.5, 0.37, 0.37, 215.0, 505.0);
            let inicio = en_elipse(0.5, 0.5, 0.37, 0.37, 215.0);
            l.flecha(inicio, 125.0 + 18.0, 0.12);
            l.linea(&[[0.5, 0.3], [0.5, 0.5], [0.63, 0.59]]);
        }
        Queue => {
            // Mensajes en fila y la flecha del sentido de avance.
            for x in [0.09, 0.39, 0.69] {
                l.rect(x, 0.22, x + 0.22, 0.48, 0.04);
            }
            l.linea(&[[0.12, 0.74], [0.88, 0.74]]);
            l.flecha([0.88, 0.74], 0.0, 0.11);
        }
        Cache => {
            // Chip de memoria con un rayo: datos servidos al instante.
            l.rect(0.22, 0.22, 0.78, 0.78, 0.07);
            for c in [0.38, 0.62] {
                l.linea(&[[c, 0.09], [c, 0.22]]);
                l.linea(&[[c, 0.78], [c, 0.91]]);
                l.linea(&[[0.09, c], [0.22, c]]);
                l.linea(&[[0.78, c], [0.91, c]]);
            }
            l.rayo(0.5, 0.5);
        }
        Mainframe => {
            // Armario ancho de dos puertas con panel de luces arriba.
            l.rect(0.1, 0.09, 0.9, 0.91, 0.06);
            l.linea(&[[0.1, 0.34], [0.9, 0.34]]);
            l.linea(&[[0.5, 0.34], [0.5, 0.91]]);
            l.punto(0.24, 0.215, 0.04);
            l.punto(0.36, 0.215, 0.04);
            l.linea(&[[0.56, 0.215], [0.76, 0.215]]);
            l.linea(&[[0.4, 0.56], [0.4, 0.7]]);
            l.linea(&[[0.6, 0.56], [0.6, 0.7]]);
        }

        // ---------------------- Clientes y usuarios ----------------------
        User => {
            // Cabeza y hombros.
            l.circ(0.5, 0.29, 0.18);
            l.trazo(arco_pts(0.5, 0.9, 0.35, 0.34, 180.0, 360.0), true, G);
        }
        UserGroup => {
            // Una persona delante y otra asomando detrás.
            l.circ(0.37, 0.33, 0.15);
            l.trazo(arco_pts(0.37, 0.88, 0.28, 0.3, 180.0, 360.0), true, G);
            l.circ(0.72, 0.31, 0.12);
            let mut p = arco_pts(0.71, 0.88, 0.2, 0.32, 290.0, 360.0);
            p.push([0.76, 0.88]);
            l.trazo(p, false, G);
        }
        Admin => {
            // Persona con una rueda dentada: quien configura el sistema.
            l.circ(0.38, 0.27, 0.16);
            let mut p = vec![[0.4, 0.88], [0.09, 0.88]];
            p.extend(arco_pts(0.38, 0.88, 0.29, 0.32, 180.0, 283.0));
            l.trazo(p, false, G);
            l.trazo(engranaje_pts(0.71, 0.7, 0.2, 0.145, 8), true, GF);
            l.punto(0.71, 0.7, 0.05);
        }
        Desktop => {
            // Monitor con peana.
            l.rect(0.09, 0.13, 0.91, 0.69, 0.06);
            l.linea(&[[0.5, 0.69], [0.5, 0.87]]);
            l.linea(&[[0.31, 0.87], [0.69, 0.87]]);
        }
        Laptop => {
            // Pantalla abierta sobre la base.
            l.rect(0.19, 0.2, 0.81, 0.66, 0.05);
            l.linea(&[[0.09, 0.79], [0.91, 0.79]]);
        }
        Mobile => {
            // Teléfono vertical con barra de inicio.
            l.rect(0.29, 0.09, 0.71, 0.91, 0.08);
            l.linea(&[[0.44, 0.78], [0.56, 0.78]]);
        }
        Tablet => {
            // Tableta apaisada con botón lateral.
            l.rect(0.09, 0.2, 0.91, 0.8, 0.08);
            l.punto(0.8, 0.5, 0.04);
        }
        Printer => {
            // Impresora: papel que entra por arriba y sale por abajo.
            l.linea(&[[0.28, 0.36], [0.28, 0.1], [0.72, 0.1], [0.72, 0.36]]);
            l.linea(&[
                [0.28, 0.72], [0.15, 0.72], [0.1, 0.67], [0.1, 0.41], [0.15, 0.36], [0.85, 0.36],
                [0.9, 0.41], [0.9, 0.67], [0.85, 0.72], [0.72, 0.72],
            ]);
            l.rect(0.28, 0.58, 0.72, 0.9, 0.02);
            l.punto(0.78, 0.47, 0.035);
        }
        Iot => {
            // Dispositivo pequeño que emite señal desde una esquina.
            l.rect(0.09, 0.47, 0.53, 0.91, 0.08);
            l.punto(0.31, 0.69, 0.06);
            l.arco(0.53, 0.47, 0.2, 0.2, 280.0, 350.0);
            l.arco(0.53, 0.47, 0.37, 0.37, 280.0, 350.0);
        }
        IpCamera => {
            // Cámara domo: base en el techo, cúpula y lente.
            l.rect(0.12, 0.18, 0.88, 0.36, 0.05);
            l.arco(0.5, 0.36, 0.3, 0.42, 0.0, 180.0);
            l.circ(0.5, 0.53, 0.09);
        }
        Pos => {
            // Datáfono: pantalla, teclado y ranura de tarjeta.
            l.rect(0.25, 0.09, 0.75, 0.91, 0.07);
            l.rect_fino(0.36, 0.2, 0.64, 0.4, 0.02);
            for y in [0.53, 0.65] {
                for x in [0.39, 0.5, 0.61] {
                    l.punto(x, y, 0.035);
                }
            }
            l.linea(&[[0.4, 0.79], [0.6, 0.79]]);
        }

        // --------------------------- Servicios ---------------------------
        Dns => {
            // Árbol jerárquico de nombres: raíz y tres hijos.
            l.circ(0.5, 0.2, 0.1);
            l.linea(&[[0.5, 0.3], [0.5, 0.71]]);
            l.linea(&[[0.18, 0.71], [0.18, 0.5], [0.82, 0.5], [0.82, 0.71]]);
            for x in [0.18, 0.5, 0.82] {
                l.circ(x, 0.8, 0.09);
            }
        }
        Mail => {
            // Sobre.
            l.rect(0.09, 0.21, 0.91, 0.79, 0.06);
            l.linea(&[[0.12, 0.27], [0.5, 0.56], [0.88, 0.27]]);
        }
        Web => {
            // Ventana de navegador con barra y contenido.
            l.rect(0.09, 0.14, 0.91, 0.86, 0.07);
            l.linea(&[[0.09, 0.35], [0.91, 0.35]]);
            l.punto(0.21, 0.245, 0.032);
            l.punto(0.32, 0.245, 0.032);
            l.fina(&[[0.22, 0.52], [0.62, 0.52]]);
            l.fina(&[[0.22, 0.67], [0.46, 0.67]]);
        }
        Api => {
            // Llaves con puntos suspensivos: datos estructurados.
            for s in [-1.0_f32, 1.0] {
                let x = |d: f32| 0.5 + s * d;
                let mut p = curva([x(0.16), 0.13], [x(0.27), 0.13], [x(0.27), 0.25]);
                p.push([x(0.27), 0.4]);
                p.extend(curva([x(0.27), 0.4], [x(0.27), 0.5], [x(0.39), 0.5]));
                p.extend(curva([x(0.39), 0.5], [x(0.27), 0.5], [x(0.27), 0.6]));
                p.push([x(0.27), 0.75]);
                p.extend(curva([x(0.27), 0.75], [x(0.27), 0.87], [x(0.16), 0.87]));
                l.trazo(p, false, G);
            }
            for x in [0.39, 0.5, 0.61] {
                l.punto(x, 0.5, 0.038);
            }
        }
        App => {
            // Cuadrícula de cuatro módulos.
            for (x, y) in [(0.11, 0.11), (0.57, 0.11), (0.11, 0.57), (0.57, 0.57)] {
                l.rect(x, y, x + 0.32, y + 0.32, 0.07);
            }
        }
        Directory => {
            // Agenda con pestañas y una persona en la cubierta.
            l.rect(0.2, 0.09, 0.88, 0.91, 0.07);
            for y in [0.28, 0.5, 0.72] {
                l.linea(&[[0.1, y], [0.27, y]]);
            }
            l.circ_fino(0.57, 0.39, 0.09);
            l.trazo(arco_pts(0.57, 0.7, 0.17, 0.15, 180.0, 360.0), false, GF);
        }
        FileServer => {
            // Carpeta con una luz y una ranura de servidor.
            l.poli(&[[0.09, 0.2], [0.38, 0.2], [0.47, 0.31], [0.91, 0.31], [0.91, 0.82], [0.09, 0.82]]);
            l.punto(0.25, 0.65, 0.04);
            l.linea(&[[0.42, 0.65], [0.76, 0.65]]);
        }
        Monitoring => {
            // Ejes y una serie que sube.
            l.linea(&[[0.11, 0.11], [0.11, 0.89], [0.89, 0.89]]);
            l.linea(&[[0.25, 0.68], [0.43, 0.45], [0.58, 0.58], [0.85, 0.24]]);
        }
        Logs => {
            // Hoja con esquina doblada y renglones.
            l.poli(&[[0.19, 0.09], [0.61, 0.09], [0.81, 0.29], [0.81, 0.91], [0.19, 0.91]]);
            l.fina(&[[0.61, 0.09], [0.61, 0.29], [0.81, 0.29]]);
            l.linea(&[[0.33, 0.47], [0.67, 0.47]]);
            l.linea(&[[0.33, 0.61], [0.67, 0.61]]);
            l.linea(&[[0.33, 0.75], [0.54, 0.75]]);
        }
        Ntp => {
            // Reloj con marcas en las horas principales.
            l.circ(0.5, 0.5, 0.39);
            l.linea(&[[0.5, 0.27], [0.5, 0.5], [0.66, 0.6]]);
            for k in 0..4 {
                let a = 90.0 * k as f32;
                l.fina(&[en_elipse(0.5, 0.5, 0.3, 0.3, a), en_elipse(0.5, 0.5, 0.33, 0.33, a)]);
            }
        }
        Code => {
            // Ramas de un repositorio: tronco y una rama que se une.
            l.circ(0.27, 0.19, 0.1);
            l.circ(0.27, 0.81, 0.1);
            l.circ(0.73, 0.3, 0.1);
            l.linea(&[[0.27, 0.29], [0.27, 0.71]]);
            l.trazo(curva([0.73, 0.4], [0.73, 0.6], [0.27, 0.6]), false, G);
        }
        CiCd => {
            // Ciclo continuo (dos flechas en círculo) con «play» en el centro.
            l.arco(0.5, 0.5, 0.37, 0.37, 200.0, 335.0);
            l.flecha(en_elipse(0.5, 0.5, 0.37, 0.37, 335.0), 335.0 + 72.0, 0.12);
            l.arco(0.5, 0.5, 0.37, 0.37, 20.0, 155.0);
            l.flecha(en_elipse(0.5, 0.5, 0.37, 0.37, 155.0), 155.0 + 72.0, 0.12);
            l.relleno(&[[0.43, 0.38], [0.43, 0.62], [0.63, 0.5]]);
        }

        // --------------------------- Nube y CPD --------------------------
        PublicCloud => {
            // Nube con un globo: accesible desde Internet.
            l.nube(0.5, 0.5, 1.0);
            l.globo(0.5, 0.56, 0.13, 0.036);
        }
        PrivateCloud => {
            // Nube con candado: uso restringido.
            l.nube(0.5, 0.5, 1.0);
            l.candadito(0.5, 0.52);
        }
        Region => {
            // Chincheta de mapa.
            let mut p = vec![[0.5, 0.91]];
            p.extend(arco_pts(0.5, 0.39, 0.29, 0.29, 145.0, 395.0));
            l.trazo(p, true, G);
            l.circ(0.5, 0.39, 0.1);
        }
        Datacenter => {
            // Nave con equipo de climatización en el tejado y filas de racks.
            l.rect(0.1, 0.3, 0.9, 0.91, 0.04);
            l.linea(&[[0.26, 0.3], [0.26, 0.12], [0.48, 0.12], [0.48, 0.3]]);
            for y in [0.44, 0.58] {
                l.punto(0.24, y, 0.036);
                l.linea(&[[0.37, y], [0.77, y]]);
            }
            l.linea(&[[0.42, 0.91], [0.42, 0.73], [0.58, 0.73], [0.58, 0.91]]);
        }
        Office => {
            // Edificio de oficinas con ventanas y puerta.
            l.rect(0.23, 0.09, 0.77, 0.91, 0.04);
            for y in [0.2, 0.36, 0.52] {
                for x in [0.345, 0.555] {
                    l.rect_lleno(x, y, x + 0.1, y + 0.09, 0.015);
                }
            }
            l.linea(&[[0.43, 0.91], [0.43, 0.74], [0.57, 0.74], [0.57, 0.91]]);
        }
        CloudFunction => {
            // Nube con un rayo: código que se ejecuta bajo demanda.
            l.nube(0.5, 0.5, 1.0);
            l.rayo(0.5, 0.54);
        }
        Cdn => {
            // Una nube que reparte contenido a tres nodos cercanos al usuario.
            l.nube(0.5, 0.3, 0.62);
            l.linea(&[[0.36, 0.54], [0.24, 0.72]]);
            l.linea(&[[0.5, 0.54], [0.5, 0.72]]);
            l.linea(&[[0.64, 0.54], [0.76, 0.72]]);
            for x in [0.18, 0.5, 0.82] {
                l.circ(x, 0.82, 0.075);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Pruebas
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn catalogo_sin_repetidos() {
        let mut kinds = HashSet::new();
        let mut nombres = HashSet::new();
        for info in catalog() {
            assert!(kinds.insert(info.kind), "kind repetido: {:?}", info.kind);
            assert!(nombres.insert(info.name), "nombre repetido: {}", info.name);
            assert!(!info.name.trim().is_empty());
        }
    }

    /// Todos los valores del enum están en el catálogo. Se comprueba de dos
    /// formas: el nombre serializado de cada entrada es distinto, y el número
    /// de entradas coincide con el de variantes (el discriminante de la
    /// última variante + 1, ya que el enum no asigna valores a mano).
    #[test]
    fn todo_kind_esta_en_el_catalogo() {
        let ultimo = IconKind::Cdn as usize; // última variante de la tabla
        assert_eq!(catalog().len(), ultimo + 1);
        let discriminantes: HashSet<usize> = catalog().iter().map(|i| i.kind as usize).collect();
        assert_eq!(discriminantes, (0..=ultimo).collect());
        for obligatorio in [IconKind::Server, IconKind::Firewall, IconKind::Database] {
            assert!(catalog().iter().any(|i| i.kind == obligatorio));
        }
    }

    #[test]
    fn todo_icono_tiene_dibujo() {
        for info in catalog() {
            assert!(!prims(info.kind).is_empty(), "{:?} sin primitivas", info.kind);
        }
    }

    /// Caja que ocupa una primitiva contando el medio grosor del trazo.
    fn extension(p: &Prim) -> ([f32; 2], [f32; 2]) {
        let (pts, margen): (Vec<[f32; 2]>, f32) = match p {
            Prim::Path { pts, width, .. } => (pts.clone(), width / 2.0),
            Prim::Fill { pts } => (pts.clone(), 0.0),
            Prim::Circle { c, r, fill, width } => (
                vec![[c[0] - r, c[1] - r], [c[0] + r, c[1] + r]],
                if *fill { 0.0 } else { width / 2.0 },
            ),
            Prim::RoundRect { min, max, fill, width, .. } => {
                (vec![*min, *max], if *fill { 0.0 } else { width / 2.0 })
            }
        };
        assert!(!pts.is_empty());
        let mut lo = [f32::MAX; 2];
        let mut hi = [f32::MIN; 2];
        for q in pts {
            for k in 0..2 {
                assert!(q[k].is_finite());
                lo[k] = lo[k].min(q[k] - margen);
                hi[k] = hi[k].max(q[k] + margen);
            }
        }
        (lo, hi)
    }

    /// Nada se sale de la caja y, además, se respeta el margen de diseño
    /// (todo, grosor incluido, dentro de 0.06..0.94).
    #[test]
    fn todo_dentro_de_la_caja() {
        const EPS: f32 = 0.0015;
        for info in catalog() {
            for p in prims(info.kind) {
                let (lo, hi) = extension(&p);
                for k in 0..2 {
                    assert!(
                        lo[k] >= 0.06 - EPS && hi[k] <= 0.94 + EPS,
                        "{:?} se sale del margen: {:?}..{:?} ({:?})",
                        info.kind, lo, hi, p
                    );
                }
                if let Prim::Path { pts, .. } | Prim::Fill { pts } = &p {
                    assert!(pts.len() >= 2);
                }
                if let Prim::RoundRect { min, max, .. } = &p {
                    assert!(min[0] < max[0] && min[1] < max[1]);
                }
            }
        }
    }

    #[test]
    fn grupos_y_palabras_clave() {
        let grupos = groups();
        let unicos: HashSet<_> = grupos.iter().collect();
        assert_eq!(unicos.len(), grupos.len(), "grupo repetido");
        for info in catalog() {
            assert!(grupos.contains(&info.group), "grupo desconocido: {}", info.group);
            assert!(!info.keywords.is_empty(), "{:?} sin palabras clave", info.kind);
            assert!(info.keywords.iter().all(|k| !k.trim().is_empty()));
        }
        // Ningún grupo vacío.
        for g in grupos {
            assert!(catalog().iter().any(|i| i.group == g), "grupo vacío: {g}");
        }
    }

    /// El identificador se guarda en los documentos: debe ir y volver intacto.
    #[test]
    fn kind_ida_y_vuelta_json() {
        for info in catalog() {
            let s = serde_json::to_string(&info.kind).unwrap();
            let k: IconKind = serde_json::from_str(&s).unwrap();
            assert_eq!(k, info.kind);
        }
        assert_eq!(serde_json::to_string(&IconKind::Server).unwrap(), "\"Server\"");
    }

    /// Convierte un icono en SVG dentro del cuadrado de lado `lado` situado
    /// en `(x, y)`.
    fn svg_icono(kind: IconKind, x: f32, y: f32, lado: f32) -> String {
        use std::fmt::Write;
        let mut s = String::new();
        let px = |p: &[f32; 2]| format!("{:.2},{:.2}", x + p[0] * lado, y + p[1] * lado);
        for p in prims(kind) {
            match p {
                Prim::Path { pts, closed, width } => {
                    let lista: Vec<String> = pts.iter().map(px).collect();
                    let etiqueta = if closed { "polygon" } else { "polyline" };
                    writeln!(
                        s,
                        r##"<{etiqueta} points="{}" fill="none" stroke="#1f2937" stroke-width="{:.2}" stroke-linecap="round" stroke-linejoin="round"/>"##,
                        lista.join(" "),
                        width * lado
                    )
                    .unwrap();
                }
                Prim::Fill { pts } => {
                    let lista: Vec<String> = pts.iter().map(px).collect();
                    writeln!(s, r##"<polygon points="{}" fill="#1f2937"/>"##, lista.join(" ")).unwrap();
                }
                Prim::Circle { c, r, fill, width } => {
                    let estilo = if fill {
                        r##"fill="#1f2937""##.to_string()
                    } else {
                        format!(r##"fill="none" stroke="#1f2937" stroke-width="{:.2}""##, width * lado)
                    };
                    writeln!(
                        s,
                        r#"<circle cx="{:.2}" cy="{:.2}" r="{:.2}" {estilo}/>"#,
                        x + c[0] * lado,
                        y + c[1] * lado,
                        r * lado
                    )
                    .unwrap();
                }
                Prim::RoundRect { min, max, radius, fill, width } => {
                    let estilo = if fill {
                        r##"fill="#1f2937""##.to_string()
                    } else {
                        format!(r##"fill="none" stroke="#1f2937" stroke-width="{:.2}""##, width * lado)
                    };
                    writeln!(
                        s,
                        r#"<rect x="{:.2}" y="{:.2}" width="{:.2}" height="{:.2}" rx="{:.2}" {estilo}/>"#,
                        x + min[0] * lado,
                        y + min[1] * lado,
                        (max[0] - min[0]) * lado,
                        (max[1] - min[1]) * lado,
                        radius * lado
                    )
                    .unwrap();
                }
            }
        }
        s
    }

    /// Galería para revisar los iconos a ojo. No se ejecuta en las pruebas
    /// normales; se lanza así:
    ///
    /// `ICON_GALLERY=/tmp/x.svg cargo test -p pizarra icon_gallery -- --ignored`
    ///
    /// Cada icono aparece en grande (96 px) y en pequeño (32 px), que es el
    /// tamaño al que tiene que seguir entendiéndose.
    #[test]
    #[ignore]
    fn icon_gallery() {
        use std::fmt::Write;
        let ruta = std::env::var("ICON_GALLERY").expect("define ICON_GALLERY con la ruta del SVG");
        const COLS: usize = 10;
        const CW: f32 = 180.0; // ancho de celda
        const CH: f32 = 150.0; // alto de celda
        const TIT: f32 = 46.0; // alto del título de grupo
        let ancho = COLS as f32 * CW + 40.0;

        let mut cuerpo = String::new();
        let mut y = 20.0;
        for g in groups() {
            let del_grupo: Vec<&IconInfo> = catalog().iter().filter(|i| i.group == g).collect();
            writeln!(
                cuerpo,
                r##"<text x="20" y="{:.0}" font-family="Helvetica, Arial, sans-serif" font-size="20" font-weight="bold" fill="#111827">{} ({})</text>"##,
                y + 28.0,
                g,
                del_grupo.len()
            )
            .unwrap();
            y += TIT;
            for (i, info) in del_grupo.iter().enumerate() {
                let cx = 20.0 + (i % COLS) as f32 * CW;
                let cy = y + (i / COLS) as f32 * CH;
                writeln!(
                    cuerpo,
                    r##"<rect x="{:.0}" y="{:.0}" width="96" height="96" fill="#f3f4f6"/><rect x="{:.0}" y="{:.0}" width="32" height="32" fill="#f3f4f6"/>"##,
                    cx + 8.0,
                    cy + 4.0,
                    cx + 118.0,
                    cy + 36.0
                )
                .unwrap();
                cuerpo.push_str(&svg_icono(info.kind, cx + 8.0, cy + 4.0, 96.0));
                cuerpo.push_str(&svg_icono(info.kind, cx + 118.0, cy + 36.0, 32.0));
                writeln!(
                    cuerpo,
                    r##"<text x="{:.0}" y="{:.0}" font-family="Helvetica, Arial, sans-serif" font-size="12" fill="#374151">{}</text>"##,
                    cx + 8.0,
                    cy + 118.0,
                    info.name
                )
                .unwrap();
            }
            y += del_grupo.len().div_ceil(COLS) as f32 * CH + 6.0;
        }
        // Lienzo cuadrado: el visor rápido de macOS (`qlmanage -t`) recorta
        // las miniaturas a un cuadrado, y así no se pierde nada.
        let ancho = ancho.max(y);
        let y = ancho;
        let svg = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{ancho:.0}\" height=\"{y:.0}\" viewBox=\"0 0 {ancho:.0} {y:.0}\">\n<rect width=\"100%\" height=\"100%\" fill=\"white\"/>\n{cuerpo}</svg>\n"
        );
        std::fs::write(&ruta, svg).expect("no se pudo escribir la galería");
    }
}
