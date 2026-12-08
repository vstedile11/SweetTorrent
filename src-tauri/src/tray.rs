//! Bandeja do sistema: o menu que mantém o app operável com a janela fechada.
//!
//! Os itens estáticos são traduzidos na hora de montar e de novo quando a
//! interface troca de idioma; os dinâmicos (pausar/retomar, velocidades e
//! limites) são atualizados pelo mesmo tick de 1 s que emite o snapshot.

use std::sync::Mutex;

use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, Wry};

use crate::commands::AppState;
use crate::engine::Snapshot;
use crate::locale;

/// Presets em KB/s, a mesma unidade de `Settings::max_*_speed`. 0 = sem limite.
const DOWN_PRESETS: [u32; 5] = [0, 1024, 5120, 10240, 51200];
const UP_PRESETS: [u32; 5] = [0, 256, 1024, 5120, 10240];

pub struct TrayMenu {
    open: MenuItem<Wry>,
    toggle: MenuItem<Wry>,
    speeds: MenuItem<Wry>,
    limits: MenuItem<Wry>,
    limits_menu: Submenu<Wry>,
    down_menu: Submenu<Wry>,
    up_menu: Submenu<Wry>,
    down_items: Vec<(u32, CheckMenuItem<Wry>)>,
    up_items: Vec<(u32, CheckMenuItem<Wry>)>,
    quit: MenuItem<Wry>,
    /// Último texto aplicado — reescrever o item a cada segundo faria o menu
    /// nativo piscar sem necessidade.
    last_toggle: String,
    last_speeds: String,
    last_limits: String,
    last_enabled: Option<bool>,
    last_down_limit: Option<u32>,
    last_up_limit: Option<u32>,
}

pub struct TrayState(Mutex<TrayMenu>);

/// Icone da bandeja: o mesmo .ico do instalador (multi-resolução, o Windows
/// escolhe a melhor). Se o arquivo sumir, a bandeja simplesmente não aparece.
fn tray_icon() -> Option<tauri::image::Image<'static>> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("icons/icon.ico");
    let bytes = std::fs::read(path).ok()?;
    tauri::image::Image::from_bytes(&bytes).ok()
}

fn limit_label(kbps: u32) -> String {
    if kbps == 0 {
        locale::tr("Unlimited", "Ilimitado").to_string()
    } else if kbps % 1024 == 0 {
        format!("{} MB/s", kbps / 1024)
    } else {
        format!("{kbps} KB/s")
    }
}

fn speed(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    if bytes as f64 >= MB {
        format!("{} MB/s", locale::decimal(bytes as f64 / MB))
    } else if bytes as f64 >= KB {
        format!("{:.0} KB/s", bytes as f64 / KB)
    } else {
        format!("{bytes} B/s")
    }
}

pub fn build(app: &AppHandle) -> tauri::Result<()> {
    let open = MenuItem::with_id(
        app,
        "show",
        locale::tr("Open SweetTorrent", "Abrir SweetTorrent"),
        true,
        None::<&str>,
    )?;
    let toggle = MenuItem::with_id(
        app,
        "toggle-pause",
        locale::tr("Pause all", "Pausar tudo"),
        false,
        None::<&str>,
    )?;
    let speeds = MenuItem::with_id(app, "speeds", "—", false, None::<&str>)?;
    let limits = MenuItem::with_id(app, "limits", "—", false, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", locale::tr("Quit", "Sair"), true, None::<&str>)?;

    let limits_menu = Submenu::with_id(
        app,
        "limits-menu",
        locale::tr("Speed limits", "Limites de velocidade"),
        true,
    )?;
    let down_menu = Submenu::with_id(
        app,
        "limit-down-menu",
        locale::tr("Download", "Download"),
        true,
    )?;
    let up_menu = Submenu::with_id(app, "limit-up-menu", locale::tr("Upload", "Upload"), true)?;

    let mut down_items = Vec::with_capacity(DOWN_PRESETS.len());
    for kbps in DOWN_PRESETS {
        let item = CheckMenuItem::with_id(
            app,
            format!("limit-down:{kbps}"),
            limit_label(kbps),
            true,
            kbps == 0,
            None::<&str>,
        )?;
        down_menu.append(&item)?;
        down_items.push((kbps, item));
    }

    let mut up_items = Vec::with_capacity(UP_PRESETS.len());
    for kbps in UP_PRESETS {
        let item = CheckMenuItem::with_id(
            app,
            format!("limit-up:{kbps}"),
            limit_label(kbps),
            true,
            kbps == 0,
            None::<&str>,
        )?;
        up_menu.append(&item)?;
        up_items.push((kbps, item));
    }

    limits_menu.append(&down_menu)?;
    limits_menu.append(&up_menu)?;

    let sep_top = PredefinedMenuItem::separator(app)?;
    let sep_bottom = PredefinedMenuItem::separator(app)?;
    let menu = Menu::with_items(
        app,
        &[
            &open,
            &sep_top,
            &toggle,
            &speeds,
            &limits,
            &limits_menu,
            &sep_bottom,
            &quit,
        ],
    )?;

    let mut builder = TrayIconBuilder::with_id("sweettorrent")
        .tooltip("SweetTorrent")
        .menu(&menu)
        // clique esquerdo abre a janela; o menu fica no direito
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| {
            let id = event.id().as_ref().to_string();
            match id.as_str() {
                "show" => crate::show_main_window(app),
                // saída definitiva: o runtime encerra o motor junto
                "quit" => app.exit(0),
                "toggle-pause" => toggle_pause(app),
                _ => {
                    if let Some(kbps) = id
                        .strip_prefix("limit-down:")
                        .and_then(|value| value.parse().ok())
                    {
                        set_limit(app, Some(kbps), None);
                    } else if let Some(kbps) = id
                        .strip_prefix("limit-up:")
                        .and_then(|value| value.parse().ok())
                    {
                        set_limit(app, None, Some(kbps));
                    }
                }
            }
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                crate::show_main_window(tray.app_handle());
            }
        });

    if let Some(icon) = tray_icon() {
        builder = builder.icon(icon);
    }
    builder.build(app)?;

    app.manage(TrayState(Mutex::new(TrayMenu {
        open,
        toggle,
        speeds,
        limits,
        limits_menu,
        down_menu,
        up_menu,
        down_items,
        up_items,
        quit,
        last_toggle: String::new(),
        last_speeds: String::new(),
        last_limits: String::new(),
        last_enabled: None,
        last_down_limit: None,
        last_up_limit: None,
    })));

    Ok(())
}

/// Pausa tudo se houver algo rodando; retoma tudo se tudo já estiver parado.
fn toggle_pause(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
        let snapshot = state.snapshot().await;
        if snapshot.torrents.is_empty() {
            return;
        }
        let all_paused = snapshot
            .torrents
            .iter()
            .all(|torrent| torrent.status == "paused");
        if let Err(err) = state.set_all_paused(!all_paused).await {
            tracing::warn!("bandeja: {err}");
        }
        crate::commands::emit_snapshot(&app).await;
    });
}

fn set_limit(app: &AppHandle, download: Option<u32>, upload: Option<u32>) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
        if let Err(err) = state.set_speed_limits(download, upload).await {
            tracing::warn!("bandeja: {err}");
        }
        // Clicar no preset já marcado faz o Windows desmarcá-lo; força o sync
        // a reaplicar o check mesmo quando o valor não mudou.
        if let Some(tray) = app.try_state::<TrayState>() {
            if let Ok(mut tray) = tray.0.lock() {
                tray.last_down_limit = None;
                tray.last_up_limit = None;
            }
        }
        crate::commands::emit_snapshot(&app).await;
    });
}

/// Reescreve os rótulos estáticos quando o idioma da interface muda.
pub fn localize(app: &AppHandle) {
    let Some(state) = app.try_state::<TrayState>() else {
        return;
    };
    let Ok(mut tray) = state.0.lock() else {
        return;
    };

    let _ = tray
        .open
        .set_text(locale::tr("Open SweetTorrent", "Abrir SweetTorrent"));
    let _ = tray.quit.set_text(locale::tr("Quit", "Sair"));
    let _ = tray
        .limits_menu
        .set_text(locale::tr("Speed limits", "Limites de velocidade"));
    let _ = tray.down_menu.set_text(locale::tr("Download", "Download"));
    let _ = tray.up_menu.set_text(locale::tr("Upload", "Upload"));
    for (kbps, item) in &tray.down_items {
        let _ = item.set_text(limit_label(*kbps));
    }
    for (kbps, item) in &tray.up_items {
        let _ = item.set_text(limit_label(*kbps));
    }

    // Força o próximo sync a reescrever os textos dinâmicos no idioma novo.
    tray.last_toggle.clear();
    tray.last_speeds.clear();
    tray.last_limits.clear();
    tray.last_enabled = None;
}

/// Atualiza estado e velocidades. Chamado junto com cada snapshot emitido.
pub fn sync(app: &AppHandle, snapshot: Option<&Snapshot>) {
    let Some(state) = app.try_state::<TrayState>() else {
        return;
    };
    let Ok(mut tray) = state.0.lock() else {
        return;
    };
    let Some(snapshot) = snapshot else {
        return;
    };

    let counts = &snapshot.stats.torrents;
    let all_paused = counts.all > 0 && counts.paused == counts.all;
    let toggle = if all_paused {
        locale::tr("Resume all", "Retomar tudo")
    } else {
        locale::tr("Pause all", "Pausar tudo")
    };
    if tray.last_toggle != toggle {
        let _ = tray.toggle.set_text(toggle);
        tray.last_toggle = toggle.to_string();
    }
    let enabled = counts.all > 0;
    if tray.last_enabled != Some(enabled) {
        let _ = tray.toggle.set_enabled(enabled);
        tray.last_enabled = Some(enabled);
    }

    let speeds = format!(
        "↓ {}   ↑ {}",
        speed(snapshot.stats.download_rate),
        speed(snapshot.stats.upload_rate)
    );
    if tray.last_speeds != speeds {
        let _ = tray.speeds.set_text(&speeds);
        tray.last_speeds = speeds;
    }

    let limits = format!(
        "{}: ↓ {} · ↑ {}",
        locale::tr("Limits", "Limites"),
        limit_label(snapshot.settings.max_download_speed),
        limit_label(snapshot.settings.max_upload_speed)
    );
    if tray.last_limits != limits {
        let _ = tray.limits.set_text(&limits);
        tray.last_limits = limits;
    }

    if tray.last_down_limit != Some(snapshot.settings.max_download_speed) {
        for (kbps, item) in &tray.down_items {
            let _ = item.set_checked(*kbps == snapshot.settings.max_download_speed);
        }
        tray.last_down_limit = Some(snapshot.settings.max_download_speed);
    }
    if tray.last_up_limit != Some(snapshot.settings.max_upload_speed) {
        for (kbps, item) in &tray.up_items {
            let _ = item.set_checked(*kbps == snapshot.settings.max_upload_speed);
        }
        tray.last_up_limit = Some(snapshot.settings.max_upload_speed);
    }
}
