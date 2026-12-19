//! Paso previo a compilar: en Windows mete el icono (assets/icono.ico) dentro
//! del .exe, que es de donde lo saca el Explorador de archivos y el acceso
//! directo. En macOS no hace nada: allí el icono va en el .app
//! (lo pone scripts/bundle-pizarra.sh).
fn main() {
    println!("cargo:rerun-if-changed=assets/icono.ico");
    // `cfg!(windows)` aquí diría dónde se COMPILA el build.rs; lo que importa
    // es para qué sistema es el programa, y eso viene en esta variable.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icono.ico");
        res.set("ProductName", "Pizarra");
        res.set("FileDescription", "Pizarra");
        if let Err(e) = res.compile() {
            // Sin icono el programa funciona igual: se avisa y se sigue.
            println!("cargo:warning=No se pudo poner el icono al .exe: {e}");
        }
    }
}
