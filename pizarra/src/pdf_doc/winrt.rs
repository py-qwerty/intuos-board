//! Dibujo de páginas de PDF en Windows (este archivo solo se compila allí).
//!
//! Windows 10 y 11 traen su propio motor de PDF —el que usa Edge— y lo
//! ofrecen a los programas con la API `Windows.Data.Pdf`. Es el equivalente a
//! Quartz en macOS: no hay que repartir ninguna biblioteca (.dll) con la app.
//!
//! Tres diferencias con Quartz que explican el código:
//!
//! - **Es asíncrona.** Cada operación devuelve "una tarea en marcha"; aquí se
//!   espera a que termine con `.join()`, porque ya estamos en un hilo de
//!   trabajo y no pasa nada por esperar.
//! - **Trabaja con "streams"**, no con bytes sueltos: el PDF se copia a un
//!   stream en memoria para abrirlo, y la página dibujada vuelve en otro.
//! - **No entrega píxeles, sino una imagen PNG** ya codificada, que se
//!   descodifica con la crate `image` (la misma que abre las imágenes pegadas).
//!
//! Unidades: Windows mide las páginas en DIP (1/96 de pulgada); el resto del
//! módulo habla en puntos PDF (1/72). `DIP_PER_PT` convierte entre ambas.

use windows::Data::Pdf::{PdfDocument, PdfPageRenderOptions};
use windows::Foundation::Rect;
use windows::Storage::Streams::{DataReader, DataWriter, InMemoryRandomAccessStream};
use windows::core::HSTRING;

const DIP_PER_PT: f64 = 96.0 / 72.0;
/// Código con el que Windows dice "la contraseña no vale" (ERROR_WRONG_PASSWORD).
const WRONG_PASSWORD: u32 = 0x8007_052B;

pub struct Renderer {
    doc: PdfDocument,
    /// El documento puede seguir leyendo del stream mientras dibuja: se
    /// guarda para que viva lo mismo que él.
    _stream: InMemoryRandomAccessStream,
}

impl Renderer {
    pub fn open(bytes: &[u8]) -> Result<Self, String> {
        // Los streams de Windows cuentan los bytes con 32 bits.
        if u32::try_from(bytes.len()).is_err() {
            return Err("el PDF es demasiado grande".into());
        }
        // Si esto falla no es culpa del PDF: a este Windows le falta el motor.
        let stream = memory_stream(bytes).map_err(|e| format!("Abrir PDF no está disponible en este Windows ({})", e.message()))?;
        let doc = match PdfDocument::LoadFromStreamAsync(&stream).and_then(|op| op.join()) {
            Ok(doc) => doc,
            // Muchos PDF "protegidos" solo limitan imprimir o copiar y se
            // abren con la contraseña vacía (igual que se hace en macOS).
            Err(e) if e.code().0 as u32 == WRONG_PASSWORD => PdfDocument::LoadFromStreamWithPasswordAsync(&stream, &HSTRING::new())
                .and_then(|op| op.join())
                .map_err(|_| "el PDF está protegido con contraseña".to_owned())?,
            Err(_) => return Err("el archivo no es un PDF válido".into()),
        };
        Ok(Self { doc, _stream: stream })
    }

    pub fn page_count(&self) -> usize {
        self.doc.PageCount().unwrap_or(0) as usize
    }

    /// Tamaño de la página tal como se ve (recorte y giro aplicados), en puntos PDF.
    pub fn page_size_pt(&self, index: usize) -> Option<[f32; 2]> {
        let size = self.doc.GetPage(u32::try_from(index).ok()?).ok()?.Size().ok()?;
        let (w, h) = (size.Width as f64 / DIP_PER_PT, size.Height as f64 / DIP_PER_PT);
        (w > 0.0 && h > 0.0).then_some([w as f32, h as f32])
    }

    /// Dibuja el trozo (x, y, w, h) —en píxeles, con el origen arriba a la
    /// izquierda— de la página ampliada a `scale` píxeles por punto.
    /// Devuelve RGBA opaco, fila superior primero.
    pub fn render(&self, index: usize, scale: f64, x: u32, y: u32, w: u32, h: u32) -> Option<Vec<u8>> {
        if w == 0 || h == 0 || !(scale > 0.0) {
            return None;
        }
        let png = self.render_png(index, scale, x, y, w, h).ok()?;
        let mut img = image::load_from_memory(&png).ok()?.into_rgba8();
        // Windows redondea a su manera: si la imagen no mide justo lo pedido
        // se ajusta, porque el resto de la app cuenta con w × h exactos.
        if img.dimensions() != (w, h) {
            img = image::imageops::resize(&img, w, h, image::imageops::FilterType::Triangle);
        }
        let mut rgba = img.into_raw();
        // Papel blanco debajo: donde el PDF no pinta nada puede venir transparente.
        for p in rgba.chunks_exact_mut(4) {
            let a = p[3] as u32;
            if a != 255 {
                for c in &mut p[..3] {
                    *c = ((*c as u32 * a + 255 * (255 - a)) / 255) as u8;
                }
                p[3] = 255;
            }
        }
        Some(rgba)
    }

    /// La parte que habla con Windows: devuelve el trozo pedido como PNG.
    fn render_png(&self, index: usize, scale: f64, x: u32, y: u32, w: u32, h: u32) -> windows::core::Result<Vec<u8>> {
        let page = self.doc.GetPage(index as u32)?;
        let size = page.Size()?;
        // "Qué trozo de la página" va en DIP; "a cuántos píxeles", aparte.
        let dip_per_px = DIP_PER_PT / scale;
        let (sx, sy) = (x as f64 * dip_per_px, y as f64 * dip_per_px);
        // El último trozo puede pasarse del borde por una fracción de píxel
        // (los tamaños en píxeles se redondean hacia arriba): se recorta.
        let sw = (w as f64 * dip_per_px).min(size.Width as f64 - sx).max(0.01);
        let sh = (h as f64 * dip_per_px).min(size.Height as f64 - sy).max(0.01);
        let options = PdfPageRenderOptions::new()?;
        options.SetSourceRect(Rect { X: sx as f32, Y: sy as f32, Width: sw as f32, Height: sh as f32 })?;
        options.SetDestinationWidth(w)?;
        options.SetDestinationHeight(h)?;
        let out = InMemoryRandomAccessStream::new()?;
        page.RenderWithOptionsToStreamAsync(&out, &options)?.join()?;

        // Se copia el resultado del stream a un Vec<u8>.
        let len = u32::try_from(out.Size()?).unwrap_or(u32::MAX);
        let reader = DataReader::CreateDataReader(&out.GetInputStreamAt(0)?)?;
        let loaded = reader.LoadAsync(len)?.join()?;
        let mut png = vec![0u8; loaded as usize];
        reader.ReadBytes(&mut png)?;
        Ok(png)
    }
}

/// Copia `bytes` a un stream en memoria, colocado al principio para leerlo.
fn memory_stream(bytes: &[u8]) -> windows::core::Result<InMemoryRandomAccessStream> {
    let stream = InMemoryRandomAccessStream::new()?;
    let writer = DataWriter::CreateDataWriter(&stream)?;
    writer.WriteBytes(bytes)?;
    writer.StoreAsync()?.join()?;
    writer.FlushAsync()?.join()?;
    // Se suelta el stream del escritor: si no, al destruirse el escritor lo cerraría.
    writer.DetachStream()?;
    stream.Seek(0)?;
    Ok(stream)
}
