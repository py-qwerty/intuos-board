//! IA: proveedores (Anthropic y OpenAI) y sus tokens.
//!
//! Ideas clave:
//! - El token **nunca** va a un archivo (ni a `ajustes.json` ni a los
//!   proyectos): se guarda en el Llavero de macOS o en el Administrador de
//!   credenciales de Windows, con el crate `keyring`. En `ajustes.json` solo
//!   queda qué proveedor está activo.
//! - Se pueden guardar los dos tokens a la vez; las funciones de IA usarán el
//!   del proveedor activo.
//! - Comprobar un token es pedir la lista de modelos al proveedor: no gasta
//!   nada y dice si la clave vale. Va en un hilo aparte para no congelar la
//!   ventana; el resultado llega por un canal.

use serde::{Deserialize, Serialize};
use std::sync::mpsc;
use std::time::Duration;

/// Nombre del "servicio" con el que se guardan los tokens en el Llavero.
const KEYRING_SERVICE: &str = "Pizarra";

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Provider {
    #[default]
    Anthropic,
    OpenAi,
}

impl Provider {
    pub const ALL: [Provider; 2] = [Provider::Anthropic, Provider::OpenAi];

    pub fn name(self) -> &'static str {
        match self {
            Provider::Anthropic => "Anthropic (Claude)",
            Provider::OpenAi => "OpenAI",
        }
    }

    /// Cómo empiezan sus tokens (para avisar si se pega el de otro).
    pub fn key_prefix(self) -> &'static str {
        match self {
            Provider::Anthropic => "sk-ant-",
            Provider::OpenAi => "sk-",
        }
    }

    /// Dónde se crea un token.
    pub fn keys_url(self) -> &'static str {
        match self {
            Provider::Anthropic => "https://platform.claude.com/settings/keys",
            Provider::OpenAi => "https://platform.openai.com/api-keys",
        }
    }

    /// Nombre de la entrada en el Llavero.
    fn keyring_user(self) -> &'static str {
        match self {
            Provider::Anthropic => "anthropic-api-key",
            Provider::OpenAi => "openai-api-key",
        }
    }
}

// ============================================================== Llavero

fn entry(p: Provider) -> Result<keyring::Entry, String> {
    keyring::Entry::new(KEYRING_SERVICE, p.keyring_user()).map_err(|e| format!("no se puede abrir el Llavero: {e}"))
}

/// Token guardado del proveedor (None si no hay o no se puede leer).
pub fn load_token(p: Provider) -> Option<String> {
    entry(p).ok()?.get_password().ok().filter(|t| !t.trim().is_empty())
}

pub fn save_token(p: Provider, token: &str) -> Result<(), String> {
    entry(p)?.set_password(token).map_err(|e| format!("no se pudo guardar en el Llavero: {e}"))
}

pub fn delete_token(p: Provider) -> Result<(), String> {
    match entry(p)?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(format!("no se pudo borrar del Llavero: {e}")),
    }
}

// ============================================================== formato

/// Limpia lo pegado: espacios, saltos de línea y comillas alrededor.
pub fn clean(token: &str) -> String {
    token.trim().trim_matches(|c| c == '"' || c == '\'').trim().to_owned()
}

/// Versión para enseñar en pantalla: el principio y los 4 últimos caracteres.
pub fn mask(token: &str) -> String {
    let chars: Vec<char> = token.chars().collect();
    if chars.len() <= 12 {
        return "••••".into();
    }
    let head: String = chars[..7].iter().collect();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{head}…{tail}")
}

/// Problema evidente con el token pegado, antes de mandarlo a ningún sitio.
pub fn format_problem(p: Provider, token: &str) -> Option<String> {
    if token.is_empty() {
        return Some("Pega primero el token.".into());
    }
    if token.chars().any(char::is_whitespace) {
        return Some("El token no puede llevar espacios: revisa que se haya copiado entero.".into());
    }
    match p {
        Provider::Anthropic if token.starts_with("sk-") && !token.starts_with("sk-ant-") => {
            Some("Ese parece un token de OpenAI: elige OpenAI arriba.".into())
        }
        Provider::OpenAi if token.starts_with("sk-ant-") => Some("Ese es un token de Anthropic: elige Anthropic arriba.".into()),
        _ if !token.starts_with(p.key_prefix()) => {
            Some(format!("Los tokens de {} empiezan por «{}».", p.name(), p.key_prefix()))
        }
        _ => None,
    }
}

// ============================================================== comprobar

/// Resultado de comprobar un token: Ok con un texto para el usuario, o Err
/// con lo que ha fallado.
pub type CheckResult = Result<String, String>;

/// Comprueba el token en un hilo aparte. El resultado llega por el canal;
/// `on_done` se llama al terminar (para pedir que se repinte la ventana).
pub fn check(p: Provider, token: String, on_done: impl FnOnce() + Send + 'static) -> mpsc::Receiver<CheckResult> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let res = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
            Ok(rt) => rt.block_on(async {
                match p {
                    Provider::Anthropic => check_anthropic(token).await,
                    Provider::OpenAi => check_openai(token).await,
                }
            }),
            Err(e) => Err(format!("no se pudo preparar la conexión: {e}")),
        };
        let _ = tx.send(res);
        on_done();
    });
    rx
}

async fn check_anthropic(token: String) -> CheckResult {
    use anthropic::types::models::ModelListParams;
    use anthropic::{ApiErrorKind, CallError};

    let client = anthropic::Client::builder()
        .api_key(token)
        .timeout(Duration::from_secs(20))
        .max_retries(1)
        .build()
        .map_err(|e| format!("el token no es válido: {e}"))?;
    match client.models().list(ModelListParams::new()).await {
        Ok(page) => Ok(format!("Token válido: tu cuenta tiene acceso a {} modelos de Claude.", page.data.len())),
        Err(CallError::Api(e)) => Err(match e.kind() {
            ApiErrorKind::Authentication => "Anthropic dice que el token no es válido (o se ha revocado).".into(),
            ApiErrorKind::PermissionDenied => "El token es válido pero no tiene permiso para usar la API.".into(),
            ApiErrorKind::RateLimit => "Demasiadas peticiones seguidas: prueba otra vez en un momento.".into(),
            _ => format!("Anthropic ha respondido con un error: {e}"),
        }),
        Err(CallError::Timeout(_)) => Err("Anthropic no ha respondido a tiempo.".into()),
        Err(CallError::Connection(_)) => Err("No hay conexión con Anthropic (¿hay Internet?).".into()),
        Err(e) => Err(format!("no se pudo comprobar: {e}")),
    }
}

async fn check_openai(token: String) -> CheckResult {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|e| format!("no se pudo preparar la conexión: {e}"))?;
    let resp = client
        .get("https://api.openai.com/v1/models")
        .bearer_auth(&token)
        .send()
        .await
        .map_err(|e| if e.is_timeout() { "OpenAI no ha respondido a tiempo.".to_owned() } else { "No hay conexión con OpenAI (¿hay Internet?).".to_owned() })?;
    let status = resp.status().as_u16();
    let body = resp.text().await.unwrap_or_default();
    match status {
        200 => {
            let n = serde_json::from_str::<serde_json::Value>(&body)
                .ok()
                .and_then(|v| v.get("data").and_then(|d| d.as_array()).map(Vec::len))
                .unwrap_or(0);
            Ok(format!("Token válido: tu cuenta tiene acceso a {n} modelos de OpenAI."))
        }
        401 => Err("OpenAI dice que el token no es válido (o se ha revocado).".into()),
        403 => Err("El token es válido pero no tiene permiso para usar la API.".into()),
        429 => Err("Demasiadas peticiones o sin saldo: revisa tu cuenta de OpenAI.".into()),
        s => Err(format!("OpenAI ha respondido con el código {s}.")),
    }
}

// ============================================================== pedir JSON

/// Un modelo de Claude que se puede elegir.
pub struct ClaudeModel {
    pub id: &'static str,
    pub name: &'static str,
    /// Precio por millón de tokens: entrada / salida.
    pub price: &'static str,
    pub note: &'static str,
    /// Admite el modelo de respaldo del servidor (`fallbacks`) si un filtro
    /// de seguridad rechaza la petición. Haiku no.
    pub fallbacks: bool,
}

/// Modelos que se ofrecen. El primero es el recomendado (y el de por defecto).
pub const CLAUDE_MODELS: [ClaudeModel; 4] = [
    ClaudeModel { id: "claude-opus-5-5", name: "Opus 5.5", price: "4 $ / 20 $", note: "Recomendado: buen equilibrio entre calidad y precio.", fallbacks: true },
    ClaudeModel { id: "claude-sonnet-5-5", name: "Sonnet 5.5", price: "2 $ / 10 $", note: "La mitad de precio y más rápido; algo menos fino con la letra a mano.", fallbacks: true },
    ClaudeModel { id: "claude-haiku-5-5", name: "Haiku 5.5", price: "0,10 $ / 0,50 $", note: "Casi gratis, pero falla más con diagramas complicados.", fallbacks: false },
    ClaudeModel { id: "claude-fable-5-2", name: "Fable 5.2", price: "8 $ / 40 $", note: "El más capaz, y el más caro y lento.", fallbacks: true },
];

/// El modelo con ese id, o el recomendado si no es ninguno de la lista
/// (p. ej. un ajustes.json con un modelo que ya no se ofrece).
pub fn claude_model(id: &str) -> &'static ClaudeModel {
    CLAUDE_MODELS.iter().find(|m| m.id == id).unwrap_or(&CLAUDE_MODELS[0])
}

/// Pide a Claude una respuesta JSON que cumpla `schema`, mandándole una
/// imagen PNG y un texto. Va en un hilo aparte, como `check`. Devuelve el
/// JSON tal cual (texto) o un mensaje de error para el usuario.
pub fn ask_claude_json(
    token: String,
    model: &'static ClaudeModel,
    system: String,
    text: String,
    png: Vec<u8>,
    schema: serde_json::Value,
    on_done: impl FnOnce() + Send + 'static,
) -> mpsc::Receiver<Result<String, String>> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let res = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
            Ok(rt) => rt.block_on(claude_json(token, model, system, text, png, schema)),
            Err(e) => Err(format!("no se pudo preparar la conexión: {e}")),
        };
        let _ = tx.send(res);
        on_done();
    });
    rx
}

async fn claude_json(token: String, model: &ClaudeModel, system: String, text: String, png: Vec<u8>, schema: serde_json::Value) -> Result<String, String> {
    use anthropic::types::beta::messages::{
        BetaBase64ImageSourceMediaType, BetaContentBlock, BetaContentBlockParam, BetaFallbacksParam, BetaImageBlockParam,
        BetaJsonOutputFormat, BetaMessageParam, BetaOutputConfig, BetaStopReason, MessageCreateParams,
    };
    use anthropic::{ApiErrorKind, CallError};

    let client = anthropic::Client::builder()
        .api_key(token)
        // Mirar un dibujo y pensar el diagrama puede llevar un rato.
        .timeout(Duration::from_secs(240))
        .build()
        .map_err(|e| format!("el token no es válido: {e}"))?;
    let content: Vec<BetaContentBlockParam> =
        vec![BetaImageBlockParam::from_bytes(&png, BetaBase64ImageSourceMediaType::Png).into(), BetaContentBlockParam::text(text)];
    let mut params = MessageCreateParams::new(model.id, [BetaMessageParam::user(content)], 16000)
        .system(system)
        .output_config(BetaOutputConfig::new().format(BetaJsonOutputFormat::new(schema)));
    if model.fallbacks {
        // Si un filtro de seguridad rechaza la petición, otro modelo la atiende.
        params = params.add_beta("server-side-fallback-2026-07-01").fallbacks(BetaFallbacksParam::Default);
    }
    let msg = match client.beta().messages().create(params).await {
        Ok(m) => m,
        Err(CallError::Api(e)) => {
            return Err(match e.kind() {
                ApiErrorKind::Authentication => "Anthropic dice que el token no es válido: revísalo en «IA: proveedor y token…».".into(),
                ApiErrorKind::RateLimit => "Demasiadas peticiones seguidas: prueba otra vez en un momento.".into(),
                ApiErrorKind::PaymentRequired => "La cuenta de Anthropic no tiene saldo.".into(),
                _ => format!("Anthropic ha respondido con un error: {e}"),
            });
        }
        Err(CallError::Timeout(_)) => return Err("Claude no ha respondido a tiempo.".into()),
        Err(CallError::Connection(_)) => return Err("No hay conexión con Anthropic (¿hay Internet?).".into()),
        Err(e) => return Err(format!("no se pudo hablar con Claude: {e}")),
    };
    match msg.stop_reason {
        Some(BetaStopReason::Refusal) => return Err(format!("Claude {} no ha querido procesar este dibujo.", model.name)),
        Some(BetaStopReason::MaxTokens) => return Err("La respuesta de Claude se ha cortado (dibujo demasiado grande): prueba con una zona más pequeña.".into()),
        _ => {}
    }
    // Solo cuenta el texto posterior al último bloque `fallback` (lo anterior
    // es del modelo que rechazó la petición).
    let mut out = String::new();
    for block in &msg.content {
        match block {
            BetaContentBlock::Text(t) => out.push_str(&t.text),
            b if b.kind() == "fallback" => out.clear(),
            _ => {}
        }
    }
    if out.trim().is_empty() {
        return Err("Claude no ha devuelto nada.".into());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limpia_lo_pegado() {
        assert_eq!(clean("  \"sk-ant-abc\"\n"), "sk-ant-abc");
        assert_eq!(clean("'sk-abc' "), "sk-abc");
    }

    #[test]
    fn enmascara() {
        assert_eq!(mask("sk-ant-api03-abcdefghijWXYZ"), "sk-ant-…WXYZ");
        assert_eq!(mask("corto"), "••••");
    }

    #[test]
    fn detecta_el_proveedor_equivocado() {
        assert!(format_problem(Provider::Anthropic, "sk-ant-api03-xxxx").is_none());
        assert!(format_problem(Provider::OpenAi, "sk-proj-xxxx").is_none());
        assert!(format_problem(Provider::Anthropic, "sk-proj-xxxx").unwrap().contains("OpenAI"));
        assert!(format_problem(Provider::OpenAi, "sk-ant-xxxx").unwrap().contains("Anthropic"));
        assert!(format_problem(Provider::OpenAi, "hola").is_some());
        assert!(format_problem(Provider::OpenAi, "").is_some());
        assert!(format_problem(Provider::Anthropic, "sk-ant-a b").is_some());
    }

    #[test]
    fn ajustes_antiguos_sin_proveedor() {
        // Un ajustes.json de antes de la IA: el proveedor y el modelo toman su valor por defecto.
        let s: crate::ink::InkSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(s.ai_provider, Provider::Anthropic);
        assert_eq!(s.ai_claude_model, "claude-opus-5-5");
    }

    #[test]
    fn modelo_desconocido_cae_en_el_recomendado() {
        assert_eq!(claude_model("claude-sonnet-5-5").name, "Sonnet 5.5");
        assert_eq!(claude_model("claude-viejo").id, CLAUDE_MODELS[0].id);
        // Haiku no admite el modelo de respaldo del servidor.
        assert!(!claude_model("claude-haiku-5-5").fallbacks);
    }
}

#[cfg(test)]
mod red {
    use super::*;

    /// Habla con los proveedores de verdad (con un token falso): `cargo test -p pizarra token_falso -- --ignored`.
    #[test]
    #[ignore]
    fn token_falso_se_rechaza() {
        for (p, t) in [(Provider::Anthropic, "sk-ant-api03-falso"), (Provider::OpenAi, "sk-proj-falso")] {
            let res = check(p, t.into(), || {}).recv().unwrap();
            println!("{p:?}: {res:?}");
            assert!(res.unwrap_err().contains("no es válido"));
        }
    }
}
