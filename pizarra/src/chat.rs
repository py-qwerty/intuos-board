//! Chat con Claude dentro de la pizarra (la ventana está en `app/chat_ui.rs`).
//!
//! - Cada mensaje del usuario abre una conversación con herramientas en un
//!   hilo aparte. La respuesta llega por trozos (streaming) para que se vea
//!   escribirse.
//! - Claude puede poner cosas en la pizarra con dos herramientas, que se
//!   comprueban aquí, en el hilo de la petición:
//!   - `insertar_nota`: Markdown que se dibuja como SVG (`markdown.rs`).
//!   - `insertar_svg`: un dibujo SVG suyo, comprobado con `svg::check`. Si
//!     no vale, Claude recibe el error y lo corrige.
//!   Lo que vale llega a la ventana como [`ChatEvent::Insert`] y la ventana
//!   lo coloca en la pizarra.
//! - La conversación entera (con los bloques de razonamiento, tal cual) se
//!   devuelve al terminar, para mandarla en el siguiente mensaje.

use crate::ai::{self, Cancel, ClaudeModel, Usage};
use anthropic::types::beta::messages::{
    BetaBase64ImageSourceMediaType, BetaCacheControl, BetaContentBlock, BetaContentBlockParam, BetaEffortLevel, BetaFallbacksParam, BetaImageBlockParam,
    BetaMessage, BetaMessageParam, BetaOutputConfig, BetaStopReason, BetaTextBlockParam, BetaThinkingConfigAdaptive, BetaThinkingDisplayMode, BetaTool,
    BetaToolInputSchema, MessageCreateParams, MessageCreateSystem,
};
use std::sync::mpsc;
use std::time::Duration;

pub const TOOL_NOTE: &str = "insertar_nota";
pub const TOOL_SVG: &str = "insertar_svg";
/// Vueltas (peticiones) como mucho por mensaje del usuario.
const MAX_TURNS: usize = 8;
const MAX_NOTE: usize = 6000;

/// Algo listo para poner en la pizarra.
#[derive(Clone, Debug)]
pub struct Inserted {
    /// Documento SVG (las notas también se dibujan como SVG).
    pub svg: String,
    /// Qué es, para el chat: «Nota», «Dibujo: arquitectura»…
    pub what: String,
}

pub enum ChatEvent {
    /// Texto de la respuesta hasta ahora (de todas las vueltas).
    Text(String),
    /// Resumen del razonamiento hasta ahora.
    Thinking(String),
    /// Algo para la pizarra.
    Insert(Inserted),
    /// Un intento de herramienta que no valió (Claude lo corrige solo).
    Retry(String),
    /// Coste estimado de esta respuesta, en dólares (acumulado).
    Cost(f64),
    /// Fin: la conversación entera para el siguiente mensaje, o el error.
    Done(Result<Vec<BetaMessageParam>, String>),
}

/// Lo que Claude necesita saber de la pizarra.
#[derive(Clone)]
pub struct Setup {
    /// Tinta actual del usuario, «#RRGGBB».
    pub ink: String,
    /// Papel oscuro.
    pub dark: bool,
}

pub fn system(s: &Setup) -> String {
    let paper = if s.dark { "oscuro" } else { "claro" };
    let ink = &s.ink;
    format!(
        r#"Eres el asistente de Pizarra, una pizarra digital para dibujar con tableta, hacer diagramas y tomar apuntes. Hablas con el usuario en un chat al lado de la pizarra.

Responde en el idioma del usuario, breve y claro, en Markdown.

Puedes poner cosas en la pizarra con dos herramientas:
- {TOOL_NOTE}: un texto en Markdown (títulos, listas, tareas, tablas, código, citas). Úsala cuando te pidan escribir, redactar, resumir, apuntar, hacer una lista o una tabla en la pizarra.
- {TOOL_SVG}: un dibujo vectorial (diagramas, esquemas, gráficos, mapas conceptuales, iconos, ilustraciones sencillas). Úsala cuando te pidan dibujar o hacer un diagrama o un esquema.
Si solo te preguntan algo, contesta en el chat sin herramientas. Cuando insertes algo, no repitas su contenido en el chat: di en una frase qué has puesto. Puedes insertar varias cosas en una misma respuesta; cada una aparece debajo de la anterior.

A veces el mensaje lleva una captura de lo que se ve ahora en la pizarra: úsala para entender a qué se refiere el usuario («esto», «el diagrama de la izquierda»). No la describas si no te lo piden.

La pizarra tiene el fondo {paper}; la tinta actual del usuario es {ink}.

Notas ({TOOL_NOTE}): Markdown normal, hasta {MAX_NOTE} caracteres. Se dibujan con la tinta del usuario, en una columna de unos 560 px. No pongas un título que solo repita la petición.

Dibujos ({TOOL_SVG}); si no cumplen esto, la herramienta devuelve el error: corrígelo y manda el SVG entero otra vez.
- Raíz <svg xmlns="http://www.w3.org/2000/svg" width="W" height="H" viewBox="0 0 W H">, entre 200 y 2000 px por lado, lo justo para el dibujo, con márgenes de 24 px. Fondo transparente: no pintes un rectángulo de fondo.
- Solo g, path, rect, line, polyline, polygon, circle, ellipse y text (texto simple, sin tspan). Atributos: los geométricos, transform, fill, stroke, stroke-width, stroke-linecap, stroke-linejoin, stroke-dasharray, opacity, fill-rule, font-size, font-family y text-anchor. Colores #RRGGBB o none. Sin style, class, defs, marcadores, degradados, url(), imágenes ni scripts.
- Flechas: la línea y la punta como polygon relleno. Para un relleno suave, un rect con fill del color y opacity 0.15 y encima otro con fill none y el borde.
- Todo el texto con <text> (la y es la línea base), de 15 a 18 px (títulos 22), con text-anchor="middle" si va centrado. No hay negrita: destaca con el tamaño. Ningún texto pisa otro ni se sale de su caja.
- Usa {ink} como color principal; puedes añadir uno o dos colores más si ayudan, siempre que se vean bien sobre fondo {paper}. Trazos de 2 a 2,5 px."#
    )
}

fn tool(name: &'static str, description: &'static str, schema: serde_json::Value) -> BetaTool {
    let schema = BetaToolInputSchema::try_from(schema).expect("esquema de herramienta");
    // Llega por trozos mientras se escribe: la entrada se comprueba en `run_tool`.
    BetaTool::new(name, schema).description(description).strict(true).eager_input_streaming(true)
}

pub fn tools() -> Vec<BetaTool> {
    vec![
        tool(
            TOOL_NOTE,
            "Pone en la pizarra una nota con texto en Markdown, debajo de lo último que hayas insertado.",
            serde_json::json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["markdown"],
                "properties": { "markdown": { "type": "string", "description": "El texto de la nota en Markdown." } }
            }),
        ),
        tool(
            TOOL_SVG,
            "Comprueba un dibujo SVG y, si es válido, lo pone en la pizarra. Si no, devuelve qué corregir.",
            serde_json::json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["titulo", "svg"],
                "properties": {
                    "titulo": { "type": "string", "description": "Qué es, en pocas palabras (p. ej. «Arquitectura de la web»)." },
                    "svg": { "type": "string", "description": "Documento SVG completo, desde <svg hasta </svg>." }
                }
            }),
        ),
    ]
}

/// Ejecuta una llamada a herramienta: lo que va a la pizarra, o el error
/// que se le devuelve a Claude para que lo corrija.
pub fn run_tool(name: &str, input: &serde_json::Value, ink: &str) -> Result<Inserted, String> {
    let field = |k: &str| input.get(k).and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty()).ok_or(format!("Falta «{k}»."));
    match name {
        TOOL_NOTE => {
            let md = field("markdown")?;
            if md.chars().count() > MAX_NOTE {
                return Err(format!("La nota tiene {} caracteres: como mucho {MAX_NOTE}. Acórtala o pártela en dos notas.", md.chars().count()));
            }
            Ok(Inserted { svg: crate::markdown::to_svg(md, ink)?, what: "Nota".into() })
        }
        TOOL_SVG => {
            let title = field("titulo").unwrap_or("Dibujo");
            let svg = field("svg")?;
            crate::svg::check(svg)?;
            Ok(Inserted { svg: svg.to_owned(), what: format!("Dibujo: {title}") })
        }
        other => Err(format!("No existe la herramienta «{other}».")),
    }
}

/// El mensaje del usuario, con la captura de la pizarra si la hay.
pub fn user_message(text: &str, png: Option<&[u8]>) -> BetaMessageParam {
    let mut content: Vec<BetaContentBlockParam> = Vec::new();
    if let Some(png) = png {
        content.push(BetaImageBlockParam::from_bytes(png, BetaBase64ImageSourceMediaType::Png).into());
    }
    content.push(BetaContentBlockParam::text(text.to_owned()));
    BetaMessageParam::user(content)
}

/// Bloques que cuentan: los de después del último cambio de modelo (lo
/// anterior es del modelo que rechazó la petición).
fn current(msg: &BetaMessage) -> &[BetaContentBlock] {
    let from = msg.content.iter().rposition(|b| b.kind() == "fallback").map_or(0, |i| i + 1);
    &msg.content[from..]
}

fn texts(msg: &BetaMessage) -> (String, String) {
    let mut text = String::new();
    let mut thinking = String::new();
    for b in current(msg) {
        match b {
            BetaContentBlock::Text(t) => text.push_str(&t.text),
            BetaContentBlock::Thinking(t) if !t.thinking.trim().is_empty() => {
                if !thinking.is_empty() {
                    thinking.push_str("\n\n");
                }
                thinking.push_str(t.thinking.trim());
            }
            _ => {}
        }
    }
    (text, thinking)
}

fn join(a: &str, b: &str) -> String {
    match (a.trim().is_empty(), b.trim().is_empty()) {
        (true, _) => b.to_owned(),
        (_, true) => a.to_owned(),
        _ => format!("{}\n\n{}", a.trim_end(), b.trim_start()),
    }
}

/// Manda el último mensaje (ya añadido a `history`) y sigue la conversación
/// hasta que Claude termina. Todo lo que pasa llega por el canal.
pub fn send(
    token: String,
    model: &'static ClaudeModel,
    history: Vec<BetaMessageParam>,
    setup: Setup,
    cancel: Cancel,
    repaint: impl Fn() + Send + 'static,
) -> mpsc::Receiver<ChatEvent> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let emit = |ev: ChatEvent| {
            let _ = tx.send(ev);
            repaint();
        };
        let res = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
            Ok(rt) => rt.block_on(converse(token, model, history, &setup, &cancel, &emit)),
            Err(e) => Err(format!("no se pudo preparar la conexión: {e}")),
        };
        emit(ChatEvent::Done(res));
    });
    rx
}

async fn converse(
    token: String,
    model: &ClaudeModel,
    mut history: Vec<BetaMessageParam>,
    setup: &Setup,
    cancel: &Cancel,
    emit: &impl Fn(ChatEvent),
) -> Result<Vec<BetaMessageParam>, String> {
    let client = anthropic::Client::builder()
        .api_key(token)
        .max_retries(1)
        .timeout(Duration::from_secs(60))
        .build()
        .map_err(|e| format!("el token no es válido: {e}"))?;
    let system = system(setup);
    // Texto y razonamiento de las vueltas anteriores de esta respuesta.
    let (mut said, mut thought) = (String::new(), String::new());
    let mut cost = 0.0;
    for _ in 0..MAX_TURNS {
        let mut params = MessageCreateParams::new(model.id, history.clone(), 16000)
            .system(MessageCreateSystem::Blocks(vec![BetaTextBlockParam::new(system.clone()).cache_control(BetaCacheControl::ephemeral())]))
            // Caché automática de la conversación: cada mensaje reaprovecha lo anterior.
            .cache_control(BetaCacheControl::ephemeral())
            .output_config(BetaOutputConfig::new().effort(BetaEffortLevel::Medium))
            .thinking(BetaThinkingConfigAdaptive::new().display(BetaThinkingDisplayMode::Summarized));
        for t in tools() {
            params = params.add_tool(t);
        }
        if model.fallbacks {
            params = params.add_beta("server-side-fallback-2026-07-01").fallbacks(BetaFallbacksParam::Default);
        }
        // Esperar a que empiece a llegar, sin dejar de mirar si se cancela.
        let call = std::future::IntoFuture::into_future(client.beta().messages().create_stream(params).accumulate().read_timeout(Duration::from_secs(60)));
        let mut call = std::pin::pin!(call);
        let mut stream = loop {
            if cancel.stopped() {
                return Err("Cancelado".into());
            }
            match tokio::time::timeout(Duration::from_millis(100), call.as_mut()).await {
                Err(_) => continue,
                Ok(Ok(s)) => break s,
                Ok(Err(e)) => return Err(ai::call_error(e)),
            }
        };
        let (mut last_text, mut last_thinking) = (String::new(), String::new());
        loop {
            if cancel.stopped() {
                return Err("Cancelado".into());
            }
            match tokio::time::timeout(Duration::from_millis(100), stream.try_next()).await {
                Err(_) => continue,
                Ok(Ok(Some(_))) => {
                    let Some(msg) = stream.message_so_far() else { continue };
                    let (text, thinking) = texts(msg);
                    if text != last_text {
                        emit(ChatEvent::Text(join(&said, &text)));
                        last_text = text;
                    }
                    if thinking != last_thinking {
                        emit(ChatEvent::Thinking(join(&thought, &thinking)));
                        last_thinking = thinking;
                    }
                }
                Ok(Ok(None)) => break,
                Ok(Err(e)) => return Err(format!("Se cortó la respuesta de Claude: {e}")),
            }
        }
        let mut msg = stream.final_message().await.map_err(|e| format!("Se cortó la respuesta de Claude: {e}"))?;
        let u = Usage {
            input: msg.usage.input_tokens,
            output: msg.usage.output_tokens,
            read: msg.usage.cache_read_input_tokens.unwrap_or(0),
            written: msg.usage.cache_creation_input_tokens.unwrap_or(0),
        };
        cost += u.estimate(model);
        emit(ChatEvent::Cost(cost));
        let (text, thinking) = texts(&msg);
        said = join(&said, &text);
        thought = join(&thought, &thinking);
        match msg.stop_reason {
            Some(BetaStopReason::Refusal) => return Err(format!("Claude {} no ha querido responder a esto.", model.name)),
            Some(BetaStopReason::MaxTokens) => {
                emit(ChatEvent::Text(join(&said, "*(respuesta cortada: era demasiado larga)*")));
            }
            _ => {}
        }
        let more = matches!(msg.stop_reason, Some(BetaStopReason::ToolUse | BetaStopReason::PauseTurn));
        // A la conversación solo vuelve lo del último modelo, sin textos vacíos.
        if let Some(i) = msg.content.iter().rposition(|b| b.kind() == "fallback") {
            msg.content.drain(..=i);
        }
        msg.content.retain(|b| !matches!(b, BetaContentBlock::Text(t) if t.text.trim().is_empty()));
        let uses: Vec<_> = msg.tool_uses().cloned().collect();
        history.push(msg.into());
        if !more {
            return Ok(history);
        }
        if uses.is_empty() {
            // `pause_turn`: se le devuelve tal cual para que siga.
            continue;
        }
        let mut results: Vec<BetaContentBlockParam> = Vec::new();
        for call in &uses {
            match run_tool(&call.name, &call.input, &setup.ink) {
                Ok(done) => {
                    let reply = format!("{} puesto en la pizarra.", done.what);
                    emit(ChatEvent::Insert(done));
                    results.push(call.result(reply).into());
                }
                Err(e) => {
                    emit(ChatEvent::Retry(e.clone()));
                    results.push(call.error_result(e).into());
                }
            }
        }
        history.push(BetaMessageParam::user(results));
    }
    // Demasiadas vueltas: lo hecho hasta aquí vale, pero la conversación
    // acaba en resultados de herramienta sin respuesta, así que se cierra.
    history.push(BetaMessageParam::assistant(vec![BetaContentBlockParam::text("(Me he detenido: demasiados intentos seguidos.)".to_owned())]));
    Ok(history)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn las_herramientas_comprueban_lo_que_reciben() {
        let note = run_tool(TOOL_NOTE, &json!({"markdown": "# Hola\n\n- uno\n- dos"}), "#202020").unwrap();
        assert_eq!(note.what, "Nota");
        assert!(crate::svg::parse(note.svg.as_bytes()).is_ok());
        assert!(run_tool(TOOL_NOTE, &json!({"markdown": "  "}), "#202020").unwrap_err().contains("markdown"));
        assert!(run_tool(TOOL_NOTE, &json!({"markdown": "a".repeat(MAX_NOTE + 1)}), "#202020").unwrap_err().contains("Acórtala"));

        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="300" height="200" viewBox="0 0 300 200"><rect x="24" y="24" width="252" height="152" rx="10" fill="none" stroke="#202020" stroke-width="2.5"/><text x="150" y="105" font-size="18" text-anchor="middle" fill="#202020">Servidor</text></svg>"##;
        let ok = run_tool(TOOL_SVG, &json!({"titulo": "Caja", "svg": svg}), "#202020").unwrap();
        assert_eq!(ok.what, "Dibujo: Caja");
        // Un SVG que no vale devuelve qué arreglar (para que Claude lo corrija).
        let bad = run_tool(TOOL_SVG, &json!({"titulo": "x", "svg": "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"300\" height=\"200\"><image/></svg>"}), "#202020");
        assert!(bad.unwrap_err().contains("image"));
        assert!(run_tool("otra", &json!({}), "#202020").is_err());
    }

    #[test]
    fn el_sistema_dice_el_papel_y_la_tinta() {
        let s = system(&Setup { ink: "#ff9f0a".into(), dark: true });
        assert!(s.contains("fondo oscuro") && s.contains("#ff9f0a"));
        assert_eq!(tools().len(), 2);
    }

    #[test]
    fn junta_las_vueltas() {
        assert_eq!(join("", "b"), "b");
        assert_eq!(join("a", " "), "a");
        assert_eq!(join("a\n", "b"), "a\n\nb");
    }

    /// Prueba DE VERDAD con Claude (gasta saldo, Haiku): pide una nota y un
    /// dibujo y enseña lo que llega.
    /// `cargo test -p pizarra chat_real -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn chat_real() {
        let token = ai::load_token(ai::Provider::Anthropic).expect("no hay token de Anthropic guardado");
        let history = vec![user_message("Pon en la pizarra una nota con 3 consejos para dormir bien y un diagrama de cajas cliente → servidor → base de datos.", None)];
        let rx = send(token, &ai::CLAUDE_MODELS[0], history, Setup { ink: "#1d1d1f".into(), dark: false }, Cancel::default(), || {});
        let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/ejemplo-ia/chat");
        std::fs::create_dir_all(&out).unwrap();
        let mut n = 0;
        let mut text = String::new();
        for ev in rx {
            match ev {
                ChatEvent::Text(t) => text = t,
                ChatEvent::Thinking(_) => {}
                ChatEvent::Insert(i) => {
                    n += 1;
                    println!("➕ {}", i.what);
                    std::fs::write(out.join(format!("{n}.svg")), &i.svg).unwrap();
                }
                ChatEvent::Retry(e) => println!("↻ {e}"),
                ChatEvent::Cost(c) => println!("$ {c:.5}"),
                ChatEvent::Done(r) => {
                    println!("--- texto ---\n{text}");
                    let h = r.unwrap();
                    println!("{} mensajes en la conversación", h.len());
                }
            }
        }
        assert!(n >= 2, "debería haber insertado la nota y el dibujo");
    }
}
