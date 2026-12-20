//! IA: proveedores (Anthropic y OpenAI) y sus tokens.
//!
//! Ideas clave:
//! - El token **nunca** va a `ajustes.json` ni a los proyectos (que están en
//!   Documentos y pueden acabar en iCloud o compartidos). Va en
//!   `tokens.json`, en la carpeta de configuración local del usuario:
//!   - macOS: `~/Library/Application Support/Pizarra`, con permisos 600 (solo
//!     lo puede leer tu usuario);
//!   - Windows: `%LOCALAPPDATA%\Pizarra`, que ya es solo de tu usuario y, a
//!     diferencia de `%APPDATA%`, no se copia a otros equipos con los perfiles
//!     móviles.
//!   Es lo mismo que hacen las CLI de Anthropic o AWS.
//! - Antes iba en el Llavero (macOS) o en el Administrador de credenciales
//!   (Windows), pero macOS pedía la contraseña en cada uso (la app no está
//!   firmada: cada compilación nueva invalida el «Permitir siempre»). Lo que
//!   hubiera allí se pasa al archivo una sola vez y se borra de allí.
//! - Se lee del disco una vez por arranque y se queda en memoria.
//! - Se pueden guardar los dos tokens a la vez; las funciones de IA usarán el
//!   del proveedor activo.
//! - Comprobar un token es pedir la lista de modelos al proveedor: no gasta
//!   nada y dice si la clave vale. Va en un hilo aparte para no congelar la
//!   ventana; el resultado llega por un canal.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, mpsc};
use std::time::Duration;

/// Nombre del "servicio" con el que se guardaban los tokens en el Llavero
/// (solo para pasarlos al archivo).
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

// ============================================================== tokens

/// Contenido de `tokens.json`.
#[derive(Clone, Default, Debug, PartialEq, Serialize, Deserialize)]
struct TokenFile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    anthropic: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    openai: Option<String>,
    /// Ya se ha mirado el Llavero: no se vuelve a mirar (pediría la contraseña).
    #[serde(default)]
    keychain_checked: bool,
}

impl TokenFile {
    fn slot(&mut self, p: Provider) -> &mut Option<String> {
        match p {
            Provider::Anthropic => &mut self.anthropic,
            Provider::OpenAi => &mut self.openai,
        }
    }
}

fn tokens_path() -> Option<PathBuf> {
    dirs::config_local_dir().map(|d| d.join("Pizarra").join("tokens.json"))
}

fn read_tokens(path: &Path) -> Option<TokenFile> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// Escribe el archivo entero, solo legible por el usuario (carpeta 700,
/// archivo 600). Primero a un temporal y luego se renombra: nunca queda a medias.
fn write_tokens(path: &Path, t: &TokenFile) -> Result<(), String> {
    let dir = path.parent().ok_or("ruta de tokens sin carpeta")?;
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir).map_err(|e| format!("no se pudo crear {}: {e}", dir.display()))?;
    let tmp = path.with_extension("json.tmp");
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    let body = serde_json::to_vec_pretty(t).map_err(|e| e.to_string())?;
    let res = opts.open(&tmp).and_then(|mut f| std::io::Write::write_all(&mut f, &body)).and_then(|()| {
        #[cfg(unix)]
        std::fs::set_permissions(&tmp, std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
        std::fs::rename(&tmp, path)
    });
    res.map_err(|e| format!("no se pudo guardar el token: {e}"))
}

/// Pasa al archivo lo que hubiera en el Llavero (una sola vez en la vida de
/// la instalación) y lo borra de allí, para que no quede en dos sitios.
fn import_keychain(t: &mut TokenFile) {
    for p in Provider::ALL {
        let Ok(entry) = keyring::Entry::new(KEYRING_SERVICE, p.keyring_user()) else { continue };
        if let Ok(token) = entry.get_password() {
            let token = clean(&token);
            if !token.is_empty() && t.slot(p).is_none() {
                *t.slot(p) = Some(token);
            }
            let _ = entry.delete_credential();
        }
    }
    t.keychain_checked = true;
}

/// Tokens en memoria: el disco (y el Llavero, la primera vez) se mira una vez.
static TOKENS: Mutex<Option<TokenFile>> = Mutex::new(None);

fn with_tokens<R>(f: impl FnOnce(&mut TokenFile, Option<&Path>) -> R) -> R {
    let mut guard = TOKENS.lock().unwrap_or_else(|e| e.into_inner());
    let path = tokens_path();
    let tokens = guard.get_or_insert_with(|| {
        let mut t = path.as_deref().and_then(read_tokens).unwrap_or_default();
        if !t.keychain_checked && !cfg!(test) {
            import_keychain(&mut t);
            if let Some(p) = &path {
                let _ = write_tokens(p, &t);
            }
        }
        t
    });
    f(tokens, path.as_deref())
}

/// Token guardado del proveedor (None si no hay).
pub fn load_token(p: Provider) -> Option<String> {
    with_tokens(|t, _| t.slot(p).clone()).filter(|t| !t.trim().is_empty())
}

fn store(p: Provider, token: Option<String>) -> Result<(), String> {
    with_tokens(|t, path| {
        let mut next = t.clone();
        *next.slot(p) = token;
        write_tokens(path.ok_or("no se encuentra la carpeta de configuración")?, &next)?;
        *t = next;
        Ok(())
    })
}

pub fn save_token(p: Provider, token: &str) -> Result<(), String> {
    store(p, Some(token.to_owned()))
}

pub fn delete_token(p: Provider) -> Result<(), String> {
    store(p, None)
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
        Provider::Anthropic if token.starts_with("sk-") && !token.starts_with("sk-ant-") => Some("Ese parece un token de OpenAI: elige OpenAI arriba.".into()),
        Provider::OpenAi if token.starts_with("sk-ant-") => Some("Ese es un token de Anthropic: elige Anthropic arriba.".into()),
        _ if !token.starts_with(p.key_prefix()) => Some(format!("Los tokens de {} empiezan por «{}».", p.name(), p.key_prefix())),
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
    let client = reqwest::Client::builder().timeout(Duration::from_secs(20)).build().map_err(|e| format!("no se pudo preparar la conexión: {e}"))?;
    let resp =
        client.get("https://api.openai.com/v1/models").bearer_auth(&token).send().await.map_err(|e| {
            if e.is_timeout() { "OpenAI no ha respondido a tiempo.".to_owned() } else { "No hay conexión con OpenAI (¿hay Internet?).".to_owned() }
        })?;
    let status = resp.status().as_u16();
    let body = resp.text().await.unwrap_or_default();
    match status {
        200 => {
            let n = serde_json::from_str::<serde_json::Value>(&body).ok().and_then(|v| v.get("data").and_then(|d| d.as_array()).map(Vec::len)).unwrap_or(0);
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
/// Solo los modelos rápidos y baratos, con esfuerzo medio. Haiku es el de
/// por defecto; un ajustes.json con un modelo que ya no está (Opus, Fable)
/// pasa solo a Haiku.
pub const CLAUDE_MODELS: [ClaudeModel; 2] = [
    ClaudeModel { id: "claude-haiku-5-5", name: "Haiku 5.5", price: "0,10 $ / 0,50 $", note: "Recomendado: rápido y casi gratis.", fallbacks: false },
    ClaudeModel {
        id: "claude-sonnet-5-5",
        name: "Sonnet 5.5",
        price: "2 $ / 10 $",
        note: "Más fino con la letra a mano y los diagramas complicados; 20 veces más caro.",
        fallbacks: true,
    },
];

/// El modelo con ese id, o el recomendado si no es ninguno de la lista
/// (p. ej. un ajustes.json con un modelo que ya no se ofrece).
pub fn claude_model(id: &str) -> &'static ClaudeModel {
    CLAUDE_MODELS.iter().find(|m| m.id == id).unwrap_or(&CLAUDE_MODELS[0])
}

/// Lo que va llegando de una conversación con herramientas.
pub enum LoopEvent {
    /// Novedad para mostrar (p. ej. «intento 2: 3 errores»).
    Progress(String),
    /// Una línea para el terminal de la IA (razonamiento, programa…).
    Log(LogKind, String),
    /// Fin: la mejor entrada válida de la herramienta, o el error.
    Done(Result<serde_json::Value, String>),
}

/// Qué es cada línea del terminal de la IA.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LogKind {
    /// Lo que hace la app (peticiones, tiempos, tokens).
    Info,
    /// Resumen del razonamiento de Claude.
    Think,
    /// Lo que Claude dice en texto.
    Say,
    /// La entrada que Claude manda a la herramienta (el programa).
    Program,
    /// La herramienta respondió que bien.
    Ok,
    /// La herramienta respondió con errores.
    Fail,
}

/// Una herramienta que Claude puede llamar y que se ejecuta aquí.
pub struct ToolSpec {
    pub name: &'static str,
    pub description: &'static str,
    pub schema: serde_json::Value,
}

pub struct Validation {
    pub feedback: String,
    pub errors: usize,
    pub warnings: usize,
}

#[derive(Clone, Default)]
pub struct Cancel(std::sync::Arc<std::sync::atomic::AtomicBool>);

impl Cancel {
    pub fn stop(&self) {
        self.0.store(true, std::sync::atomic::Ordering::Release);
    }
    pub fn stopped(&self) -> bool {
        self.0.load(std::sync::atomic::Ordering::Acquire)
    }
}

pub struct Budget {
    pub strokes: usize,
    pub auto: bool,
    pub cancel: Cancel,
}

impl Budget {
    fn output_limit(&self) -> i64 {
        (4096 + self.strokes.min(256) as i64 * 128).min(32000)
    }
}

#[derive(Default)]
struct Attempts {
    seen: std::collections::HashSet<String>,
    best: Option<(usize, serde_json::Value)>,
    fewest_errors: Option<usize>,
    stalled: usize,
}

impl Attempts {
    fn repeated(&mut self, input: &serde_json::Value) -> bool {
        let program = input["programa"].as_str().unwrap_or_default();
        !self.seen.insert(program.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n"))
    }

    fn record(&mut self, input: &serde_json::Value, result: &Validation) -> bool {
        if result.errors == 0 && self.best.as_ref().is_none_or(|(w, _)| result.warnings < *w) {
            self.best = Some((result.warnings, input.clone()));
            self.stalled = 0;
        } else if self.fewest_errors.is_some_and(|n| result.errors >= n) {
            self.stalled += 1;
        } else {
            self.stalled = 0;
        }
        self.fewest_errors = Some(self.fewest_errors.unwrap_or(usize::MAX).min(result.errors));
        result.errors == 0 && result.warnings == 0
    }
}

#[derive(Default)]
pub(crate) struct Usage {
    pub input: i64,
    pub output: i64,
    pub read: i64,
    pub written: i64,
}

impl Usage {
    pub fn estimate(&self, model: &ClaudeModel) -> f64 {
        // Tarifas orientativas de la interfaz. Caché efímera de cinco minutos.
        let rate = if model.id == CLAUDE_MODELS[0].id { 0.10 } else { 2.0 };
        (self.input as f64 + self.output as f64 * 5.0 + self.read as f64 * 0.1 + self.written as f64 * 1.25) * rate / 1_000_000.0
    }
}

/// Una tarea por dibujo. Solo se conserva la mejor compilación válida.
#[allow(clippy::too_many_arguments)]
pub fn claude_tool_loop(
    token: String,
    model: &'static ClaudeModel,
    system: String,
    text: String,
    images: Vec<Vec<u8>>,
    tool: ToolSpec,
    budget: Budget,
    run: impl FnMut(&serde_json::Value) -> Validation + Send + 'static,
    repaint: impl Fn() + Send + 'static,
) -> mpsc::Receiver<LoopEvent> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let emit = {
            let tx = tx.clone();
            move |ev: LoopEvent| {
                let _ = tx.send(ev);
                repaint();
            }
        };
        let progress = |m: String| emit(LoopEvent::Progress(m));
        let log = |k: LogKind, m: String| emit(LoopEvent::Log(k, m));
        let res = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
            Ok(rt) => rt.block_on(async {
                let client = anthropic::Client::builder()
                    .api_key(token)
                    // Mirar un dibujo y pensar el diagrama puede llevar un rato.
                    .max_retries(0)
                    .timeout(Duration::from_secs(90))
                    .build()
                    .map_err(|e| format!("el token no es válido: {e}"))?;
                tool_loop(
                    |params| std::future::IntoFuture::into_future(client.beta().messages().create(params)),
                    model,
                    system,
                    text,
                    images,
                    tool,
                    budget,
                    run,
                    &progress,
                    &log,
                )
                .await
            }),
            Err(e) => Err(format!("no se pudo preparar la conexión: {e}")),
        };
        let _ = tx.send(LoopEvent::Done(res));
        progress(String::new());
    });
    rx
}

/// Traduce los errores de la API a algo que se pueda enseñar.
pub(crate) fn call_error(e: anthropic::CallError) -> String {
    use anthropic::{ApiErrorKind, CallError};
    match e {
        CallError::Api(e) => match e.kind() {
            ApiErrorKind::Authentication => "Anthropic dice que el token no es válido: revísalo en «IA: proveedor y token…».".into(),
            ApiErrorKind::RateLimit => "Demasiadas peticiones seguidas: prueba otra vez en un momento.".into(),
            ApiErrorKind::PaymentRequired => "La cuenta de Anthropic no tiene saldo.".into(),
            _ => format!("Anthropic ha respondido con un error: {e}"),
        },
        CallError::Timeout(_) => "Claude no ha respondido a tiempo.".into(),
        CallError::Connection(_) => "No hay conexión con Anthropic (¿hay Internet?).".into(),
        e => format!("no se pudo hablar con Claude: {e}"),
    }
}

#[allow(clippy::too_many_arguments)]
async fn tool_loop<F: Future<Output = Result<anthropic::types::beta::messages::BetaMessage, anthropic::CallError>>>(
    mut send: impl FnMut(anthropic::types::beta::messages::MessageCreateParams) -> F,
    model: &ClaudeModel,
    system: String,
    text: String,
    images: Vec<Vec<u8>>,
    tool: ToolSpec,
    budget: Budget,
    mut run: impl FnMut(&serde_json::Value) -> Validation,
    progress: &impl Fn(String),
    log: &impl Fn(LogKind, String),
) -> Result<serde_json::Value, String> {
    use anthropic::types::beta::messages::{
        BetaBase64ImageSourceMediaType, BetaCacheControl, BetaContentBlock, BetaContentBlockParam, BetaEffortLevel, BetaFallbacksParam, BetaImageBlockParam,
        BetaMessageParam, BetaOutputConfig, BetaStopReason, BetaTextBlockParam, BetaThinkingConfigAdaptive, BetaThinkingDisplayMode, BetaTool,
        BetaToolInputSchema, MessageCreateParams, MessageCreateSystem,
    };

    let schema = BetaToolInputSchema::try_from(tool.schema).map_err(|e| format!("esquema de herramienta mal formado: {e}"))?;
    let mut content: Vec<BetaContentBlockParam> =
        images.iter().map(|png| BetaImageBlockParam::from_bytes(png, BetaBase64ImageSourceMediaType::Png).into()).collect();
    content.push(BetaContentBlockParam::text(text));
    let mut model = model;
    let base = MessageCreateParams::new(model.id, [BetaMessageParam::user(content)], budget.output_limit())
        .system(MessageCreateSystem::Blocks(vec![BetaTextBlockParam::new(system).cache_control(BetaCacheControl::ephemeral())]))
        // Esfuerzo medio como mucho: más rápido y barato.
        .output_config(BetaOutputConfig::new().effort(BetaEffortLevel::Medium))
        // Resumen del razonamiento, para enseñarlo en el terminal de la IA.
        .thinking(BetaThinkingConfigAdaptive::new().display(BetaThinkingDisplayMode::Summarized))
        // `strict`: la entrada siempre cumple el esquema. Sin `tool_choice`
        // forzado (los modelos 5.5 no lo admiten): el prompt dice que la use.
        .add_tool(BetaTool::new(tool.name, schema).description(tool.description).strict(true));
    let mut params = base.clone();
    if model.fallbacks {
        params = params.add_beta("server-side-fallback-2026-07-01").fallbacks(BetaFallbacksParam::Default);
    }
    const MAX_CALLS: usize = 6;
    let mut attempts = Attempts::default();
    let mut last_fail = String::new();
    let mut calls = 0;
    let mut cost = 0.0;
    let mut remaining = (budget.output_limit() * 3).min(48000);
    let start = std::time::Instant::now();
    log(LogKind::Info, format!("{} · esfuerzo medio · {} imágenes · hasta {remaining} tokens de salida", model.name, images.len()));
    'turns: for turn in 1..=MAX_CALLS + 2 {
        if budget.cancel.stopped() {
            return Err("Cancelado".into());
        }
        if remaining < 1024 || start.elapsed() >= Duration::from_secs(120) {
            log(LogKind::Info, "Presupuesto agotado".into());
            break;
        }
        params.max_tokens = remaining.min(budget.output_limit());
        log(LogKind::Info, format!("Petición {turn} · {} · esperando respuesta…", model.name));
        let t0 = std::time::Instant::now();
        let request = send(params.clone());
        let mut request = std::pin::pin!(request);
        let mut msg = loop {
            if budget.cancel.stopped() {
                return Err("Cancelado".into());
            }
            if start.elapsed() >= Duration::from_secs(120) {
                if attempts.best.is_none() {
                    return Err("Se agotaron los 120 s del dibujo.".into());
                }
                break 'turns;
            }
            match tokio::time::timeout(Duration::from_millis(100), request.as_mut()).await {
                Err(_) => continue,
                Ok(Ok(m)) => break m,
                Ok(Err(e)) => {
                    let e = call_error(e);
                    log(LogKind::Fail, e.clone());
                    if attempts.best.is_some() {
                        break 'turns;
                    }
                    return Err(e);
                }
            }
        };
        let u = Usage {
            input: msg.usage.input_tokens,
            output: msg.usage.output_tokens,
            read: msg.usage.cache_read_input_tokens.unwrap_or(0),
            written: msg.usage.cache_creation_input_tokens.unwrap_or(0),
        };
        remaining -= u.output;
        cost += u.estimate(model);
        log(
            LogKind::Info,
            format!(
                "Petición {turn} · {:.2} s · tokens: {} entrada, {} salida, caché {} leídos y {} escritos · {:.6} $ estimados (acumulado {:.6} $)",
                t0.elapsed().as_secs_f32(),
                u.input,
                u.output,
                u.read,
                u.written,
                u.estimate(model),
                cost
            ),
        );
        for b in &msg.content {
            match b {
                BetaContentBlock::Thinking(t) if !t.thinking.trim().is_empty() => log(LogKind::Think, t.thinking.trim().to_owned()),
                BetaContentBlock::Text(t) if !t.text.trim().is_empty() => log(LogKind::Say, t.text.trim().to_owned()),
                BetaContentBlock::ToolUse(u) => {
                    let p = u.input.get("programa").and_then(|v| v.as_str()).map_or_else(|| u.input.to_string(), str::to_owned);
                    log(LogKind::Program, p.trim().to_owned());
                }
                _ => {}
            }
        }
        match msg.stop_reason {
            Some(BetaStopReason::Refusal) => return Err(format!("Claude {} no ha querido procesar este dibujo.", model.name)),
            Some(BetaStopReason::MaxTokens) if attempts.best.is_none() => {
                return Err("La respuesta de Claude se ha cortado (dibujo demasiado grande): prueba con una zona más pequeña.".into());
            }
            Some(BetaStopReason::ToolUse) | Some(BetaStopReason::PauseTurn) => {}
            // Ha terminado (o se ha cortado después de un programa bueno).
            _ => break,
        }
        // Lo anterior al último bloque `fallback` es del modelo que rechazó:
        // la API no lo admite de vuelta. Los textos vacíos, tampoco.
        if let Some(i) = msg.content.iter().rposition(|b| b.kind() == "fallback") {
            msg.content.drain(..=i);
        }
        msg.content.retain(|b| !matches!(b, BetaContentBlock::Text(t) if t.text.trim().is_empty()));
        let uses: Vec<_> = msg.tool_uses().cloned().collect();
        params = params.add_message(msg);
        if uses.is_empty() {
            // `pause_turn`: se le devuelve tal cual para que siga.
            continue;
        }
        let mut results: Vec<BetaContentBlockParam> = Vec::new();
        for call in &uses {
            if calls >= MAX_CALLS {
                break 'turns;
            }
            if call.name != tool.name {
                return Err("Claude solicitó una herramienta desconocida.".into());
            }
            if attempts.repeated(&call.input) {
                log(LogKind::Info, "Programa repetido. Se detiene la revisión.".into());
                attempts.stalled = 2;
                break;
            }
            calls += 1;
            let result = run(&call.input);
            let clean = attempts.record(&call.input, &result);
            let ok = result.errors == 0;
            let reply = result.feedback;
            log(if ok { LogKind::Ok } else { LogKind::Fail }, reply.split("\n\nInforme").next().unwrap_or(&reply).trim().to_owned());
            progress(format!("intento {calls}: {} errores, {} avisos", result.errors, result.warnings));
            if clean {
                break 'turns;
            }
            if ok {
                results.push(call.result(reply).into());
            } else {
                last_fail = reply.clone();
                results.push(call.error_result(reply).into());
            }
        }
        if calls >= MAX_CALLS {
            break;
        }
        if attempts.stalled >= 2 || (attempts.best.is_some() && attempts.stalled > 0) {
            if budget.auto && model.id == CLAUDE_MODELS[0].id && attempts.best.is_none() {
                // Reiniciar sin reutilizar bloques de razonamiento de otro modelo.
                model = &CLAUDE_MODELS[1];
                params = base.clone().model(model.id).add_beta("server-side-fallback-2026-07-01").fallbacks(BetaFallbacksParam::Default);
                attempts = Attempts::default();
                log(LogKind::Info, "Sin progreso con Haiku. Segundo intento con Sonnet.".into());
                continue;
            }
            log(LogKind::Info, "Sin mejora. Fin de la revisión.".into());
            break;
        }
        params = params.add_message(BetaMessageParam::user(results));
    }
    attempts.best.map(|(_, input)| input).ok_or_else(|| {
        let first_error = last_fail.lines().find(|l| l.starts_with("- ")).unwrap_or("").trim_start_matches("- ").to_owned();
        if first_error.is_empty() {
            "Claude no ha terminado el diagrama.".to_owned()
        } else {
            format!("Claude no ha conseguido un diagrama sin errores (el último: {first_error}).")
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revisiones_simuladas() {
        use serde_json::json;
        // Cada propuesta indica programa, errores y avisos. Fallará si se
        // intenta pedir una confirmación o se supera la secuencia prevista.
        let simulate = |steps: &[(&str, usize, usize)], auto: bool| {
            let mut cursor = 0;
            let mut models = Vec::new();
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            let result = rt.block_on(tool_loop(
                |params| {
                    let model = serde_json::to_value(&params.model).unwrap();
                    models.push(model.clone());
                    let (program, _, _) = steps[cursor];
                    cursor += 1;
                    std::future::ready(Ok(serde_json::from_value(json!({
                        "id": "m", "type":"message", "model": model, "role":"assistant",
                        "stop_reason":"tool_use", "stop_sequence":null,
                        "content":[{"type":"tool_use","id":format!("u{cursor}"),"name":"compilar","input":{"programa":program}}],
                        "usage":{"input_tokens":120,"output_tokens":30}
                    }))
                    .unwrap()))
                },
                &CLAUDE_MODELS[0],
                "sistema".into(),
                "dibujo".into(),
                vec![],
                ToolSpec { name: "compilar", description: "prueba", schema: crate::cleanup::tool_schema() },
                Budget { strokes: 10, auto, cancel: Cancel::default() },
                |input| {
                    let (_, errors, warnings) = *steps.iter().find(|s| input["programa"] == s.0).unwrap();
                    Validation { errors, warnings, feedback: "informe".into() }
                },
                &|_| {},
                &|_, _| {},
            ));
            assert_eq!(cursor, steps.len());
            (result.map(|v| v["programa"].as_str().unwrap().to_owned()), models)
        };
        assert_eq!(simulate(&[("a", 0, 0)], false).0.unwrap(), "a");
        assert_eq!(simulate(&[("a", 1, 0), ("b", 0, 0)], false).0.unwrap(), "b");
        assert_eq!(simulate(&[("a", 0, 3), ("b", 0, 1), ("c", 1, 0)], true).0.unwrap(), "b");
        assert!(simulate(&[("a", 1, 0), (" a ", 1, 0)], false).0.is_err());
        let (result, models) = simulate(&[("a", 1, 0), ("a", 1, 0), ("b", 0, 0)], true);
        assert_eq!(result.unwrap(), "b");
        assert_eq!(models[2], CLAUDE_MODELS[1].id);
        assert!(simulate(&[("a", 7, 0), ("b", 6, 0), ("c", 5, 0), ("d", 4, 0), ("e", 3, 0), ("f", 2, 0)], false).0.is_err());
    }

    #[test]
    fn cancela_peticion_en_curso_sin_otra_llamada() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let cancel = Cancel::default();
        let pending = cancel.clone();
        let result = rt.block_on(async {
            let work = tool_loop(
                |_| {
                    let pending = pending.clone();
                    async move {
                        pending.stop();
                        std::future::pending().await
                    }
                },
                &CLAUDE_MODELS[0],
                "sistema".into(),
                "dibujo".into(),
                vec![],
                ToolSpec { name: "compilar", description: "prueba", schema: crate::cleanup::tool_schema() },
                Budget { strokes: 10, auto: false, cancel },
                |_| panic!("no debe compilar"),
                &|_| {},
                &|_, _| {},
            );
            tokio::time::timeout(Duration::from_secs(2), work).await.unwrap()
        });
        assert_eq!(result.unwrap_err(), "Cancelado");
    }

    #[test]
    fn presupuesto_y_coste() {
        let mut b = Budget { strokes: 1, auto: false, cancel: Cancel::default() };
        assert_eq!(b.output_limit(), 4224);
        b.strokes = usize::MAX;
        assert_eq!(b.output_limit(), 32000);
        let u = Usage { input: 1000, output: 100, read: 1000, written: 100 };
        assert!((u.estimate(&CLAUDE_MODELS[0]) - 0.0001725).abs() < 1e-10);
        let other = b.cancel.clone();
        other.stop();
        assert!(b.cancel.stopped());
    }

    #[test]
    fn el_archivo_de_tokens_solo_lo_lee_el_usuario() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Pizarra").join("tokens.json");
        let mut t = TokenFile { keychain_checked: true, ..Default::default() };
        *t.slot(Provider::Anthropic) = Some("sk-ant-uno".into());
        write_tokens(&path, &t).unwrap();
        assert_eq!(read_tokens(&path).unwrap(), t);
        // Sobrescribir no deja temporales ni cambia los permisos.
        *t.slot(Provider::OpenAi) = Some("sk-dos".into());
        write_tokens(&path, &t).unwrap();
        assert_eq!(read_tokens(&path).unwrap().openai.as_deref(), Some("sk-dos"));
        assert_eq!(std::fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
            assert_eq!(std::fs::metadata(path.parent().unwrap()).unwrap().permissions().mode() & 0o777, 0o700);
        }
        // Un archivo antiguo o a medias no rompe nada.
        assert_eq!(serde_json::from_str::<TokenFile>("{}").unwrap(), TokenFile::default());
    }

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
        assert_eq!(s.ai_claude_model, "claude-haiku-5-5");
    }

    #[test]
    fn modelo_desconocido_cae_en_el_recomendado() {
        assert_eq!(claude_model("claude-sonnet-5-5").name, "Sonnet 5.5");
        assert_eq!(claude_model("claude-viejo").id, CLAUDE_MODELS[0].id);
        // Quien tuviera Opus guardado pasa a Haiku.
        assert_eq!(claude_model("claude-opus-5-5").id, "claude-haiku-5-5");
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
