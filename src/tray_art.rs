//! Arte do ícone da bandeja: o glifo desenhado para cada tamanho (16/20/24/32 px, fonte em
//! `styx/tray-icons`) e na cor que contrasta com a barra de tarefas — escuro na barra clara,
//! branco na escura.
//!
//! No Windows a bandeja mora numa thread própria com laço de mensagens (`host`): com a janela
//! oculta o app não roda frame, e é justamente quando só o ícone aparece que o tema ou a escala
//! da barra podem mudar. A thread confere a cada segundo e troca o ícone quando muda.

/// Tamanhos desenhados, crescentes.
pub const SIZES: [u32; 4] = [16, 20, 24, 32];

/// Tema da barra de tarefas (`SystemUsesLightTheme`), não o do app.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Taskbar {
    Light,
    Dark,
}

/// O valor do registro → tema da barra. Sem o valor (Windows antigo ou chave ausente) a barra
/// é escura, o padrão do sistema.
pub fn taskbar_from(system_uses_light_theme: Option<u32>) -> Taskbar {
    match system_uses_light_theme {
        Some(v) if v != 0 => Taskbar::Light,
        _ => Taskbar::Dark,
    }
}

/// O desenho para o tamanho que a barra pede: o menor que o cobre (o shell reduz melhor do que
/// amplia); acima do maior, o maior.
pub fn pick_size(target: u32) -> u32 {
    SIZES.iter().copied().find(|&s| s >= target).unwrap_or(SIZES[SIZES.len() - 1])
}

/// Tamanho do ícone pequeno numa escala, quando o SO não responde: 16 px a 96 dpi.
pub fn small_icon_px(dpi: u32) -> u32 {
    (16 * dpi + 48) / 96
}

macro_rules! art {
    ($variant:literal, $size:literal) => {
        include_bytes!(concat!("../icons/tray/", $variant, "-", $size, ".png"))
    };
}

/// O PNG para a barra e o tamanho pedidos. Barra clara leva o glifo escuro (`light-*`); escura,
/// o branco (`dark-*`).
pub fn png(bar: Taskbar, target: u32) -> &'static [u8] {
    match (bar, pick_size(target)) {
        (Taskbar::Light, 16) => art!("light", "16"),
        (Taskbar::Light, 20) => art!("light", "20"),
        (Taskbar::Light, 24) => art!("light", "24"),
        (Taskbar::Light, _) => art!("light", "32"),
        (Taskbar::Dark, 16) => art!("dark", "16"),
        (Taskbar::Dark, 20) => art!("dark", "20"),
        (Taskbar::Dark, 24) => art!("dark", "24"),
        (Taskbar::Dark, _) => art!("dark", "32"),
    }
}

#[cfg(windows)]
pub use win::{Host, spawn};

#[cfg(windows)]
mod win {
    use std::sync::mpsc::channel;
    use std::thread::JoinHandle;

    use tray_icon::{Icon, TrayIconBuilder};
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, FindWindowW, GetMessageW, KillTimer, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, SM_CXSMICON, SetTimer,
        TranslateMessage, WM_QUIT, WM_TIMER, WM_USER,
    };
    use windows::core::w;

    use super::{Taskbar, png, small_icon_px, taskbar_from};

    /// De quanto em quanto a thread confere o tema e a escala da barra.
    const CHECK_MS: u32 = 1000;

    /// Tema da barra de tarefas, lido do registro a cada conferida (o usuário troca ao vivo).
    fn taskbar() -> Taskbar {
        let mut value = 0u32;
        let mut len = std::mem::size_of::<u32>() as u32;
        // SAFETY: `value` e `len` vivem até o fim da chamada; o tipo pedido (DWORD) cabe em `value`.
        let read = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
                w!("SystemUsesLightTheme"),
                RRF_RT_REG_DWORD,
                None,
                Some((&raw mut value).cast()),
                Some(&raw mut len),
            )
        };
        taskbar_from(read.is_ok().then_some(value))
    }

    /// Tamanho do ícone pequeno na escala do monitor da barra (muda ao arrastar a barra ou trocar a escala).
    fn target_px() -> u32 {
        // SAFETY: só leitura de janela do shell e métrica do sistema, sem ponteiro nosso.
        unsafe {
            let dpi = FindWindowW(w!("Shell_TrayWnd"), None).map(|h| GetDpiForWindow(h)).unwrap_or(0);
            let dpi = if dpi == 0 { 96 } else { dpi };
            match u32::try_from(GetSystemMetricsForDpi(SM_CXSMICON, dpi)) {
                Ok(px) if px > 0 => px,
                _ => small_icon_px(dpi),
            }
        }
    }

    fn icon(bar: Taskbar, target: u32) -> Option<Icon> {
        let img = image::load_from_memory(png(bar, target)).ok()?.to_rgba8();
        let (w, h) = img.dimensions();
        Icon::from_rgba(img.into_raw(), w, h).ok()
    }

    /// A bandeja viva na thread dela. O drop encerra a thread, que tira o ícone da barra.
    pub struct Host {
        thread_id: u32,
        join: Option<JoinHandle<()>>,
    }

    impl Drop for Host {
        fn drop(&mut self) {
            // SAFETY: mensagem sem ponteiro para uma thread nossa, que tem fila desde a subida.
            let _ = unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) };
            if let Some(join) = self.join.take() {
                let _ = join.join();
            }
        }
    }

    /// Sobe a bandeja numa thread própria. `build` monta o builder (menu, tooltip) DENTRO da thread,
    /// porque menu e ícone não são `Send`; o ícone é posto aqui. `None` = a bandeja não subiu.
    pub fn spawn<F>(name: &str, build: F) -> Option<Host>
    where
        F: FnOnce() -> TrayIconBuilder + Send + 'static,
    {
        let (ready_tx, ready_rx) = channel::<Option<u32>>();
        let join = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                let mut msg = MSG::default();
                // SAFETY: `msg` é nosso; só cria a fila da thread (o `PostThreadMessageW` do drop precisa dela).
                let _ = unsafe { PeekMessageW(&mut msg, None, WM_USER, WM_USER, PM_NOREMOVE) };
                let mut shown = (taskbar(), target_px());
                let mut builder = build();
                if let Some(icon) = icon(shown.0, shown.1) {
                    builder = builder.with_icon(icon);
                }
                let tray = match builder.build() {
                    Ok(tray) => tray,
                    Err(e) => {
                        eprintln!("bandeja: não deu para criar: {e}");
                        let _ = ready_tx.send(None);
                        return;
                    }
                };
                // SAFETY: sem ponteiro.
                let _ = ready_tx.send(Some(unsafe { GetCurrentThreadId() }));
                // SAFETY: timer da thread (sem janela nem callback): chega como WM_TIMER na fila.
                let timer = unsafe { SetTimer(None, 0, CHECK_MS, None) };
                loop {
                    // SAFETY: `msg` é nosso; o laço é o que atende a janela oculta do tray-icon.
                    let got = unsafe { GetMessageW(&mut msg, None, 0, 0) };
                    if got.0 <= 0 {
                        break;
                    }
                    if msg.message == WM_TIMER && msg.hwnd.is_invalid() {
                        let now = (taskbar(), target_px());
                        if now != shown {
                            if let Some(icon) = icon(now.0, now.1) {
                                let _ = tray.set_icon(Some(icon));
                            }
                            shown = now;
                        }
                        continue;
                    }
                    // SAFETY: mensagem vinda do `GetMessageW` acima.
                    unsafe {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }
                // SAFETY: o timer desta thread, criado acima.
                let _ = unsafe { KillTimer(None, timer) };
                drop(tray);
            })
            .ok()?;
        match ready_rx.recv() {
            Ok(Some(thread_id)) => Some(Host { thread_id, join: Some(join) }),
            _ => {
                let _ = join.join();
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_scale_gets_the_size_drawn_for_it() {
        // 100%, 125%, 150%, 200% da barra: o desenho exato.
        for (target, size) in [(16, 16), (20, 20), (24, 24), (32, 32)] {
            assert_eq!(pick_size(target), size);
        }
    }

    #[test]
    fn between_sizes_the_next_one_up_is_used() {
        assert_eq!(pick_size(18), 20);
        assert_eq!(pick_size(28), 32, "175%");
        assert_eq!(pick_size(1), 16);
    }

    #[test]
    fn above_the_largest_the_largest_is_used() {
        assert_eq!(pick_size(40), 32, "250%");
    }

    #[test]
    fn the_small_icon_follows_the_dpi() {
        assert_eq!(small_icon_px(96), 16);
        assert_eq!(small_icon_px(120), 20);
        assert_eq!(small_icon_px(144), 24);
        assert_eq!(small_icon_px(168), 28);
        assert_eq!(small_icon_px(192), 32);
    }

    #[test]
    fn the_registry_value_picks_the_taskbar_theme() {
        assert_eq!(taskbar_from(Some(1)), Taskbar::Light);
        assert_eq!(taskbar_from(Some(0)), Taskbar::Dark);
        assert_eq!(taskbar_from(None), Taskbar::Dark, "sem o valor, a barra é escura");
    }

    /// Pixels opacos do PNG: (largura, altura, luminância média deles).
    fn ink(bytes: &[u8]) -> (u32, u32, u32) {
        let img = image::load_from_memory(bytes).expect("png").to_rgba8();
        let lum: Vec<u32> = img.pixels().filter(|p| p.0[3] > 200).map(|p| (u32::from(p.0[0]) + u32::from(p.0[1]) + u32::from(p.0[2])) / 3).collect();
        assert!(!lum.is_empty(), "glifo vazio");
        (img.width(), img.height(), lum.iter().sum::<u32>() / lum.len() as u32)
    }

    #[test]
    fn the_png_has_the_size_asked_and_contrasts_with_the_taskbar() {
        for size in SIZES {
            let (w, h, light_bar) = ink(png(Taskbar::Light, size));
            assert_eq!((w, h), (size, size));
            assert!(light_bar < 64, "barra clara pede glifo escuro ({size} px)");
            let (w, h, dark_bar) = ink(png(Taskbar::Dark, size));
            assert_eq!((w, h), (size, size));
            assert!(dark_bar > 192, "barra escura pede glifo branco ({size} px)");
        }
    }
}
