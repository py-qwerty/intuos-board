//! Encontrar y abrir la tableta (Wacom Intuos PT S, USB `056A:0302`) en
//! cualquier sistema. Lo comparten el lápiz (`pen.rs`) y el táctil (`touch.rs`).
//!
//! ¿Por qué hace falta un módulo para esto? Porque cada sistema enseña la
//! tableta de forma distinta:
//!
//! - **macOS**: una entrada por *interfaz USB* (0 = lápiz, 1 = táctil,
//!   2 = ratón). Basta con buscar el número de interfaz.
//!
//! - **Windows**: una entrada por *colección de primer nivel* del descriptor
//!   HID (las que en el Administrador de dispositivos acaban en `&Col01`,
//!   `&Col02`…). Una misma interfaz puede traer varias: por ejemplo «ratón» y
//!   «digitalizador». Además Windows se queda para él las de ratón y teclado:
//!   se pueden abrir, pero no leer. Hay que elegir la colección correcta
//!   mirando también su *uso* (`usage_page`/`usage`), y si hay varias
//!   candidatas, escuchar todas hasta ver por cuál llegan los datos.
//!
//! La decisión («de esta lista, ¿cuáles abro y en qué orden?») es una función
//! pura, [`plan`], que no toca el hardware: así se prueba en cualquier
//! ordenador, también las reglas de Windows desde un Mac.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};


pub const WACOM_VID: u16 = 0x056A;
pub const INTUOS_PT_S_PID: u16 = 0x0302;

/// Feature report que pasa el lápiz a "modo Wacom" (coordenadas absolutas y
/// presión; deja de comportarse como un ratón). Ver docs/protocolo.md.
const WACOM_MODE: [u8; 2] = [0x02, 0x02];

/// Mientras hay varias candidatas abiertas, cuánto se espera en cada una
/// antes de mirar la siguiente (milisegundos).
const POLL_MS: i32 = 4;

/// Qué parte de la tableta se quiere abrir.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Pen,
    Touch,
}

impl Role {
    /// Interfaz USB en la que vive.
    fn interface(self) -> i32 {
        match self {
            Role::Pen => 0,
            Role::Touch => 1,
        }
    }

    /// Página de uso propia de Wacom por la que manda sus paquetes
    /// (medido en macOS; el descriptor HID es el mismo en Windows).
    fn usage_page(self) -> u16 {
        match self {
            Role::Pen => 0xFF0D,
            Role::Touch => 0xFF00,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Role::Pen => "lápiz",
            Role::Touch => "táctil",
        }
    }
}

/// Una entrada de la lista de dispositivos HID, reducida a lo que importa.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Collection {
    /// Interfaz USB (−1 si el sistema no lo sabe).
    pub interface: i32,
    pub usage_page: u16,
    pub usage: u16,
    /// Ruta con la que el sistema identifica la entrada.
    pub path: String,
}

impl Collection {
    /// Texto corto para el panel de debug: `if0 ff0d:0001 col02`.
    pub fn label(&self) -> String {
        let col = short_path(&self.path).map(|c| format!(" {c}")).unwrap_or_default();
        format!("if{} {:04x}:{:04x}{col}", self.interface, self.usage_page, self.usage)
    }
}

/// De una ruta de Windows (`\\?\hid#vid_056a&pid_0302&mi_00&col02#…`) saca
/// `col02`. En macOS las rutas no llevan colección: devuelve `None`.
fn short_path(path: &str) -> Option<String> {
    let lower = path.to_ascii_lowercase();
    let at = lower.find("&col")? + 1;
    let col: String = lower[at..].chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
    (col.len() > 3).then_some(col)
}

/// Qué entradas abrir (índices de la lista que recibió [`plan`]).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Plan {
    /// Para leer paquetes, de la más probable a la menos.
    pub read: Vec<usize>,
    /// Para pedir el modo Wacom, en orden (solo el lápiz). Incluye las de
    /// `read` y, al final, las que el sistema no deja leer.
    pub feature: Vec<usize>,
}

/// ¿Colección que Windows abre en exclusiva (ratón o teclado genéricos)?
/// Se puede abrir "sin permisos" para mandarle un feature report, pero leer
/// de ella da error.
fn os_owned(c: &Collection) -> bool {
    c.usage_page == 0x01 && matches!(c.usage, 0x02 | 0x06)
}

/// Decide qué entradas abrir para `role`. `windows` activa las reglas de
/// Windows (es un parámetro, y no un `cfg`, para poder probarlas en cualquier
/// sistema; la app pasa `cfg!(windows)`).
pub fn plan(role: Role, list: &[Collection], windows: bool) -> Plan {
    // 1) Sin repetidos: macOS puede listar la misma ruta varias veces (una
    //    por cada uso que declara el dispositivo). Se abre una sola vez.
    let mut seen = HashSet::new();
    let unique: Vec<usize> = (0..list.len()).filter(|&i| list[i].path.is_empty() || seen.insert(list[i].path.as_str())).collect();

    // 2) Las de la interfaz USB que toca. Si el sistema no supo decir la
    //    interfaz de ninguna (−1), se reconoce por la página de uso de Wacom.
    let mut mine: Vec<usize> = unique.iter().copied().filter(|&i| list[i].interface == role.interface()).collect();
    if mine.is_empty() {
        mine = unique.iter().copied().filter(|&i| list[i].interface < 0 && list[i].usage_page == role.usage_page()).collect();
    }

    // 3) Orden de preferencia para leer: la página propia de Wacom que se
    //    espera, otra página de fabricante (0xFF00 en adelante), un
    //    digitalizador estándar (0x0D) y, por último, cualquier otra.
    let rank = |c: &Collection| {
        if c.usage_page == role.usage_page() {
            0
        } else if c.usage_page >= 0xFF00 {
            1
        } else if c.usage_page == 0x0D {
            2
        } else {
            3
        }
    };
    let blocked = |c: &Collection| windows && os_owned(c);
    let mut read: Vec<usize> = mine.iter().copied().filter(|&i| !blocked(&list[i])).collect();
    // `sort_by_key` es estable: a igual preferencia se respeta el orden del sistema.
    read.sort_by_key(|&i| rank(&list[i]));

    // 4) El cambio de modo solo lo necesita el lápiz. En Windows un feature
    //    report solo lo acepta la colección que lo declara, y no se sabe cuál
    //    es sin probar: se intenta en todas, también en la del ratón.
    let mut feature = Vec::new();
    if role == Role::Pen {
        feature.extend(read.iter().copied());
        feature.extend(mine.iter().copied().filter(|&i| blocked(&list[i])));
    }
    Plan { read, feature }
}

/// Lo que los hilos lectores cuentan a la interfaz: si algo va mal (para el
/// aviso de abajo a la izquierda) y qué se encontró (para el panel de debug).
#[derive(Default)]
pub struct Diag {
    inner: Mutex<DiagState>,
}

#[derive(Default)]
struct DiagState {
    problem: Option<String>,
    log: Vec<String>,
    /// Último error al leer. Se conserva entre reintentos: si la tableta se
    /// abre pero leer falla, cada reintento borraría la pista.
    read_error: Option<String>,
}

impl Diag {
    /// Problema actual, en una frase corta. `None` si todo va bien o si
    /// sencillamente la tableta no está enchufada.
    pub fn problem(&self) -> Option<String> {
        self.inner.lock().ok().and_then(|g| g.problem.clone())
    }

    /// Qué colecciones se vieron y qué pasó al abrirlas.
    pub fn log(&self) -> Vec<String> {
        self.inner.lock().map(|g| g.log.clone()).unwrap_or_default()
    }

    pub fn clear_problem(&self) {
        if let Ok(mut g) = self.inner.lock() {
            g.problem = None;
            g.read_error = None;
        }
    }

    fn report(&self, problem: Option<String>, mut log: Vec<String>) {
        if let Ok(mut g) = self.inner.lock() {
            if let Some(e) = &g.read_error {
                log.push(format!("última lectura fallida: {e}"));
            }
            g.problem = problem;
            g.log = log;
        }
    }

    fn push(&self, line: String) {
        if let Ok(mut g) = self.inner.lock() {
            g.log.push(line);
        }
    }

    fn read_failed(&self, line: String) {
        if let Ok(mut g) = self.inner.lock() {
            g.read_error = Some(line);
        }
    }
}

/// Tras un intento fallido de abrir la tableta, cuánto se espera para el
/// siguiente. Corto, porque al recuperar el foco puede que el controlador
/// (intuos-mac-driver) aún no la haya soltado del todo.
pub const RETRY: Duration = Duration::from_millis(500);

/// ¿Tiene el foco la ventana de Pizarra? Lo apunta la interfaz al empezar
/// cada frame ([`set_focus`]); al ganar o perder el foco, egui siempre pinta
/// un frame, así que el valor no se queda viejo.
///
/// Antes los hilos lectores se lo preguntaban a egui (`ctx.input`) antes de
/// cada paquete. Eso bloquea el contexto de egui: si la interfaz lo tenía
/// ocupado, la lectura siguiente se retrasaba y la hora del paquete salía
/// desplazada (y con ella la velocidad del filtro y la predicción).
static FOCUSED: AtomicBool = AtomicBool::new(false);

/// La interfaz dice si la ventana tiene el foco (una vez por frame).
pub fn set_focus(focused: bool) {
    FOCUSED.store(focused, Ordering::Relaxed);
}

/// Solo con el foco se queda Pizarra con la tableta: con el foco en otra app
/// la suelta, para que el controlador la recupere y la tableta siga
/// funcionando como siempre en el resto del sistema. Se puede preguntar
/// desde cualquier hilo y no bloquea nada.
pub fn has_focus() -> bool {
    FOCUSED.load(Ordering::Relaxed)
}

/// Espera, sin tocar la tableta, a que la ventana tenga el foco.
pub fn wait_for_focus() {
    while !has_focus() {
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Pista para el usuario cuando la tableta está pero no se deja abrir.
/// `cfg!(…)` es una constante `true`/`false` según el sistema para el que se
/// compila: el `if` desaparece al compilar, pero el compilador revisa las
/// tres ramas en todos los sistemas (no se "pudren" sin que nadie lo vea).
pub fn hint() -> &'static str {
    if cfg!(windows) {
        " (cierra el driver oficial de Wacom)"
    } else if cfg!(target_os = "macos") {
        " (revisa el permiso de Monitorización de entrada)"
    } else {
        ""
    }
}

/// Las colecciones abiertas de un `Role`. Normalmente una; en Windows puede
/// haber varias hasta que se ve por cuál llegan los datos.
pub struct Port {
    devs: Vec<(hidapi::HidDevice, String)>,
    diag: Arc<Diag>,
}

impl Port {
    /// Lee un paquete (0 = no llegó nada en `timeout_ms`). `accept` dice si
    /// un paquete es de los que se esperan: la primera colección que entrega
    /// uno así se queda como única y las demás se cierran.
    pub fn read(&mut self, buf: &mut [u8], timeout_ms: i32, accept: impl Fn(&[u8]) -> bool) -> hidapi::HidResult<usize> {
        if self.devs.len() == 1 {
            let (dev, label) = &self.devs[0];
            return dev.read_timeout(buf, timeout_ms).inspect_err(|e| self.diag.read_failed(format!("{label} ({e})")));
        }
        let deadline = Instant::now() + Duration::from_millis(timeout_ms.max(0) as u64);
        loop {
            let mut i = 0;
            while i < self.devs.len() {
                match self.devs[i].0.read_timeout(buf, POLL_MS) {
                    Ok(0) => i += 1,
                    Ok(n) => {
                        if accept(&buf[..n]) {
                            let chosen = self.devs.swap_remove(i);
                            self.diag.push(format!("{} → por aquí llegan los datos", chosen.1));
                            self.devs = vec![chosen];
                        }
                        return Ok(n);
                    }
                    Err(e) => {
                        // Esta no se deja leer: se descarta y se sigue con el resto.
                        let (_, label) = self.devs.remove(i);
                        self.diag.push(format!("{label} → no se puede leer ({e})"));
                        self.diag.read_failed(format!("{label} ({e})"));
                        if self.devs.is_empty() {
                            return Err(e);
                        }
                    }
                }
            }
            if self.devs.len() == 1 || Instant::now() >= deadline {
                return Ok(0);
            }
        }
    }
}

/// Busca la tableta y abre lo necesario para `role`. Si es el lápiz, pide
/// además el modo Wacom. Nunca hace `panic`: si algo falla lo deja escrito en
/// `diag` y devuelve `None` (el hilo lector lo reintenta al rato).
pub fn open(role: Role, diag: &Arc<Diag>) -> Option<Port> {
    let api = match hidapi::HidApi::new() {
        Ok(api) => api,
        Err(e) => {
            diag.report(Some("no se pudo acceder a los dispositivos USB".into()), vec![format!("{}: hidapi no arranca ({e})", role.name())]);
            return None;
        }
    };
    let infos: Vec<&hidapi::DeviceInfo> = api.device_list().filter(|d| d.vendor_id() == WACOM_VID && d.product_id() == INTUOS_PT_S_PID).collect();
    if infos.is_empty() {
        // No es un fallo: la tableta no está enchufada.
        diag.report(None, vec![format!("{}: tableta no encontrada (USB 056a:0302)", role.name())]);
        return None;
    }
    let list: Vec<Collection> = infos
        .iter()
        .map(|d| Collection { interface: d.interface_number(), usage_page: d.usage_page(), usage: d.usage(), path: d.path().to_string_lossy().into_owned() })
        .collect();
    let plan = plan(role, &list, cfg!(windows));
    let mut log = vec![format!("{}: {} entradas HID, {} candidatas (interfaz {})", role.name(), list.len(), plan.read.len(), role.interface())];

    // Primero las que se leen; después las que solo sirven para el cambio de modo.
    let mut order = plan.read.clone();
    order.extend(plan.feature.iter().copied().filter(|i| !plan.read.contains(i)));

    let mut devs = Vec::new();
    let mut mode_ok = plan.feature.is_empty();
    for i in order {
        let label = list[i].label();
        match infos[i].open_device(&api) {
            Ok(dev) => {
                let mut note = String::from("abierta");
                if !mode_ok && plan.feature.contains(&i) {
                    match dev.send_feature_report(&WACOM_MODE) {
                        Ok(()) => {
                            mode_ok = true;
                            note.push_str(" · modo Wacom activado");
                        }
                        Err(e) => note.push_str(&format!(" · no acepta el cambio de modo ({e})")),
                    }
                }
                log.push(format!("{label} → {note}"));
                if plan.read.contains(&i) {
                    devs.push((dev, label));
                }
            }
            Err(e) => log.push(format!("{label} → no se abre ({e})")),
        }
    }

    if devs.is_empty() {
        let problem = if plan.read.is_empty() { "la tableta no muestra la interfaz esperada" } else { "no se pudo abrir" };
        diag.report(Some(problem.into()), log);
        return None;
    }
    // Abierta pero sin modo Wacom: se sigue leyendo (quizá ya estaba en ese
    // modo), y el aviso desaparece en cuanto llegue el primer paquete.
    let problem = (!mode_ok).then(|| "no se pudo activar el modo Wacom".to_owned());
    diag.report(problem, log);
    Some(Port { devs, diag: diag.clone() })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(interface: i32, usage_page: u16, usage: u16, path: &str) -> Collection {
        Collection { interface, usage_page, usage, path: path.into() }
    }

    /// macOS: una entrada por interfaz. Se abre la de siempre y nada más.
    #[test]
    fn macos_picks_by_interface() {
        let list = [c(0, 0xFF0D, 0x01, "DevSrvsID:1"), c(1, 0xFF00, 0x01, "DevSrvsID:2"), c(2, 0x01, 0x02, "DevSrvsID:3")];
        assert_eq!(plan(Role::Pen, &list, false), Plan { read: vec![0], feature: vec![0] });
        assert_eq!(plan(Role::Touch, &list, false), Plan { read: vec![1], feature: vec![] });
    }

    /// macOS puede repetir la misma ruta con usos distintos: no se abre dos veces.
    #[test]
    fn repeated_paths_open_once() {
        let list = [c(0, 0x01, 0x02, "DevSrvsID:1"), c(0, 0xFF0D, 0x01, "DevSrvsID:1"), c(1, 0xFF00, 0x01, "DevSrvsID:2")];
        // En macOS el ratón no está vetado: se abre la ruta tal cual, como antes.
        assert_eq!(plan(Role::Pen, &list, false), Plan { read: vec![0], feature: vec![0] });
    }

    /// Windows: la interfaz 0 trae ratón + digitalizador de Wacom. Se lee del
    /// de Wacom; el ratón (que Windows no deja leer) queda solo para intentar
    /// el cambio de modo, y el último.
    #[test]
    fn windows_skips_the_mouse_collection_for_reading() {
        let list = [
            c(0, 0x01, 0x02, r"\\?\hid#vid_056a&pid_0302&mi_00&col01#8&1#{4d1e}"),
            c(0, 0xFF0D, 0x01, r"\\?\hid#vid_056a&pid_0302&mi_00&col02#8&1#{4d1e}"),
            c(1, 0x01, 0x02, r"\\?\hid#vid_056a&pid_0302&mi_01&col01#8&2#{4d1e}"),
            c(1, 0xFF00, 0x01, r"\\?\hid#vid_056a&pid_0302&mi_01&col02#8&2#{4d1e}"),
        ];
        assert_eq!(plan(Role::Pen, &list, true), Plan { read: vec![1], feature: vec![1, 0] });
        assert_eq!(plan(Role::Touch, &list, true), Plan { read: vec![3], feature: vec![] });
    }

    /// Varias candidatas: primero la página de Wacom esperada, luego otras de
    /// fabricante, luego el digitalizador estándar.
    #[test]
    fn windows_orders_candidates_by_usage() {
        let list = [
            c(0, 0x0D, 0x02, "a&col01"),
            c(0, 0xFF00, 0x0A, "a&col02"),
            c(0, 0xFF0D, 0x01, "a&col03"),
            c(0, 0x01, 0x06, "a&col04"),
        ];
        let p = plan(Role::Pen, &list, true);
        assert_eq!(p.read, [2, 1, 0]);
        assert_eq!(p.feature, [2, 1, 0, 3]);
    }

    /// Si el sistema no sabe la interfaz (−1), vale la página de uso de Wacom.
    #[test]
    fn falls_back_to_usage_page_without_interface() {
        let list = [c(-1, 0x01, 0x02, "x1"), c(-1, 0xFF0D, 0x01, "x2"), c(-1, 0xFF00, 0x01, "x3")];
        assert_eq!(plan(Role::Pen, &list, true).read, [1]);
        assert_eq!(plan(Role::Touch, &list, true).read, [2]);
    }

    /// Sin tableta, o con una que no trae esa interfaz, no hay nada que abrir.
    #[test]
    fn nothing_to_open() {
        assert_eq!(plan(Role::Pen, &[], true), Plan::default());
        // Solo el ratón de la interfaz 0: en Windows no se puede leer.
        let list = [c(0, 0x01, 0x02, "a&col01")];
        assert_eq!(plan(Role::Pen, &list, true), Plan { read: vec![], feature: vec![0] });
        assert_eq!(plan(Role::Touch, &list, true), Plan::default());
    }

    #[test]
    fn labels_show_the_windows_collection() {
        let win = c(0, 0xFF0D, 0x01, r"\\?\HID#VID_056A&PID_0302&MI_00&Col02#8&1a2b&0&0001#{4d1e55b2}");
        assert_eq!(win.label(), "if0 ff0d:0001 col02");
        assert_eq!(c(1, 0xFF00, 0x01, "DevSrvsID:4294969885").label(), "if1 ff00:0001");
    }
}
