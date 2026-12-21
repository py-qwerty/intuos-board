//! Mover la flecha del sistema y hacer clic, para la opción «un dedo = ratón»
//! (ver `touch::TouchPad::one_finger_mouse`).
//!
//! - Windows: `SetCursorPos` (Windows la mantiene dentro de las pantallas y
//!   manda los mensajes de movimiento) y `SendInput` para el clic.
//! - macOS: eventos de Quartz (`CGEventPost`). Hace falta el permiso de
//!   Accesibilidad para Pizarra, como para cualquier app que mueve el ratón.
//!   Sin probar en un Mac: escrito desde Windows.

/// Convierte el movimiento del dedo en movimiento de la flecha, con una
/// aceleración sencilla (despacio = preciso, rápido = cruza la pantalla), y
/// guarda los decimales para no perder movimiento.
#[derive(Default)]
pub struct FingerMouse {
    rest: (f64, f64),
}

impl FingerMouse {
    /// `d`: desplazamiento del dedo en puntos (el `cursor` del gesto).
    /// `dt`: segundos desde el frame anterior. `scale`: píxeles reales por
    /// punto (en Windows la flecha va en píxeles; en macOS, en puntos).
    pub fn feed(&mut self, d: eframe::egui::Vec2, dt: f32, scale: f32) {
        if d == eframe::egui::Vec2::ZERO {
            return;
        }
        let speed = d.length() / dt.max(0.001); // puntos por segundo
        let gain = (0.35 + speed / 3000.0).clamp(0.35, 1.6);
        let (x, y) = (self.rest.0 + (d.x * gain * scale) as f64, self.rest.1 + (d.y * gain * scale) as f64);
        let (ix, iy) = (x.trunc(), y.trunc());
        self.rest = (x - ix, y - iy);
        if ix != 0.0 || iy != 0.0 {
            move_by(ix as i32, iy as i32);
        }
    }
}

/// Clic izquierdo donde esté la flecha.
pub fn click() {
    imp::click();
}

fn move_by(dx: i32, dy: i32) {
    imp::move_by(dx, dy);
}

#[cfg(windows)]
mod imp {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::Input::KeyboardAndMouse::{INPUT, INPUT_0, INPUT_MOUSE, MOUSE_EVENT_FLAGS, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEINPUT, SendInput};
    use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, SetCursorPos};

    pub fn move_by(dx: i32, dy: i32) {
        let mut p = POINT::default();
        // SAFETY: llamadas sin punteros salvo `p`, que vive aquí.
        unsafe {
            if GetCursorPos(&mut p).is_ok() {
                let _ = SetCursorPos(p.x + dx, p.y + dy);
            }
        }
    }

    pub fn click() {
        let ev = |flags: MOUSE_EVENT_FLAGS| INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi: MOUSEINPUT { dwFlags: flags, ..Default::default() } } };
        let inputs = [ev(MOUSEEVENTF_LEFTDOWN), ev(MOUSEEVENTF_LEFTUP)];
        // SAFETY: `inputs` es un array válido de INPUT con su tamaño correcto.
        unsafe {
            SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
        }
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use std::ffi::c_void;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGPoint {
        x: f64,
        y: f64,
    }

    const MOUSE_MOVED: u32 = 5; // kCGEventMouseMoved
    const LEFT_DOWN: u32 = 1; // kCGEventLeftMouseDown
    const LEFT_UP: u32 = 2; // kCGEventLeftMouseUp
    const LEFT_BUTTON: u32 = 0; // kCGMouseButtonLeft
    const HID_TAP: u32 = 0; // kCGHIDEventTap

    #[link(name = "ApplicationServices", kind = "framework")]
    unsafe extern "C" {
        fn CGEventCreate(source: *const c_void) -> *mut c_void;
        fn CGEventGetLocation(event: *mut c_void) -> CGPoint;
        fn CGEventCreateMouseEvent(source: *const c_void, kind: u32, at: CGPoint, button: u32) -> *mut c_void;
        fn CGEventPost(tap: u32, event: *mut c_void);
        fn CFRelease(cf: *const c_void);
    }

    fn location() -> Option<CGPoint> {
        // SAFETY: se crea un evento vacío solo para leer dónde está la flecha.
        unsafe {
            let e = CGEventCreate(std::ptr::null());
            if e.is_null() {
                return None;
            }
            let p = CGEventGetLocation(e);
            CFRelease(e);
            Some(p)
        }
    }

    fn post(kind: u32, at: CGPoint) {
        // SAFETY: el evento se crea, se manda y se libera aquí mismo.
        unsafe {
            let e = CGEventCreateMouseEvent(std::ptr::null(), kind, at, LEFT_BUTTON);
            if !e.is_null() {
                CGEventPost(HID_TAP, e);
                CFRelease(e);
            }
        }
    }

    pub fn move_by(dx: i32, dy: i32) {
        if let Some(p) = location() {
            // El sistema mantiene la flecha dentro de las pantallas.
            post(MOUSE_MOVED, CGPoint { x: p.x + dx as f64, y: p.y + dy as f64 });
        }
    }

    pub fn click() {
        if let Some(p) = location() {
            post(LEFT_DOWN, p);
            post(LEFT_UP, p);
        }
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod imp {
    pub fn move_by(_dx: i32, _dy: i32) {}
    pub fn click() {}
}
