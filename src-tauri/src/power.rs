//! Ações de energia do "ao concluir". Ficam em processos separados para o app
//! não precisar de privilégios nem segurar o encerramento enquanto o Windows
//! desliga.

/// Suspende o computador. No Windows o caminho confiável é o
/// `SetSuspendState` exposto pelo .NET; `rundll32` hiberna em máquinas com
/// hibernação ligada, o que surpreende quem pediu apenas suspender.
#[cfg(windows)]
pub fn sleep() {
    let _ = std::process::Command::new("powershell")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-Command",
            "Add-Type -AssemblyName System.Windows.Forms; [System.Windows.Forms.Application]::SetSuspendState('Suspend', $false, $false)",
        ])
        .spawn();
}

#[cfg(not(windows))]
pub fn sleep() {
    let _ = std::process::Command::new("systemctl")
        .arg("suspend")
        .spawn();
}

/// Desliga com 60 s de carência: dá tempo de ver a notificação e cancelar com
/// `shutdown /a` se o desligamento não era o que a pessoa queria.
#[cfg(windows)]
pub fn shutdown() {
    let _ = std::process::Command::new("shutdown")
        .args([
            "/s",
            "/t",
            "60",
            "/c",
            crate::locale::tr(
                "SweetTorrent: all downloads finished.",
                "SweetTorrent: todos os downloads terminaram.",
            ),
        ])
        .spawn();
}

#[cfg(not(windows))]
pub fn shutdown() {
    let _ = std::process::Command::new("shutdown")
        .args(["-h", "now"])
        .spawn();
}
