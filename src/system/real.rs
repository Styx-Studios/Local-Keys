//! The system itself. Not compiled in the tests (see `system.rs`).

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use zeroize::Zeroizing;

use super::Copied;
use crate::pickers::Ask;

/// O serviço das chaves do desbloqueio rápido no cofre de credenciais do SO.
#[cfg(windows)]
const KEYRING_SERVICE: &str = "LocalKeys";

/// The app's settings folder (`config.json`, `state.json`, the instance lock).
pub fn settings_folder() -> PathBuf {
    crate::prefs::config_dir(crate::APP_ID)
}

/// Shows the native dialog and waits for its answer (in a thread of `pickers.rs`): empty when it was cancelled.
pub async fn show_dialog(ask: Ask) -> Vec<PathBuf> {
    match ask {
        Ask::File(d) => d.pick_file().await.map(|h| vec![h.path().to_path_buf()]).unwrap_or_default(),
        Ask::Files(d) => d.pick_files().await.map(|hs| hs.into_iter().map(|h| h.path().to_path_buf()).collect()).unwrap_or_default(),
        Ask::Save(d) => d.save_file().await.map(|h| vec![h.path().to_path_buf()]).unwrap_or_default(),
    }
}

/// How long a copied password stays in the clipboard.
const CLEAR_AFTER: Duration = Duration::from_secs(30);

/// The clipboard, the credential store and the browser, for one app.
#[derive(Default)]
pub struct System {
    copied: Arc<Copied>,
}

impl System {
    /// Copia texto que não é segredo.
    pub fn copy_text(&self, text: String) -> Result<(), String> {
        arboard::Clipboard::new().and_then(|mut c| c.set_text(text)).map_err(|e| e.to_string())
    }

    /// Copia um segredo sem vazar em histórico/nuvem, e o limpa em 30 s se ainda for ele que está lá.
    pub fn copy_secret(&self, text: String) -> Result<(), String> {
        let text = Zeroizing::new(text);
        clipboard::set_secret(&text)?;
        let which = self.copied.put(text);
        let copied = self.copied.clone();
        let clearing = std::thread::Builder::new().name("keys-clipboard".into()).spawn(move || {
            std::thread::sleep(CLEAR_AFTER);
            copied.forget(Some(which), clipboard::clear_if_it_holds);
        });
        clearing.map(|_| ()).map_err(|error| {
            // Nobody would clear it later.
            self.clear_copied_secret();
            error.to_string()
        })
    }

    /// Clears the clipboard now if it still holds the last copied password: only this process does it, so whatever
    /// closes the app calls this. Quick, and nothing when there is no password to clear.
    pub fn clear_copied_secret(&self) {
        self.copied.forget(None, clipboard::clear_if_it_holds);
    }

    /// The image in the clipboard. `None` also when its size doesn't match its bytes: that is no image.
    pub fn clipboard_image(&self) -> Option<image::RgbaImage> {
        let image = arboard::Clipboard::new().and_then(|mut c| c.get_image()).ok()?;
        let (width, height) = (u32::try_from(image.width).ok()?, u32::try_from(image.height).ok()?);
        image::RgbaImage::from_raw(width, height, image.bytes.into_owned())
    }

    /// A chave (base64) do desbloqueio rápido guardada para o cofre em `path`. Só no Windows: o secret-service do
    /// Linux puxaria libdbus pro build (runner/AppImage sem dbus-1); lá nunca há chave.
    #[cfg(windows)]
    pub fn stored_key(&self, path: &str) -> Option<String> {
        keyring::Entry::new(KEYRING_SERVICE, path).and_then(|e| e.get_password()).ok()
    }

    #[cfg(not(windows))]
    pub fn stored_key(&self, _path: &str) -> Option<String> {
        None
    }

    #[cfg(windows)]
    pub fn store_key(&self, path: &str, key: &str) {
        if let Ok(entry) = keyring::Entry::new(KEYRING_SERVICE, path) {
            let _ = entry.set_password(key);
        }
    }

    #[cfg(not(windows))]
    pub fn store_key(&self, _path: &str, _key: &str) {}

    #[cfg(windows)]
    pub fn forget_key(&self, path: &str) {
        if let Ok(entry) = keyring::Entry::new(KEYRING_SERVICE, path) {
            let _ = entry.delete_credential();
        }
    }

    #[cfg(not(windows))]
    pub fn forget_key(&self, _path: &str) {}

    /// Abre a página da release no navegador — ação "Download" do prompt do
    /// updater, para instalações que não se auto-atualizam (zip solto, dev build).
    pub fn open_url(&self, url: &str) {
        #[cfg(windows)]
        {
            use windows::Win32::UI::Shell::ShellExecuteW;
            use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
            use windows::core::{HSTRING, PCWSTR};
            let verb = HSTRING::from("open");
            let file = HSTRING::from(url);
            // > 32 = lançou (mesma convenção do antigo autoupdate com "runas").
            let res = unsafe { ShellExecuteW(None, PCWSTR(verb.as_ptr()), PCWSTR(file.as_ptr()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) };
            if res.0 as usize <= 32 {
                eprintln!("update: falha ao abrir {url} (código {})", res.0 as usize);
            }
        }
        #[cfg(not(windows))]
        {
            if std::process::Command::new("xdg-open").arg(url).spawn().is_err() {
                eprintln!("update: falha ao abrir {url}");
            }
        }
    }
}

// Copiar segredo sem vazar em histórico/nuvem.
//
// Windows: escreve marcando os formatos de exclusão (KeePass/1Password-style). É o que impede a senha de cair no Win+V
// e no histórico do lab-clip/LocalClip.
//
// Fora do Windows: arboard, sem os formatos, que são convenção do Windows.

#[cfg(windows)]
mod clipboard {
    //! Clipboard no Windows com **exclusão do histórico (Win+V) e da nuvem**.
    use std::time::Duration;

    use clipboard_win::{Clipboard, raw, register_format};
    use zeroize::Zeroizing;

    /// Formatos que instruem o Windows a não guardar/sincronizar o conteúdo.
    const EXCLUSION_FORMATS: [&str; 3] =
        ["ExcludeClipboardContentFromMonitorProcessing", "CanIncludeInClipboardHistory", "CanUploadToCloudClipboard"];

    pub fn set_secret(text: &str) -> Result<(), String> {
        // Abre a área de transferência (RAII: fecha ao sair da função).
        let _clip = Clipboard::new_attempts(10).map_err(|e| format!("abrir clipboard: {e}"))?;
        // set_string limpa e grava o texto (CF_UNICODETEXT).
        raw::set_string(text).map_err(|e| format!("gravar clipboard: {e}"))?;
        // Adiciona os formatos de exclusão SEM limpar o texto.
        for name in EXCLUSION_FORMATS {
            if let Some(fmt) = register_format(name) {
                let _ = raw::set_without_clear(fmt.get(), &[0u8; 4]);
            }
        }
        Ok(())
    }

    /// Só limpa se a área de transferência ainda contiver o segredo (para não apagar algo que o usuário copiou depois).
    /// Looked at and cleared with the clipboard open once: nothing is copied in between. Another program may have it
    /// open for a moment, so this tries for about 100 ms; an app that is closing waits for no more than that.
    pub fn clear_if_it_holds(text: &str) {
        for _ in 0..10 {
            if let Ok(_clip) = Clipboard::new_attempts(10) {
                let mut current = Zeroizing::new(Vec::new());
                // An error: what is there is no text, so not the password.
                if raw::get_string(&mut current).is_ok() && current.as_slice() == text.as_bytes() {
                    let _ = raw::empty();
                }
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

#[cfg(not(windows))]
mod clipboard {
    use zeroize::Zeroizing;

    pub fn set_secret(text: &str) -> Result<(), String> {
        arboard::Clipboard::new().and_then(|mut c| c.set_text(text)).map_err(|e| e.to_string())
    }

    /// Só limpa se a área de transferência ainda contiver o segredo (para não apagar algo que o usuário copiou depois).
    pub fn clear_if_it_holds(text: &str) {
        if let Ok(mut c) = arboard::Clipboard::new()
            && c.get_text().map(Zeroizing::new).is_ok_and(|current| current.as_str() == text)
        {
            let _ = c.set_text("");
        }
    }
}
