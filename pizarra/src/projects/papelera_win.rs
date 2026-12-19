//! Papelera de reciclaje de Windows (este archivo solo se compila en Windows).
//!
//! En macOS la Papelera es una carpeta normal (`~/.Trash`) y basta con mover
//! el archivo. En Windows no: cada disco tiene la suya, oculta, con un índice
//! propio. Lo correcto es pedírselo al sistema, igual que hace el Explorador,
//! con la función `SHFileOperationW` ("operación de archivos del shell").

use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use windows::Win32::UI::Shell::{FO_DELETE, FOF_ALLOWUNDO, FOF_NO_UI, FOF_WANTNUKEWARNING, SHFILEOPSTRUCTW, SHFileOperationW};
use windows::core::PCWSTR;

/// Manda `path` (archivo o carpeta) a la Papelera de reciclaje.
pub fn send(path: &Path) -> Result<(), String> {
    // Con una ruta relativa Windows borraría de verdad en vez de reciclar.
    let abs = std::path::absolute(path).map_err(|e| e.to_string())?;
    // Windows quiere el texto en UTF-16 y la lista de rutas acabada con DOS
    // ceros (uno cierra la ruta y otro la lista).
    let mut from: Vec<u16> = abs.as_os_str().encode_wide().collect();
    if from.contains(&0) {
        return Err("ruta no válida".into());
    }
    from.extend([0, 0]);

    // - FOF_ALLOWUNDO: "que se pueda deshacer" = a la Papelera, no borrar.
    // - FOF_NO_UI: sin ventanas de progreso, de confirmación ni de error.
    // - FOF_WANTNUKEWARNING: si no cabe en la Papelera y se fuera a borrar
    //   para siempre, que Windows pregunte en vez de hacerlo en silencio.
    let flags = FOF_ALLOWUNDO.0 | FOF_NO_UI.0 | FOF_WANTNUKEWARNING.0;
    let mut op = SHFILEOPSTRUCTW { wFunc: FO_DELETE, pFrom: PCWSTR(from.as_ptr()), fFlags: flags as u16, ..Default::default() };
    // SAFETY: `op` apunta a `from`, que sigue vivo durante toda la llamada y
    // termina en doble cero como exige la función.
    let code = unsafe { SHFileOperationW(&mut op) };
    if code != 0 {
        return Err(format!("Windows no pudo moverlo a la Papelera (código {code:#x})"));
    }
    if op.fAnyOperationsAborted.as_bool() || abs.exists() {
        return Err("no se movió a la Papelera".into());
    }
    Ok(())
}
