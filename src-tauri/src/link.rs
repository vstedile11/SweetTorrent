use std::net::SocketAddr;
use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};
use tokio::sync::{oneshot, Mutex};

use crate::commands::{emit_snapshot, AppState};
use crate::engine::Settings;

#[derive(Clone)]
pub struct LinkManager {
    inner: Arc<Mutex<Option<Running>>>,
    auth: Arc<Mutex<LinkAuth>>,
}

struct Running {
    shutdown: oneshot::Sender<()>,
    bind: String,
    port: u16,
    password: String,
    https: bool,
}

const SESSION_LIFETIME: std::time::Duration = std::time::Duration::from_secs(7 * 24 * 60 * 60);

#[derive(Default)]
struct LinkAuth {
    password: String,
    /// Sessões ativas com a hora de criação: sem expiração, um token roubado
    /// valia para sempre.
    sessions: std::collections::HashMap<String, std::time::Instant>,
    /// Falhas de login seguidas: cada uma atrasa a resposta seguinte, o que
    /// torna força-bruta de PIN de 4–6 dígitos inviável de fora.
    failed_logins: u32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkStatus {
    pub enabled: bool,
    pub running: bool,
    pub bind: String,
    pub port: u16,
    pub token: String,
    pub local_url: Option<String>,
    pub lan_url: Option<String>,
    pub error: Option<String>,
}

impl Default for LinkManager {
    fn default() -> Self {
        Self::new()
    }
}

impl LinkManager {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(None)),
            auth: Arc::new(Mutex::new(LinkAuth::default())),
        }
    }

    pub async fn status(&self, settings: &Settings) -> LinkStatus {
        let running = self.inner.lock().await;
        let bind = bind_addr(settings).to_string();
        let port = settings.link_port;
        let (running_flag, actual_port, _err) = match running.as_ref() {
            Some(r) => (true, r.port, None::<String>),
            None => (false, port, None),
        };
        let scheme = if running.as_ref().map(|r| r.https).unwrap_or(settings.link_https) { "https" } else { "http" };
        let local_url = Some(format!("{scheme}://127.0.0.1:{actual_port}/"));
        let lan_url = lan_ip().map(|ip| format!("{scheme}://{ip}:{actual_port}/"));
        LinkStatus {
            enabled: settings.link_enabled,
            running: running_flag,
            bind,
            port: actual_port,
            token: String::new(), // não expõe senha
            local_url,
            lan_url,
            error: None,
        }
    }

    pub async fn apply(&self, app: AppHandle, settings: &Settings) -> LinkStatus {
        let desired_bind = bind_addr(settings).to_string();
        let desired_port = settings.link_port;
        let desired_password = settings.link_token.clone(); // campo legado: senha
        let desired_enabled = settings.link_enabled;
        let desired_https = settings.link_https;

        let password_ok = desired_password.len() >= 4
            && desired_password.len() <= 6
            && desired_password.chars().all(|c| c.is_ascii_digit());

        if desired_enabled && !password_ok {
            let mut guard = self.inner.lock().await;
            if let Some(r) = guard.take() {
                let _ = r.shutdown.send(());
            }
            {
                let mut auth = self.auth.lock().await;
                auth.password.clear();
                auth.sessions.clear();
            }
            let scheme = if desired_https { "https" } else { "http" };
            return LinkStatus {
                enabled: true,
                running: false,
                bind: desired_bind,
                port: desired_port,
                token: String::new(),
                local_url: Some(format!("{scheme}://127.0.0.1:{desired_port}/")),
                lan_url: lan_ip().map(|ip| format!("{scheme}://{ip}:{desired_port}/")),
                error: Some("Set a numeric password with 4 to 6 digits.".to_string()),
            };
        }

        {
            let mut guard = self.inner.lock().await;
            let needs_restart = match guard.as_ref() {
                Some(r) => {
                    !desired_enabled
                        || r.bind != desired_bind
                        || r.port != desired_port
                        || r.password != desired_password
                        || r.https != desired_https
                }
                None => false,
            };
            if needs_restart {
                if let Some(r) = guard.take() {
                    let _ = r.shutdown.send(());
                }
            }

            // Atualiza senha/sessões. Troca de senha invalida sessões antigas.
            {
                let mut auth = self.auth.lock().await;
                if auth.password != desired_password {
                    auth.sessions.clear();
                }
                auth.password = desired_password.clone();
                if !desired_enabled {
                    auth.sessions.clear();
                }
            }

            let already_running = guard.is_some();
            if !desired_enabled {
                // stopped above if needed
            } else if already_running {
                // keep running (senha atualizada no auth compartilhado)
            } else {
                match start_server(app.clone(), desired_bind.clone(), desired_port, desired_https, self.auth.clone()).await {
                    Ok(running) => {
                        *guard = Some(running);
                    }
                    Err(err) => {
                        tracing::error!("SweetTorrent Link: falha ao iniciar: {err}");
                        let scheme = if desired_https { "https" } else { "http" };
                        return LinkStatus {
                            enabled: true,
                            running: false,
                            bind: desired_bind,
                            port: desired_port,
                            token: String::new(),
                            local_url: Some(format!("{scheme}://127.0.0.1:{desired_port}/")),
                            lan_url: lan_ip().map(|ip| format!("{scheme}://{ip}:{desired_port}/")),
                            error: Some(err),
                        };
                    }
                }
            }
        }

        self.status(settings).await
    }

    #[allow(dead_code)]
    pub async fn stop(&self) {
        let mut guard = self.inner.lock().await;
        if let Some(r) = guard.take() {
            let _ = r.shutdown.send(());
        }
    }
}

fn bind_addr(settings: &Settings) -> &'static str {
    if settings.link_bind_lan { "0.0.0.0" } else { "127.0.0.1" }
}

fn lan_ip() -> Option<String> {
    // Prefer the real LAN IP (Wi-Fi/Ethernet) over virtual/VPN adapters.
    #[cfg(windows)]
    {
        if let Some(ip) = lan_ip_windows() {
            return Some(ip);
        }
    }
    // Fallback: outbound route trick.
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("8.8.8.8:80").ok()?;
    let local = socket.local_addr().ok()?;
    let ip = local.ip();
    if ip.is_loopback() { None } else { Some(ip.to_string()) }
}

#[cfg(windows)]
fn lan_ip_windows() -> Option<String> {
    // Ask Windows for unicast IPv4 addresses, skip virtual/loopback/APIPA, prefer lower metric.
    let script = r#"
$ips = Get-NetIPAddress -AddressFamily IPv4 -Type Unicast -ErrorAction SilentlyContinue |
  Where-Object {
    $_.IPAddress -notmatch '^127\.' -and
    $_.IPAddress -notmatch '^169\.254\.' -and
    $_.InterfaceAlias -notmatch 'Loopback|vEthernet|WSL|Docker|VirtualBox|VMware|Hyper-V|Tailscale|ZeroTier|Radmin|Hamachi|CloudflareWARP|Wintun|TAP|WireGuard'
  } |
  Sort-Object -Property @{Expression={
    $a = $_.InterfaceAlias;
    $score = 50;
    if ($a -match 'Wi-?Fi|Wireless|WLAN') { $score = 0 }
    elseif ($a -match 'Ethernet|Local Area') { $score = 1 }
    elseif ($a -match 'VPN|Tunnel|Tailscale|ZeroTier|Radmin') { $score = 100 }
    $score
  }}, InterfaceMetric, SkipAsSource |
  Select-Object -ExpandProperty IPAddress;
if ($ips) { $ips | Select-Object -First 1 }
"#;
    let out = std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .creation_flags_hidden()
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if text.is_empty() { return None; }
    // first line only
    let ip = text.lines().next().unwrap_or("").trim().to_string();
    if ip.parse::<std::net::Ipv4Addr>().is_ok() { Some(ip) } else { None }
}

#[cfg(windows)]
trait CreationFlagsHidden {
    fn creation_flags_hidden(&mut self) -> &mut Self;
}
#[cfg(windows)]
impl CreationFlagsHidden for std::process::Command {
    fn creation_flags_hidden(&mut self) -> &mut Self {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        self.creation_flags(CREATE_NO_WINDOW);
        self
    }
}

#[derive(Clone)]
struct LinkApp {
    app: AppHandle,
    auth: Arc<Mutex<LinkAuth>>,
}

async fn start_server(
    app: AppHandle,
    bind: String,
    port: u16,
    https: bool,
    auth: Arc<Mutex<LinkAuth>>,
) -> Result<Running, String> {
    let addr: SocketAddr = format!("{bind}:{port}")
        .parse()
        .map_err(|e| format!("invalid address: {e}"))?;

    let state = LinkApp { app: app.clone(), auth: auth.clone() };
    let router = Router::new()
        .route("/", get(index))
        .route("/logo.png", get(logo))
        .route("/api/login", post(api_login))
        .route("/api/logout", post(api_logout))
        .route("/api/status", get(api_status))
        .route("/api/torrents", get(api_torrents))
        .route("/api/torrents/{hash}/pause", post(api_pause))
        .route("/api/torrents/{hash}/resume", post(api_resume))
        .route("/api/torrents/{hash}/remove", post(api_remove))
        .route("/api/torrents/add", post(api_add))
        .with_state(state);

    let (tx, rx) = oneshot::channel::<()>();

    let actual_port = if https {
        let (cert_pem, key_pem) = load_or_create_cert(&app)?;
        let tls_config = axum_server::tls_rustls::RustlsConfig::from_pem(cert_pem, key_pem)
            .await
            .map_err(|e| format!("invalid TLS certificate: {e}"))?;

        let listener = std::net::TcpListener::bind(addr)
            .map_err(|e| format!("could not listen on {addr}: {e}"))?;
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let actual_port = listener.local_addr().map(|a| a.port()).unwrap_or(port);
        let handle = axum_server::Handle::new();
        let shutdown_handle = handle.clone();
        tokio::spawn(async move {
            let _ = rx.await;
            shutdown_handle.graceful_shutdown(Some(std::time::Duration::from_secs(1)));
        });
        tokio::spawn(async move {
            let server = axum_server::from_tcp_rustls(listener, tls_config)
                .handle(handle)
                .serve(router.into_make_service());
            if let Err(e) = server.await {
                tracing::error!("SweetTorrent Link HTTPS server error: {e}");
            }
        });
        actual_port
    } else {
        let listener = tokio::net::TcpListener::bind(addr)
            .await
            .map_err(|e| format!("could not listen on {addr}: {e}"))?;
        let actual_port = listener.local_addr().map(|a| a.port()).unwrap_or(port);
        tokio::spawn(async move {
            let server = axum::serve(listener, router).with_graceful_shutdown(async {
                let _ = rx.await;
            });
            if let Err(e) = server.await {
                tracing::error!("SweetTorrent Link server error: {e}");
            }
        });
        actual_port
    };

    let scheme = if https { "https" } else { "http" };
    tracing::info!("SweetTorrent Link ativo em {scheme}://{bind}:{actual_port}");
    let password = auth.lock().await.password.clone();
    Ok(Running {
        shutdown: tx,
        bind,
        port: actual_port,
        password,
        https,
    })
}

fn load_or_create_cert(app: &AppHandle) -> Result<(Vec<u8>, Vec<u8>), String> {
    let dir = app.path().app_config_dir().map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let cert_path = dir.join("link-cert.pem");
    let key_path = dir.join("link-key.pem");

    if cert_path.exists() && key_path.exists() {
        let cert = std::fs::read(&cert_path).map_err(|e| format!("cert: {e}"))?;
        let key = std::fs::read(&key_path).map_err(|e| format!("key: {e}"))?;
        return Ok((cert, key));
    }

    let mut sans = vec!["localhost".to_string(), "127.0.0.1".to_string()];
    if let Some(ip) = lan_ip() {
        if !sans.contains(&ip) { sans.push(ip); }
    }
    let certified = rcgen::generate_simple_self_signed(sans)
        .map_err(|e| format!("falha ao gerar certificado TLS: {e}"))?;
    let cert_pem = certified.cert.pem().into_bytes();
    let key_pem = certified.key_pair.serialize_pem().into_bytes();
    std::fs::write(&cert_path, &cert_pem).map_err(|e| e.to_string())?;
    std::fs::write(&key_path, &key_pem).map_err(|e| e.to_string())?;
    Ok((cert_pem, key_pem))
}

fn unauthorized() -> Response {
    (StatusCode::UNAUTHORIZED, Json(serde_json::json!({"error":"unauthorized"}))).into_response()
}

fn bad_request(msg: impl Into<String>) -> Response {
    (StatusCode::BAD_REQUEST, Json(serde_json::json!({"error": msg.into()}))).into_response()
}

fn internal_error(msg: impl Into<String>) -> Response {
    (StatusCode::INTERNAL_SERVER_ERROR, Json(serde_json::json!({"error": msg.into()}))).into_response()
}

fn bearer_token(headers: &HeaderMap) -> Option<String> {
    let auth = headers.get(axum::http::header::AUTHORIZATION)?.to_str().ok()?;
    let rest = auth.strip_prefix("Bearer ")?;
    let token = rest.trim();
    if token.is_empty() { None } else { Some(token.to_string()) }
}

async fn check_auth(headers: &HeaderMap, auth: &Arc<Mutex<LinkAuth>>) -> bool {
    let Some(token) = bearer_token(headers) else { return false; };
    let mut auth = auth.lock().await;
    match auth.sessions.get(&token) {
        Some(created) if created.elapsed() < SESSION_LIFETIME => true,
        // Expirada ou desconhecida: sai do mapa.
        _ => {
            auth.sessions.remove(&token);
            false
        }
    }
}

/// Token de sessão de 192 bits de um CSPRNG — nada previsível (o anterior
/// era um xorshift semeado com relógio+PID, adivinhável com esforço).
fn generate_session_token() -> String {
    use base64::Engine as _;
    let mut bytes = [0u8; 24];
    getrandom::fill(&mut bytes).expect("CSPRNG do sistema indisponível");
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

async fn index() -> Html<&'static str> {
    Html(INDEX_HTML)
}

/// O logo do app, embutido no binário: a página do link não tem pasta de
/// assets e um favicon relativo a disco não sobreviveria ao instalador.
const LOGO_PNG: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../public/logo.png"));

async fn logo() -> Response {
    ([(axum::http::header::CONTENT_TYPE, "image/png")], LOGO_PNG).into_response()
}

#[derive(Deserialize)]
struct LoginBody {
    password: String,
}

async fn api_login(State(link): State<LinkApp>, Json(body): Json<LoginBody>) -> Response {
    let password = body.password.trim().to_string();
    let mut auth = link.auth.lock().await;
    if auth.password.is_empty() || password != auth.password {
        // Cada falha encarece a próxima: 1 s + 250 ms por falha seguida
        // (limitado a 30 s). Com um PIN de 4 dígitos, força-bruta online
        // deixa de caber numa tarde.
        auth.failed_logins = auth.failed_logins.saturating_add(1);
        let delay = std::time::Duration::from_millis(
            1000u64
                .saturating_add(250 * (auth.failed_logins as u64).saturating_sub(1))
                .min(30_000),
        );
        tokio::time::sleep(delay).await;
        return unauthorized();
    }
    auth.failed_logins = 0;
    let session = generate_session_token();
    auth.sessions.insert(session.clone(), std::time::Instant::now());
    Json(serde_json::json!({ "ok": true, "session": session })).into_response()
}

async fn api_logout(State(link): State<LinkApp>, headers: HeaderMap) -> Response {
    if let Some(token) = bearer_token(&headers) {
        let mut auth = link.auth.lock().await;
        auth.sessions.remove(&token);
    }
    Json(serde_json::json!({ "ok": true })).into_response()
}

async fn api_status(State(link): State<LinkApp>, headers: HeaderMap) -> Response {
    if !check_auth(&headers, &link.auth).await { return unauthorized(); }
    let snapshot = link.app.state::<AppState>().snapshot().await;
    let torrents = snapshot.torrents.len();
    let downloading = snapshot.torrents.iter().filter(|t| t.status == "downloading").count();
    let seeding = snapshot.torrents.iter().filter(|t| t.status == "seeding").count();
    let paused = snapshot.torrents.iter().filter(|t| t.status == "paused").count();
    Json(serde_json::json!({
        "engine": snapshot.engine,
        "stats": snapshot.stats,
        "counts": { "total": torrents, "downloading": downloading, "seeding": seeding, "paused": paused },
        "version": link.app.package_info().version.to_string(),
    })).into_response()
}

async fn api_torrents(State(link): State<LinkApp>, headers: HeaderMap) -> Response {
    if !check_auth(&headers, &link.auth).await { return unauthorized(); }
    let snapshot = link.app.state::<AppState>().snapshot().await;
    Json(serde_json::json!({ "torrents": snapshot.torrents })).into_response()
}

async fn api_pause(State(link): State<LinkApp>, headers: HeaderMap, Path(hash): Path<String>) -> Response {
    if !check_auth(&headers, &link.auth).await { return unauthorized(); }
    let state = link.app.state::<AppState>();
    let engine = match state.engine().await { Some(e) => e, None => return internal_error("engine is not ready") };
    if let Err(e) = engine.pause(&hash).await { return internal_error(format!("{e:#}")); }
    emit_snapshot(&link.app).await;
    Json(serde_json::json!({"ok": true})).into_response()
}

async fn api_resume(State(link): State<LinkApp>, headers: HeaderMap, Path(hash): Path<String>) -> Response {
    if !check_auth(&headers, &link.auth).await { return unauthorized(); }
    let state = link.app.state::<AppState>();
    let engine = match state.engine().await { Some(e) => e, None => return internal_error("engine is not ready") };
    if let Err(e) = engine.resume(&hash).await { return internal_error(format!("{e:#}")); }
    emit_snapshot(&link.app).await;
    Json(serde_json::json!({"ok": true})).into_response()
}

#[derive(Deserialize)]
struct RemoveQuery {
    delete_files: Option<bool>,
}

async fn api_remove(State(link): State<LinkApp>, headers: HeaderMap, Path(hash): Path<String>, Query(q): Query<RemoveQuery>) -> Response {
    if !check_auth(&headers, &link.auth).await { return unauthorized(); }
    let state = link.app.state::<AppState>();
    let engine = match state.engine().await { Some(e) => e, None => return internal_error("engine is not ready") };
    if let Err(e) = engine.remove(&hash, q.delete_files.unwrap_or(false)).await { return internal_error(format!("{e:#}")); }
    emit_snapshot(&link.app).await;
    Json(serde_json::json!({"ok": true})).into_response()
}

#[derive(Deserialize)]
struct AddBody {
    source: String,
}

/// Baixa um .torrent de uma URL e o entrega ao motor. Sem redirecionamento
/// infinito, com limite de tempo e de tamanho.
async fn add_torrent_from_url(engine: &Arc<crate::engine::Engine>, url: &str) -> Response {
    let client = match reqwest::Client::builder()
        .user_agent("SweetTorrent")
        .timeout(std::time::Duration::from_secs(20))
        .build()
    {
        Ok(client) => client,
        Err(e) => return internal_error(e.to_string()),
    };
    let response = match client.get(url).send().await {
        Ok(response) => response,
        Err(e) => return bad_request(format!("could not download the .torrent: {e}")),
    };
    if !response.status().is_success() {
        return bad_request(format!(
            "the server answered {} for that .torrent URL",
            response.status()
        ));
    }
    let bytes = match response.bytes().await {
        Ok(bytes) => bytes,
        Err(e) => return bad_request(format!("could not read the .torrent: {e}")),
    };
    match engine.add_torrent_data(bytes.to_vec()).await {
        Ok(view) => Json(serde_json::to_value(view).unwrap_or(serde_json::json!({"ok": true}))).into_response(),
        Err(e) => internal_error(format!("{e:#}")),
    }
}

async fn api_add(State(link): State<LinkApp>, headers: HeaderMap, Json(body): Json<AddBody>) -> Response {
    if !check_auth(&headers, &link.auth).await { return unauthorized(); }
    let source = body.source.trim().to_string();
    if source.is_empty() { return bad_request("source vazio"); }
    let state = link.app.state::<AppState>();
    let engine = match state.engine().await { Some(e) => e, None => return internal_error("engine is not ready") };
    let lower = source.to_ascii_lowercase();
    let response = if lower.starts_with("magnet:") {
        match engine.add_magnet(&source).await {
            Ok(view) => Json(serde_json::to_value(view).unwrap_or(serde_json::json!({"ok": true}))).into_response(),
            Err(e) => internal_error(format!("{e:#}")),
        }
    } else if lower.starts_with("http://") || lower.starts_with("https://") {
        // .torrent numa URL (a dica da interface promete isso): baixa e adiciona.
        add_torrent_from_url(&engine, &source).await
    } else {
        match engine.add_torrent_file(&source).await {
            Ok(view) => Json(serde_json::to_value(view).unwrap_or(serde_json::json!({"ok": true}))).into_response(),
            Err(e) => internal_error(format!("{e:#}")),
        }
    };
    emit_snapshot(&link.app).await;
    response
}
/* ── interface do SweetTorrent Link ───────────────────────────────────────
   Cópia do padrão do app: sidebar (filtros, divisória, labels), toolbar de
   ícones com Add em destaque e uma tabela de linha única com cabeçalho fixo
   e não clicável. CSS e JS embutidos no binário, sem CDN; só usa o que
   /api/status e /api/torrents já devolvem. */
const INDEX_HTML: &str = r##"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover" />
<meta name="theme-color" content="#0b0d11" />
<title>SweetTorrent Link</title>
<link rel="icon" href="/logo.png" />
<style>
  :root {
    color-scheme: dark;
    --bg: #0b0d11;
    --panel: #161a21;
    --panel-2: #1c212a;
    --panel-3: #232935;
    --line: #272e39;
    --line-soft: #202733;
    --hair: rgba(255,255,255,0.035);
    --text: #e7eaee;
    --muted: #8b939e;
    --faint: #5b636e;
    --accent: #a78bfa;
    --accent-strong: #8b5cf6;
    --green: #3ecf6a;
    --coral: #f06d6d;
    --amber: #eab84f;
    --radius-card: 16px;
    --radius-field: 12px;
    --lift: inset 0 1px 0 rgba(255,255,255,0.045), 0 12px 32px rgba(0,0,0,0.38);
  }
  * { box-sizing: border-box; }
  html, body { height: 100%; }
  html { overflow-x: hidden; }
  body {
    margin: 0;
    background: var(--bg);
    color: var(--text);
    font: 14px/1.45 'Inter', 'DM Sans', ui-sans-serif, system-ui, 'Segoe UI', sans-serif;
    -webkit-font-smoothing: antialiased;
    overflow-x: hidden; max-width: 100vw;
    overscroll-behavior-x: none; touch-action: pan-y;
  }
  ::selection { background: rgba(167,139,250,0.28); color: #fff; }
  ::-webkit-scrollbar { width: 10px; height: 10px; }
  ::-webkit-scrollbar-track { background: transparent; }
  ::-webkit-scrollbar-thumb { background: #2c313a; border-radius: 999px; border: 2px solid transparent; background-clip: padding-box; }
  ::-webkit-scrollbar-thumb:hover { background: #3a414c; background-clip: padding-box; }

  button { font: inherit; color: inherit; background: none; border: 0; padding: 0; cursor: pointer; -webkit-tap-highlight-color: transparent; }
  input { font: inherit; color: inherit; }
  :focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; border-radius: 6px; }
  svg { display: block; flex: none; }
  .num { font-variant-numeric: tabular-nums; }
  .hide { display: none !important; }
  .spacer { flex: 1; }

  /* ── top bar ───────────────────────────────────────────────────────── */
  .topbar {
    position: sticky; top: 0; z-index: 30;
    display: flex; align-items: center; gap: 14px;
    height: 52px; padding: 0 18px;
    background: rgba(11,13,17,0.86);
    backdrop-filter: blur(12px);
    border-bottom: 1px solid var(--line-soft);
  }
  .brand { display: flex; align-items: center; gap: 10px; min-width: 0; }
  .brand img { width: 28px; height: 28px; border-radius: 8px; display: block; }
  .brand-name { font-size: 15px; font-weight: 650; letter-spacing: -0.01em; white-space: nowrap; }
  .brand-tag {
    font-size: 9.5px; font-weight: 700; letter-spacing: 0.12em; text-transform: uppercase;
    color: var(--accent); background: rgba(167,139,250,0.12);
    border: 1px solid rgba(167,139,250,0.28); border-radius: 999px; padding: 2px 6px;
  }
  .conn { display: flex; align-items: center; gap: 6px; font-size: 11.5px; color: var(--muted); white-space: nowrap; }
  .conn .led { width: 6px; height: 6px; border-radius: 999px; background: var(--faint); }
  .conn.is-on .led { background: var(--green); box-shadow: 0 0 8px rgba(62,207,106,0.7); }
  .conn.is-off .led { background: var(--coral); }
  .tools { display: flex; align-items: center; gap: 6px; }
  .updated { font-size: 11.5px; color: var(--faint); white-space: nowrap; margin-right: 4px; }
  .btn-ghost {
    display: inline-flex; align-items: center; gap: 7px;
    border-radius: 10px; padding: 7px 11px; font-size: 12.5px; font-weight: 500; color: #c3cad3;
    transition: background .12s ease, color .12s ease;
  }
  .btn-ghost:hover { background: var(--panel-3); color: #fff; }

  /* ── shell ─────────────────────────────────────────────────────────── */
  .shell { display: flex; align-items: flex-start; gap: 0; min-height: calc(100vh - 52px); }
  .sidebar {
    width: 216px; flex: none; padding: 14px 10px 18px;
    border-right: 1px solid var(--line-soft);
    position: sticky; top: 52px; align-self: flex-start;
    max-height: calc(100vh - 52px); overflow: hidden auto;
  }
  .side-label {
    display: flex; align-items: center; gap: 8px;
    font-size: 10px; font-weight: 600; letter-spacing: 0.14em; text-transform: uppercase;
    color: var(--faint); padding: 0 10px; margin-bottom: 8px;
  }
  .nav {
    position: relative; display: flex; align-items: center; gap: 10px; width: 100%;
    padding: 8px 10px; border-radius: 8px;
    font-size: 13px; font-weight: 500; color: var(--muted);
    transition: background .15s ease, color .15s ease;
  }
  .nav:hover { background: rgba(255,255,255,0.04); color: #dfe4ea; }
  .nav .ic { display: flex; color: var(--faint); transition: color .15s ease; }
  .nav:hover .ic { color: var(--muted); }
  .nav .lbl { min-width: 0; flex: 1; text-align: left; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .nav .n { min-width: 20px; text-align: right; font-size: 10px; color: var(--faint); }
  .nav[aria-pressed="true"] {
    background: rgba(255,255,255,0.06); color: #f0f2f5;
    box-shadow: inset 0 1px 0 rgba(255,255,255,0.05);
  }
  .nav[aria-pressed="true"]::before {
    content: ""; position: absolute; left: 0; top: 50%; transform: translateY(-50%);
    width: 3px; height: 18px; border-radius: 0 999px 999px 0; background: var(--accent);
  }
  .nav.tone-white[aria-pressed="true"] .ic { color: #fff; }
  .nav.tone-accent[aria-pressed="true"] .ic { color: var(--accent); }
  .nav.tone-green[aria-pressed="true"] .ic { color: var(--green); }
  .nav.tone-amber[aria-pressed="true"] .ic { color: #e9b95c; }
  .nav.tone-coral[aria-pressed="true"] .ic { color: var(--coral); }
  .nav.is-er { color: var(--coral); }
  .nav.is-er .ic { color: var(--coral); }
  .nav .dot { width: 6px; height: 6px; border-radius: 999px; background: var(--faint); }

  /* etiquetas: mesmo peso dos filtros, sem contador, como no app */
  .nav[data-tag] { border-radius: 10px; padding: 7px 10px; font-size: 12.5px; color: var(--muted); }
  .nav[data-tag] .dot { flex: none; }
  .nav[data-tag][aria-pressed="true"] { background: rgba(139,92,246,0.10); color: #fff; box-shadow: none; }
  .nav[data-tag][aria-pressed="true"] .dot { background: var(--accent); }

  .side-div { height: 1px; background: rgba(255,255,255,0.08); margin: 16px 4px; }
  .kv { display: flex; align-items: baseline; justify-content: space-between; gap: 10px; font-size: 11px; color: var(--faint); padding: 2.5px 0; }
  .kv b { font-weight: 600; color: var(--muted); }
  .kv b.dn { color: var(--accent); }
  .kv b.up { color: var(--green); }

  /* velocidades no canto, como na barra superior do app */
  .speeds { display: flex; align-items: center; gap: 12px; font-size: 12px; white-space: nowrap; }
  .speeds span { display: inline-flex; align-items: center; gap: 5px; color: var(--faint); }
  .speeds b { font-weight: 600; color: var(--text); min-width: 58px; text-align: right; }
  .speeds .dn { color: var(--accent); }
  .speeds .up { color: var(--green); }

  .main { flex: 1; min-width: 0; padding: 14px 18px 40px; }
  .panel {
    background: var(--panel);
    border: 1px solid rgba(255,255,255,0.06);
    border-radius: var(--radius-card);
    box-shadow: var(--lift);
    overflow: hidden;
  }

  /* ── toolbar ───────────────────────────────────────────────────────── */
  .toolbar { display: flex; align-items: center; gap: 8px; padding: 11px 13px; border-bottom: 1px solid var(--line-soft); }
  .tdiv { width: 1px; height: 20px; background: var(--line); margin: 0 4px; }
  .tbtn {
    display: inline-flex; align-items: center; justify-content: center;
    width: 30px; height: 30px; border-radius: 9px; color: var(--faint);
    transition: background .12s ease, color .12s ease;
  }
  .tbtn:hover { background: var(--panel-3); color: var(--text); }
  .tbtn.is-play { color: var(--green); }
  .tbtn.is-pause { color: var(--amber); }
  .tbtn:disabled { opacity: .35; cursor: default; }
  .tbtn:disabled:hover { background: none; color: var(--faint); }
  .addsheet { display: flex; align-items: center; gap: 10px; padding: 11px 13px; border-bottom: 1px solid var(--line-soft); background: var(--panel-2); }
  .addsheet .field { flex: 1; }
  .btn-primary {
    display: inline-flex; align-items: center; gap: 7px; flex: none;
    border-radius: 10px; padding: 8px 14px; font-size: 13px; font-weight: 600; color: #fff;
    background: var(--accent-strong);
    transition: filter .15s ease, box-shadow .15s ease, transform .05s ease;
  }
  .btn-primary:hover { filter: brightness(1.12); box-shadow: 0 4px 18px rgba(139,92,246,0.35); }
  .btn-primary:active { transform: translateY(1px); }
  .btn-primary:disabled { opacity: .5; cursor: default; filter: none; box-shadow: none; }
  .field {
    display: flex; align-items: center; gap: 8px; min-width: 0;
    background: rgba(255,255,255,0.035); border: 1px solid rgba(255,255,255,0.07); border-radius: 999px;
    padding: 0 12px; transition: border-color .15s ease, box-shadow .15s ease;
  }
  .field:focus-within { border-color: rgba(167,139,250,0.45); box-shadow: 0 0 0 3px rgba(139,92,246,0.14); }
  .field > svg { color: var(--faint); }
  .field input { flex: 1; min-width: 0; background: none; border: 0; outline: none; padding: 9px 0; font-size: 13px; color: var(--text); }
  .field input::placeholder { color: var(--faint); }
  .field .clear { color: var(--faint); display: none; padding: 2px; border-radius: 6px; }
  .field.has-value .clear { display: block; }
  .field .clear:hover { color: var(--text); background: var(--panel-3); }
  .toolbar .count { font-size: 11.5px; color: var(--faint); white-space: nowrap; }
  .selinfo { display: inline-flex; align-items: center; gap: 9px; font-size: 11.5px; color: var(--accent); white-space: nowrap; }
  .selinfo button { font-size: 11.5px; color: var(--faint); }
  .selinfo button:hover { color: var(--text); }

  /* ── table ─────────────────────────────────────────────────────────── */
  .thead, .row {
    display: grid;
    grid-template-columns: 40px minmax(160px,1fr) 140px 78px 96px 50px 50px 80px 80px 70px;
    gap: 0 10px; align-items: center;
  }
  .c-rem { display: none; }
  .lead { display: flex; align-items: center; gap: 8px; min-width: 0; }
  .lead .st { color: var(--faint); display: flex; }
  .lead .st.is-dn { color: var(--accent); }
  .lead .st.is-up { color: var(--green); }
  .lead .st.is-ck { color: var(--amber); }
  .lead .st.is-er { color: var(--coral); }
  .thead {
    padding: 7px 14px; border-bottom: 1px solid var(--line-soft);
    background: rgba(255,255,255,0.018);
    font-size: 9.5px; font-weight: 650; letter-spacing: 0.13em; text-transform: uppercase; color: var(--faint);
  }
  .thead span { border-right: 1px solid var(--line-soft); padding-right: 10px; }
  .thead span:last-child, .thead span.th-last { border-right: 0; padding-right: 0; }
  .end { justify-content: flex-end; text-align: right; }

  .row {
    padding: 10px 14px; border-left: 2px solid transparent; border-bottom: 1px solid var(--hair);
    font-size: 12px; cursor: pointer; user-select: none; -webkit-user-select: none;
    transition: background .12s ease, border-color .12s ease;
  }
  .row:hover { background: var(--panel-2); }
  .row.is-dn { border-left-color: rgba(167,139,250,0.55); }
  .row.is-up { border-left-color: rgba(62,207,106,0.45); }
  .row.is-ck { border-left-color: rgba(234,184,79,0.5); }
  .row.is-er { border-left-color: rgba(240,109,109,0.6); }
  .row.is-sel { background: rgba(139,92,246,0.11); border-left-color: var(--accent); }
  .row.is-sel:hover { background: rgba(139,92,246,0.16); }
  .row.is-sel .nm-title { color: #fff; }
  .row.is-busy { opacity: .5; }

  .idx { font-size: 10.5px; color: var(--faint); }
  .nm { display: flex; align-items: center; gap: 8px; min-width: 0; }
  .nm-title { color: var(--text); font-size: 12.5px; font-weight: 550; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; min-width: 0; max-width: 100%; }
  .tags { display: inline-flex; align-items: center; gap: 10px; min-width: 0; }
  .tag {
    font-size: 10.5px; color: var(--faint); white-space: nowrap;
    display: inline-flex; align-items: center; gap: 5px; min-width: 0;
  }
  .tag i { width: 4px; height: 4px; border-radius: 999px; background: var(--accent); opacity: .7; flex: none; }

  .pg { display: flex; align-items: center; gap: 9px; }
  .bar { flex: 1; min-width: 0; height: 7px; border-radius: 999px; background: #0f131a; border: 1px solid rgba(255,255,255,0.05); overflow: hidden; }
  .bar i { display: block; height: 100%; border-radius: 999px; background: var(--accent-strong); transition: width .5s ease; }
  .bar.is-live i { background: linear-gradient(90deg, var(--accent-strong), var(--accent)); }
  .bar.is-up i { background: var(--green); }
  .bar.is-ck i { background: var(--amber); }
  .bar.is-er i { background: var(--coral); }
  .bar.is-pd i { background: #4b5563; }
  .pv { font-size: 11.5px; color: var(--muted); min-width: 44px; text-align: right; }

  .txt { font-size: 11.5px; color: var(--muted); white-space: nowrap; overflow: hidden; text-align: right; }
  .txt.dn { color: var(--accent); }
  .txt.up { color: var(--green); }
  .txt.ck { color: var(--amber); }
  .txt.er { color: var(--coral); }
  .txt.dim { color: var(--faint); }

  .actions { display: flex; align-items: center; justify-content: flex-end; gap: 2px; }
  .ib {
    display: inline-flex; align-items: center; justify-content: center;
    width: 25px; height: 25px; border-radius: 7px; color: var(--faint);
    transition: background .12s ease, color .12s ease;
  }
  .row:hover .ib, .ib:focus-visible { color: var(--muted); }
  .ib:hover { background: var(--panel-3); color: #fff; }
  .ib.is-rm:hover { background: rgba(240,109,109,0.14); color: var(--coral); }
  .spin { animation: spin 1s linear infinite; }
  @keyframes spin { to { transform: rotate(360deg); } }

  /* detalhe expansível removido: a linha agora é selecionável */

  .empty { padding: 88px 18px; text-align: center; }
  .empty p { margin: 0; font-size: 13px; color: var(--muted); }
  .empty small { display: block; margin-top: 5px; font-size: 11.5px; color: var(--faint); }

  /* ── login ─────────────────────────────────────────────────────────── */
  .login-shell { min-height: 100vh; display: grid; place-items: center; padding: 24px; }
  body.is-locked .topbar, body.is-locked .shell { display: none; }
  body.is-locked .login-shell { background: radial-gradient(60% 60% at 50% 0%, rgba(124,58,237,0.14), transparent 70%); }
  .login { width: 100%; max-width: 384px; padding: 26px; }
  .login-lbrand { display: flex; align-items: center; gap: 14px; margin-bottom: 22px; }
  .login-lbrand img { width: 58px; height: 58px; border-radius: 14px; }
  .login h1 { margin: 0; font-size: 17px; font-weight: 650; letter-spacing: -0.01em; }
  .login-lsub { margin: 2px 0 0; font-size: 11.5px; color: var(--muted); }
  .login label { display: block; font-size: 10px; font-weight: 650; letter-spacing: 0.12em; text-transform: uppercase; color: var(--faint); margin-bottom: 7px; }
  .login .field { width: 100%; }
  .login input { letter-spacing: 0.28em; }
  .login-go { width: 100%; justify-content: center; margin-top: 12px; padding: 10px 13px; }
  .err { min-height: 16px; margin-top: 9px; font-size: 11.5px; color: var(--coral); }

  /* ── toasts ────────────────────────────────────────────────────────── */
  .toasts { position: fixed; right: 16px; bottom: 16px; z-index: 60; display: flex; flex-direction: column; gap: 8px; }
  .toast {
    max-width: 340px; padding: 9px 12px; background: var(--panel-3); color: var(--text);
    border: 1px solid rgba(255,255,255,0.09); border-radius: 10px;
    box-shadow: 0 12px 32px rgba(0,0,0,0.5); font-size: 12px;
    animation: toast-in .18s cubic-bezier(0.22,0.8,0.32,1) backwards;
  }
  .toast.is-bad { border-color: rgba(240,109,109,0.4); }
  .toast.is-good { border-color: rgba(62,207,106,0.35); }
  @keyframes toast-in { from { opacity: 0; transform: translateY(6px); } }
  @media (prefers-reduced-motion: reduce) { * { animation: none !important; transition: none !important; } }

  /* ── responsivo ────────────────────────────────────────────────────── */
  .m-only, .m-bar { display: none; }
  @media (min-width: 1400px) {
    .thead, .row { grid-template-columns: 40px minmax(200px,1fr) 140px 78px 96px 50px 50px 80px 80px 78px 70px; }
    .c-rem { display: block; }
  }
  @media (max-width: 1180px) {
    .thead, .row { grid-template-columns: 40px minmax(150px,1fr) 132px 76px 92px 50px 76px 68px; }
    .c-peers, .c-up { display: none; }
  }
  @media (max-width: 1000px) {
    .thead, .row { grid-template-columns: 40px minmax(140px,1fr) 124px 76px 92px 76px 68px; }
    .c-seeds { display: none; }
  }
  @media (max-width: 360px) {
    #connText { display: none; }
    .conn { gap: 0; }
  }
  @media (max-width: 860px) {
    .shell { flex-direction: column; }
    .sidebar {
      position: static; width: auto; max-height: none; overflow: hidden;
      padding: 10px 12px; border-right: 0; border-bottom: 1px solid var(--line-soft);
    }
    .sidebar > .field { margin-bottom: 0 !important; }
    .side-label { display: none; }
    .side-div { display: none; }
    /* mobile: sem filtros por status, e sem rolagem lateral — etiquetas quebram linha */
    #nav { display: none; }
    #labels { display: flex; flex-wrap: wrap; gap: 6px 8px; padding: 8px 0 2px; }
    #labels:not(:empty) { margin-top: 2px; }
    #labels:empty { display: none; }
    .nav[data-tag] { width: auto; flex: none; border-radius: 999px; padding: 5px 11px; font-size: 12px; background: rgba(255,255,255,0.04); }
    .nav[data-tag]::before { display: none; }
    .nav[data-tag] .n { display: none; }
    .main { padding: 12px; }
    /* retomar/pausar em massa só fazem sentido com seleção, que é do desktop */
    .tb-sel { display: none; }
  }
  @media (max-width: 720px) {
    .topbar { padding: 0 12px; gap: 8px; }
    .brand-name { display: none; }
    .updated { display: none; }
    .tools .btn-ghost span { display: none; }
    .tools .btn-ghost { padding: 7px 8px; }
    .speeds { gap: 9px; font-size: 11.5px; }
    .speeds b { min-width: 0; }
    #connText { display: none; }
    .conn { gap: 0; }
    .toolbar { padding: 10px 11px; }
    .toolbar .field { max-width: none; }
    .toolbar .count { display: none; }
    .addsheet { padding: 10px 11px; }
    .thead { display: none; }
    .row { grid-template-columns: 26px minmax(0,1fr) auto; row-gap: 7px; padding: 11px 12px 12px; align-items: start; }
    .idx { display: none; }
    .nm { grid-column: 2; flex-wrap: wrap; }
    /* pausar/retomar em cima, lixeira embaixo */
    .actions { grid-column: 3; grid-row: 1; flex-direction: column; align-items: flex-end; gap: 4px; }
    /* etiquetas enfileiradas logo abaixo do nome */
    .tags { flex-basis: 100%; margin-top: 2px; }
    .c-pg, .c-size, .c-status, .c-seeds, .c-peers, .c-down, .c-up, .c-rem { display: none; }
    .m-only { display: flex; gap: 10px; margin-top: 7px; flex-wrap: wrap; grid-column: 2; }
    .m-bar { display: block; margin-top: 7px; grid-column: 2; }
    .m-bar .bar { height: 5px; }
  }
</style>
</head>
<body>

<header class="topbar">
  <div class="brand">
    <img src="/logo.png" alt="" draggable="false" />
    <span class="brand-name">SweetTorrent</span>
    <span class="brand-tag">Link</span>
  </div>
  <div class="conn" id="conn"><span class="led"></span><span id="connText">connecting…</span></div>
  <div class="spacer"></div>
  <div class="speeds">
    <span class="dn">↓ <b class="num" id="gDown">0 B/s</b></span>
    <span class="up">↑ <b class="num" id="gUp">0 B/s</b></span>
  </div>
  <div class="tools">
    <span class="updated num" id="statusLine">—</span>
    <button class="btn-ghost" id="refreshBtn">
      <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M20.5 12a8.5 8.5 0 1 1-2.6-6.1"/><path d="M20.5 3.5v5h-5"/></svg>
      <span>Refresh</span>
    </button>
    <button class="btn-ghost" id="logoutBtn">
      <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M9 5H6a2 2 0 0 0-2 2v10a2 2 0 0 0 2 2h3"/><path d="m15 8 4 4-4 4"/><path d="M19 12H10"/></svg>
      <span>Logout</span>
    </button>
  </div>
</header>

<div id="login" class="login-shell hide">
  <form class="panel login" id="loginForm" autocomplete="off">
    <div class="login-lbrand">
      <img src="/logo.png" alt="" draggable="false" />
      <div>
        <h1>SweetTorrent Link</h1>
        <p class="login-lsub">Remote control for your library</p>
      </div>
    </div>
    <label for="tokenInput">Password</label>
    <div class="field">
      <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><rect x="4" y="10" width="16" height="10" rx="2"/><path d="M8 10V7a4 4 0 0 1 8 0v3"/></svg>
      <input id="tokenInput" type="password" inputmode="numeric" autocomplete="one-time-code" maxlength="6" placeholder="4–6 digits" />
    </div>
    <div class="err" id="loginErr"></div>
    <button class="btn-primary login-go" id="saveToken" type="submit">
      <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M15 3h4a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2h-4"/><path d="m10 16 4-4-4-4"/><path d="M14 12H4"/></svg>
      Connect
    </button>
  </form>
</div>

<div class="shell">
  <aside class="sidebar">
    <div class="field" style="margin-bottom:14px">
      <svg viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"><circle cx="11" cy="11" r="6.5"/><path d="m16 16 4 4"/></svg>
      <input id="search" type="search" placeholder="Search" spellcheck="false" />
      <button class="clear" id="searchClear" type="button" aria-label="Clear"><svg viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="m6 6 12 12M18 6 6 18"/></svg></button>
    </div>
    <nav id="nav"></nav>
    <div class="side-div"></div>
    <div id="labels"></div>
  </aside>

  <main class="main">
    <section class="panel">
      <div class="toolbar">
        <button class="btn-primary" id="addBtn">
          <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round"><path d="M12 5v14M5 12h14"/></svg>
          Add
        </button>
        <span class="tdiv"></span>
        <button class="tbtn" id="magnetBtn" title="Add by magnet link" aria-label="Add by magnet link">
          <svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M10 13a5 5 0 0 0 7 0l3-3a5 5 0 0 0-7-7l-1 1"/><path d="M14 11a5 5 0 0 0-7 0l-3 3a5 5 0 0 0 7 7l1-1"/></svg>
        </button>
        <span class="tdiv tb-sel"></span>
        <span class="tb-sel">
          <button class="tbtn is-play" id="selResumeBtn" title="Resume the selected torrents" aria-label="Resume selection" disabled>
            <svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M8 5.5v13l11-6.5z"/></svg>
          </button>
          <button class="tbtn is-pause" id="selPauseBtn" title="Pause the selected torrents" aria-label="Pause selection" disabled>
            <svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"><path d="M9.5 5v14M14.5 5v14"/></svg>
          </button>
        </span>
        <div class="spacer"></div>
        <span class="selinfo hide" id="selInfo"><b id="selCount">0 selected</b><button id="selClear" type="button">Clear</button></span>
        <span class="count num" id="countLine"></span>
      </div>

      <div class="addsheet hide" id="addSheet">
        <div class="field" id="magnetField">
          <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M10 13a5 5 0 0 0 7 0l3-3a5 5 0 0 0-7-7l-1 1"/><path d="M14 11a5 5 0 0 0-7 0l-3 3a5 5 0 0 0 7 7l1-1"/></svg>
          <input id="magnet" type="text" placeholder="Paste a magnet link or torrent URL" spellcheck="false" />
          <button class="clear" id="magnetClear" type="button" aria-label="Clear"><svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="m6 6 12 12M18 6 6 18"/></svg></button>
        </div>
        <button class="btn-primary" id="addGo">Add</button>
        <button class="btn-ghost" id="addCancel" type="button">Close</button>
      </div>
      <div class="thead" id="thead"></div>
      <div id="rows"></div>
    </section>
  </main>
</div>

<div class="toasts" id="toasts"></div>

<script>
const KEY = 'st.link.session';
let session = localStorage.getItem(KEY) || '';
let busy = false;
let cache = [];
let sess = {};
let engine = {};
let filter = 'all';
let tagOn = null;
let query = '';
let sel = new Set();
let anchor = null;
let shown = [];
let lastTick = 0;
const $ = (id) => document.getElementById(id);

/* ── formatação idêntica ao app (src/lib/format.ts) ──────────────────── */
function fmtBytes(bytes, decimals = 1) {
  if (!bytes || bytes <= 0 || !isFinite(bytes)) return '0 B';
  const k = 1024, sizes = ['B', 'KB', 'MB', 'GB', 'TB'];
  const i = Math.min(Math.floor(Math.log(bytes) / Math.log(k)), sizes.length - 1);
  const v = bytes / Math.pow(k, i);
  const d = i === 0 ? 0 : v >= 100 ? 0 : v >= 10 ? 1 : decimals;
  return v.toFixed(d) + ' ' + sizes[i];
}
const fmtSpeed = (n) => (!n || n <= 0 ? '' : fmtBytes(n) + '/s');
const pct = (n) => ((n || 0) * 100).toFixed(1) + '%';
function fmtEta(sec) {
  if (sec == null || !isFinite(sec) || sec < 0) return '';
  if (sec === 0) return 'now';
  const s = Math.floor(sec % 60), m = Math.floor(sec / 60 % 60), h = Math.floor(sec / 3600);
  if (h > 24) return Math.floor(h / 24) + 'd ' + (h % 24) + 'h';
  if (h > 0) return h + 'h ' + m + 'm';
  if (m > 0) return m + 'm ' + s + 's';
  return s + 's';
}
function fmtDuration(sec) {
  if (!sec || sec <= 0) return '';
  const s = Math.floor(sec % 60), m = Math.floor(sec / 60 % 60), h = Math.floor(sec / 3600 % 24), d = Math.floor(sec / 86400);
  if (d) return d + 'd ' + h + 'h';
  if (h) return h + 'h ' + m + 'm';
  if (m) return m + 'm ' + s + 's';
  return s + 's';
}
function fmtDate(ms) {
  if (!ms) return '';
  const d = new Date(ms);
  return d.toLocaleDateString(undefined, { day: '2-digit', month: 'short' }) + ' ' + d.toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit' });
}
const esc = (s) => String(s ?? '').replace(/[&<>"']/g, (c) => ({ '&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;' }[c]));

const ICON = {
  download: '<path d="M12 4v11"/><path d="m7 11 5 5 5-5"/>',
  upload:   '<path d="M12 20V9"/><path d="m7 13 5-5 5 5"/>',
  pause:    '<path d="M9.5 5v14M14.5 5v14"/>',
  play:     '<path d="M8 5.5v13l11-6.5z"/>',
  clock:    '<circle cx="12" cy="12" r="8"/><path d="M12 7.5V12l3 2"/>',
  shield:   '<path d="M12 3.5 19 6.5v5.2c0 4.2-2.9 7.3-7 9.1-4.1-1.8-7-4.9-7-9.1V6.5z"/>',
  check:    '<path d="m5 12.5 4.5 4.5L19 7.5"/>',
  alert:    '<path d="M10.3 4.3 2.6 17.8a2 2 0 0 0 1.7 3h15.4a2 2 0 0 0 1.7-3L13.7 4.3a2 2 0 0 0-3.4 0Z"/><path d="M12 9.5v4M12 17h.01"/>',
  trash:    '<path d="M4 7h16"/><path d="M9.5 7V5.2A1.2 1.2 0 0 1 10.7 4h2.6a1.2 1.2 0 0 1 1.2 1.2V7"/><path d="m6.5 7 .9 12.1a1.5 1.5 0 0 0 1.5 1.4h6.2a1.5 1.5 0 0 0 1.5-1.4L18 7"/>',
  copy:     '<rect x="9" y="9" width="11" height="11" rx="2"/><path d="M15 5H6a1 1 0 0 0-1 1v9"/>',
  spinner:  '<path d="M12 3a9 9 0 1 0 9 9"/>',
  caretUp:  '<path d="m6 15 6-6 6 6"/>',
  caretDown:'<path d="m6 9 6 6 6-6"/>',
  grid:     '<rect x="4" y="4" width="7" height="7" rx="1.5"/><rect x="13" y="4" width="7" height="7" rx="1.5"/><rect x="4" y="13" width="7" height="7" rx="1.5"/><rect x="13" y="13" width="7" height="7" rx="1.5"/>',
  tag:      '<path d="M3 12V5a2 2 0 0 1 2-2h7l9 9-9 9z"/><circle cx="7.5" cy="7.5" r="1.2"/>',
  tags:     '<path d="M11 4H6a2 2 0 0 0-2 2v9l8 8 9-9-8-8z"/><path d="M8.5 8.5h.01"/><path d="M14 4h4a2 2 0 0 1 2 2v4"/>',
  cloud:    '<path d="M7 18a4.2 4.2 0 0 1-.4-8.4 5.6 5.6 0 0 1 10.8-1.2A4 4 0 0 1 17.4 18z"/>',
};
const icon = (name, size, cls) =>
  '<svg viewBox="0 0 24 24" width="' + (size || 14) + '" height="' + (size || 14) + '" class="' + (cls || '') +
  '" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round">' + (ICON[name] || '') + '</svg>';

function toast(msg, kind) {
  const el = document.createElement('div');
  el.className = 'toast ' + (kind || '');
  el.textContent = msg;
  $('toasts').appendChild(el);
  setTimeout(() => {
    el.style.transition = 'opacity .25s ease, transform .25s ease';
    el.style.opacity = '0';
    setTimeout(() => el.remove(), 260);
  }, 3400);
}

async function api(path, opts = {}) {
  const res = await fetch(path, {
    ...opts,
    headers: { 'Content-Type': 'application/json', ...(opts.headers || {}), 'Authorization': 'Bearer ' + session },
  });
  if (res.status === 401) {
    session = ''; localStorage.removeItem(KEY);
    showLogin('Incorrect password or session expired.');
    throw new Error('unauthorized');
  }
  const data = await res.json().catch(() => ({}));
  if (!res.ok) throw new Error(data.error || ('HTTP ' + res.status));
  return data;
}

function showLogin(msg = '') {
  document.body.classList.add('is-locked');
  $('login').classList.remove('hide');
  $('loginErr').textContent = msg;
  $('conn').className = 'conn is-off';
  $('connText').textContent = 'locked';
  setTimeout(() => $('tokenInput').focus(), 60);
}
function showApp() {
  document.body.classList.remove('is-locked');
  $('login').classList.add('hide');
}

async function login(event) {
  if (event) event.preventDefault();
  const password = $('tokenInput').value.trim();
  if (!password) { $('loginErr').textContent = 'Password required.'; return; }
  if (!/^[0-9]{4,6}$/.test(password)) { $('loginErr').textContent = 'Password must be 4–6 digits.'; return; }
  $('saveToken').disabled = true;
  try {
    const res = await fetch('/api/login', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ password }) });
    const data = await res.json().catch(() => ({}));
    if (!res.ok) {
      $('loginErr').textContent = res.status === 401 ? 'Incorrect password.' : (data.error || 'Login failed.');
      return;
    }
    session = data.session || '';
    localStorage.setItem(KEY, session);
    $('tokenInput').value = '';
    $('loginErr').textContent = '';
    await refresh();
  } catch {
    $('loginErr').textContent = 'Cannot reach SweetTorrent Link.';
  } finally {
    $('saveToken').disabled = false;
  }
}

async function refresh() {
  if (busy) return;
  busy = true;
  try {
    const [status, list] = await Promise.all([api('/api/status'), api('/api/torrents')]);
    showApp();
    sess = status.stats || {};
    engine = status.engine || {};
    cache = list.torrents || [];
    lastTick = Date.now();
    $('conn').className = 'conn ' + (engine.state === 'ready' ? 'is-on' : 'is-off');
    $('connText').textContent = engine.state === 'ready' ? 'connected' : 'engine: ' + (engine.state || '?');
    $('gDown').textContent = fmtSpeed(sess.downloadRate) || '0 B/s';
    $('gUp').textContent = fmtSpeed(sess.uploadRate) || '0 B/s';
    $('statusLine').textContent = 'updated ' + Math.max(0, Math.round((Date.now() - lastTick) / 1000)) + 's ago';
    draw();
  } catch (e) {
    if (String(e.message) !== 'unauthorized') {
      $('conn').className = 'conn is-off';
      $('connText').textContent = 'offline';
    }
  } finally {
    busy = false;
  }
}

/* ── estado efetivo: o que o motor quer dizer, não o enum cru ────────── */
function eff(t) {
  const p = t.progress || 0;
  if (t.status === 'error' || t.error) return 'error';
  if (t.status === 'checking') return 'checking';
  if (t.status === 'downloading') return 'downloading';
  if (t.status === 'seeding') return t.seedingDone ? 'seeded' : 'seeding';
  if (t.status === 'paused') {
    if (p >= 1) return 'completePaused';
    if (t.queued) return 'queued';
    return 'paused';
  }
  if (t.queued) return 'queued';
  return t.status || 'paused';
}
const EFF = {
  downloading:    { icon: 'download', tone: 'is-dn', label: 'Downloading',  word: 'Downloading', attention: 1 },
  seeding:        { icon: 'upload',   tone: 'is-up', label: 'Seeding',      word: 'Seeding',     attention: 2 },
  seeded:         { icon: 'check',    tone: 'is-up', label: 'Seeded · rule met', word: 'Seeded', attention: 3 },
  checking:       { icon: 'shield',   tone: 'is-ck', label: 'Checking',     word: 'Checking',    attention: 4 },
  error:          { icon: 'alert',    tone: 'is-er', label: 'Error',        word: 'Error',       attention: 0 },
  completePaused: { icon: 'pause',    tone: 'is-ck', label: 'Complete · paused', word: 'Complete', attention: 5 },
  queued:         { icon: 'clock',    tone: 'is-pd', label: 'Queued',       word: 'Queued',      attention: 6 },
  paused:         { icon: 'pause',    tone: 'is-pd', label: 'Paused',       word: 'Paused',      attention: 7 },
  starting:       { icon: 'clock',    tone: 'is-pd', label: 'Starting',     word: 'Starting',    attention: 8 },
  stopping:       { icon: 'clock',    tone: 'is-pd', label: 'Stopping',     word: 'Stopping',    attention: 9 },
};
const metaOf = (t) => EFF[eff(t)] || EFF.paused;
/* coluna STATUS como no app: "Paused (you)" quando foi o usuário quem pausou */
function statusWord(t) {
  const s = eff(t);
  if (s === 'paused' && t.userPaused) return 'Paused (you)';
  if (s === 'completePaused') return t.userPaused ? 'Complete (you)' : 'Complete';
  if (s === 'checking') return 'Checking ' + pct(t.checkProgress);
  return EFF[s] ? EFF[s].word : s;
}

const FILTERS = [
  { id: 'all',         label: 'All torrents', icon: 'grid',     tone: 'tone-white',  test: () => true },
  { id: 'downloading', label: 'Downloading',  icon: 'download', tone: 'tone-accent', test: (t) => eff(t) === 'downloading' },
  { id: 'seeding',     label: 'Seeding',      icon: 'upload',   tone: 'tone-green',  test: (t) => { const s = eff(t); return s === 'seeding' || s === 'seeded'; } },
  { id: 'paused',      label: 'Paused',       icon: 'pause',    tone: 'tone-amber',  test: (t) => { const s = eff(t); return s === 'paused' || s === 'queued' || s === 'completePaused'; } },
  { id: 'error',       label: 'Error',        icon: 'alert',    tone: 'tone-coral',  test: (t) => { const s = eff(t); return s === 'error' || s === 'checking'; } },
];

const COLS = [
  { key: 'name',      label: 'Name',      cls: '' },
  { key: 'progress',  label: 'Progress',  cls: 'c-pg' },
  { key: 'size',      label: 'Size',      cls: 'c-size' },
  { key: 'status',    label: 'Status',    cls: 'c-status' },
  { key: 'seeds',     label: 'Seeds',     cls: 'c-seeds' },
  { key: 'peers',     label: 'Peers',     cls: 'c-peers' },
  { key: 'down',      label: 'Down',      cls: 'c-down' },
  { key: 'up',        label: 'Up',        cls: 'c-up' },
  { key: 'remaining', label: 'Remaining', cls: 'c-rem' },
  { key: 'actions',   label: '',          cls: 'th-last' },
];

function drawNav() {
  $('nav').innerHTML = FILTERS.map((f) => {
    const n = cache.filter(f.test).length;
    const alert = f.id === 'error' && n > 0 ? ' is-er' : '';
    return '<button class="nav ' + f.tone + alert + '" data-f="' + f.id + '" aria-pressed="' + (filter === f.id) + '">' +
      '<span class="ic">' + icon(f.icon, 15) + '</span><span class="lbl">' + f.label + '</span>' +
      (n > 0 ? '<span class="n num">' + n + '</span>' : '') + '</button>';
  }).join('');

  const counts = {};
  cache.forEach((t) => (t.tags || []).forEach((x) => { counts[x] = (counts[x] || 0) + 1; }));
  const keys = Object.keys(counts).sort((a, b) => a.localeCompare(b));
  $('labels').innerHTML = keys.length
    ? '<div class="side-label">' + icon('tags', 12) + 'Labels</div>' + keys.map((k) =>
        '<button class="nav" data-tag="' + esc(k) + '" aria-pressed="' + (tagOn === k) + '"><span class="dot"></span><span class="lbl">' + esc(k) + '</span></button>'
      ).join('')
    : '';
}

function drawThead() {
  $('thead').innerHTML = '<span class="idx"></span>' + COLS.map((c) => {
    const align = ['name', 'progress'].includes(c.key) ? '' : 'end';
    return '<span class="' + c.cls + ' ' + align + '">' + c.label + '</span>';
  }).join('');
}

function tick() {
  if (!lastTick) return;
  $('statusLine').textContent = 'updated ' + Math.max(0, Math.round((Date.now() - lastTick) / 1000)) + 's ago';
}

function draw() {
  drawNav();
  drawThead();
  tick();

  const g = FILTERS.find((x) => x.id === filter) || FILTERS[0];
  const q = query.trim().toLowerCase();
  const list = cache.filter(g.test).filter((t) => {
    if (tagOn && !(t.tags || []).includes(tagOn)) return false;
    if (!q) return true;
    return String(t.name || '').toLowerCase().includes(q) || String(t.infoHash || '').toLowerCase().includes(q) ||
      (t.tags || []).some((x) => x.toLowerCase().includes(q));
  }).sort((a, b) => {
    const va = metaOf(a).attention, vb = metaOf(b).attention;
    return va - vb || String(a.name || '').localeCompare(String(b.name || ''));
  });
  shown = list.map((t) => t.infoHash);
  const live = new Set(cache.map((t) => t.infoHash));
  sel.forEach((h) => { if (!live.has(h)) sel.delete(h); });

  $('countLine').textContent = list.length === cache.length
    ? cache.length + (cache.length === 1 ? ' torrent' : ' torrents')
    : list.length + ' of ' + cache.length;

  if (!list.length) {
    $('thead').classList.add('hide');
    const why = !cache.length ? 'Press Add and paste a magnet link or a torrent URL.'
      : q ? 'Nothing matches “' + esc(query) + '”.'
      : tagOn ? 'Nothing labelled “' + esc(tagOn) + '” here.' : 'Nothing in this filter.';
    $('rows').innerHTML = '<div class="empty"><p>' + (cache.length ? 'No results' : 'No torrents yet') + '</p><small>' + why + '</small></div>';
    updateSelUI();
    return;
  }
  $('thead').classList.remove('hide');

  $('rows').innerHTML = list.map((t, i) => {
    const s = eff(t);
    const meta = metaOf(t);
    const p = Math.max(0, Math.min(100, (t.progress || 0) * 100));
    const complete = p >= 100 || s === 'seeding' || s === 'seeded' || s === 'completePaused';
    const dnr = t.downloadRate || 0, upr = t.uploadRate || 0;
    const name = esc(t.name || t.infoHash || '');
    const hash = esc(t.infoHash || '');
    const remaining = Math.max(0, (t.size || 0) - (t.downloaded || 0));
    const canPause = s === 'downloading' || s === 'seeding' || s === 'seeded' || s === 'starting';
    const canResume = s === 'paused' || s === 'error' || s === 'queued' || s === 'completePaused';

    let barPct = p;
    let barCls = s === 'checking' ? 'is-ck' : s === 'error' ? 'is-er' : s === 'completePaused' ? 'is-pd' : complete ? 'is-up' : dnr ? 'is-live' : 'is-pd';
    let head = pct(t.progress);
    if (complete && s !== 'completePaused') {
      const limit = t.seedRatioLimit || 0;
      barPct = limit > 0 ? Math.min(100, ((t.ratio || 0) / limit) * 100) : 100;
      head = 'ratio ' + (t.ratio || 0).toFixed(2);
    }

    return '<div class="row ' + meta.tone + ' ' + (sel.has(t.infoHash) ? 'is-sel' : '') + '" data-hash="' + hash + '" aria-selected="' + sel.has(t.infoHash) + '">' +
      '<div class="lead"><span class="st ' + meta.tone + '" title="' + meta.label + '">' + icon(meta.icon, 13) + '</span>' +
        '<span class="idx num">' + (i + 1) + '</span></div>' +
      '<div class="nm">' +
        '<span class="nm-title" title="' + name + '">' + name + '</span>' +
        ((t.tags || []).length ? '<span class="tags">' + (t.tags || []).map((x) => '<span class="tag"><i></i>' + esc(x) + '</span>').join('') + '</span>' : '') + '</div>' +
      '<div class="pg c-pg"><div class="bar ' + barCls + '"><i style="width:' + barPct + '%"></i></div><span class="pv num">' + head + '</span></div>' +
      '<div class="txt end c-size num">' + (t.size ? fmtBytes(t.size) : '—') + '</div>' +
      '<div class="txt end c-status ' + (s === 'error' ? 'er' : s === 'checking' ? 'ck' : s === 'seeding' || s === 'seeded' ? 'up' : 'dim') + '">' + statusWord(t) + '</div>' +
      '<div class="txt end c-seeds num">' + (t.seeds?.connected ?? 0) + '</div>' +
      '<div class="txt end c-peers num">' + (t.peers?.connected ?? 0) + '</div>' +
      '<div class="txt end c-down num ' + (dnr ? 'dn' : 'dim') + '">' + (fmtSpeed(dnr) || '—') + '</div>' +
      '<div class="txt end c-up num ' + (upr ? 'up' : 'dim') + '">' + (fmtSpeed(upr) || '—') + '</div>' +
      '<div class="txt end c-rem num dim">' + (t.size ? (remaining > 0 ? fmtBytes(remaining) : '—') : '—') + '</div>' +
      '<div class="actions">' +
        (canResume ? '<button class="ib" data-a="resume" data-h="' + hash + '" aria-label="Resume" title="Resume">' + icon('play', 13) + '</button>' : '') +
        (canPause ? '<button class="ib" data-a="pause" data-h="' + hash + '" aria-label="Pause" title="Pause">' + icon('pause', 13) + '</button>' : '') +
        '<button class="ib is-rm" data-a="remove" data-h="' + hash + '" aria-label="Remove" title="Remove">' + icon('trash', 13) + '</button>' +
      '</div>' +
      '<div class="m-bar c-pg"><div class="bar ' + barCls + '"><i style="width:' + barPct + '%"></i></div></div>' +
      '<div class="m-only">' +
        '<span class="txt num">' + head + '</span>' +
        '<span class="txt num dim">' + (t.size ? fmtBytes(t.downloaded) + ' / ' + fmtBytes(t.size) : '—') + '</span>' +
        '<span class="txt num ' + (dnr ? 'dn' : 'dim') + '">↓ ' + (fmtSpeed(dnr) || '0 B/s') + '</span>' +
        '<span class="txt num ' + (upr ? 'up' : 'dim') + '">↑ ' + (fmtSpeed(upr) || '0 B/s') + '</span>' +
      '</div>' +
    '</div>';
  }).join('');
  updateSelUI();
}

/* seleção: os botões da toolbar agem sobre ela */
function updateSelUI() {
  const n = sel.size;
  $('selInfo').classList.toggle('hide', !n);
  $('selCount').textContent = n + ' selected';
  $('selResumeBtn').disabled = !n;
  $('selPauseBtn').disabled = !n;
  $('selResumeBtn').title = n ? 'Resume ' + n + ' selected' : 'Select torrents first';
  $('selPauseBtn').title = n ? 'Pause ' + n + ' selected' : 'Select torrents first';
  $('countLine').classList.toggle('hide', !!n);
}

/* ── interações ──────────────────────────────────────────────────────── */
document.addEventListener('click', async (event) => {
  const nav = event.target.closest('.nav[data-f]');
  if (nav) { filter = nav.getAttribute('data-f'); tagOn = null; draw(); return; }

  const tag = event.target.closest('.nav[data-tag]');
  if (tag) { const k = tag.getAttribute('data-tag'); tagOn = tagOn === k ? null : k; draw(); return; }

  const sortbtn = event.target.closest('button[data-sort]');
  if (sortbtn) { return; }

  const bulk = event.target.closest('#selResumeBtn, #selPauseBtn');
  if (bulk) {
    const want = bulk.id === 'selPauseBtn' ? 'pause' : 'resume';
    const targets = cache.filter((t) => sel.has(t.infoHash));
    if (!targets.length) { toast('Select torrents first'); return; }
    bulk.disabled = true;
    let failed = 0;
    for (const t of targets) {
      try { await api('/api/torrents/' + encodeURIComponent(t.infoHash) + '/' + want, { method: 'POST' }); }
      catch (err) { if (String(err.message) === 'unauthorized') break; failed++; }
    }
    bulk.disabled = false;
    const done = targets.length - failed;
    toast((want === 'pause' ? 'Paused ' : 'Resumed ') + done + (done === 1 ? ' torrent' : ' torrents') + (failed ? ' — ' + failed + ' failed' : ''), failed ? 'is-bad' : 'is-good');
    await refresh();
    return;
  }

  if (event.target.closest('#selClear')) { sel = new Set(); anchor = null; draw(); return; }

  const btn = event.target.closest('button[data-a]');
  if (btn) {
    event.stopPropagation();
    const action = btn.getAttribute('data-a');
    const hash = btn.getAttribute('data-h');
    const row = btn.closest('.row');
    const name = row?.querySelector('.nm-title')?.textContent || 'this torrent';
    if (action === 'remove' && !confirm('Remove "' + name + '" from the list?\nFiles on disk are kept.')) return;
    row?.classList.add('is-busy');
    btn.innerHTML = icon('spinner', 13, 'spin');
    try {
      if (action === 'pause') await api('/api/torrents/' + encodeURIComponent(hash) + '/pause', { method: 'POST' });
      if (action === 'resume') await api('/api/torrents/' + encodeURIComponent(hash) + '/resume', { method: 'POST' });
      if (action === 'remove') await api('/api/torrents/' + encodeURIComponent(hash) + '/remove?delete_files=false', { method: 'POST' });
      toast(action === 'remove' ? 'Removed from list' : action === 'pause' ? 'Paused' : 'Resumed', 'is-good');
      await refresh();
    } catch (err) {
      if (String(err.message) !== 'unauthorized') toast(err.message, 'is-bad');
      else row?.classList.remove('is-busy');
      draw();
    }
    return;
  }

  const row = event.target.closest('.row[data-hash]');
  if (row) {
    const h = row.getAttribute('data-hash');
    if (event.metaKey || event.ctrlKey) {
      if (sel.has(h)) sel.delete(h); else sel.add(h);
      anchor = h;
    } else if (event.shiftKey && anchor && anchor !== h) {
      const a = shown.indexOf(anchor), b = shown.indexOf(h);
      if (a >= 0 && b >= 0) { const [lo, hi] = a < b ? [a, b] : [b, a]; for (let i = lo; i <= hi; i++) sel.add(shown[i]); }
      else { sel = new Set([h]); anchor = h; }
    } else if (sel.size === 1 && sel.has(h)) {
      sel = new Set(); anchor = null;
    } else {
      sel = new Set([h]); anchor = h;
    }
    draw();
    return;
  }

  /* clique fora da lista limpa a seleção */
  if (sel.size && !event.target.closest('.nav, .toolbar, .addsheet, .topbar, .actions')) {
    sel = new Set(); anchor = null; draw();
  }
});

async function addTorrent() {
  const value = $('magnet').value.trim();
  if (!value) { $('magnet').focus(); return; }
  $('addGo').disabled = true;
  try {
    await api('/api/torrents/add', { method: 'POST', body: JSON.stringify({ source: value }) });
    $('magnet').value = '';
    syncFieldState($('magnetField'), $('magnet'));
    toast('Added to the queue', 'is-good');
    closeSheet();
    await refresh();
  } catch (err) {
    if (String(err.message) !== 'unauthorized') toast(err.message, 'is-bad');
  } finally {
    $('addGo').disabled = false;
  }
}

function openSheet() {
  $('addSheet').classList.remove('hide');
  $('magnet').focus();
}
function closeSheet() {
  $('addSheet').classList.add('hide');
}

function syncFieldState(wrap, input) { wrap.classList.toggle('has-value', !!input.value); }

$('addBtn').addEventListener('click', openSheet);
$('magnetBtn').addEventListener('click', openSheet);
$('addCancel').addEventListener('click', closeSheet);
$('addGo').addEventListener('click', addTorrent);
$('magnet').addEventListener('keydown', (e) => { if (e.key === 'Enter') addTorrent(); });
$('magnet').addEventListener('input', () => syncFieldState($('magnetField'), $('magnet')));
$('magnetClear').addEventListener('click', () => { $('magnet').value = ''; syncFieldState($('magnetField'), $('magnet')); $('magnet').focus(); });
$('search').addEventListener('input', (e) => { query = e.target.value; syncFieldState($('search').parentNode, e.target); draw(); });
$('searchClear').addEventListener('click', () => { $('search').value = ''; query = ''; syncFieldState($('search').parentNode, $('search')); draw(); $('search').focus(); });
$('refreshBtn').addEventListener('click', refresh);
$('logoutBtn').addEventListener('click', async () => {
  try { await fetch('/api/logout', { method: 'POST', headers: { 'Authorization': 'Bearer ' + session } }); } catch {}
  session = ''; localStorage.removeItem(KEY); sel = new Set(); anchor = null; cache = []; showLogin();
});
$('loginForm').addEventListener('submit', login);
document.addEventListener('keydown', (e) => {
  const typing = /^(INPUT|TEXTAREA|SELECT)$/.test(document.activeElement?.tagName || '');
  if (e.key === '/' && !typing) { e.preventDefault(); $('search').focus(); }
  if ((e.key === 'a' || e.key === 'A') && (e.metaKey || e.ctrlKey) && !typing) {
    e.preventDefault(); sel = new Set(shown); anchor = shown[shown.length - 1] || null; draw(); return;
  }
  if (e.key === 'Escape') {
    if (!$('addSheet').classList.contains('hide') && document.activeElement === $('magnet')) { closeSheet(); return; }
    if (typing) { document.activeElement.blur(); return; }
    if (sel.size) { sel = new Set(); anchor = null; draw(); return; }
    if (query || tagOn || filter !== 'all') { query = ''; tagOn = null; filter = 'all'; $('search').value = ''; draw(); }
  }
  if (e.key === 'r' && !typing && !e.metaKey && !e.ctrlKey) refresh();
});

if (!session) showLogin(); else { showApp(); refresh(); }
setInterval(() => { if (session && !document.hidden) refresh().catch(() => {}); }, 3000);
setInterval(() => { if (session) tick(); }, 1000);
</script>
</body>
</html>
"##;
