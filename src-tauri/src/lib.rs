#[macro_use]
mod locale; // primeiro: o macro trf! precisa estar visível para os módulos abaixo
mod commands;
mod engine;
mod guardian;
mod link;
mod plugins;
mod power;
mod recheck;
mod sources;
mod tray;

#[cfg(test)]
mod vendor_engine_tests;

use std::path::PathBuf;
use std::time::Duration;

use tauri::{Manager, RunEvent, WindowEvent};

use commands::AppState;
use engine::Settings;
use sources::parse_sources;

/// Entrega o foco à "próxima" janela do Windows (usada depois de esconder a
/// nossa). Sem janela para receber, o SO simplesmente ignora.
#[cfg(windows)]
fn focus_previous_window() {
    #[link(name = "user32")]
    extern "system" {
        fn GetForegroundWindow() -> isize;
        fn SetForegroundWindow(hwnd: isize) -> i32;
        fn IsWindow(hwnd: isize) -> i32;
    }
    unsafe {
        let previous = GetForegroundWindow();
        if previous != 0 && IsWindow(previous) != 0 {
            SetForegroundWindow(previous);
        }
    }
}

#[cfg(not(windows))]
fn focus_previous_window() {}

/// Tenta criar um mutex nomeado para garantir instância única.
/// Retorna `true` se esta é a primeira instância, `false` se já existe outra.
#[cfg(windows)]
fn try_acquire_single_instance_mutex() -> bool {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::sync::OnceLock;

    static MUTEX_HANDLE: OnceLock<isize> = OnceLock::new();

    let name: Vec<u16> = OsStr::new("Global\\SweetTorrentSingleInstanceMutex")
        .encode_wide()
        .chain(Some(0))
        .collect();

    unsafe {
        #[link(name = "kernel32")]
        extern "system" {
            fn CreateMutexW(lpMutexAttributes: isize, bInitialOwner: i32, lpName: *const u16) -> isize;
            fn GetLastError() -> u32;
            fn CloseHandle(hObject: isize) -> i32;
        }

        const ERROR_ALREADY_EXISTS: u32 = 183;

        let handle = CreateMutexW(0, 1, name.as_ptr());
        if handle == 0 {
            return true;
        }

        let last_error = GetLastError();
        if last_error == ERROR_ALREADY_EXISTS {
            CloseHandle(handle);
            return false;
        }

        let _ = MUTEX_HANDLE.set(handle);
        true
    }
}

#[cfg(not(windows))]
fn try_acquire_single_instance_mutex() -> bool {
    true // Em não-Windows, sempre permite (pode ser melhorado depois)
}

/// Encontra e traz para frente a janela principal do SweetTorrent já aberta.
#[cfg(windows)]
fn show_existing_window() {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;

    unsafe {
        #[link(name = "user32")]
        extern "system" {
            fn FindWindowW(lpClassName: *const u16, lpWindowName: *const u16) -> isize;
            fn ShowWindow(hWnd: isize, nCmdShow: i32) -> i32;
            fn SetForegroundWindow(hWnd: isize) -> i32;
            fn IsIconic(hWnd: isize) -> i32;
        }

        const SW_RESTORE: i32 = 9;

        let class_name: Vec<u16> = OsStr::new("Tauri Window")
            .encode_wide()
            .chain(Some(0))
            .collect();
        let window_name: Vec<u16> = OsStr::new("SweetTorrent")
            .encode_wide()
            .chain(Some(0))
            .collect();

        let hwnd = FindWindowW(class_name.as_ptr(), window_name.as_ptr());
        if hwnd != 0 {
            if IsIconic(hwnd) != 0 {
                ShowWindow(hwnd, SW_RESTORE);
            }
            SetForegroundWindow(hwnd);
        }
    }
}

#[cfg(not(windows))]
fn show_existing_window() {}

pub(crate) fn show_main_window(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

/// A interface já pintou o primeiro frame. O fallback de visibilidade só age
/// se isto nunca tiver acontecido — senão reabriria a janela que o usuário
/// acabou de mandar para a bandeja.
static FRONTEND_READY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(crate) fn mark_frontend_ready(app: &tauri::AppHandle) {
    FRONTEND_READY.store(true, std::sync::atomic::Ordering::SeqCst);
    show_main_window(app);
}

use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::{fmt, layer::SubscriberExt, util::SubscriberInitExt, EnvFilter, Layer};

/// Guarda do worker de logging não-bloqueante (arquivo).
/// Precisa ser mantida viva até o fim do programa; caso contrário, logs pendentes são perdidos.
static LOG_GUARD: std::sync::OnceLock<WorkerGuard> = std::sync::OnceLock::new();

/// Inicializa logging com rotação diária + limite de tamanho.
/// Escreve em `<config_dir>/logs/sweettorrent-YYYY-MM-DD.log`.
/// Mantém até 30 arquivos (≈30 dias). Em dev, também loga no stdout.
fn init_logging(app_handle: &tauri::AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    let config_dir = app_handle.path().app_config_dir()?;
    let log_dir = config_dir.join("logs");
    std::fs::create_dir_all(&log_dir)?;

    // Rolling file: rotação diária, prefixo "sweettorrent-"
    let file_appender = tracing_appender::rolling::daily(&log_dir, "sweettorrent");
    let (non_blocking_file, guard) = tracing_appender::non_blocking(file_appender);

    let env_filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("warn,sweettorrent=info"));

    // Layer para arquivo (sem ANSI)
    let file_layer = fmt::layer()
        .with_writer(non_blocking_file)
        .with_ansi(false)
        .with_filter(env_filter.clone());

    // Layer para stdout (com ANSI em dev) — só ativa se não estivermos num bundle Tauri
    let is_dev = std::env::var("TAURI_DEV").is_ok() || std::env::var("TAURI_DEBUG").is_ok();
    let stdout_layer = if is_dev {
        let (non_blocking_stdout, _stdout_guard) = tracing_appender::non_blocking(std::io::stdout());
        Some(
            fmt::layer()
                .with_writer(non_blocking_stdout)
                .with_ansi(true)
                .with_filter(env_filter),
        )
    } else {
        None
    };

    // Inicializa subscriber com uma ou duas layers
    let subscriber = tracing_subscriber::registry().with(file_layer);
    if let Some(layer) = stdout_layer {
        subscriber.with(layer).try_init()?;
    } else {
        subscriber.try_init()?;
    }

    // Guarda o guard do arquivo para não ser droppado (senão perde logs no buffer)
    let _ = LOG_GUARD.set(guard);

    // Limpa logs antigos (> 30 dias) em background
    let cleanup_log_dir = log_dir.clone();
    tauri::async_runtime::spawn(async move {
        cleanup_old_logs(&cleanup_log_dir).await;
    });

    Ok(())
}

/// Remove arquivos de log com mais de 30 dias.
async fn cleanup_old_logs(log_dir: &PathBuf) {
    use std::fs;
    use std::time::{Duration, SystemTime};

    let max_age = Duration::from_secs(30 * 24 * 60 * 60); // 30 dias
    let now = SystemTime::now();

    if let Ok(entries) = fs::read_dir(log_dir) {
        for entry in entries.flatten() {
            if let Ok(metadata) = entry.metadata() {
                if let Ok(modified) = metadata.modified() {
                    if let Ok(age) = now.duration_since(modified) {
                        if age > max_age {
                            let _ = fs::remove_file(entry.path());
                        }
                    }
                }
            }
        }
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // Instância única: se já existe outra rodando, mostrar a janela existente e sair
    if !try_acquire_single_instance_mutex() {
        show_existing_window();
        std::process::exit(0);
    }

    // Builder temporário só para pegar o AppHandle e inicializar logging.
    // O builder real vem depois.
    let _logging_setup = || -> Result<(), Box<dyn std::error::Error>> {
        // Não podemos pegar AppHandle aqui ainda, vamos inicializar logging
        // dentro do .setup() onde temos acesso ao handle.
        Ok(())
    };

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_notification::init())
        .setup(|app| {
            // Inicializa logging rotativo (arquivo + stdout) o mais cedo possível.
            if let Err(e) = init_logging(&app.handle()) {
                // Usa println! para garantir que aparece no terminal mesmo se stderr redirecionado
                println!("[LOGGING ERROR] falha ao inicializar logging rotativo: {e}");
                eprintln!("[LOGGING ERROR] falha ao inicializar logging rotativo: {e}");
            }

            let handle = app.handle().clone();
            let settings = Settings::load_for(&handle);
            app.manage(AppState::new(settings.clone()));
            app.manage(link::LinkManager::new());
            // Plugins vivem fora do código do app, numa pasta do usuário.
            app.manage(plugins::Plugins::load(&handle));
            // IP Guardian: mecanismo nativo, sem UI — o plugin é quem configura.
            if let Ok(config_dir) = handle.path().app_config_dir() {
                guardian::init(&config_dir);
            }
            guardian::spawn_watcher(handle.clone());

            // SweetTorrent Link (acesso remoto), se habilitado.
            let link_handle = handle.clone();
            let link_settings = settings.clone();
            tauri::async_runtime::spawn(async move {
                let manager = link_handle.state::<link::LinkManager>();
                let status = manager.apply(link_handle.clone(), &link_settings).await;
                if let Some(err) = status.error {
                    tracing::error!("SweetTorrent Link não iniciou: {err}");
                }
            });

            // A bandeja é o que mantém o motor vivo com a janela fechada.
            tray::build(&handle)?;

            // A janela nasce oculta (sem o branco do WebView2 antes do
            // primeiro frame). Se a interface não conseguir avisar — erro de
            // carregamento, por exemplo — ela aparece de qualquer forma:
            // invisível para sempre seria pior que um flash.
            let reveal = handle.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(Duration::from_secs(6)).await;
                if !FRONTEND_READY.swap(true, std::sync::atomic::Ordering::SeqCst) {
                    show_main_window(&reveal);
                }
            });

            let init_handle = handle.clone();
            tauri::async_runtime::spawn(async move {
                // start_engine registra a falha no próprio AppState, então o
                // snapshot mostra o erro real e permite tentar de novo.
                let _ = init_handle
                    .state::<AppState>()
                    .start_engine(&init_handle, settings)
                    .await;
                commands::emit_snapshot(&init_handle).await;
            });

            // Fontes entregues pelo SO: "abrir com", atalho de linha de
            // comando ou arrastar-e-soltar. Só chegam à interface; nada é
            // adicionado sem confirmação.
            let setup_handle = handle.clone();
            let cli = parse_sources(std::env::args().skip(1));
            if !cli.is_empty() {
                tauri::async_runtime::spawn(async move {
                    setup_handle
                        .state::<AppState>()
                        .push_sources(&setup_handle, cli)
                        .await;
                });
            }

            let ticker = handle.clone();
            tauri::async_runtime::spawn(async move {
                let mut interval = tokio::time::interval(Duration::from_secs(1));
                interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                loop {
                    interval.tick().await;
                    commands::emit_snapshot(&ticker).await;
                }
            });

            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                let to_tray = window
                    .app_handle()
                    .try_state::<AppState>()
                    .map(|state| state.close_to_tray())
                    .unwrap_or(false);
                if to_tray {
                    // Esconde em vez de encerrar: o motor segue baixando. Para
                    // sair de fato: bandeja → Sair.
                    api.prevent_close();
                    let _ = window.hide();
                    // Só esconder não basta: o Windows pode manter a janela
                    // como ativa mesmo invisível, e aí a interface nunca recebe
                    // o blur — a renderização ficaria "focada" para sempre.
                    // Passar o foco para a janela do sistema resolve na origem.
                    focus_previous_window();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_snapshot,
            commands::get_torrent_details,
            commands::add_magnet,
            commands::add_torrent_file,
            commands::preview_torrent,
            commands::add_torrent_selected,
            commands::pause_torrent,
            commands::recheck_torrent,
            commands::resume_torrent,
            commands::force_start_torrent,
            commands::remove_torrent,
            commands::set_file_selection,
            commands::set_tags,
            commands::set_seeding_rules,
            commands::move_torrent,
            commands::export_torrent,
            commands::save_settings,
            commands::restart_engine,
            commands::apply_live_settings,
            commands::set_speed_limits,
            commands::get_app_version,
            commands::check_app_update,
            commands::set_language,
            commands::set_theme,
            commands::frontend_ready,
            commands::open_external_url,
            commands::get_link_status,
            commands::get_pending_sources,
            commands::clear_pending_sources,
            commands::push_sources,
            plugins::commands::plugins_list,
            plugins::commands::plugins_set_enabled,
            plugins::commands::plugins_reload,
            plugins::commands::plugins_root,
            plugins::commands::plugins_open_dir,
            plugins::commands::plugin_bundle,
            plugins::commands::plugin_resolve_icon,
            plugins::commands::plugin_store_list,
            plugins::commands::plugin_store_install,
            plugins::commands::plugins_remove,
            plugins::commands::plugin_call,
            plugins::commands::plugins_logs,
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|app, event| {
            // Sair pela bandeja é `app.exit(0)`: derrubar o runtime não é
            // gravar. Sem isto, tudo que estava só na memória desde o último
            // snapshot (pausa, tags, regras de semeadura) ia embora calado —
            // justamente no caminho normal de saída, já que fechar a janela
            // esconde para a bandeja.
            if let RunEvent::Exit = event {
                flush_before_exit(app);
            }
        });
}

/// Grava o store e encerra o motor quando o app está de fato terminando.
///
/// Roda com um prazo: um flush que trave (disco lento, `sync_all` preso) não
/// pode impedir a pessoa de fechar o app. O `Engine::shutdown` já grava e para a
/// sessão em paralelo, então o prazo é só uma rede de segurança.
fn flush_before_exit(app: &tauri::AppHandle) {
    use std::sync::atomic::{AtomicBool, Ordering};

    static FLUSHED: AtomicBool = AtomicBool::new(false);
    if FLUSHED.swap(true, Ordering::SeqCst) {
        return;
    }

    let Some(state) = app.try_state::<AppState>() else {
        return;
    };

    // O `AppState` é emprestado do handle: o motor sai daqui como `Arc` antes
    // de entrar na tarefa, senão o empréstimo escaparia do `spawn`. A leitura
    // bloqueante é segura aqui — na saída não há outra tarefa escrevendo nele,
    // e `set_engine` só troca o `Arc`.
    let engine = state.engine_now();

    let (done, finished) = std::sync::mpsc::channel::<()>();
    tauri::async_runtime::spawn(async move {
        if let Some(engine) = engine {
            engine.shutdown().await;
        }
        let _ = done.send(());
    });

    if finished.recv_timeout(Duration::from_secs(5)).is_err() {
        tracing::warn!("gravação do store ao sair não terminou em 5 s");
    }
}
