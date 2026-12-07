mod commands;
mod engine;
mod guardian;
mod plugins;
mod recheck;
mod sources;

use std::time::Duration;

use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Manager, WindowEvent};

use commands::AppState;
use engine::Settings;
use sources::parse_sources;

/// Icone da bandeja: o mesmo .ico do instalador (multi-resolução, o Windows
/// escolhe a melhor). Se o arquivo sumir, a bandeja simplesmente não aparece.
fn tray_icon() -> Option<tauri::image::Image<'static>> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("icons/icon.ico");
    let bytes = std::fs::read(path).ok()?;
    tauri::image::Image::from_bytes(&bytes).ok()
}

fn build_tray(app: &tauri::AppHandle) -> tauri::Result<()> {
    let show = MenuItem::with_id(app, "show", "Abrir SweetTorrent", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Sair", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show, &quit])?;

    let mut builder = TrayIconBuilder::with_id("sweettorrent")
        .tooltip("SweetTorrent")
        .menu(&menu)
        // clique esquerdo abre a janela; o menu fica no direito
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "show" => show_main_window(app),
            "quit" => {
                // saída definitiva: desliga o motor antes de encerrar
                app.exit(0);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main_window(tray.app_handle());
            }
        });

    if let Some(icon) = tray_icon() {
        builder = builder.icon(icon);
    }
    builder.build(app)?;
    Ok(())
}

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

fn show_main_window(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn,sweettorrent=info")),
        )
        .try_init();

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(|app| {
            let handle = app.handle().clone();
            let settings = Settings::load_for(&handle);
            app.manage(AppState::new(settings.clone()));
            // Plugins vivem fora do código do app, numa pasta do usuário.
            app.manage(plugins::Plugins::load(&handle));
            // IP Guardian: mecanismo nativo, sem UI — o plugin é quem configura.
            if let Ok(config_dir) = handle.path().app_config_dir() {
                guardian::init(&config_dir);
            }
            guardian::spawn_watcher(handle.clone());

            // A bandeja é o que mantém o motor vivo com a janela fechada.
            build_tray(&handle)?;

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
            commands::remove_torrent,
            commands::set_file_selection,
            commands::set_tags,
            commands::save_settings,
            commands::restart_engine,
            commands::apply_live_settings,
            commands::get_app_version,
            commands::check_app_update,
            commands::open_external_url,
            commands::get_pending_sources,
            commands::clear_pending_sources,
            commands::push_sources,
            plugins::commands::plugins_list,
            plugins::commands::plugins_set_enabled,
            plugins::commands::plugins_reload,
            plugins::commands::plugins_root,
            plugins::commands::plugins_open_dir,
            plugins::commands::plugin_bundle,
            plugins::commands::plugin_store_list,
            plugins::commands::plugin_store_install,
            plugins::commands::plugins_remove,
            plugins::commands::plugin_call,
            plugins::commands::plugins_logs,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
