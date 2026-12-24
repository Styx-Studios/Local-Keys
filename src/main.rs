//! Local Keys — gerenciador de senhas 100% local e offline da suíte Local (Rust + egui forkado).
//!
//! - **Cofre `.tkeys`**: cifra e formato em `crypto.rs` (Argon2id + XChaCha20-Poly1305, primitivas prontas,
//!   nada feito em casa), TOTP em `totp.rs`, o JSON do cofre e a gravação atômica em `vault.rs`.
//! - **Nada pesado na thread da UI**: Argon2id, PBKDF2 do Bitwarden, `.kdbx` e leitura de arquivo rodam num job
//!   (`jobs.rs`), um por vez; o resultado volta por canal e a thread acorda a UI com `request_repaint()`.
//! - **Desbloqueio rápido** (Windows, opt-in): a chave derivada fica no cofre do SO (keyring).
//! - **Bandeja** (Windows): o X esconde; "Sair" fecha de verdade. Os handlers vivem numa thread própria porque a
//!   janela oculta congela o `update` (`winctl.rs`).
//! - **Importa** KeePass `.kdbx`, Bitwarden (cifrado ou não) e CSV; **exporta** JSON/CSV em claro com aviso.
//!   Gerador de senha/passphrase com medidor zxcvbn, anexos, pastas, favoritos ★, lixeira.
//! - **Casca da suíte** em `shell.rs` (tema, Configurações, paleta), idiomas em `i18n.rs`, preferências em
//!   `prefs.rs`, cores em `theme.rs`.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod clipboard;
// What closes the app over work that is not saved: an update waits, the end of the Windows session saves.
mod closing;
mod i18n;
mod jobs;
mod pickers;
mod prefs;
mod qr;
// A gravação do cofre fora da thread da interface (item 5): um save por vez, sem segredo na thread.
mod save;
// O modelo de seleção da lista (unidade 5, peça 2): a tela usa o estado e a barra em `selection_ui.rs`.
mod selection;
mod selection_ui;
mod shell;
mod size_limit;
mod theme;

#[cfg(windows)]
mod winctl;

#[cfg(test)]
mod ui_tests;

use localkeys_core::{
    bwdecrypt, card, change_kind, cpf, crypto, disk_merge, export, filters, generation, generator, import, kdbx, merge, merge_other, otpauth, rekey,
    totp, vault, vault_export, vault_file,
};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;

use craft_icons::Icon;
use craft_platform::graphics::{FailureText, Launch, OpenGlProbe};
use eframe::egui;
use i18n::{tr, tr_fmt, tr_n, trc};
use jobs::{AttachmentRead, Created, Job, JobError, JobResult, Renewed, Unlocked};
use prefs::{Prefs, config_dir};
use zeroize::Zeroizing;

const APP_ID: &str = "local-keys";
#[cfg(windows)]
const KEYRING_SERVICE: &str = "LocalKeys";

/// Título da janela: o `winctl` acha a janela por ele para escondê-la e trazê-la de volta pela bandeja.
const WINDOW_TITLE: &str = "Local Keys";

/// Alvo dos anexos escolhidos no formulário de item: não é um id de item (os ids são UUIDs).
const FORM_ATTACH: &str = "\u{0}form";
/// O diálogo de anexos de um item salvo só tem o campo de caminho digitado fora do Windows (sem gtk
/// no AppImage); no Windows o picker nativo é a única fonte. Fonte única do `cfg` — usado no campo e
/// na decisão de avisar quando o seletor volta vazio.
const HAS_TYPED_ATTACH_PATH: bool = !cfg!(windows);
const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Carrega o ícone da janela (title bar + taskbar) do `icon.ico` embutido.
fn load_window_icon() -> egui::IconData {
    let icon_bytes = include_bytes!("../icon.ico");
    match image::load_from_memory(icon_bytes) {
        Ok(img) => {
            let rgba = img.to_rgba8();
            let (w, h) = rgba.dimensions();
            egui::IconData { rgba: rgba.into_raw(), width: w, height: h }
        }
        Err(e) => {
            eprintln!("ícone: falha ao decodificar icon.ico: {e}");
            egui::IconData::default()
        }
    }
}

fn main() -> ExitCode {
    // First of all. Windows: `Launch` may start a copy of this program just to see whether the OpenGL driver
    // loads; in that copy this ends the process. Whatever came before would run in the copy too: the
    // single-instance lock below would call the window of the app that started it.
    let opengl = craft_platform::graphics::answer_opengl_probe();

    // Windows: o helper de update é uma CÓPIA deste programa iniciada com
    // `--finish-update` (craft_update). Roda ANTES da guarda de instância
    // única abaixo, que o helper não pode bloquear (ele espera o app sair e
    // instala por conta própria).
    #[cfg(windows)]
    if let Some(result) = craft_update::self_update::finish(&craft_update::suite::LOCALKEYS, &std::env::args_os().skip(1).collect::<Vec<_>>()) {
        std::process::exit(i32::from(result.is_err()));
    }

    let settings = config_dir(APP_ID);
    // ── single-instance (só Windows — é lá que o X esconde pra bandeja) ──
    // Mesmo desenho do lab-clip (onda 9): lock de ARQUIVO (`File::try_lock` —
    // o kernel libera sozinho em crash) + flag "mostra-te" consumida pela
    // thread da bandeja. Sem isso, abrir pelo ícone de novo cria uma segunda
    // instância (e segunda bandeja) em vez de acordar a que já existe.
    #[cfg(windows)]
    match single_instance(&settings) {
        Instance::Second => return ExitCode::SUCCESS,    // a bandeja do primeiro atende a flag e mostra
        Instance::First(lock) => std::mem::forget(lock), // lock vive até o processo morrer
    }

    let prefs = Prefs::load_from(&settings.join("config.json"));
    // "Abrir com" / duplo clique num `.tkeys`: o Explorer e o `%F` do .desktop mandam o caminho no argv.
    let initial_vault = vault_from_args(std::env::args_os().skip(1));
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(WINDOW_TITLE)
            .with_inner_size([480.0, 660.0])
            .with_min_inner_size([340.0, 640.0])
            .with_icon(load_window_icon()),
        ..Default::default()
    };
    launch(opengl, &prefs, &settings).run_to_exit_code(
        options,
        Box::new(move |cc| {
            // O carregador de SVG dos ícones da suíte (craft-icons).
            egui_extras::install_image_loaders(&cc.egui_ctx);
            theme::apply(&cc.egui_ctx, prefs.mode());
            // Linux: a escolha clara/escura do desktop, que o winit não informa.
            craft_desktop_theme::follow(&cc.egui_ctx);
            // A preferência decide se a verificação do arranque roda: lida antes de `prefs` ir para o app.
            let mut app = KeysApp::new(prefs, initial_vault);
            // O seletor nativo nasce com a janela do app como mãe (abre na frente dela).
            app.attach_dialog_parent(cc);
            // Check de update no arranque: achou release nova, o prompt do updater abre sozinho
            // (craft_update::dialog), a nao ser que a pessoa o tenha desligado nas Configurações.
            app.check_updates_at_start(&cc.egui_ctx);
            Ok(Box::new(app))
        }),
    )
}

/// What a start of the app finds.
#[cfg(windows)]
enum Instance {
    /// No other is running. The lock lasts as long as the file is open; `None` when it can't be opened, and the
    /// app runs unguarded, which is better than not running.
    First(Option<std::fs::File>),
    /// Another holds the lock, and was asked to show itself.
    Second,
}

/// Takes the single-instance lock in `dir`, the settings folder, or calls the instance that has it.
#[cfg(windows)]
fn single_instance(dir: &Path) -> Instance {
    let _ = std::fs::create_dir_all(dir);
    let Ok(lock) = std::fs::OpenOptions::new().create(true).write(true).truncate(false).open(dir.join("instance.lock")) else {
        return Instance::First(None);
    };
    if lock.try_lock().is_ok() {
        return Instance::First(Some(lock));
    }
    let _ = std::fs::write(dir.join("show.flag"), b"1");
    Instance::Second
}

/// How the window opens. On Windows: never Vulkan, OpenGL only where DirectX 12 has no usable GPU and its driver
/// loads in a copy of the app, and a second start when the first finds no graphics. When nothing opens, a message
/// says so, in the language of the settings: this sets it, for the interface as well. The record of the start's
/// graphics goes to `settings`, the app's settings folder (the app has no log).
fn launch(opengl: OpenGlProbe, prefs: &Prefs, settings: &Path) -> Launch {
    i18n::set_language(&prefs.language);
    // A relative folder (no profile in the environment) would leave the file wherever the app was started from.
    let record = settings.is_absolute().then(|| settings.join("graphics.log"));
    Launch::new(APP_ID)
        .probe_opengl(opengl)
        .record_in(record)
        .failure_text(FailureText::default().translated(|source| i18n::tr_text(source).to_owned()))
}

/// O cofre pedido na linha de comando: o primeiro argumento com extensão `.tkeys` (sem diferenciar
/// maiúsculas). Flags como `--finish-update` e arquivos de outro tipo não contam; um caminho que
/// não é UTF-8 também não (o campo de caminho da tela de desbloqueio é `String`).
fn vault_from_args<I>(args: I) -> Option<String>
where
    I: IntoIterator,
    I::Item: Into<std::ffi::OsString>,
{
    args.into_iter().map(Into::into).find_map(|arg: std::ffi::OsString| {
        let path = std::path::Path::new(&arg);
        let is_vault = path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("tkeys"));
        if is_vault { arg.into_string().ok() } else { None }
    })
}

/// Abre a página da release no navegador — ação "Download" do prompt do
/// updater, para instalações que não se auto-atualizam (zip solto, dev build).
fn open_url(url: &str) {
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

/// Formato escolhido na janela de importação (a senha só é pedida nos dois
/// primeiros; CSV é texto claro).
#[derive(Clone, Copy, PartialEq, Eq)]
enum ImportKind {
    Kdbx,
    Bitwarden,
    Csv,
}

/// Linux: os caminhos digitados no campo vêm separados por `;` — separa,
/// tira os espaços das pontas e descarta os vazios. (No Windows sobrevive
/// como fallback do campo — que lá não é renderizado.)
fn split_attachment_paths(text: &str) -> Vec<String> {
    text.split(';').map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect()
}

/// Formato do export em claro — o oficial só tem estes dois (`export.ts`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum ExportKind {
    Json,
    Csv,
}

/// O que o "+" oferece antes de abrir o formulário (o `NewItemSheet` do Android). **Item livre** é uma
/// nota que já abre com um campo personalizado vazio — sem formato pronto.
#[derive(Clone, Copy, PartialEq, Eq)]
enum NewKind {
    Login,
    Card,
    Identity,
    Note,
    FreeItem,
}

impl NewKind {
    /// O tipo que vai no cofre (item livre é uma nota).
    fn kind(self) -> vault::ItemKind {
        match self {
            Self::Login => vault::ItemKind::Login,
            Self::Card => vault::ItemKind::Card,
            Self::Identity => vault::ItemKind::Identity,
            Self::Note | Self::FreeItem => vault::ItemKind::Note,
        }
    }

    fn icon(self) -> &'static str {
        if self == Self::FreeItem { "📄" } else { kind_icon(self.kind()) }
    }

    fn label(self) -> &'static str {
        if self == Self::FreeItem { tr("Free item") } else { kind_label(self.kind()) }
    }
}

/// Ícone de cada tipo (lista, seletor e crachá do form usam o mesmo) — os glifos existem nas fontes
/// embutidas (Noto Emoji), o guarda de glyphs dos testes confirma.
fn kind_icon(kind: vault::ItemKind) -> &'static str {
    match kind {
        vault::ItemKind::Login => "🔑",
        vault::ItemKind::Note => "📝",
        vault::ItemKind::Card => "💳",
        vault::ItemKind::Identity => "👤",
    }
}

/// Nome de cada tipo no idioma da interface.
fn kind_label(kind: vault::ItemKind) -> &'static str {
    match kind {
        vault::ItemKind::Login => tr("Login"),
        vault::ItemKind::Note => tr("Note"),
        vault::ItemKind::Card => tr("Card"),
        vault::ItemKind::Identity => tr("Identity"),
    }
}

/// O rótulo de um tipo no popup Filtrar e no chip (plural, como o Android; "All" é "Todos" no
/// contexto `filter`, que não é o "Todas" das pastas).
fn filter_kind_label(kind: filters::KindFilter) -> &'static str {
    match kind {
        filters::KindFilter::All => trc("filter", "All"),
        filters::KindFilter::Logins => tr("Logins"),
        filters::KindFilter::Notes => tr("Notes"),
        filters::KindFilter::Cards => tr("Cards"),
        filters::KindFilter::Identities => tr("Identities"),
    }
}

/// Os rótulos dos campos que a mudança de tipo gera (a regra do núcleo): as MESMAS chaves que o formulário
/// já mostra para esses campos, para o campo extra nascer com o nome que a pessoa conhece — com uma exceção:
/// o número do cartão vira "Card number", embora o formulário o rotule "Number"; sozinho, fora do cartão, o
/// rótulo curto não diz o que é.
fn field_labels() -> change_kind::FieldLabels {
    change_kind::FieldLabels {
        username: tr("Username").into(),
        password: tr("Password").into(),
        website: tr("URL").into(),
        totp: tr("TOTP").into(),
        cardholder: tr("Cardholder").into(),
        brand: tr("Brand").into(),
        card_number: tr("Card number").into(),
        expiry: tr("Expiry (MM/YY)").into(),
        security_code: tr("Security code").into(),
        first_name: tr("First name").into(),
        last_name: tr("Last name").into(),
        email: tr("E-mail").into(),
        phone: tr("Phone").into(),
        address: tr("Address").into(),
    }
}

/// O motivo do export da SELEÇÃO recusado, no idioma da interface. O `Display` do núcleo é diagnóstico em inglês e
/// não chega à tela; o id cru do item não aparece.
fn export_vault_error_text(error: &vault_export::ExportVaultError) -> String {
    match error {
        vault_export::ExportVaultError::NoItems => tr("Select at least one item to export."),
        vault_export::ExportVaultError::NotAnObject | vault_export::ExportVaultError::MissingId => {
            tr("The selection has an item that is not valid; nothing was exported.")
        }
        vault_export::ExportVaultError::UnknownId { .. } => tr("One of the selected items no longer exists in the vault; nothing was exported."),
        vault_export::ExportVaultError::MalformedVault => tr("The vault has no valid item list; nothing was exported."),
        vault_export::ExportVaultError::InvalidJson { .. } | vault_export::ExportVaultError::Serialize(_) => {
            tr("The export could not be completed; nothing was exported.")
        }
    }
    .to_string()
}

/// O motivo da junção de outro cofre recusada, no idioma da interface. O `Display` do núcleo é diagnóstico em
/// inglês e não chega à tela; o id cru do item não aparece.
fn merge_other_error_text(error: &merge_other::MergeOtherError) -> String {
    match error {
        merge_other::MergeOtherError::MalformedVault { .. } => tr("one of the vaults has no valid item list; nothing was merged"),
        merge_other::MergeOtherError::ItemNotObject { .. } => tr("an item in one of the vaults is not valid; nothing was merged"),
        merge_other::MergeOtherError::ItemWithoutId { .. } => tr("an item in one of the vaults has no id; nothing was merged"),
        merge_other::MergeOtherError::FolderNotObject { .. } => tr("a folder in one of the vaults is not valid; nothing was merged"),
        merge_other::MergeOtherError::FolderWithoutId { .. } => tr("a folder in one of the vaults has no id; nothing was merged"),
        merge_other::MergeOtherError::InvalidJson { .. } | merge_other::MergeOtherError::Serialize(_) => {
            tr("the vaults could not be merged; nothing was merged")
        }
    }
    .to_string()
}

/// O motivo da conversão recusada no idioma da interface. O `Display` do núcleo é diagnóstico em inglês e
/// não chega à tela; o nome cru do campo/objeto também não (o usuário vê só a explicação).
fn change_kind_error_text(error: &change_kind::ChangeKindError) -> String {
    match error {
        change_kind::ChangeKindError::NotAnObject => tr("This item cannot change type: it is not a valid vault item."),
        change_kind::ChangeKindError::UnknownKind => tr("This item cannot change type: its current type is unknown."),
        change_kind::ChangeKindError::UnknownField { .. } => tr("This item cannot change type: it has a field this app cannot convert."),
        change_kind::ChangeKindError::UnexpectedValue { .. } => tr("This item cannot change type: one of its fields has an unexpected value."),
        change_kind::ChangeKindError::MalformedTypedObject { .. } => tr("This item cannot change type: one of its parts is not a valid object."),
        change_kind::ChangeKindError::MalformedCustomFields => tr("This item cannot change type: its custom fields are not a valid list."),
        change_kind::ChangeKindError::MalformedVault => tr("This item cannot change type: the vault has no valid item list."),
        change_kind::ChangeKindError::InvalidJson(_) => tr("This item cannot change type: its data is not valid JSON."),
        change_kind::ChangeKindError::Serialize(_) => tr("This item cannot change type: its data could not be written."),
    }
    .to_string()
}

/// O texto do aviso de parâmetros fora do padrão (por exemplo "8 dígitos, 60 s, SHA-256").
fn unsupported_text(u: &otpauth::Unsupported) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(digits) = u.digits {
        parts.push(tr_fmt("{n} digits", &[("n", &digits.to_string())]));
    }
    if let Some(period) = u.period {
        parts.push(format!("{} {}", period, tr("s")));
    }
    if let Some(algorithm) = &u.algorithm {
        parts.push(algorithm.clone());
    }
    tr_fmt(
        "key saved, but the QR asks for {params}. Local Keys makes 6-digit codes every 30 s (SHA-1), so the codes may not match.",
        &[("params", &parts.join(", "))],
    )
}

/// O motivo do erro de TOTP no idioma da interface (`None` = campo vazio, sem texto).
fn totp_error_text(reason: otpauth::Reason) -> Option<&'static str> {
    match reason {
        otpauth::Reason::NotTotp => Some(tr("this is not a TOTP link (HOTP is not supported)")),
        otpauth::Reason::NoSecret => Some(tr("the link has no secret key")),
        otpauth::Reason::BadKey => Some(tr("invalid key: it must be base32 (letters A-Z and digits 2-7)")),
        otpauth::Reason::Empty => None,
    }
}

/// O código ao vivo de um segredo GRAVADO na linha da lista: a chave base32 crua ou o `secret` de um link
/// `otpauth://…` (o mesmo que o formulário e o Android aceitam — a paridade fecha aqui). Na falha, o texto já vem
/// no idioma da interface: o motivo do formulário quando o texto não serve; o erro cru do núcleo só quando um
/// segredo válido falha por outro motivo. `Err(None)` = nada a mostrar (segredo vazio).
fn totp_list_code(secret: &str) -> Result<totp::TotpCode, Option<String>> {
    match otpauth::parse(secret) {
        otpauth::ParseResult::Ok(parsed) => totp::now(&parsed.secret).map_err(|e| Some(format!("TOTP: {e}"))),
        otpauth::ParseResult::Invalid(reason) => Err(totp_error_text(reason).map(|msg| format!("TOTP: {msg}"))),
    }
}

/// O pedaço de `text` a partir do `otpauth://` (sem diferenciar maiúsculas), se houver — o link colado
/// pode entrar no fim de uma chave que já estava no campo.
fn otpauth_tail(text: &str) -> Option<&str> {
    let at = text.to_lowercase().find("otpauth://")?;
    Some(&text[at..])
}

/// Reposiciona o cursor de um `TextEdit` formatado-enquanto-digita: quem digitava no FIM do texto cru
/// (o caso comum) continua no fim do texto formatado; quem edita no meio fica como o egui deixar
/// (clampado). Sem isso, o formato que insere separadores deixa o cursor atrás deles e o próximo
/// dígito entra no meio.
fn cursor_do_fim(ctx: &egui::Context, id: egui::Id, cru_len: usize, novo_len: usize) {
    if let Some(mut st) = egui::text_edit::TextEditState::load(ctx, id)
        && let Some(range) = st.cursor.char_range()
        && range.primary.index.0 >= cru_len
    {
        st.cursor.set_char_range(Some(egui::text_selection::CCursorRange::one(egui::epaint::text::cursor::CCursor::new(novo_len))));
        st.store(ctx, id);
    }
}

/// Lê o `.tkeys` do caminho e confere que abre com a chave da sessão e parseia como cofre.
#[cfg(test)]
fn copia_abre(session: &crypto::SessionKey, path: &std::path::Path) -> bool {
    std::fs::read(path).is_ok_and(|file| {
        crypto::open_with_key(&session.key_bytes(), &file).is_ok_and(|(plain, _)| serde_json::from_slice::<serde_json::Value>(&plain).is_ok())
    })
}

/// How many versions changed on disk are joined in a row before the save gives up (a file that keeps
/// changing while it is saved). A new edit or a Save pressed by the person starts the count again.
const DISK_MERGE_LIMIT: u8 = 3;

/// The refusal shown when the version on disk could not be joined: what happened, why, and the way out.
fn disk_refusal(reason: &str, way_out: &str) -> String {
    format!("{}: {}. {}", tr(save::DISK_NOT_MERGED), reason, way_out)
}

/// Why the version on disk could not be joined, in the window's language.
fn disk_merge_reason(error: disk_merge::DiskMergeError) -> &'static str {
    match error {
        disk_merge::DiskMergeError::NotAVault => tr("the file on disk is not a .tkeys vault"),
        disk_merge::DiskMergeError::NewerFormat => tr("the file on disk uses a newer format version"),
        disk_merge::DiskMergeError::OtherKey => {
            tr("the file on disk does not open with this vault's key: a different password, or the file is damaged or incomplete; try saving again")
        }
        disk_merge::DiskMergeError::OtherKeySettings => tr("the file on disk was sealed with other key settings (salt or Argon2 parameters)"),
        disk_merge::DiskMergeError::Invalid => tr("the file on disk is not a valid vault"),
    }
}

/// What the window says after saving a vault joined with versions changed on disk: what came in.
fn disk_merged_text(summary: &disk_merge::DiskSummary) -> String {
    let mut parts = Vec::new();
    if summary.added > 0 {
        parts.push(tr_n(summary.added, "{n} item added from the file on disk", "{n} items added from the file on disk"));
    }
    if summary.updated > 0 {
        parts.push(tr_n(summary.updated, "{n} item updated from the file on disk", "{n} items updated from the file on disk"));
    }
    if summary.deleted > 0 {
        parts.push(tr_n(summary.deleted, "{n} item deleted by the other copy", "{n} items deleted by the other copy"));
    }
    if summary.restored > 0 {
        parts.push(tr_n(summary.restored, "{n} item restored by the other copy", "{n} items restored by the other copy"));
    }
    if summary.folders > 0 {
        parts.push(tr_n(summary.folders, "{n} folder change from the file on disk", "{n} folder changes from the file on disk"));
    }
    if summary.conflicts > 0 {
        parts.push(tr_n(
            summary.conflicts,
            "{n} conflict: changed on both sides; one version was kept",
            "{n} conflicts: changed on both sides; one version was kept",
        ));
    }
    if summary.older_copy {
        parts.push(tr("the file on disk was an older copy, so nothing was deleted from this one").to_string());
    }
    format!("{}: {}", tr(save::DISK_MERGED), parts.join(", "))
}

/// O caminho absoluto com `.` e `..` resolvidos no texto, sem tocar no disco: o fallback do [`same_path`] vale
/// também para arquivo que ainda não existe (o destino do export) e para caminho relativo.
fn absolute_lexical(path: &std::path::Path) -> std::path::PathBuf {
    let base = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut out = std::path::PathBuf::new();
    for component in base.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Os dois caminhos apontam para o MESMO arquivo? Compara canonicalizado quando os dois existem; senão, o caminho
/// absoluto com `.`/`..` resolvidos no texto (barras do SO e, no Windows, sem diferenciar maiúsculas). Usado para
/// recusar exportar por cima do cofre aberto, sincronizar/juntar o cofre com ele mesmo.
fn same_path(first: &str, second: &str) -> bool {
    let first = std::path::Path::new(first.trim());
    let second = std::path::Path::new(second.trim());
    if first.as_os_str().is_empty() || second.as_os_str().is_empty() {
        return false;
    }
    match (first.canonicalize(), second.canonicalize()) {
        (Ok(first), Ok(second)) => first == second,
        _ => {
            let normalize = |path: &std::path::Path| {
                let text = absolute_lexical(path).to_string_lossy().replace('/', std::path::MAIN_SEPARATOR_STR);
                #[cfg(windows)]
                let text = text.to_lowercase();
                text
            };
            normalize(first) == normalize(second)
        }
    }
}

/// Um campo personalizado no formulário: `id` vazio = campo novo (o `set_custom_fields` gera o id ao
/// gravar). `revealed` é estado só da UI (o 👁 do campo Oculto).
struct FormCustomField {
    id: String,
    name: String,
    value: String,
    hidden: bool,
    revealed: bool,
}

/// O aviso de tamanho antes de GUARDAR o anexo já lido (unidade 8): o anexo (cap de 10 MiB já conferido) e o
/// tamanho previsto do cofre. "Continuar" aplica o anexo e segue a fila; "Cancelar" descarta os dois.
struct AttachWarning {
    read: AttachmentRead,
    predicted: u64,
}

/// A sincronização calculada, esperando a confirmação (o resumo aparece ANTES de gravar).
#[derive(Clone)]
struct SyncPlan {
    /// O caminho da outra cópia (para gravar nela também).
    other_path: String,
    /// O cofre juntado (`merge::merge` do core).
    merged: serde_json::Value,
    /// O resumo que a tela mostra.
    summary: merge::MergeSummary,
    /// The memory's `state_version` the plan was computed from: a vault changed since (an edit, a join with
    /// the file on disk) makes the plan stale, and applying it would undo that change.
    version: u64,
}

/// A junção de um cofre DIFERENTE calculada, esperando a confirmação (o resumo aparece ANTES de gravar).
#[derive(Clone)]
struct MergePlan {
    /// O caminho do outro cofre (só leitura: nunca é gravado).
    other_path: String,
    /// O cofre juntado (`merge_other::merge_other` do core).
    merged: serde_json::Value,
    /// O resumo que a tela mostra.
    summary: merge_other::MergeSummary,
    /// The memory's `state_version` the join was computed from (see [`SyncPlan::version`]).
    version: u64,
}

/// O que espera o resultado de uma gravação ESPECIAL (não é o save do cofre aberto): a ordem é uma só por
/// vez, e cada uma tem um efeito diferente quando termina.
enum WriteWait {
    /// Trocar a senha mestra: o arquivo já recifrado com a senha nova. No ok, tranca — a sessão em memória
    /// foi derivada do salt antigo e um save reescreveria o cofre com a senha velha.
    Rekey,
    /// Sincronizar com outra cópia: as duas cópias com o cofre juntado. No ok, adota o resultado do plano.
    Sync,
    /// "Salvar cópia em pasta sincronizada": no ok, o arquivo novo passa a ser o cofre em uso. `version` é a
    /// versão da memória retratada (edição feita durante a gravação ainda conta como suja).
    Carry { destino: PathBuf, version: u64 },
}

impl ExportKind {
    fn ext(self) -> &'static str {
        match self {
            ExportKind::Json => "json",
            ExportKind::Csv => "csv",
        }
    }
}

/// MIME mínimo por extensão (o anexo vai pro JSON do vault; sem adivinhar
/// demais, o resto cai em `application/octet-stream`).
fn mime_by_ext(path: &str) -> &'static str {
    let ext = std::path::Path::new(path).extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "pdf" => "application/pdf",
        "txt" => "text/plain",
        "zip" => "application/zip",
        "json" => "application/json",
        _ => "application/octet-stream",
    }
}

/// Tamanho legível pra lista de anexos (o JSON guarda bytes crus).
fn human_size(bytes: usize) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    let b = bytes as f64;
    if b < KB {
        format!("{bytes} B")
    } else if b < MB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{:.1} MB", b / MB)
    }
}

/// Nome do item pelo id — só pro feedback ("fulano — restaurado"). Vazio se
/// o id não existir mais.
fn item_name(raw: &serde_json::Value, id: &str) -> String {
    raw.get("items")
        .and_then(serde_json::Value::as_array)
        .and_then(|arr| arr.iter().find(|it| it.get("id").and_then(serde_json::Value::as_str) == Some(id)))
        .and_then(|it| it.get("name"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .to_string()
}

/// O `kind` CRU do item no cofre, sem o mapeamento para nota do `item_full`: `None` quando falta ou é
/// desconhecido — nesse caso o formulário não oferece o seletor de tipo (o tipo fica fixo, como antes).
fn item_wire_kind(raw: &serde_json::Value, id: &str) -> Option<vault::ItemKind> {
    raw.get("items")
        .and_then(serde_json::Value::as_array)
        .and_then(|arr| arr.iter().find(|it| it.get("id").and_then(serde_json::Value::as_str) == Some(id)))
        .and_then(|it| it.get("kind"))
        .and_then(serde_json::Value::as_str)
        .and_then(vault::ItemKind::from_wire)
}

/// Ids (String) de TODOS os itens do vault — a lista "antes" do add.
fn item_ids(raw: &serde_json::Value) -> Vec<String> {
    raw.get("items")
        .and_then(serde_json::Value::as_array)
        .map(|arr| arr.iter().filter_map(|it| it.get("id").and_then(serde_json::Value::as_str).map(str::to_string)).collect())
        .unwrap_or_default()
}

/// O id do item ACABADO de criar: o primeiro id que não existia antes
/// (`add_login` gera o id lá dentro — o diff é como a UI o encontra).
fn novo_item_id(raw: &serde_json::Value, antes: &[String]) -> Option<String> {
    item_ids(raw).into_iter().find(|id| !antes.contains(id))
}

/// Rótulo da escala zxcvbn (0–4), no idioma da interface.
fn strength_label(score: u8) -> &'static str {
    match score {
        0 => tr("terrible"),
        1 => tr("weak"),
        2 => tr("fair"),
        3 => tr("strong"),
        _ => tr("excellent"),
    }
}

/// Vermelho → verde, um degrau por score.
fn strength_color(score: u8) -> egui::Color32 {
    match score {
        0 => egui::Color32::from_rgb(220, 60, 60),
        1 => egui::Color32::from_rgb(230, 130, 40),
        2 => egui::Color32::from_rgb(215, 190, 60),
        3 => egui::Color32::from_rgb(120, 190, 80),
        _ => egui::Color32::from_rgb(60, 170, 90),
    }
}

// ── kit de UI (onda 23) ────────────────────────────────────────────────────
// Versão SIMPLIFICADA do `widgets.rs` do local-pdf: mesmo desenho (modal com
// cartão, campo alto, pill, ghost, toast no rodapé), sem o sistema de tokens/
// motion/bidi de lá. As cores saem do tema aplicado (`theme::apply`), então o
// mesmo desenho funciona nos dois temas.

/// Recuo interno de um campo — molde do `FIELD_MARGIN` do local-pdf.
const FIELD_MARGIN: egui::Margin = egui::Margin::symmetric(10, 6);
/// Altura externa mínima de um campo de uma linha.
const FIELD_MIN_HEIGHT: f32 = 30.0;
/// Altura do botão pill desenhado à mão (o rodapé do formulário reserva essa altura).
const PILL_HEIGHT: f32 = 28.0;
/// Moldura do modal na vertical (`modal_frame` recua 16 em cima e 16 embaixo).
const MODAL_VERTICAL_MARGIN: f32 = 32.0;
/// Respiro entre o modal centrado e as bordas da janela.
const WINDOW_MARGIN: f32 = 16.0;
/// Rodapé fixo do formulário: o espaço antes dos botões (12) + a altura do pill.
const FORM_FOOTER_HEIGHT: f32 = 12.0 + PILL_HEIGHT;
/// Quanto tempo o toast fica na tela (o mesmo do local-pdf).
const TOAST_LIFETIME: std::time::Duration = std::time::Duration::from_millis(3500);

/// Cores derivadas do tema vigente (nada fixo: claro e escuro).
#[derive(Clone, Copy)]
struct Skin {
    /// Fundo do cartão do diálogo (o "sunken" da paleta).
    card: egui::Color32,
    /// Fundo dos campos DENTRO do diálogo (o "base", o inverso do cartão).
    field: egui::Color32,
    accent: egui::Color32,
    /// Texto sobre `accent` (pill primário).
    on_accent: egui::Color32,
    /// Tinta da opção/linha marcada e dos anéis de foco sobre a `selection`.
    accent_text: egui::Color32,
    text: egui::Color32,
    muted: egui::Color32,
    border: egui::Color32,
    /// Lavagem de hover (ghost buttons).
    hover: egui::Color32,
    /// Cartão invertido do toast/progresso (claro no tema escuro e vice-versa).
    inverted_fill: egui::Color32,
    inverted_text: egui::Color32,
    /// Aviso em texto (o tipo do formulário mudou).
    warn: egui::Color32,
    /// Erro em texto (gravação recusada).
    danger: egui::Color32,
}

impl Skin {
    fn of(ui: &egui::Ui) -> Self {
        Self::from_visuals(ui.visuals())
    }

    fn from_visuals(v: &egui::Visuals) -> Self {
        let text = v.override_text_color.unwrap_or(v.widgets.noninteractive.fg_stroke.color);
        // O accent cheio do hyperlink (chips "Todas", ★, filtros e o pill primário). A seleção não usa
        // mais um accent translúcido: o fundo é o token `selection`, opaco.
        let accent = v.hyperlink_color;
        Self {
            card: v.extreme_bg_color,
            field: v.panel_fill,
            accent,
            on_accent: theme::ink_on(accent),
            // O texto marcado e o fraco saem dos tokens do tema (`theme::Tokens`): um valor medido
            // contra o fundo, não um `× 0,6` que muda com ele.
            accent_text: v.selection.stroke.color,
            text,
            muted: v.weak_text_color(),
            border: if v.dark_mode { egui::Color32::from_white_alpha(30) } else { egui::Color32::from_black_alpha(30) },
            // O mesmo `hover` do tema (o fundo contra o qual o texto secundário dos ghosts é medido).
            hover: v.widgets.hovered.bg_fill,
            inverted_fill: if v.dark_mode { egui::Color32::from_rgb(0xEC, 0xEC, 0xEF) } else { egui::Color32::from_rgb(0x2A, 0x2A, 0x2F) },
            inverted_text: if v.dark_mode { egui::Color32::from_rgb(0x22, 0x22, 0x26) } else { egui::Color32::WHITE },
            warn: v.warn_fg_color,
            danger: v.error_fg_color,
        }
    }
}

/// Campo de uma linha com altura de clique decente.
fn line(text: &mut dyn egui::TextBuffer) -> egui::TextEdit<'_> {
    egui::TextEdit::singleline(text).margin(FIELD_MARGIN).min_size(egui::vec2(0.0, FIELD_MIN_HEIGHT))
}

/// Campo multilinha (notas) com o mesmo recuo horizontal.
fn block(text: &mut dyn egui::TextBuffer) -> egui::TextEdit<'_> {
    egui::TextEdit::multiline(text).margin(FIELD_MARGIN)
}

/// Moldura do diálogo: cartão com canto de 10, borda sutil e a sombra do tema.
fn modal_frame(ctx: &egui::Context) -> egui::Frame {
    let style = ctx.style_of(ctx.theme());
    let skin = Skin::from_visuals(&style.visuals);
    egui::Frame::NONE
        .fill(skin.card)
        .stroke(egui::Stroke::new(1.0_f32, skin.border))
        .corner_radius(egui::CornerRadius::same(10))
        .inner_margin(egui::Margin::symmetric(20, 16))
        .shadow(style.visuals.window_shadow)
}

/// Largura de um diálogo: a pedida, mas nunca mais larga que a janela menos a moldura e uma margem de cada lado
/// (na largura mínima de 340 pt o diálogo não encosta nas bordas).
fn dialog_width(ui: &mut egui::Ui, wanted: f32) {
    let room = ui.ctx().content_rect().width() - 80.0;
    ui.set_width(wanted.min(room).max(160.0));
}

/// Visuals de dentro do diálogo: campos com contorno e no tom "base" (o cartão
/// é o "sunken" — sem isso o campo some no fundo do modal).
fn begin_dialog(ui: &mut egui::Ui) {
    let skin = Skin::of(ui);
    let v = ui.visuals_mut();
    v.extreme_bg_color = skin.field;
    v.selection.stroke = egui::Stroke::new(1.5_f32, skin.accent_text);
    let w = &mut v.widgets;
    w.inactive.bg_stroke = egui::Stroke::new(1.0_f32, skin.border);
    w.inactive.weak_bg_fill = skin.field;
    w.hovered.bg_stroke = egui::Stroke::new(1.0_f32, skin.muted);
    for state in [&mut w.inactive, &mut w.hovered, &mut w.active, &mut w.open] {
        state.corner_radius = egui::CornerRadius::same(4);
    }
    ui.spacing_mut().interact_size.y = FIELD_MIN_HEIGHT;
}

/// Sinais de pintura que só os testes de UI leem: o teste roda sem janela e não vê pixels, então o
/// próprio desenho avisa quando o indicador de foco saiu e onde ficou a área visível da rolagem. É o
/// mesmo tipo de gancho do `persist_count` e do `dialog_asked` (só existem em `cfg(test)`).
#[cfg(test)]
mod pintura {
    use egui::{Context, Id, Rect};

    const INDICADORES: &str = "pintura-indicadores-de-foco";
    const VIEWPORT: &str = "pintura-miolo-do-form";
    const TOAST: &str = "pintura-toast";
    const ERRO_EXPORT: &str = "pintura-erro-do-export";

    /// Zera o quadro (chamado no começo de cada passe do app).
    pub(crate) fn limpar(ctx: &Context) {
        ctx.data_mut(|data| {
            data.insert_temp(Id::unique(INDICADORES), Vec::<(String, egui::Stroke)>::new());
            data.remove::<Rect>(Id::unique(VIEWPORT));
            data.remove::<Rect>(Id::unique(TOAST));
            data.remove::<Rect>(Id::unique(ERRO_EXPORT));
        });
    }

    /// O contorno de foco saiu para este botão desenhado à mão, com este traço.
    pub(crate) fn indicador(ctx: &Context, rotulo: &str, traco: egui::Stroke) {
        ctx.data_mut(|data| {
            let mut rotulos = data.get_temp::<Vec<(String, egui::Stroke)>>(Id::unique(INDICADORES)).unwrap_or_default();
            rotulos.push((rotulo.to_owned(), traco));
            data.insert_temp(Id::unique(INDICADORES), rotulos);
        });
    }

    /// Onde ficou a área visível da rolagem do formulário neste passe.
    pub(crate) fn viewport(ctx: &Context, rect: Rect) {
        ctx.data_mut(|data| data.insert_temp(Id::unique(VIEWPORT), rect));
    }

    /// Rótulos e traços que mostraram o contorno no último passe.
    pub(crate) fn indicadores(ctx: &Context) -> Vec<(String, egui::Stroke)> {
        ctx.data(|data| data.get_temp::<Vec<(String, egui::Stroke)>>(Id::unique(INDICADORES))).unwrap_or_default()
    }

    /// A área visível da rolagem do formulário no último passe.
    pub(crate) fn viewport_do_form(ctx: &Context) -> Option<Rect> {
        ctx.data(|data| data.get_temp::<Rect>(Id::unique(VIEWPORT)))
    }

    /// Onde o cartão do toast ficou neste passe.
    pub(crate) fn toast(ctx: &Context, rect: Rect) {
        ctx.data_mut(|data| data.insert_temp(Id::unique(TOAST), rect));
    }

    /// O cartão do toast no último passe (inclui a moldura, não só o texto).
    pub(crate) fn toast_do_rodape(ctx: &Context) -> Option<Rect> {
        ctx.data(|data| data.get_temp::<Rect>(Id::unique(TOAST)))
    }

    /// Onde ficou o slot reservado para o erro do "Export to vault" neste passe.
    pub(crate) fn erro_do_export(ctx: &Context, rect: Rect) {
        ctx.data_mut(|data| data.insert_temp(Id::unique(ERRO_EXPORT), rect));
    }

    /// O slot do erro do "Export to vault" no último passe.
    pub(crate) fn slot_do_erro_do_export(ctx: &Context) -> Option<Rect> {
        ctx.data(|data| data.get_temp::<Rect>(Id::unique(ERRO_EXPORT)))
    }
}

/// Botão pill: `primary` preenche com o accent, o secundário fica no contorno.
/// Desenhado à mão porque o `egui::Button` não tem raio/altura própria.
fn pill(ui: &mut egui::Ui, label: &str, primary: bool) -> egui::Response {
    let skin = Skin::of(ui);
    if primary {
        pill_colored(ui, label, skin.accent, skin.on_accent, false)
    } else {
        pill_colored(ui, label, egui::Color32::TRANSPARENT, skin.text, true)
    }
}

/// Pill de ação destrutiva (vermelho fixo, igual nos dois temas; a tinta e o fundo moram em `theme`).
fn pill_danger(ui: &mut egui::Ui, label: &str) -> egui::Response {
    pill_colored(ui, label, theme::DANGER_PILL, theme::ON_DANGER_PILL, false)
}

/// Pill com cores explícitas; `outline` desenha só a borda.
fn pill_colored(ui: &mut egui::Ui, label: &str, fill: egui::Color32, ink: egui::Color32, outline: bool) -> egui::Response {
    let skin = Skin::of(ui);
    let enabled = ui.is_enabled();
    let ink = if enabled { ink } else { skin.muted };
    let font = egui::TextStyle::Button.resolve(ui.style());
    let galley = ui.painter().layout_no_wrap(label.to_owned(), font, ink);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(galley.size().x + 28.0, PILL_HEIGHT), egui::Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, label));
    let hovered = resp.hovered() && enabled;
    let fill = if !enabled { fill.gamma_multiply(0.45) } else { theme::pill_fill(fill, hovered) };
    let fill = if outline { if hovered { skin.hover } else { egui::Color32::TRANSPARENT } } else { fill };
    let stroke = if outline { egui::Stroke::new(1.0_f32, skin.border) } else { egui::Stroke::NONE };
    ui.painter().rect(rect, egui::CornerRadius::same(14), fill, stroke, egui::StrokeKind::Inside);
    let pos = rect.center() - galley.size() / 2.0;
    ui.painter().galley(pos, galley, ink);
    // Foco pelo Tab: o `selection.stroke` — dentro dos diálogos o `begin_dialog` o engrossa para
    // 1,5 pt na tinta `accent_text` do tema (fora deles vale o padrão de 1 pt do tema) —, o mesmo traço
    // que o campo focado usa, por fora do pill. O pill é desenhado à mão; sem isto o botão recebia o
    // foco e não mostrava.
    if resp.has_focus() {
        ui.painter().add(anel_de_foco(ui, label, rect, 16));
    }
    resp
}

/// Monta o anel de foco dos botões desenhados à mão: 2 pt por fora do widget, com o
/// `selection.stroke` (dentro dos diálogos, a tinta `accent_text` de 1,5 pt que o `begin_dialog`
/// define; fora deles, a de 1 pt do tema). O traço que vai para o `Shape` é o mesmo registrado no
/// gancho de teste — quem apagar a chamada de pintura apaga o registro junto.
fn anel_de_foco(ui: &egui::Ui, _rotulo: &str, rect: egui::Rect, raio: u8) -> egui::Shape {
    let traco = ui.visuals().selection.stroke;
    #[cfg(test)]
    pintura::indicador(ui.ctx(), _rotulo, traco);
    egui::Shape::rect_stroke(rect.expand(2.0), egui::CornerRadius::same(raio), traco, egui::StrokeKind::Middle)
}

/// Largura ocupada por um texto num estilo (para reservar espaço antes de desenhar).
fn text_width(ui: &egui::Ui, text: &str, style: egui::TextStyle) -> f32 {
    let font = style.resolve(ui.style());
    ui.painter().layout_no_wrap(text.to_owned(), font, egui::Color32::PLACEHOLDER).size().x
}

/// Caminho longo legível num diálogo: mantém o começo (a unidade e o usuário) e o fim (o arquivo), com
/// reticência NO MEIO. O `.truncate()` do egui corta no fim — que é justo onde está o nome do arquivo.
fn caminho_do_meio(path: &str, max_chars: usize) -> String {
    let chars: Vec<char> = path.chars().collect();
    if chars.len() <= max_chars {
        return path.to_owned();
    }
    // Orçamento mínimo: não há espaço para reticência no meio — corta no fim mesmo (sempre ≤ max_chars).
    if max_chars <= 3 {
        return chars[..max_chars].iter().collect();
    }
    // Sem a reticência: ~40% do começo, ~60% do fim (o nome do arquivo é o que importa).
    let keep = max_chars - 1;
    let inicio = (keep * 2 / 5).max(1);
    let fim = (keep - inicio).max(1);
    format!("{}…{}", chars[..inicio].iter().collect::<String>(), chars[chars.len() - fim..].iter().collect::<String>())
}

/// Uma linha de anexo: o nome à esquerda e, ao lado, o tamanho e os botões ([actions], que ocupam
/// [actions_width]). Enquanto o nome cabe ao lado deles, fica numa linha só; quando não cabe, o nome
/// quebra dentro do espaço que sobra — em vez de alargar o diálogo para fora da janela.
fn attachment_row(ui: &mut egui::Ui, name: &str, weak: bool, actions_width: f32, actions: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        let wanted = text_width(ui, name, egui::TextStyle::Body) + 1.0;
        let width = wanted.min((ui.available_width() - actions_width).max(80.0));
        let text = if weak { egui::RichText::new(name).weak() } else { egui::RichText::new(name) };
        ui.allocate_ui_with_layout(egui::vec2(width, 0.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.add(egui::Label::new(text).wrap());
        });
        actions(ui);
    });
}

/// Ação de linha: transparente até o hover (o "ghost button" do local-pdf).
fn ghost(ui: &mut egui::Ui, label: &str) -> egui::Response {
    ghost_ink(ui, label, Skin::of(ui).muted)
}

/// [`ghost`] com tinta própria (o ★ favorito usa o accent quando ativo).
fn ghost_ink(ui: &mut egui::Ui, label: &str, ink: egui::Color32) -> egui::Response {
    ghost_ink_named(ui, label, label, ink)
}

/// Como `ghost_ink`, mas com o nome acessível separado do texto visível (o chip "Cartões ×" se chama
/// "Remover filtro Cartões" para leitor de tela).
fn ghost_ink_named(ui: &mut egui::Ui, label: &str, accessible: &str, ink: egui::Color32) -> egui::Response {
    let skin = Skin::of(ui);
    let font = egui::TextStyle::Button.resolve(ui.style());
    let galley = ui.painter().layout_no_wrap(label.to_owned(), font, ink);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(galley.size().x + 14.0, 24.0), egui::Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), accessible));
    if resp.hovered() {
        ui.painter().rect_filled(rect, egui::CornerRadius::same(6), skin.hover);
    }
    let pos = rect.center() - galley.size() / 2.0;
    ui.painter().galley(pos, galley, ink);
    // Foco pelo Tab, como no [`pill_colored`].
    if resp.has_focus() {
        ui.painter().add(anel_de_foco(ui, accessible, rect, 8));
    }
    resp
}

/// O texto de um tooltip em linhas de até [largura] caracteres (sem partir um caractere UTF-8): nomes
/// muito longos numa palavra só precisam de um tooltip estreito, que caiba na janela de 480 px.
fn tooltip_curto(texto: &str, largura: usize) -> String {
    let mut linhas: Vec<&str> = Vec::new();
    let mut resto = texto;
    while resto.chars().count() > largura {
        let corte = resto.char_indices().nth(largura).map_or(resto.len(), |(i, _)| i);
        linhas.push(&resto[..corte]);
        resto = &resto[corte..];
    }
    linhas.push(resto);
    linhas.join("\n")
}

/// Como `ghost_ink_named`, mas o texto visível TRUNCA com reticências numa largura máxima - chips de
/// pastas com nome longo não podem inflar a linha nem sair da janela (D02 do teste independente). O
/// nome acessível e o tooltip ficam com o nome inteiro.
fn ghost_ink_elided(ui: &mut egui::Ui, label: &str, accessible: &str, ink: egui::Color32, max_width: f32) -> egui::Response {
    let skin = Skin::of(ui);
    let font = egui::TextStyle::Button.resolve(ui.style());
    let galley = ui.painter().layout_job({
        let mut job = egui::text::LayoutJob::single_section(label.to_owned(), egui::TextFormat::simple(font, ink));
        job.wrap.max_width = (max_width - 14.0).max(24.0);
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        job
    });
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(galley.size().x + 14.0, 24.0), egui::Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), accessible));
    if resp.hovered() {
        ui.painter().rect_filled(rect, egui::CornerRadius::same(6), skin.hover);
    }
    let pos = rect.center() - galley.size() / 2.0;
    ui.painter().galley(pos, galley, ink);
    resp
}

/// `dd/mm/aaaa` a partir de epoch-ms — o app não tem crate de data, e o único
/// uso é mostrar quando o item foi pra lixeira.
fn date_from_ms(ms: i64) -> String {
    let days = ms.div_euclid(86_400_000);
    // Algoritmo civil-from-days (Hinnant), o mesmo que o chrono usa.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{d:02}/{m:02}/{y:04}")
}

/// Export cifrado do Bitwarden traz `passwordProtected` (ou `encrypted`) true.
/// Checamos ANTES de decifrar pra não chamar o decrypt num JSON claro.
fn bitwarden_encrypted(text: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(text)
        .map(|v| {
            v.get("passwordProtected").and_then(serde_json::Value::as_bool) == Some(true)
                || v.get("encrypted").and_then(serde_json::Value::as_bool) == Some(true)
        })
        .unwrap_or(false)
}

/// Último cofre aberto (pra pré-preencher o caminho e alimentar o quick mode). [KeysApp::state_file] diz onde:
/// os testes apontam para uma pasta temporária, senão cada `cargo test` trocaria o cofre do usuário.
fn state_path() -> std::path::PathBuf {
    config_dir(APP_ID).join("state.json")
}

/// Writes a NEW vault's file. When the person confirmed replacing a file that was already there (the
/// "Replace" of the create dialog), that file is kept as `<file>.bak` first, as before: it was not read
/// in this session, but it is what they would want back if the replace was a mistake, and the `.bak`
/// belongs to that file, not to a vault this session opened. A backup that cannot be written stops the
/// create.
fn create_over(path: &Path, file: &[u8]) -> Result<(), String> {
    match std::fs::read(path) {
        Ok(previous) => {
            let backup = vault_file::backup_path(path);
            vault::atomic_write(&backup, &previous)?;
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(format!("cannot read '{}' before replacing it: {error}", path.display())),
    }
    vault::atomic_write(path, file)
}

/// Best effort: when it fails, the next start offers the previous vault.
fn remember_last_path(file: &std::path::Path, path: &str) {
    if let Err(error) = prefs::write_replacing(file, serde_json::json!({ "lastPath": path }).to_string().as_bytes()) {
        eprintln!("state.json: {error}");
    }
}

fn last_path() -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(state_path()).ok()?).ok()?;
    v.get("lastPath")?.as_str().map(str::to_string)
}

/// Invalida a entrada do desbloqueio rápido no keyring: a chave guardada foi
/// derivada do salt ANTIGO (a troca de senha recifra com salt novo), então ela
/// não abre mais o cofre.
#[cfg(windows)]
#[cfg_attr(test, allow(dead_code))] // nos testes `invalidate_quick` só registra
fn invalidate_quick_key(path: &str) {
    if path.is_empty() {
        return;
    }
    if let Ok(entry) = keyring::Entry::new(KEYRING_SERVICE, path) {
        let _ = entry.delete_credential();
    }
}

#[cfg(not(windows))]
#[cfg_attr(test, allow(dead_code))]
fn invalidate_quick_key(_path: &str) {}

// ── tray (Windows) ─────────────────────────────────────────────────────────

/// What the tray asks for (`craft-tray` only carries it).
#[cfg(windows)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum TrayCmd {
    /// A left click on the icon, or "Show/Hide".
    ShowHide,
    Quit,
}

/// The tray glyph (from the studio's `tray-icons`): dark on a light taskbar, white on a dark one.
#[cfg(windows)]
const TRAY_ART: craft_tray::Art = craft_tray::art!("../icons/tray");

/// Puts the icon in the tray and starts the thread that serves its commands. Returns the tray (the
/// app keeps it alive; `craft-tray` runs the icon on a thread of its own) and the quit flag read in
/// `update`.
///
/// The thread is needed: with the window hidden eframe freezes (no WM_PAINT, no frame), so the
/// tray's commands cannot depend on `update`: they show and hide through `winctl` (the system,
/// directly). Quitting is always "show + quit flag": `update`, with the window visible, sends
/// `ViewportCommand::Close`, the clean path in winit 0.30.
#[cfg(windows)]
fn spawn_tray() -> (Option<craft_tray::Tray>, Arc<AtomicBool>) {
    let (tx, rx) = std::sync::mpsc::channel::<TrayCmd>();
    let quit = Arc::new(AtomicBool::new(false));

    // Without a tray the app opens as usual (the X then closes it for real).
    let tray = craft_tray::spawn(
        craft_tray::Spec {
            id: "local-keys",
            tooltip: "Local Keys".to_string(),
            art: TRAY_ART,
            click: Some(TrayCmd::ShowHide),
            menu: vec![craft_tray::Item::new(tr("Show/Hide"), TrayCmd::ShowHide), craft_tray::Item::new(tr("Exit"), TrayCmd::Quit)],
        },
        tx,
    );

    let quit_flag = quit.clone();
    std::thread::Builder::new()
        .name("keys-tray".into())
        .spawn(move || {
            // The "show yourself" flag of a second instance (single-instance): this thread consumes
            // it, since `update` does not run with the window hidden.
            let show_flag = config_dir(APP_ID).join("show.flag");
            loop {
                match rx.recv_timeout(std::time::Duration::from_millis(200)) {
                    Ok(cmd) => match cmd {
                        TrayCmd::ShowHide => {
                            if winctl::is_visible() {
                                winctl::hide();
                            } else {
                                winctl::show();
                            }
                        }
                        TrayCmd::Quit => {
                            quit_flag.store(true, Ordering::Relaxed);
                            // The window VISIBLE first: `update` has to run to close the clean way.
                            winctl::show();
                        }
                    },
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                }
                if show_flag.exists() {
                    let _ = std::fs::remove_file(&show_flag);
                    winctl::show();
                }
            }
        })
        .expect("spawn keys-tray");

    (tray, quit)
}

/// Aplica a janela-mãe do app a um seletor nativo: o `set_parent` do rfd pede o `HasWindowHandle` e o
/// `HasDisplayHandle` da janela; guardado como closure para o app não nomear o tipo do winit.
type DialogParent = Box<dyn Fn(rfd::AsyncFileDialog) -> rfd::AsyncFileDialog>;

struct KeysApp {
    prefs: Prefs,
    /// Seletor nativo async (src/pickers.rs): a resposta chega num frame
    /// posterior, como closure — cada fluxo tem a sua continuação.
    pickers: pickers::Pickers,
    /// Janela-mãe dos seletores nativos: sem ela o diálogo do Windows abre solto e pode ficar atrás
    /// do app. `None` sem janela (testes) e onde o eframe não entrega o handle; os testes instalam um
    /// gancho no lugar quando querem observar a passagem pelo gancho.
    dialog_parent: Option<DialogParent>,
    /// Pasta inicial do próximo seletor: a do último arquivo escolhido (o anexo anterior). Sem escolha
    /// nesta sessão, vale a pasta do cofre aberto (`picker_start_dir`).
    last_picked_dir: Option<PathBuf>,
    // trancado
    path: String,
    master: String,
    /// Senhas do formulário "New vault" (tela de trancado). Buffers PRÓPRIOS: a senha digitada
    /// para destrancar não pode aparecer no cofre novo, nem a do cofre novo na de destrancar.
    new_master: String,
    new_confirm: String,
    err: Option<String>,
    quick_unlock: bool,
    quick_ativa: bool, // há chave guardada no cofre do SO pra este path
    // destrancado
    session: Option<crypto::SessionKey>,
    raw: Option<serde_json::Value>,
    items: Vec<vault::ItemView>,
    search: String,
    /// Filtros do popup ao lado da busca (tipo + "mostrar só"), combinados com E — a lógica pura mora
    /// no `filters.rs` do core, espelho do `VaultFilters.kt` do Android. Estado de sessão, como a busca.
    filters: filters::Filters,
    /// Pasta selecionada nos chips da toolbar (None = todas).
    folder_filter: Option<String>,
    /// Itens marcados na lista principal (Ctrl+clique alterna, Shift+clique faz o intervalo, Ctrl+A pega os
    /// visíveis). Trocar filtro/pasta/busca, trancar ou fechar zera.
    selection: selection::Selection,
    /// Âncora do Shift+clique: o último item marcado (por Ctrl+clique) na ordem visível.
    selection_anchor: Option<String>,
    /// Apagar a seleção esperando confirmação (quantos itens); `None` = sem confirmação na tela.
    batch_delete_ask: Option<usize>,
    // formulário de adição/edição
    form_open: bool,
    /// O tipo do item no formulário — escolhido no seletor do "+" (novo) ou o do próprio item (edição); é
    /// ele que decide os campos mostrados e o `edit_*` da gravação. A troca de tipo na edição passa por
    /// [`Self::form_target_kind`].
    form_kind: vault::ItemKind,
    /// Na edição de um item de tipo CONHECIDO, o tipo escolhido no seletor (começa no atual); a conversão
    /// acontece ao salvar. `None` = sem seletor: item novo (o tipo veio do "+") ou `kind` desconhecido no
    /// arquivo, que fica fixo como antes.
    form_target_kind: Option<vault::ItemKind>,
    /// Erro da última gravação do formulário (conversão de tipo recusada pelo núcleo ou falha do `persist`):
    /// aparece DENTRO do modal, que continua aberto — a tela de trás fica coberta por ele.
    form_err: Option<String>,
    /// Seletor de tipo do "+" (Login, Cartão, Identidade, Nota, Item livre) antes de abrir o form.
    new_kind_open: bool,
    /// Anexos escolhidos no formulário, gravados junto com o item ao salvar (o item novo ainda
    /// não tem id quando o arquivo é escolhido).
    form_attachments: Vec<AttachmentRead>,
    form_edit_id: Option<String>,
    add_name: String,
    add_user: String,
    add_pass: String,
    add_totp: String,
    /// Primeira URI do item (o form edita só ela, como o oficial).
    add_url: String,
    add_notes: String,
    /// Campos do cartão no form (número/validade/código normalizados ao vivo, como são gravados).
    add_cardholder: String,
    add_brand: String,
    add_number: String,
    add_exp: String,
    add_code: String,
    /// A bandeira atual foi preenchida pela DETECÇÃO do número (então o número pode trocá-la);
    /// digitada pela pessoa, fica (o `brandAuto` do Android).
    brand_auto: bool,
    /// 👁 do código de segurança do cartão (CVV oculto, como a senha).
    reveal_code: bool,
    /// Campos da identidade no form.
    add_first: String,
    add_last: String,
    add_email: String,
    add_phone: String,
    add_address: String,
    /// Campos personalizados do form (todos os tipos têm).
    form_custom: Vec<FormCustomField>,
    /// Pasta escolhida no form (None = sem pasta; `set_item_folder` aplica).
    add_folder_id: Option<String>,
    /// 👁 do campo de senha do form (volta a ocultar ao fechar).
    reveal_form: bool,
    /// Aviso de parâmetros fora do padrão (digits/period/algorithm ≠ 6/30 s/SHA-1) do último link/QR
    /// TOTP aplicado no form. Some quando o campo muda — a chave é gravada do mesmo jeito.
    totp_warn: Option<String>,
    /// 👁 da chave TOTP do form — a chave base32 é segredo de longo prazo, o campo nasce mascarado.
    reveal_totp: bool,
    /// Link `otpauth://` colado no campo, esperando o próximo quadro para virar chave: aplicar dentro
    /// do `changed` trocaria o buffer sob o TextEdit e quebraria o cursor (o paste seguinte entraria
    /// no meio da chave). Fora do widget, o cursor só clampa — comportamento normal.
    totp_pending: Option<String>,
    /// 👁 da senha do arquivo de import.
    reveal_import: bool,
    /// Exclusão esperando confirmação (um clique sem querer não apaga).
    delete_ask: Option<(String, String)>,
    // onda 23 — lixeira
    trash_open: bool,
    /// "Excluir de vez" esperando o segundo clique (o `confirm()` do oficial).
    purge_ask: Option<String>,
    /// "Novo cofre" achou um arquivo no caminho: espera o Replace/Cancelar.
    create_replace_ask: bool,
    /// O anexo cujo "excluir de vez" espera a confirmação (diálogo de anexos).
    att_purge_ask: Option<String>,
    // onda 23 — export em claro
    export_open: bool,
    export_kind: ExportKind,
    export_path: String,
    // unidade 6 — export da seleção para um cofre NOVO (nome = o do arquivo; senha pedida duas vezes)
    export_vault_open: bool,
    /// Caminho escolhido no "Salvar como" (o nome do cofre novo é o nome do arquivo).
    export_vault_path: String,
    export_vault_pass: String,
    export_vault_confirm: String,
    /// 👁 das senhas do cofre novo (volta a ocultar ao fechar/criar).
    export_vault_reveal: bool,
    /// Erro de validação do diálogo (senha vazia/diferente), mostrado DENTRO dele.
    export_vault_err: Option<String>,
    /// Parâmetros do Argon2id do cofre exportado: o padrão do app; os testes usam um leve.
    export_vault_kdf: crypto::KdfParams,
    /// Verificação e instalação de atualização (craft_update): check no
    /// arranque/pedido, prompt egui próprio e self-update em thread própria.
    updater: craft_update::updater::Updater,
    // onda 6 — importação
    import_open: bool,
    import_kind: ImportKind,
    import_path: String,
    import_password: String,
    /// `(importados, pulados card/identity)` — Some = janela de relatório.
    import_report: Option<(usize, usize)>,
    // onda 6 — gerador (defaults do oficial)
    gen_open: bool,
    gen_passphrase: bool,
    gen_pw: generator::PasswordOptions,
    gen_pp: generator::PassphraseOptions,
    gen_result: String,
    // onda 6 — troca de senha mestra
    change_open: bool,
    chg_old: String,
    chg_new: String,
    chg_confirm: String,
    // onda 6 — anexos (id do item com a janela aberta + caminho digitável)
    attach_item: Option<String>,
    attach_path: String,
    /// Anexos restantes do multi-pick: `(id do item, caminho)`. O mecanismo de
    /// jobs é UM por vez: o primeiro arquivo roda já, o resto espera aqui e
    /// é consumido a cada resultado que chega (`apply_job`).
    attach_queue: Vec<(String, String)>,
    /// Anexos escolhidos que fariam o cofre passar do aviso de tamanho: o diálogo Continuar/Cancelar (unidade 8).
    attach_warn: Option<AttachWarning>,
    /// O "Continuar" do aviso vale para o resto da seleção múltipla: um aviso por seleção, não por arquivo.
    attach_warn_confirmed: bool,
    /// Tamanho do `.tkeys` em disco, guardado ao abrir/salvar (o aviso evita `metadata` na thread da UI).
    vault_bytes: u64,
    // onda 24 — pastas (gerência e criação, ambos os modais usam `folder_new`)
    folders_open: bool,
    folder_new_open: bool,
    folder_new: String,
    /// Cada abertura do menu "Move to folder…" ganha um salt novo para a rolagem interna: o estado do
    /// ScrollArea persistia entre aberturas e o menu reabria rolda (o começo — "No folder" — ficava
    /// fora da vista; mão na massa do cofre com 20 pastas).
    move_menu_opens: u64,
    /// Cada abertura do formulário (novo ou edição) incrementa o salt da rolagem do miolo: o estado do
    /// ScrollArea persistia por id e o Edit reabria na rolagem do formulário anterior — outro item
    /// abria com o Title fora da vista (D04 do teste independente).
    form_scroll_seq: u64,
    /// Pasta em renomeação inline (`folders_modal`) + buffer do nome.
    folder_edit_id: Option<String>,
    folder_edit_name: String,
    /// Toast do rodapé: `(mensagem, quando apareceu)`. Um só canal de
    /// feedback — "copiado", "senha trocada", "exportado" caem todos aqui.
    toast: Option<(String, std::time::Instant)>,
    /// Canal do job pesado em andamento (`jobs.rs`). Um por vez: enquanto
    /// `job_label` é Some, os gatilhos de job ficam desabilitados.
    job_rx: Option<Receiver<jobs::Sent>>,
    /// O que está rodando (chave i18n do spinner).
    job_label: Option<&'static str>,
    /// Geração do job em andamento: o resultado só é aplicado se veio desta geração (um resultado de job cancelado
    /// é descartado em vez de reabrir um diálogo).
    job_generation: u64,
    /// Shared with each job that writes a file, while it writes: such a job goes on after the vault is locked, when
    /// `job_label` no longer tells of it.
    file_jobs: Arc<()>,
    /// Shared with each copied password that is still to be cleared from the clipboard.
    clearing: clipboard::Clearing,
    /// Gravação do cofre FORA da thread da interface (item 5): um pedido por vez, o resultado volta por canal.
    writer: save::Writer,
    /// A gravação que está na thread agora (`None` = nada em andamento).
    inflight_write: Option<save::Tag>,
    /// Gravações esperando a vez, na ordem. O retrato do cofre é sempre o mais novo (os antigos que ainda não
    /// saíram são substituídos); as ordens especiais nunca se misturam entre si.
    write_queue: std::collections::VecDeque<(save::Write, save::Tag)>,
    /// A ordem especial em andamento/na fila (trocar senha, sincronizar, copiar) e o efeito do resultado.
    write_wait: Option<WriteWait>,
    /// Versão da memória e versão que está no disco: `!=` = cofre sujo (mudança ainda não gravada).
    state_version: u64,
    saved_version: u64,
    /// A "época" da sessão do cofre: muda ao trancar e ao adotar outro cofre, para o resultado de uma gravação
    /// de um cofre anterior chegar e ser descartado.
    session_epoch: u64,
    /// O último erro de GRAVAÇÃO do cofre (o "Save" de tentar de novo na linha do erro), separado dos outros.
    save_err: Option<String>,
    /// What the open vault's file held when this session last read (and decrypted) it or wrote it. A save
    /// compares the file with it first: a file changed by another program is not overwritten, and only a
    /// file that matches (so a known-good vault) becomes the `.bak`. `None` while no vault is open.
    disk_known: Option<vault_file::Known>,
    /// Versions changed on disk joined in a row without a save going through (see [`DISK_MERGE_LIMIT`]).
    disk_merge_streak: u8,
    /// What this session last read from or wrote to the vault file, item by item: the common base of the
    /// three-way join when the file changed on disk (`disk_merge`). `None`: no join, the save is refused.
    disk_base: Option<disk_merge::Base>,
    /// What the joins with versions changed on disk brought in since the last save that went through: that
    /// save says so.
    disk_merged_unsaid: Option<disk_merge::DiskSummary>,
    /// O fechamento foi cancelado porque o save final falhou: o aviso oferece "Quit without saving".
    quit_blocked: bool,
    /// O trancar foi barrado porque o save falhou: o aviso oferece "Lock without saving".
    lock_blocked: bool,
    /// A pessoa escolheu fechar sem salvar.
    force_quit: bool,
    /// Desde quando há gravação em andamento (o status "Saving…" só aparece depois de um tempo).
    write_started: Option<std::time::Instant>,
    /// O arquivo da troca de senha em gravação (para invalidar a chave do desbloqueio rápido no resultado).
    rekey_path: Option<String>,
    /// The vault file whose master-password change left its clean-up unfinished, and what the window says about it.
    /// Kept apart from `err`: neither another error nor locking nor unlocking clears it, only a clean-up that finished
    /// (at the change, or at a later unlock of that vault) or a check of the disk that finds nothing pending there.
    rekey_warning: Option<(String, String)>,
    /// The vault path the disk, at the last check, said has an unfinished clean-up (`None`: none). Shown only while
    /// that path is the one on screen, so a path typed or picked meanwhile shows no warning of the previous one.
    rekey_pending: Option<String>,
    /// The vault path the last check was about: a different one on screen triggers the next check.
    rekey_checked: Option<String>,
    /// The vaults whose clean-up orders wait in the write queue, in their order (the result names no path).
    cleanup_paths: std::collections::VecDeque<String>,
    /// The check of the disk for a pending clean-up still running: the path it is about and where the answer comes.
    rekey_check: Option<(String, std::sync::mpsc::Receiver<bool>)>,
    /// A vault path field had the keyboard focus in the last frame (the path is being typed: no check yet).
    path_editing: bool,
    /// O `egui::Context` do último quadro: a gravação pedida fora do quadro (e o fechamento) avisa a UI por ele.
    app_ctx: egui::Context,
    /// Viva enquanto o app viver: derruba a bandeja no drop.
    #[cfg(windows)]
    _tray: Option<craft_tray::Tray>,
    /// "Sair" da bandeja: o update responde com `ViewportCommand::Close`
    /// (o único caminho que encerra de verdade).
    quit: Arc<AtomicBool>,
    /// Janela de Configurações (idioma, tema, Sobre) — a engrenagem e a paleta abrem (`shell.rs`).
    settings_open: bool,
    /// Sincronização com outra cópia (pedido 022, fase D): o plano calculado esperando o "Gravar" do
    /// modal de resumo — o resumo aparece ANTES de gravar qualquer coisa.
    sync_plan: Option<SyncPlan>,
    /// O modal de resumo da sincronização está aberto.
    sync_open: bool,
    // unidade 7 — juntar outro cofre (o outro é só leitura; o resultado é o cofre aberto + o que entrou)
    /// O diálogo da senha do outro cofre está aberto (a chave da sessão não abriu).
    merge_open: bool,
    /// Caminho do outro cofre escolhido (só leitura).
    merge_path: String,
    merge_password: String,
    /// 👁 da senha do outro cofre (volta a ocultar ao fechar).
    merge_reveal: bool,
    /// Erro do diálogo da senha (senha errada/vazia) — aparece DENTRO dele.
    merge_error: Option<String>,
    /// A junção calculada, esperando a confirmação do resumo.
    merge_plan: Option<MergePlan>,
    /// The `state_version` the running "Merge another vault" job started from (it becomes the plan's).
    merge_started_version: u64,
    /// Paleta de comandos da suíte (lupa e Ctrl+K).
    palette: craft_palette::Palette,
    /// A barra de cima (lupa, tema, engrenagem) neste quadro. Com um diálogo modal aberto o clique
    /// nela cai no véu (a barra está por baixo) e não pode fechar o diálogo.
    top_bar_rect: Option<egui::Rect>,
    /// O painel de rodapé (barra da seleção ou contagem) neste quadro. O toast é desenhado ACIMA
    /// dele: em janela estreita a barra quebra em duas linhas e o aviso cobria "Clear selection".
    footer_rect: Option<egui::Rect>,
    /// Onde o config.json é gravado (os testes apontam para uma pasta temporária).
    config_file: std::path::PathBuf,
    /// Onde o `state.json` é gravado (último cofre aberto); os testes apontam para uma pasta temporária.
    state_file: std::path::PathBuf,
    /// Quantas gravações deram certo (só nos testes: afirma que o lote grava UMA vez).
    #[cfg(test)]
    pub(crate) persist_count: usize,
    /// Os caminhos cuja chave do desbloqueio rápido foi invalidada (só nos testes: o keyring real não é tocado).
    #[cfg(test)]
    pub(crate) quick_invalidated: Vec<String>,
}

impl KeysApp {
    /// The updater. Each app of a test has folders of its own: in the real ones it would hold the window lock of the
    /// installed app and take the error its last update left.
    fn new_updater() -> craft_update::updater::Updater {
        let updater = craft_update::updater::Updater::new(&craft_update::suite::LOCALKEYS, CURRENT_VERSION);
        #[cfg(test)]
        let updater = {
            static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let folder = std::env::temp_dir().join(format!("local-keys-updater-{}", std::process::id()));
            updater.with_paths(craft_update::Paths::under(&folder.join(NEXT.fetch_add(1, Ordering::Relaxed).to_string())))
        };
        updater
    }

    /// O estado inicial, sem tocar no disco, no cofre do SO nem na bandeja (os testes de UI partem daqui).
    fn bare(prefs: Prefs) -> Self {
        Self {
            prefs,
            pickers: pickers::Pickers::default(),
            dialog_parent: None,
            last_picked_dir: None,
            path: String::new(),
            master: String::new(),
            new_master: String::new(),
            new_confirm: String::new(),
            err: None,
            quick_unlock: false,
            quick_ativa: false,
            session: None,
            raw: None,
            items: Vec::new(),
            search: String::new(),
            filters: filters::Filters::default(),
            folder_filter: None,
            selection: selection::Selection::new(),
            selection_anchor: None,
            batch_delete_ask: None,
            form_open: false,
            form_kind: vault::ItemKind::Login,
            form_target_kind: None,
            form_err: None,
            new_kind_open: false,
            form_edit_id: None,
            add_name: String::new(),
            add_user: String::new(),
            add_pass: String::new(),
            add_totp: String::new(),
            add_url: String::new(),
            add_notes: String::new(),
            add_cardholder: String::new(),
            add_brand: String::new(),
            add_number: String::new(),
            add_exp: String::new(),
            add_code: String::new(),
            brand_auto: true,
            reveal_code: false,
            add_first: String::new(),
            add_last: String::new(),
            add_email: String::new(),
            add_phone: String::new(),
            add_address: String::new(),
            form_custom: Vec::new(),
            add_folder_id: None,
            form_attachments: Vec::new(),
            reveal_form: false,
            totp_warn: None,
            reveal_totp: false,
            totp_pending: None,
            reveal_import: false,
            delete_ask: None,
            trash_open: false,
            purge_ask: None,
            create_replace_ask: false,
            att_purge_ask: None,
            export_open: false,
            export_kind: ExportKind::Json,
            export_path: String::new(),
            export_vault_open: false,
            export_vault_path: String::new(),
            export_vault_pass: String::new(),
            export_vault_confirm: String::new(),
            export_vault_reveal: false,
            export_vault_err: None,
            export_vault_kdf: crypto::KdfParams::default(),
            updater: Self::new_updater(),
            import_open: false,
            import_kind: ImportKind::Kdbx,
            import_path: String::new(),
            import_password: String::new(),
            import_report: None,
            gen_open: false,
            gen_passphrase: false,
            gen_pw: generator::PasswordOptions::default(),
            gen_pp: generator::PassphraseOptions::default(),
            gen_result: String::new(),
            change_open: false,
            chg_old: String::new(),
            chg_new: String::new(),
            chg_confirm: String::new(),
            attach_item: None,
            attach_path: String::new(),
            attach_queue: Vec::new(),
            attach_warn: None,
            attach_warn_confirmed: false,
            vault_bytes: 0,
            folders_open: false,
            folder_new_open: false,
            move_menu_opens: 0,
            form_scroll_seq: 0,
            folder_new: String::new(),
            folder_edit_id: None,
            folder_edit_name: String::new(),
            toast: None,
            job_rx: None,
            job_label: None,
            job_generation: 0,
            file_jobs: Arc::default(),
            clearing: clipboard::Clearing::default(),
            writer: save::Writer::new(),
            inflight_write: None,
            write_queue: std::collections::VecDeque::new(),
            write_wait: None,
            state_version: 0,
            saved_version: 0,
            session_epoch: 0,
            save_err: None,
            disk_known: None,
            disk_merge_streak: 0,
            disk_base: None,
            disk_merged_unsaid: None,
            quit_blocked: false,
            lock_blocked: false,
            force_quit: false,
            write_started: None,
            rekey_path: None,
            rekey_warning: None,
            rekey_pending: None,
            rekey_checked: None,
            cleanup_paths: std::collections::VecDeque::new(),
            rekey_check: None,
            path_editing: false,
            app_ctx: egui::Context::default(),
            #[cfg(windows)]
            _tray: None,
            quit: Arc::new(AtomicBool::new(false)),
            settings_open: false,
            sync_plan: None,
            sync_open: false,
            merge_open: false,
            merge_path: String::new(),
            merge_password: String::new(),
            merge_reveal: false,
            merge_error: None,
            merge_plan: None,
            merge_started_version: 0,
            palette: craft_palette::Palette::default(),
            top_bar_rect: None,
            footer_rect: None,
            config_file: config_dir(APP_ID).join("config.json"),
            state_file: config_dir(APP_ID).join("state.json"),
            #[cfg(test)]
            persist_count: 0,
            #[cfg(test)]
            quick_invalidated: Vec::new(),
        }
    }

    /// `initial_vault`: o `.tkeys` recebido no argv. Vira o caminho da tela de desbloqueio no lugar do
    /// último cofre usado; sem ele, vale o último.
    fn new(prefs: Prefs, initial_vault: Option<String>) -> Self {
        let mut app = Self::bare(prefs);
        #[cfg(windows)]
        {
            let (tray, quit) = spawn_tray();
            app._tray = tray;
            app.quit = quit;
        }
        app.path = initial_vault.or_else(last_path).unwrap_or_default();
        app.quick_ativa = app.path_has_stored_key();
        app.try_quick_unlock();
        app
    }

    fn locked(&self) -> bool {
        self.session.is_none()
    }

    // ── seletores nativos: um construtor só, com janela-mãe e pasta inicial ──

    /// A verificação de atualização do arranque: só quando a pessoa não a desligou em Configurações
    /// (a verificação manual continua lá). Fica no app, e não no criador do eframe, para dar para
    /// testar: com a opção desligada, o atualizador não é acionado.
    /// Se a verificação do arranque roda: a opção de Configurações, ligada por padrão.
    fn wants_the_startup_update_check(prefs: &Prefs) -> bool {
        prefs.check_updates_at_startup
    }

    /// A verificação de atualização do arranque: só quando a pessoa não a desligou em Configurações
    /// (a manual continua lá). A decisão é uma função à parte porque chamá-la de verdade dispara uma
    /// consulta de rede, que teste não faz.
    fn check_updates_at_start(&mut self, ctx: &egui::Context) {
        if Self::wants_the_startup_update_check(&self.prefs) {
            self.updater.check_at_start(ctx);
        }
    }

    /// Dá ao app a janela-mãe dos seletores nativos: `cc.winit_window()` entrega o `Window` do winit,
    /// que já implementa o `HasWindowHandle` e o `HasDisplayHandle` que o `set_parent` do rfd pede (sem
    /// crate nova). Guardado como closure para o app não precisar nomear o tipo do winit. Que a
    /// janela-mãe de verdade põe o diálogo na frente só o app real prova.
    fn attach_dialog_parent(&mut self, cc: &eframe::CreationContext<'_>) {
        let Some(window) = cc.winit_window().cloned() else { return };
        self.dialog_parent = Some(Box::new(move |dialog: rfd::AsyncFileDialog| dialog.set_parent(&*window)));
    }

    /// O ÚNICO lugar que cria seletor nativo: todo diálogo do app nasce com a janela-mãe (para abrir
    /// na frente, não solto atrás do app) e com a pasta decidida em `picker_start_dir`. O teste
    /// verifica, pelo `Debug` do rfd, a pasta aplicada e que o diálogo passou pelo gancho da
    /// janela-mãe; a janela-mãe de verdade e a pasta que o diálogo nativo mostra só o app real prova.
    fn file_dialog(&self) -> rfd::AsyncFileDialog {
        let start = self.picker_start_dir();
        #[cfg(test)]
        self.pickers.dialog_asked(start.clone());
        let dialog = rfd::AsyncFileDialog::new();
        let dialog = match &self.dialog_parent {
            Some(parent) => parent(dialog),
            None => dialog,
        };
        match start {
            Some(dir) => dialog.set_directory(dir),
            None => dialog,
        }
    }

    /// Pasta inicial do próximo seletor: a do último arquivo escolhido (o anexo anterior, o cofre
    /// importado…) e, se ela não existe mais, a do cofre aberto. Sem cofre nem escolha, nenhuma — o
    /// seletor usa o padrão do sistema. Só pasta viva: o app não decide uma pasta que não existe (o
    /// rfd ignora em silêncio uma pasta inicial que não resolve — no Windows,
    /// `rfd-0.17.2/src/backend/win_cid/file_dialog/dialog_ffi.rs:223-252` só chama `SetFolder` quando
    /// `SHCreateItemFromParsingName` deu certo).
    fn picker_start_dir(&self) -> Option<PathBuf> {
        if let Some(dir) = self.last_picked_dir.as_ref().filter(|dir| dir.is_dir()) {
            return Some(dir.clone());
        }
        let vault = self.path.trim();
        if vault.is_empty() {
            return None;
        }
        Path::new(vault).parent().filter(|dir| dir.is_dir()).map(Path::to_path_buf)
    }

    /// A pasta do que a pessoa escolheu no seletor vira o ponto de partida do próximo diálogo.
    fn remember_picked_dir(&mut self, paths: &[PathBuf]) {
        let Some(dir) = paths.first().and_then(|path| path.parent()) else { return };
        if dir.as_os_str().is_empty() {
            return;
        }
        self.last_picked_dir = Some(dir.to_path_buf());
    }

    /// Tranca: apaga a sessão (Drop → Zeroizing limpa a chave) e o vault em
    /// claro da memória. Ordem session → raw, como no oficial.
    fn lock(&mut self) {
        // Um job em andamento (leitura de anexo, junção) fica órfão ao trancar: a geração muda e o resultado tardio é
        // descartado em vez de cair no formulário/cofre que não está mais aberto.
        if self.job_label.is_some() {
            self.job_generation = self.job_generation.wrapping_add(1);
            self.job_label = None;
        }
        // A gravação em curso NÃO é cancelada: o retrato é só o cofre, e a cópia de escrita da chave que viajou
        // com ele se apaga sozinha depois de selar (a sessão da interface sai AGORA). O resultado tardio é
        // ignorado aqui; o retrato que esperava a vez segue para a thread, para a última edição não se perder.
        self.inflight_write = None;
        // Ordens de sincronizar/copiar que esperavam a vez morrem com a sessão (a de trocar a senha é um arquivo
        // já recifrado: segue, e o resultado dela ainda invalida a chave do desbloqueio rápido).
        self.write_queue.retain(|(_, tag)| !matches!(tag, save::Tag::Special { .. }));
        // The snapshot left waiting leaves after the session is gone, unguarded: it gets its generation now, after
        // the newest one known (the write still in flight, whose generation the memory holds, or the base).
        let memory_generation = self.raw.as_ref().map(generation::Generation::of).unwrap_or_default();
        let base_generation = self.disk_base.as_ref().map(|base| base.generation().clone()).unwrap_or_default();
        let latest = generation::newer(&memory_generation, &base_generation).clone();
        let epoch = self.session_epoch;
        for (write, tag) in &mut self.write_queue {
            if matches!(tag, save::Tag::Snapshot { epoch: queued, .. } if *queued == epoch)
                && let save::Body::Vault { raw, .. } = &mut write.body
            {
                generation::stamp(raw, Some(&latest));
            }
        }
        self.state_version = 0;
        self.saved_version = 0;
        self.session_epoch = self.session_epoch.wrapping_add(1);
        self.check_rekey_pending();
        self.save_err = None;
        self.disk_known = None;
        self.disk_merge_streak = 0;
        self.disk_base = None;
        self.disk_merged_unsaid = None;
        self.lock_blocked = false;
        self.quit_blocked = false;
        self.write_wait = None;
        self.session = None;
        self.raw = None;
        self.items.clear();
        self.master.clear();
        self.new_master.clear();
        self.new_confirm.clear();
        self.add_pass.clear();
        self.form_open = false;
        self.form_edit_id = None;
        self.form_target_kind = None;
        self.form_err = None;
        self.new_kind_open = false;
        self.add_url.clear();
        self.add_notes.clear();
        self.add_cardholder.clear();
        self.add_brand.clear();
        self.add_number.clear();
        self.add_exp.clear();
        self.add_code.clear();
        self.brand_auto = true;
        self.reveal_code = false;
        self.add_first.clear();
        self.add_last.clear();
        self.add_email.clear();
        self.add_phone.clear();
        self.add_address.clear();
        self.form_custom.clear();
        self.form_attachments.clear();
        self.reveal_form = false;
        self.totp_warn = None;
        self.reveal_totp = false;
        self.totp_pending = None;
        self.delete_ask = None;
        self.trash_open = false;
        self.purge_ask = None;
        self.export_open = false;
        self.export_path.clear();
        self.export_vault_open = false;
        self.export_vault_path.clear();
        drop(Zeroizing::new(std::mem::take(&mut self.export_vault_pass)));
        drop(Zeroizing::new(std::mem::take(&mut self.export_vault_confirm)));
        self.export_vault_reveal = false;
        self.export_vault_err = None;
        // Onda 6: nenhum segredo de import/gerador/senha mestra sobrevive ao
        // trancar, e as janelas fecham junto.
        self.import_open = false;
        self.import_path.clear();
        self.import_password.clear();
        self.reveal_import = false;
        self.import_report = None;
        self.gen_open = false;
        self.gen_result.clear();
        self.change_open = false;
        self.chg_old.clear();
        self.chg_new.clear();
        self.chg_confirm.clear();
        self.attach_item = None;
        self.att_purge_ask = None;
        self.attach_path.clear();
        self.attach_queue.clear();
        self.attach_warn = None;
        self.attach_warn_confirmed = false;
        self.vault_bytes = 0;
        // A pasta do último arquivo escolhido é memória da sessão destrancada: o seletor da tela de
        // trancado parte da pasta do cofre, não da pasta de anexos da sessão anterior.
        self.last_picked_dir = None;
        // onda 24: gerência/criação de pastas fecha junto, e a fila de anexos
        // multi-selecionados não sobrevive ao trancar (o raw já era).
        self.folders_open = false;
        self.folder_new_open = false;
        self.folder_new.clear();
        self.folder_edit_id = None;
        self.folder_edit_name.clear();
        self.sync_plan = None;
        self.sync_open = false;
        self.merge_plan = None;
        self.merge_open = false;
        self.merge_path.clear();
        drop(Zeroizing::new(std::mem::take(&mut self.merge_password)));
        self.merge_reveal = false;
        self.merge_error = None;
        // O cofre seguinte abre sem filtro nenhum ligado (como a pasta, zerada no `adopt`).
        self.filters.clear();
        self.clear_selection();
        self.toast = None;
    }

    fn adopt(&mut self, session: crypto::SessionKey, raw: serde_json::Value) {
        self.clear_selection();
        // Sessão nova (outro cofre, ou o mesmo reaberto): a pasta escolhida na sessão anterior não é
        // ponto de partida do seletor deste — vale a pasta do cofre.
        self.last_picked_dir = None;
        self.items = vault::items_view(&raw);
        // O cofre pode ser OUTRO (destrancar depois de trancar): a pasta lembrada só vale se este cofre ainda
        // tem essa pasta; senão a lista começa em "todas" (a preferência fica como está).
        self.folder_filter = self.prefs.folder.clone().filter(|id| vault::folders(&raw).iter().any(|folder| &folder.id == id));
        self.raw = Some(raw);
        self.session = Some(session);
        // Cofre recém-aberto: memória e arquivo estão iguais. A época muda para um resultado de gravação de um
        // cofre anterior (que ainda pode estar na thread) não marcar ESTE como salvo.
        self.session_epoch = self.session_epoch.wrapping_add(1);
        self.state_version = 0;
        self.saved_version = 0;
        self.inflight_write = None;
        self.save_err = None;
        self.write_wait = None;
        self.err = None;
        self.master.clear();
        self.new_master.clear();
        self.new_confirm.clear();
    }

    /// Troca a pasta do filtro da lista e lembra a escolha no config.json (o próximo cofre abre nela). O cofre
    /// não é tocado: a lembrança é estado de UI.
    fn set_folder_filter(&mut self, folder: Option<String>) {
        self.prefs.folder = folder.clone();
        self.folder_filter = folder;
        // A lista muda de conteúdo: a seleção da lista antiga não vale para a nova.
        self.reset_selection_for_filter_change();
        self.save_prefs();
    }

    // ── desbloqueio rápido (keyring do SO — desenho do oficial) ────────
    // Só no Windows: secret-service no Linux puxaria libdbus pro build
    // (runner/AppImage sem dbus-1). Fora do Windows os stubs desligam tudo.

    #[cfg(windows)]
    fn path_has_stored_key(&self) -> bool {
        let path = self.path.trim();
        !path.is_empty() && keyring::Entry::new(KEYRING_SERVICE, path).and_then(|e| e.get_password()).is_ok()
    }

    #[cfg(not(windows))]
    fn path_has_stored_key(&self) -> bool {
        false
    }

    /// Tenta abrir o último cofre com a chave guardada no cofre do SO, sem
    /// pedir a master. Falha silenciosa (chave inválida → apaga a entrada:
    /// senha mudou em outro lugar, a chave velha não serve mais).
    ///
    /// Fica SÍNCRONO de propósito: a chave já está derivada, então
    /// `open_with_key` é só o AEAD de poucos KB (sem Argon2) — não há KDF pra
    /// tirar da thread da UI.
    #[cfg(windows)]
    fn try_quick_unlock(&mut self) {
        use base64::Engine as _;

        // O caminho da tela de desbloqueio (o último cofre ou o `.tkeys` do argv): a chave guardada é
        // por caminho, então um cofre aberto pelo Explorer só destranca sozinho se tiver a dele.
        let path = self.path.trim().to_string();
        if path.is_empty() {
            return;
        }
        let Ok(b64) = keyring::Entry::new(KEYRING_SERVICE, &path).and_then(|e| e.get_password()) else {
            return;
        };
        let Ok(key) = base64::engine::general_purpose::STANDARD.decode(b64) else {
            return;
        };
        let Ok(mut key) = <[u8; 32]>::try_from(key) else {
            return;
        };
        let Ok(file) = std::fs::read(&path) else {
            return;
        };
        match crypto::open_with_key(&key, &file) {
            Ok((plaintext, session)) => match serde_json::from_slice::<serde_json::Value>(&plaintext) {
                Ok(raw) => {
                    // A clean-up a password change left unfinished goes to the write thread (writing the backup is no
                    // work for the thread that opens the window; this one just read the vault, the mark is beside it).
                    if rekey::has_mark(std::path::Path::new(&path)) {
                        self.queue_rekey_cleanup(path.clone(), file.clone());
                    }
                    self.path = path.clone();
                    let base = disk_merge::Base::of(&raw);
                    self.adopt(session, raw);
                    // The bytes that just decrypted: a good vault, the baseline of the next save.
                    self.disk_known = Some(vault_file::Known::of(&file));
                    self.disk_base = Some(base);
                    remember_last_path(&self.state_file, &path);
                }
                Err(_) => self.err = Some(tr("the vault is not valid JSON").into()),
            },
            Err(_) => {
                // chave guardada não serve mais (senha trocada / arquivo outro)
                if let Ok(entry) = keyring::Entry::new(KEYRING_SERVICE, &path) {
                    let _ = entry.delete_credential();
                }
            }
        }
        key.fill(0);
        self.quick_ativa = self.path_has_stored_key();
    }

    #[cfg(not(windows))]
    fn try_quick_unlock(&mut self) {}

    #[cfg(windows)]
    fn store_quick_key(&self, session: &crypto::SessionKey) {
        use base64::Engine as _;

        let path = self.path.trim();
        if path.is_empty() {
            return;
        }
        let b64 = base64::engine::general_purpose::STANDARD.encode(session.key_bytes());
        if let Ok(entry) = keyring::Entry::new(KEYRING_SERVICE, path) {
            let _ = entry.set_password(&b64);
        }
    }

    #[cfg(not(windows))]
    fn store_quick_key(&self, _session: &crypto::SessionKey) {}

    #[cfg(windows)]
    fn forget_quick_key(&mut self) {
        let path = self.path.trim();
        if !path.is_empty()
            && let Ok(entry) = keyring::Entry::new(KEYRING_SERVICE, path)
        {
            let _ = entry.delete_credential();
        }
        self.quick_unlock = false;
        self.quick_ativa = false;
    }

    #[cfg(not(windows))]
    fn forget_quick_key(&mut self) {
        self.quick_unlock = false;
        self.quick_ativa = false;
    }

    // ── abrir / criar / salvar ──────────────────────────────────────────

    /// Destranca: a validação é barata (fica aqui); ler o arquivo e rodar o
    /// Argon2id vão pra thread. A master sai do campo como `Zeroizing` inteiro
    /// (a thread é dona dela e a apaga ao terminar).
    fn unlock(&mut self, ctx: &egui::Context) {
        let path = self.path.trim().to_string();
        if path.is_empty() || self.master.is_empty() {
            return;
        }
        let password = Zeroizing::new(std::mem::take(&mut self.master));
        let quick = self.quick_unlock;
        // Trancar deixa gravações na thread/fila: o job lê o arquivo, então espera a última edição chegar ao
        // disco (senão o cofre abre sem ela e o próximo save a sobrescreve).
        self.flush_saves();
        self.start_job(ctx, tr("unlocking…"), Job::Unlock { path, password, quick });
    }

    fn create(&mut self, ctx: &egui::Context) {
        if self.path.trim().is_empty() {
            return;
        }
        if self.new_master.is_empty() {
            self.err = Some(tr("the master password cannot be empty").into());
            return;
        }
        if self.new_master != self.new_confirm {
            self.err = Some(tr("the passwords do not match").into());
            return;
        }
        // Um arquivo que já existe não é sobrescrito sem a pessoa dizer que quer (o "Replace" do diálogo).
        if std::path::Path::new(self.path.trim()).exists() {
            self.create_replace_ask = true;
            return;
        }
        self.start_create(ctx);
    }

    /// Cria o cofre novo no caminho (já validado e, se existia um arquivo ali, já confirmado).
    fn start_create(&mut self, ctx: &egui::Context) {
        self.create_replace_ask = false;
        let password = Zeroizing::new(std::mem::take(&mut self.new_master));
        self.new_confirm.clear();
        // O cofre novo pode ser gravado no MESMO caminho de uma gravação que ainda está na fila (trancou com o
        // save em curso e criou outro ali): espera a fila — nada de dois escritores no mesmo arquivo.
        self.flush_saves();
        let quick = self.quick_unlock;
        let path = self.path.trim().to_string();
        self.start_job(ctx, tr("working…"), Job::Create { path, password, quick });
    }

    /// Aplica `next` na memória AGORA e pede a gravação fora da thread da interface (item 5). Devolve `true`
    /// quando o cofre aberto aceitou o retrato (há sessão); o resultado da GRAVAÇÃO chega depois, no
    /// `poll_writes`: deu certo, o cofre fica "salvo"; falhou, o erro vai para a tela e o cofre continua sujo
    /// (a mudança não se perde — memória e disco podem divergir até o próximo save).
    fn persist(&mut self, next: serde_json::Value) -> bool {
        if self.session.is_none() {
            return false;
        }
        if self.path.trim().is_empty() {
            self.err = Some(tr("there is no vault file path to save to").into());
            return false;
        }
        // A troca de senha recifra o arquivo e tranca no fim: uma edição feita no meio se perderia, então ela
        // é recusada com aviso (a pessoa refaz depois de destrancar com a senha nova).
        if matches!(self.write_wait, Some(WriteWait::Rekey)) {
            self.err = Some(tr("the master password is being changed; try again in a moment").into());
            return false;
        }
        self.items = vault::items_view(&next);
        // A lista pode ter mudado (o ★ com o filtro "Favoritos" ligado, pasta/tipo trocados): a seleção é da
        // lista VISÍVEL, então item marcado que saiu da tela sai junto.
        self.prune_selection();
        self.raw = Some(next);
        self.state_version = self.state_version.wrapping_add(1);
        // A new edit is a new save the person asked for: the joins start counting again.
        self.disk_merge_streak = 0;
        #[cfg(test)]
        {
            self.persist_count += 1;
        }
        self.request_save();
        true
    }

    /// O cofre em memória tem mudança ainda não gravada?
    fn is_dirty(&self) -> bool {
        self.saved_version != self.state_version
    }

    /// Pede o retrato do cofre AGORA para a thread de gravação. O retrato é o `raw` deste instante: uma edição
    /// feita durante a gravação é outra versão, que espera a vez (o pendente é sempre o mais novo). Com uma
    /// ordem especial na fila o pedido espera — ela reescreve o arquivo por inteiro.
    fn request_save(&mut self) {
        if self.write_wait.is_some() {
            return;
        }
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let Some(raw) = self.raw.clone() else {
            return;
        };
        let path = PathBuf::from(self.path.trim());
        if path.as_os_str().is_empty() {
            return;
        }
        // Os retratos que ainda não saíram são versões antigas desta: sai só o mais novo.
        // Só os da MESMA sessão: o retrato que esperava a vez antes de trancar ainda tem de chegar ao disco.
        let epoch = self.session_epoch;
        self.write_queue.retain(|(_, tag)| !matches!(tag, save::Tag::Snapshot { epoch: queued, .. } if *queued == epoch));
        let tag = save::Tag::Snapshot { epoch, version: self.state_version };
        self.write_queue.push_back((
            save::Write { body: save::Body::Vault { raw, key: session.save_key() }, targets: vec![path], verify: false, guard: None },
            tag,
        ));
        self.pump_writes();
    }

    /// Enfileira uma gravação ESPECIAL (trocar senha, sincronizar, copiar). Uma por vez, por contrato: o
    /// `write_wait` já diz qual é.
    fn enqueue_special(&mut self, write: save::Write, wait: WriteWait) {
        // O retrato pendente DESTA sessão é mais antigo do que o que esta ordem grava: não precisa sair.
        let current = self.session_epoch;
        self.write_queue.retain(|(_, tag)| !matches!(tag, save::Tag::Snapshot { epoch, .. } if *epoch == current));
        let epoch = self.session_epoch;
        let tag = match wait {
            WriteWait::Rekey => {
                self.rekey_path = write.targets.first().map(|path| path.display().to_string());
                save::Tag::Rekey { epoch }
            }
            WriteWait::Sync | WriteWait::Carry { .. } => save::Tag::Special { epoch },
        };
        self.write_queue.push_back((write, tag));
        self.write_wait = Some(wait);
        self.pump_writes();
    }

    /// Queues the clean-up a master-password change of the vault at `path` left unfinished, with `opened`, the
    /// bytes that just opened. It runs on the write thread, in turn with the saves and with the next password
    /// change (which waits for the queue). Locking leaves it queued: it is about the disk, not the session. The
    /// next frame starts it (this can be called before the window exists).
    fn queue_rekey_cleanup(&mut self, path: String, opened: Vec<u8>) {
        let write = save::Write { body: save::Body::CleanUp(opened), targets: vec![PathBuf::from(&path)], verify: false, guard: None };
        self.write_queue.push_back((write, save::Tag::CleanUp));
        self.cleanup_paths.push_back(path);
    }

    /// Manda o próximo pedido para a thread (se não há nenhum em andamento).
    fn pump_writes(&mut self) {
        // `inflight_write` pode ter sido zerado no trancar com a thread ainda gravando: o `Writer` é quem diz
        // se há pedido na mão.
        while self.inflight_write.is_none() && !self.writer.is_busy() {
            let Some((mut write, tag)) = self.write_queue.pop_front() else {
                return;
            };
            write.guard = self.guard_for(tag);
            // A write of this session's vault carries the next generation: `rev` one more than the base's (the
            // latest known when it leaves the queue), a new `revId`, and the base's `revId` and content digest as its
            // parent. A snapshot left over at the lock was stamped by `lock` and goes as it is.
            if write.guard.is_some()
                && let save::Body::Vault { raw, .. } = &mut write.body
            {
                disk_merge::stamp_rev(raw, self.disk_base.as_ref());
                // The memory follows: a snapshot taken later (one left over at the lock included) chains to this
                // write instead of going out with an older generation.
                if let Some(memory) = self.raw.as_mut() {
                    generation::copy_fields(raw, memory);
                }
            }
            let ctx = self.app_ctx.clone();
            match self.writer.start(write, tag, ctx) {
                Ok(()) => self.inflight_write = Some(tag),
                Err(error) => {
                    // Sem thread não há gravação: o erro vai para a tela como uma falha do save.
                    self.on_write_done(save::Done { tag, result: Err(save::WriteError::Failed(error)), known: None, base: None, rekey: None });
                    return;
                }
            }
        }
    }

    /// The open vault's file and what is known to be in it, for a write leaving the queue now. Only a write
    /// of THIS session is guarded: one left over from a vault already locked checks nothing (its session's
    /// knowledge of the file is gone). A left-over snapshot goes out as a plain atomic write and makes no `.bak`;
    /// a left-over master-password change still makes the `.bak` a copy of the new vault (`rekey::save_rekeyed`).
    fn guard_for(&self, tag: save::Tag) -> Option<save::Guard> {
        let epoch = match tag {
            save::Tag::Snapshot { epoch, .. } | save::Tag::Special { epoch } | save::Tag::Rekey { epoch } => epoch,
            save::Tag::CleanUp => return None,
        };
        if epoch != self.session_epoch || self.session.is_none() {
            return None;
        }
        let path = PathBuf::from(self.path.trim());
        if path.as_os_str().is_empty() {
            return None;
        }
        Some(save::Guard { path, expect: self.disk_known })
    }

    /// Drena o resultado da gravação no início do quadro e segue a fila.
    fn poll_writes(&mut self) {
        if let Some(done) = self.writer.poll() {
            self.inflight_write = None;
            // Um resultado de sessão antiga também passa: o `on_write_done` decide o que ainda vale dele.
            self.on_write_done(done);
        }
        self.pump_writes();
    }

    /// O resultado de uma gravação. Save do cofre aberto: "salvo" só até a versão retratada — edição feita
    /// durante a gravação mantém o cofre sujo e um save novo segue, na ordem. Ordem especial: o efeito dela
    /// (trancar, adotar o juntado, trocar o caminho) só com o resultado ok.
    fn on_write_done(&mut self, done: save::Done) {
        match done.tag {
            save::Tag::Snapshot { epoch, version } => {
                // Gravação de um cofre que já foi trancado/trocado: o arquivo é dele, o estado daqui não é.
                if epoch != self.session_epoch {
                    return;
                }
                match done.result {
                    Ok(size) => {
                        // O tamanho guardado é o do arquivo que acabou de ser gravado: o aviso de anexo não faz `metadata`.
                        self.vault_bytes = size;
                        if done.known.is_some() {
                            self.disk_known = done.known;
                            self.disk_base = done.base;
                        }
                        self.saved_version = self.saved_version.max(version);
                        if self.err.as_deref() == self.save_err.as_deref() {
                            self.err = None;
                        }
                        self.save_err = None;
                        self.saved_through_disk_merge();
                        // Edição feita durante a gravação: o retrato dela espera a vez.
                        if self.is_dirty() && self.session.is_some() && self.write_wait.is_none() {
                            self.request_save();
                        }
                    }
                    // Another copy saved the file: its version joins the memory and the joined vault is saved.
                    Err(save::WriteError::ChangedOnDisk) => match self.absorb_disk_change() {
                        Ok(()) => {
                            if self.write_wait.is_none() {
                                self.request_save();
                            }
                        }
                        Err(message) => self.save_err = Some(message),
                    },
                    // O erro do save aparece no aviso "Unsaved changes" (não também na linha de erro).
                    Err(error) => self.save_err = Some(error.message()),
                }
            }
            save::Tag::Rekey { epoch } => {
                let current = epoch == self.session_epoch;
                match done.result {
                    Ok(size) => {
                        // A chave do keyring foi derivada do salt antigo: invalida mesmo se o cofre já foi trancado.
                        let rekeyed = self.rekey_path.take();
                        if let Some(path) = &rekeyed {
                            self.invalidate_quick(path);
                            // What is left beside the vault under the old password is said whichever session is
                            // open now, and stays said until a clean-up finishes.
                            if let Some(cleanup) = &done.rekey {
                                self.note_rekey_cleanup(path, cleanup);
                            }
                        }
                        if current {
                            self.write_wait = None;
                            self.vault_bytes = size;
                            // A sessão em memória foi derivada do salt ANTIGO: trancar força o destrancar com
                            // a senha nova (como no oficial).
                            self.lock();
                            self.quick_ativa = false;
                            self.err = None;
                            let msg = tr("master password changed").to_string();
                            self.notice(msg);
                        }
                    }
                    Err(error) => {
                        self.rekey_path = None;
                        // O arquivo não mudou: o cofre continua destrancado com a senha antiga.
                        if current {
                            self.write_wait = None;
                            self.err = Some(error.message());
                        }
                    }
                }
                if current && self.is_dirty() && self.session.is_some() && self.write_wait.is_none() {
                    self.request_save();
                }
            }
            save::Tag::CleanUp => {
                let path = self.cleanup_paths.pop_front().unwrap_or_default();
                match (&done.result, &done.rekey) {
                    (Ok(_), Some(cleanup)) => self.note_rekey_cleanup(&path, cleanup),
                    // Nothing was pending, or the order ended without a result: the disk says what is left.
                    _ => self.check_rekey_pending(),
                }
            }
            save::Tag::Special { epoch } => {
                // Ordem de uma sessão que já foi trancada/trocada: o efeito dela não vale aqui.
                if epoch != self.session_epoch {
                    return;
                }
                let Some(wait) = self.write_wait.take() else {
                    return;
                };
                match wait {
                    // A troca de senha tem tag própria (`Tag::Rekey`).
                    WriteWait::Rekey => {}
                    WriteWait::Sync => match done.result {
                        Ok(size) => {
                            // Both copies, the open vault's file included, now hold these bytes.
                            if done.known.is_some() {
                                self.disk_known = done.known;
                                self.disk_base = done.base;
                            }
                            self.adopt_synced(size);
                        }
                        Err(error) => self.err = Some(format!("{}: {}", tr("could not write the copy"), error.message())),
                    },
                    WriteWait::Carry { destino, version } => match done.result {
                        Ok(size) => {
                            if self.session.is_none() {
                                return;
                            }
                            self.err = None;
                            self.vault_bytes = size;
                            self.saved_version = self.saved_version.max(version);
                            // The copy is the vault now, and what was written there is what it holds.
                            self.disk_known = done.known;
                            self.disk_base = done.base;
                            self.path = destino.display().to_string();
                            remember_last_path(&self.state_file, &self.path);
                            let msg = tr("copy checked — this file is the vault now").to_string();
                            self.notice(msg);
                        }
                        Err(error) => self.err = Some(format!("{}: {}", tr("could not write the copy"), error.message())),
                    },
                }
                // Uma edição que ficou esperando a ordem especial (o `write_wait` barra os saves) segue agora, no
                // caminho de sempre. Falha do save comum NÃO retenta sozinha — quem tenta é a pessoa.
                if self.is_dirty() && self.session.is_some() && self.write_wait.is_none() {
                    self.request_save();
                }
            }
        }
    }

    /// Records how far the clean-up after a master-password change of the vault at `path` got: finished, the
    /// warning about that vault goes; unfinished, the warning says what is left (it survives errors, locking and
    /// unlocking, see `rekey_warning`). The disk is read again after it: if it no longer backs the warning,
    /// [`Self::apply_rekey_check`] takes it off too.
    fn note_rekey_cleanup(&mut self, path: &str, cleanup: &rekey::RekeyCleanup) {
        match cleanup {
            rekey::RekeyCleanup::Done => {
                if self.rekey_warning.as_ref().is_some_and(|(warned, _)| warned == path) {
                    self.rekey_warning = None;
                }
            }
            rekey::RekeyCleanup::Pending(reasons) => {
                let message = format!("{}: {}", tr(save::REKEY_PENDING), reasons.join("; "));
                self.rekey_warning = Some((path.to_string(), message));
            }
            rekey::RekeyCleanup::Unverified(reason) => {
                let message = format!("{}: {reason}", tr(save::REKEY_UNVERIFIED));
                self.rekey_warning = Some((path.to_string(), message));
            }
        }
        self.check_rekey_pending();
    }

    /// Reads from the disk (the vault's and the backup's headers and the mark, nothing decrypted) whether the
    /// vault on screen has an unfinished clean-up after a password change. Called when the vault's path is set or
    /// changes, at lock and after each clean-up, never at every frame. A detail kept in memory that the disk no
    /// longer backs (the mark was deleted by hand) goes.
    fn check_rekey_pending(&mut self) {
        let path = self.path.trim().to_string();
        self.rekey_checked = Some(path.clone());
        if path.is_empty() {
            self.rekey_check = None;
            self.apply_rekey_check(&path, false);
            return;
        }
        // Off the interface thread: even reading only the mark's metadata can hang on a cloud-only or offline
        // folder. A newer check replaces an older one still running (its answer is dropped).
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = self.app_ctx.clone();
        let asked = path.clone();
        let spawned = std::thread::Builder::new().name("keys-rekey-check".into()).spawn(move || {
            let _ = tx.send(rekey::cleanup_pending(std::path::Path::new(&asked)));
            ctx.request_repaint();
        });
        match spawned {
            Ok(_) => self.rekey_check = Some((path, rx)),
            // No thread to spare: the check runs here rather than not at all.
            Err(_) => {
                self.rekey_check = None;
                let pending = rekey::cleanup_pending(std::path::Path::new(&path));
                self.apply_rekey_check(&path, pending);
            }
        }
    }

    /// The answer of the check started by [`Self::check_rekey_pending`], once it is back (without waiting).
    fn poll_rekey_check(&mut self) {
        let Some((path, rx)) = self.rekey_check.take() else {
            return;
        };
        match rx.try_recv() {
            Ok(pending) => self.apply_rekey_check(&path, pending),
            Err(std::sync::mpsc::TryRecvError::Empty) => self.rekey_check = Some((path, rx)),
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {}
        }
    }

    /// What the disk said about the vault at `path`: it counts only while that vault is still the one on screen.
    /// A detail kept in memory that the disk no longer backs (the mark was deleted by hand) goes.
    fn apply_rekey_check(&mut self, path: &str, pending: bool) {
        if path != self.path.trim() {
            return;
        }
        self.rekey_pending = pending.then(|| path.to_string());
        if !pending && self.rekey_warning.as_ref().is_some_and(|(warned, _)| warned == path) {
            self.rekey_warning = None;
        }
    }

    /// The warning about an unfinished clean-up after a master-password change of the vault on screen (the lock
    /// screen's path, or the open vault's): the detail of the last try when there is one, a general line when the
    /// app learned it from the disk only (it was restarted).
    fn rekey_warning_ui(&self, ui: &mut egui::Ui) {
        if self.rekey_pending.as_deref() != Some(self.path.trim()) {
            return;
        }
        let detail = self.rekey_warning.as_ref().filter(|(path, _)| path == self.path.trim()).map(|(_, message)| message.as_str());
        let message = detail.unwrap_or(tr(save::REKEY_PENDING_ON_DISK));
        let warn = Skin::of(ui).warn;
        ui.label(egui::RichText::new(tr("Warning")).strong().color(warn));
        ui.label(egui::RichText::new(message).small().color(warn));
        ui.add_space(6.0);
    }

    /// Invalida a chave do desbloqueio rápido do cofre (nos testes só registra: o keyring real não é tocado).
    fn invalidate_quick(&mut self, path: &str) {
        #[cfg(test)]
        self.quick_invalidated.push(path.to_string());
        #[cfg(not(test))]
        invalidate_quick_key(path);
    }

    /// Adota o cofre juntado da sincronização (as duas cópias já estão no disco com ele).
    fn adopt_synced(&mut self, size: u64) {
        let Some(plan) = self.sync_plan.take() else {
            self.sync_open = false;
            return;
        };
        if self.session.is_none() {
            self.sync_open = false;
            return;
        }
        // O cofre que está no disco é o juntado: a memória o adota e a versão zera (nada pendente).
        self.err = None;
        self.vault_bytes = size;
        self.state_version = self.state_version.wrapping_add(1);
        self.saved_version = self.state_version;
        self.items = vault::items_view(&plan.merged);
        self.raw = Some(plan.merged);
        // A mescla pode apagar/mover itens: a seleção da lista antiga não vale para o resultado.
        self.clear_selection();
        // O cofre mesclado pode não ter mais a pasta do filtro (apagada na outra cópia): a lista cai em "Todas" e a
        // preferência acompanha — como no Android —, em vez de ficar apontando para uma pasta que não existe.
        let gone = self
            .folder_filter
            .as_deref()
            .is_some_and(|id| !self.raw.as_ref().is_some_and(|raw| vault::folders(raw).iter().any(|folder| folder.id == id)));
        if gone {
            self.set_folder_filter(None);
        }
        self.sync_plan = None;
        self.sync_open = false;
        self.notice(tr("synced: both copies identical").to_string());
    }

    /// Grava AGORA, na própria thread da interface: o `flush_saves` do fechamento e o da troca de senha (o
    /// disco precisa estar igual à memória antes de outra chave reescrever o arquivo). A file changed on disk
    /// by another copy is joined first ([`Self::absorb_disk_change`]) and the joined vault written.
    fn write_now(&mut self) {
        loop {
            match self.write_now_once() {
                Ok(()) => {
                    self.saved_through_disk_merge();
                    return;
                }
                Err(save::WriteError::ChangedOnDisk) => {
                    if let Err(message) = self.absorb_disk_change() {
                        self.save_err = Some(message);
                        return;
                    }
                }
                Err(error) => {
                    self.save_err = Some(error.message());
                    return;
                }
            }
        }
    }

    /// One synchronous save of the vault in memory, guarded like the background one.
    fn write_now_once(&mut self) -> Result<(), save::WriteError> {
        // The generation goes into the memory itself (no copy of a large vault on this thread); a failed write
        // only skips a number.
        let mut sealed_base = None;
        if let Some(raw) = self.raw.as_mut() {
            disk_merge::stamp_rev(raw, self.disk_base.as_ref());
            sealed_base = Some(disk_merge::seal_digest(raw));
        }
        let (Some(session), Some(raw)) = (self.session.as_ref(), self.raw.as_ref()) else {
            return Ok(());
        };
        let path = PathBuf::from(self.path.trim());
        if path.as_os_str().is_empty() {
            return Err(save::WriteError::Failed(tr("there is no vault file path to save to").into()));
        }
        let version = self.state_version;
        let expect = self.disk_known;
        let bytes = serde_json::to_vec(raw).map_err(|error| save::WriteError::Failed(error.to_string()))?;
        let sealed = session.save_key().seal(&bytes).map_err(|error| save::WriteError::Failed(error.to_string()))?;
        let known = match vault_file::save_vault(&path, &sealed, expect.as_ref()) {
            Ok(known) => known,
            Err(vault_file::SaveError::ChangedOnDisk) => return Err(save::WriteError::ChangedOnDisk),
            Err(vault_file::SaveError::Io(message)) => return Err(save::WriteError::Failed(message)),
        };
        self.vault_bytes = sealed.len() as u64;
        self.disk_known = Some(known);
        self.disk_base = sealed_base;
        self.saved_version = self.saved_version.max(version);
        if self.err.as_deref() == self.save_err.as_deref() {
            self.err = None;
        }
        self.save_err = None;
        Ok(())
    }

    /// The open vault's file changed on disk since this session read or wrote it (another copy saved it): its
    /// version is opened with this vault's key and joined with the memory in three ways over the session's
    /// base (`disk_merge`): what changed only on one side wins, so nothing done here is undone. The memory then
    /// holds the joined vault (still to be saved) and the file read becomes the known state and the new base, so
    /// the next save keeps it as `.bak`. A summary or sync waiting for confirmation was computed from the old
    /// memory and is dropped. Err: the message for the window; the memory is untouched and nothing was written.
    fn absorb_disk_change(&mut self) -> Result<(), String> {
        if self.disk_merge_streak >= DISK_MERGE_LIMIT {
            return Err(disk_refusal(tr("it kept changing while it was being saved"), tr(save::DISK_WAY_OUT_BUSY)));
        }
        let (Some(session), Some(raw)) = (self.session.as_ref(), self.raw.as_ref()) else {
            return Err(tr("the vault could not be saved").into());
        };
        // Without a base there is no telling a deletion here from an addition there: no join.
        let Some(base) = self.disk_base.as_ref() else {
            return Err(tr(save::CHANGED_ON_DISK).into());
        };
        let path = PathBuf::from(self.path.trim());
        let file = std::fs::read(&path).map_err(|_| disk_refusal(tr("the file on disk could not be read"), tr(save::DISK_WAY_OUT)))?;
        let joined = disk_merge::merge_disk_version(raw, base, &file, session)
            .map_err(|error| disk_refusal(disk_merge_reason(error), tr(save::DISK_WAY_OUT)))?;
        self.disk_merge_streak += 1;
        self.disk_known = Some(vault_file::Known::of(&file));
        self.disk_base = Some(joined.disk_base);
        self.items = vault::items_view(&joined.vault);
        self.prune_selection();
        self.raw = Some(joined.vault);
        self.state_version = self.state_version.wrapping_add(1);
        self.disk_merged_unsaid.get_or_insert_with(disk_merge::DiskSummary::default).add(joined.summary);
        // Summaries computed from the memory before the join, and a confirmed sync still waiting in the queue,
        // would write the old memory over what came from the disk: all dropped (none of them has written yet).
        let sync_dropped = self.sync_plan.take().is_some();
        let merge_dropped = self.merge_plan.take().is_some();
        let mut queued_sync = false;
        if matches!(self.write_wait, Some(WriteWait::Sync)) {
            let epoch = self.session_epoch;
            let before = self.write_queue.len();
            self.write_queue.retain(|(_, tag)| !matches!(tag, save::Tag::Special { epoch: queued } if *queued == epoch));
            queued_sync = self.write_queue.len() != before;
            if queued_sync {
                self.write_wait = None;
            }
        }
        if sync_dropped || merge_dropped || queued_sync {
            self.sync_open = false;
            self.merge_path.clear();
            self.err = Some(tr("the vault changed while the summary was open; start again").into());
        }
        Ok(())
    }

    /// A save went through: the streak of joins ends and, when it carried versions joined from disk that brought
    /// something in, the window says what.
    fn saved_through_disk_merge(&mut self) {
        self.disk_merge_streak = 0;
        let Some(summary) = self.disk_merged_unsaid.take() else {
            return;
        };
        if summary.nothing() {
            return;
        }
        self.notice(disk_merged_text(&summary));
    }

    /// Espera a fila de gravação esvaziar e, se o cofre tem mudança ainda não gravada, grava o retrato AGORA.
    /// Bloqueia a thread da interface — só é chamado onde a ordem importa: antes de reescrever o arquivo com
    /// outra chave, antes de criar um cofre por cima e no fechamento do app (nada pode ficar pendente).
    /// Devolve `false` quando o cofre aberto continua com mudança por gravar (o erro fica em `save_err`).
    pub(crate) fn flush_saves(&mut self) -> bool {
        loop {
            if self.inflight_write.is_some() || self.writer.is_busy() {
                let Some(done) = self.writer.wait() else {
                    break;
                };
                self.inflight_write = None;
                self.on_write_done(done);
            }
            self.pump_writes();
            if self.inflight_write.is_none() && !self.writer.is_busy() {
                break;
            }
        }
        if self.session.is_some() && self.is_dirty() && self.write_wait.is_none() {
            self.write_now();
        }
        let clean = self.session.is_none() || !self.is_dirty();
        if !clean && self.save_err.is_none() {
            // O aviso e o botão de escape dependem do `save_err`: nunca fica sujo sem dizer por quê.
            self.save_err = Some(tr("the vault could not be saved").into());
        }
        clean
    }

    /// Tranca com segurança: grava o que falta ANTES. Se o cofre continua sujo (a gravação falhou), NÃO tranca —
    /// o aviso "Unsaved changes" oferece "Lock without saving", a escolha explícita de perder a edição.
    fn request_lock(&mut self) {
        if self.flush_saves() {
            self.lock();
        } else {
            self.lock_blocked = true;
        }
    }

    /// Há gravação pedida que ainda não chegou ao disco? (os testes esperam por isto)
    #[cfg(test)]
    pub(crate) fn save_busy(&self) -> bool {
        self.save_busy_now()
    }

    fn save_busy_now(&self) -> bool {
        self.inflight_write.is_some() || self.writer.is_busy() || !self.write_queue.is_empty()
    }

    /// O item aparece na lista com a busca, os filtros e a pasta ATUAIS? A mesma regra vale para o desenho da lista
    /// e para a poda da seleção depois de um `persist` — uma linha marcada que sai da tela sai da seleção.
    fn in_view(&self, item: &vault::ItemView) -> bool {
        let needle = self.search.trim().to_lowercase();
        filters::matches(&self.filters, item)
            && (needle.is_empty() || item.name.to_lowercase().contains(&needle))
            && (self.folder_filter.is_none() || item.folder_id.as_deref() == self.folder_filter.as_deref())
    }

    /// Os ids da lista visível (busca, filtros e pasta aplicados), na ordem do cofre.
    fn visible_ids(&self) -> Vec<String> {
        self.items.iter().filter(|item| self.in_view(item)).map(|item| item.id.clone()).collect()
    }

    /// Salva o item do formulário (novo ou edição), de qualquer tipo, e persiste.
    fn save_form(&mut self) {
        let name = self.add_name.trim().to_string();
        if name.is_empty() {
            return;
        }
        // Owned antes: os campos do `form_modal` emprestam estes buffers e o
        // `persist` precisa de `&mut self`.
        //
        // Trim como o `ItemEditorState.build` do Android: texto de formulário chega limpo ao cofre
        // (titular, bandeira, usuário, os cinco da identidade). A senha NUNCA é trimada (espaço pode
        // ser parte dela) e as notas só perdem o fim (`trimEnd`).
        let username = self.add_user.trim().to_string();
        let password = self.add_pass.clone();
        let totp = self.add_totp.trim().to_string();
        let url = self.add_url.trim().to_string();
        let notes = self.add_notes.trim_end().to_string();
        let cardholder = self.add_cardholder.trim().to_string();
        let brand = self.add_brand.trim().to_string();
        let number = self.add_number.clone();
        let exp = self.add_exp.clone();
        let code = self.add_code.clone();
        let (first, last, email, phone, address) = (
            self.add_first.trim().to_string(),
            self.add_last.trim().to_string(),
            self.add_email.trim().to_string(),
            self.add_phone.trim().to_string(),
            self.add_address.trim().to_string(),
        );
        let custom: Vec<vault::CustomFieldView> = self
            .form_custom
            .iter()
            .map(|f| vault::CustomFieldView { id: f.id.clone(), name: f.name.clone(), value: f.value.clone(), hidden: f.hidden })
            .collect();
        let Some(mut next) = self.raw.clone() else {
            return;
        };
        // "antes" do add — com ele achamos o id gerado pelo `add_*` depois.
        let antes = item_ids(&next);
        let edit_id = self.form_edit_id.clone();
        let ok = match (self.form_kind, edit_id.as_deref()) {
            (vault::ItemKind::Login, Some(id)) => vault::edit_login(
                &mut next,
                id,
                vault::LoginForm { name: &name, username: &username, password: &password, totp: &totp, url: &url, notes: &notes },
            ),
            (vault::ItemKind::Login, None) => {
                vault::add_login(
                    &mut next,
                    vault::LoginForm { name: &name, username: &username, password: &password, totp: &totp, url: &url, notes: &notes },
                );
                true
            }
            (vault::ItemKind::Card, Some(id)) => vault::edit_card(
                &mut next,
                id,
                vault::CardForm { name: &name, cardholder: &cardholder, brand: &brand, number: &number, exp: &exp, code: &code, notes: &notes },
            ),
            (vault::ItemKind::Card, None) => {
                vault::add_card(
                    &mut next,
                    vault::CardForm { name: &name, cardholder: &cardholder, brand: &brand, number: &number, exp: &exp, code: &code, notes: &notes },
                );
                true
            }
            (vault::ItemKind::Identity, Some(id)) => vault::edit_identity(
                &mut next,
                id,
                vault::IdentityForm {
                    name: &name,
                    first_name: &first,
                    last_name: &last,
                    email: &email,
                    phone: &phone,
                    address: &address,
                    notes: &notes,
                },
            ),
            (vault::ItemKind::Identity, None) => {
                vault::add_identity(
                    &mut next,
                    vault::IdentityForm {
                        name: &name,
                        first_name: &first,
                        last_name: &last,
                        email: &email,
                        phone: &phone,
                        address: &address,
                        notes: &notes,
                    },
                );
                true
            }
            (vault::ItemKind::Note, Some(id)) => vault::edit_note(&mut next, id, vault::NoteForm { name: &name, notes: &notes }),
            (vault::ItemKind::Note, None) => {
                vault::add_note(&mut next, vault::NoteForm { name: &name, notes: &notes });
                true
            }
        };
        if !ok {
            self.err = Some(tr("item not found").into());
            return;
        }
        // onda 24 — pasta do item: aplicar DEPOIS do add/edit (o `add_*`
        // gera o id interno, então o item novo é o diff de ids).
        let alvo = match self.form_edit_id.clone() {
            Some(id) => Some(id),
            None => novo_item_id(&next, &antes),
        };
        if let Some(id) = alvo.as_deref() {
            for a in &self.form_attachments {
                if !vault::add_attachment(&mut next, id, &a.name, a.mime, &a.data_b64) {
                    self.err = Some(tr("could not attach to the item").into());
                    return;
                }
            }
            // Campos personalizados (todos os tipos): a lista do form substitui a do item.
            if !vault::set_custom_fields(&mut next, id, &custom) {
                self.err = Some(tr("item not found").into());
                return;
            }
        }
        if let Some(id) = alvo {
            // `set_item_folder` grava `updatedAt` — só tocar se de fato mudou
            // (no item novo, sempre aplica).
            let igual = self.form_edit_id.is_some()
                && self.items.iter().find(|i| i.id == id).and_then(|i| i.folder_id.clone()).as_deref() == self.add_folder_id.as_deref();
            if !igual {
                vault::set_item_folder(&mut next, &id, self.add_folder_id.as_deref());
            }
        }
        // Mudança de tipo (unidade 4, peça 2): as edições acima já estão no clone `next`; a regra do núcleo
        // converte o item por cima. `persist` é a ÚNICA gravação — se a conversão recusar, `next` é
        // descartado (memória e disco intactos) e o formulário continua aberto no tipo original.
        if let (Some(id), Some(target)) = (edit_id.as_deref(), self.form_target_kind)
            && target != self.form_kind
        {
            match change_kind::change_item_kind(&mut next, id, target, &field_labels()) {
                Ok(true) => {}
                Ok(false) => {
                    self.form_err = Some(tr("item not found").into());
                    return;
                }
                Err(error) => {
                    self.form_err = Some(change_kind_error_text(&error));
                    self.form_target_kind = Some(self.form_kind);
                    return;
                }
            }
        }
        if self.persist(next) {
            self.close_form_buffers();
            self.form_open = false;
            self.form_edit_id = None;
        } else {
            // Sem cofre aberto não há o que gravar (não acontece com o formulário aberto): o motivo fica no
            // formulário, como antes. A falha da GRAVAÇÃO chega depois, na linha de erro da tela.
            self.form_err = self.err.clone();
        }
    }

    /// Zera os buffers do formulário (sucesso, cancelamento ou trancar).
    fn close_form_buffers(&mut self) {
        self.add_name.clear();
        self.add_user.clear();
        self.add_pass.clear();
        self.add_totp.clear();
        self.add_url.clear();
        self.add_notes.clear();
        self.add_cardholder.clear();
        self.add_brand.clear();
        self.add_number.clear();
        self.add_exp.clear();
        self.add_code.clear();
        self.brand_auto = true;
        self.reveal_code = false;
        self.add_first.clear();
        self.add_last.clear();
        self.add_email.clear();
        self.add_phone.clear();
        self.add_address.clear();
        self.add_folder_id = None;
        self.form_attachments.clear();
        self.form_custom.clear();
        self.reveal_form = false;
        self.totp_warn = None;
        self.reveal_totp = false;
        self.totp_pending = None;
        self.form_target_kind = None;
        self.form_err = None;
    }

    // ── TOTP por link/QR (pedido 022, fase B) ─────────────────────────

    /// Aplica no formulário o texto lido de um QR ou colado: link `otpauth://totp/…` ou chave crua —
    /// o `apply` do `TotpEditorField` do Android. Texto inválido fica no campo (o motivo do erro
    /// aparece abaixo dele, derivado a cada quadro); válido grava só a chave base32.
    fn apply_totp_raw(&mut self, raw: &str) {
        let text = raw.trim();
        if text.is_empty() {
            return;
        }
        match otpauth::parse(text) {
            otpauth::ParseResult::Ok(p) => self.apply_parsed_totp(p),
            otpauth::ParseResult::Invalid(_) => {
                self.add_totp = text.to_string();
                self.totp_warn = None;
            }
        }
    }

    /// O `applyTotp` do Android: grava só a chave base32, preenche nome e usuário quando estão vazios
    /// (nunca sobrescreve) e guarda o aviso de parâmetros fora do padrão.
    fn apply_parsed_totp(&mut self, p: otpauth::Parsed) {
        self.totp_warn = p.unsupported.as_ref().map(unsupported_text);
        self.add_totp = p.secret;
        if self.add_name.trim().is_empty()
            && let Some(nome) = p.issuer.clone().or(p.account.clone())
        {
            self.add_name = nome;
        }
        if self.form_kind == vault::ItemKind::Login
            && self.add_user.trim().is_empty()
            && let Some(conta) = &p.account
        {
            self.add_user = conta.clone();
        }
    }

    /// QR decodificado de bytes de imagem (arquivo do seletor ou imagem colada): o texto vai pro campo
    /// pelo mesmo caminho de um link colado.
    fn apply_qr_bytes(&mut self, bytes: &[u8]) {
        match qr::decode(bytes) {
            Ok(text) => self.apply_totp_raw(&text),
            Err(qr::QrError::NotAnImage) => self.notice(tr("could not read the image file").to_string()),
            Err(qr::QrError::NoQr) => self.notice(tr("no QR code found in the image").to_string()),
            Err(qr::QrError::TooBig) => self.notice(tr("the image is too large (over 4096×4096)").to_string()),
        }
    }

    /// "Ler QR de imagem…": seletor nativo de arquivo de imagem (a leitura e o decode correm no callback).
    fn add_totp_from_file(&mut self, ctx: &egui::Context) {
        let dialog = self.file_dialog().add_filter("PNG/JPEG/BMP", &["png", "jpg", "jpeg", "bmp"]);
        let _ = self.pickers.ask(
            ctx,
            pickers::Ask::File(dialog),
            Box::new(|app, paths| {
                let Some(path) = paths.first() else { return };
                match std::fs::read(path) {
                    Ok(bytes) => app.apply_qr_bytes(&bytes),
                    Err(_) => app.notice(tr("could not read the image file").to_string()),
                }
            }),
        );
    }

    /// "Colar imagem": lê a imagem da área de transferência e decodifica o QR dela.
    fn paste_totp_image(&mut self) {
        let image = arboard::Clipboard::new().and_then(|mut c| c.get_image());
        let Ok(image) = image else {
            self.notice(tr("the clipboard has no image").to_string());
            return;
        };
        // O arboard entrega RGBA; um tamanho que não bate com os bytes não é imagem.
        let Some(rgba) = u32::try_from(image.width)
            .ok()
            .zip(u32::try_from(image.height).ok())
            .and_then(|(w, h)| image::RgbaImage::from_raw(w, h, image.bytes.into_owned()))
        else {
            self.notice(tr("the clipboard has no image").to_string());
            return;
        };
        match qr::decode_gray(&image::imageops::grayscale(&rgba)) {
            Ok(text) => self.apply_totp_raw(&text),
            Err(qr::QrError::NoQr) => self.notice(tr("no QR code found in the image").to_string()),
            Err(qr::QrError::NotAnImage) => self.notice(tr("could not read the image file").to_string()),
            Err(qr::QrError::TooBig) => self.notice(tr("the image is too large (over 4096×4096)").to_string()),
        }
    }

    // ── sincronização (pedido 022, fase D) — sempre manual, nada automático ──

    /// "Salvar cópia em pasta sincronizada…": grava uma cópia CIFRADA do cofre em `destino` (OneDrive,
    /// Drive, rclone, Syncthing… — a pasta que a pessoa escolher), CONFIRMA que a cópia confere com o que foi
    /// gravado e passa a usar o arquivo novo; o antigo fica no disco como backup. A gravação e a conferência
    /// rodam na thread do save (item 5): a cópia pode ser grande e a pasta pode ser de rede.
    fn carry_vault_to(&mut self, destino: &std::path::Path) {
        if self.write_wait.is_some() {
            return;
        }
        let Some(session) = self.session.as_ref() else { return };
        let Some(raw) = self.raw.clone() else { return };
        let write =
            save::Write { body: save::Body::Vault { raw, key: session.save_key() }, targets: vec![destino.to_path_buf()], verify: true, guard: None };
        self.enqueue_special(write, WriteWait::Carry { destino: destino.to_path_buf(), version: self.state_version });
    }

    /// "Sincronizar com outra cópia…": abre a outra cópia COM A SENHA deste cofre, junta item a item
    /// (`merge::merge` do core, as regras do `docs/sync-merge.md`) e mostra o resumo ANTES de gravar.
    fn sync_with_other(&mut self, caminho: &str) {
        let Some(session) = self.session.as_ref() else { return };
        if same_path(caminho, self.path.trim()) {
            self.err = Some(tr("That file is the vault already open. Choose a different copy.").to_string());
            return;
        }
        let file = match std::fs::read(caminho) {
            Ok(file) => file,
            Err(_) => {
                self.err = Some(tr("could not read the other copy").to_string());
                return;
            }
        };
        let plain = match crypto::open_with_key(&session.key_bytes(), &file) {
            Ok((plain, _)) => plain,
            // O `CryptoError` diz o que foi (sem separar senha errada de adulterado — de propósito).
            Err(crypto::CryptoError::BadFormat) => {
                self.err = Some(tr("the other copy is not a .tkeys vault").to_string());
                return;
            }
            Err(crypto::CryptoError::UnsupportedVersion(_)) => {
                self.err = Some(tr("the other copy uses a newer format version").to_string());
                return;
            }
            Err(crypto::CryptoError::Decrypt) => {
                self.err = Some(tr("the other copy does not open with this vault's password").to_string());
                return;
            }
            Err(_) => {
                self.err = Some(tr("could not read the other copy").to_string());
                return;
            }
        };
        let other: serde_json::Value = match serde_json::from_slice(&plain) {
            Ok(v) => v,
            Err(_) => {
                self.err = Some(tr("the other copy is not a valid vault").to_string());
                return;
            }
        };
        // Shape de cofre ANTES do merge: sem isso, um JSON qualquer decifrado viraria "cofre vazio" e
        // a sincronização regravaria a outra cópia com o conteúdo daqui.
        if !vault::vault_shaped(&other) {
            self.err = Some(tr("the other copy is not a valid vault").to_string());
            return;
        }
        let Some(raw) = self.raw.as_ref() else {
            self.err = Some(tr("could not read the other copy").to_string());
            return;
        };
        let result = merge::merge(raw, &other);
        self.sync_plan =
            Some(SyncPlan { other_path: caminho.to_string(), merged: result.vault, summary: result.summary, version: self.state_version });
        self.err = None;
        self.sync_open = true;
    }

    /// Grava o resultado da sincronização NAS DUAS cópias (o mesmo conteúdo, selado uma vez) e confere que as
    /// duas ficaram iguais ao que foi gravado, na thread do save (item 5). A OUTRA cópia vai primeiro: se ela
    /// falhar (sem permissão, bloqueada), nada mudou; se o cofre atual falhar depois, a outra já mudou — nada é
    /// adotado e o erro diz o que aconteceu (repetir a sincronização converge as duas de novo). O resumo
    /// continua aberto até o resultado; confirmar de novo com a gravação em curso não faz nada.
    fn sync_apply(&mut self) {
        if self.write_wait.is_some() {
            return;
        }
        let Some(plan) = self.sync_plan.as_ref() else { return };
        if plan.version != self.state_version {
            self.sync_plan = None;
            self.sync_open = false;
            self.err = Some(tr("the vault changed while the summary was open; start again").into());
            return;
        }
        let Some(session) = self.session.as_ref() else { return };
        let targets = vec![PathBuf::from(&plan.other_path), PathBuf::from(self.path.trim())];
        let write = save::Write { body: save::Body::Vault { raw: plan.merged.clone(), key: session.save_key() }, targets, verify: true, guard: None };
        self.enqueue_special(write, WriteWait::Sync);
    }

    // ── unidade 7: juntar outro cofre ───────────────────────────────────

    /// Seletor nativo do outro `.tkeys` para juntar ao aberto.
    fn pick_merge_other(&mut self, ctx: &egui::Context) {
        if self.job_label.is_some() {
            return;
        }
        let dialog = self.file_dialog().add_filter("Cofre LocalKeys (.tkeys)", &["tkeys"]);
        let ctx2 = ctx.clone();
        let _ = self.pickers.ask(
            ctx,
            pickers::Ask::File(dialog),
            Box::new(move |app, paths| {
                if let Some(path) = paths.first() {
                    app.merge_other_chosen(&ctx2, &path.display().to_string());
                }
            }),
        );
    }

    /// Outro cofre escolhido: tenta abrir com a chave da sessão (mesma senha do aberto). Se a chave não servir, o
    /// diálogo pede a senha do outro cofre. O arquivo é só LIDO: nada é gravado nele, nem no aberto.
    fn merge_other_chosen(&mut self, ctx: &egui::Context, path: &str) {
        if self.job_label.is_some() {
            return;
        }
        if same_path(path, self.path.trim()) {
            self.err = Some(tr("That file is the vault already open. Choose a different vault.").to_string());
            return;
        }
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let file = match std::fs::read(path) {
            Ok(file) => file,
            Err(_) => {
                self.err = Some(tr("could not read the other vault").to_string());
                return;
            }
        };
        match crypto::open_with_key(&session.key_bytes(), &file) {
            Ok((plain, _)) => match serde_json::from_slice::<serde_json::Value>(&plain) {
                Ok(other) => self.start_merge(ctx, path, other),
                Err(_) => self.err = Some(tr("the other vault is not a valid vault").to_string()),
            },
            // Pode ser outra senha (ou arquivo adulterado — indistinguíveis de propósito): o diálogo decide.
            Err(crypto::CryptoError::Decrypt) => {
                self.merge_path = path.to_string();
                drop(Zeroizing::new(std::mem::take(&mut self.merge_password)));
                self.merge_reveal = false;
                self.merge_error = None;
                self.merge_open = true;
            }
            Err(crypto::CryptoError::BadFormat) => self.err = Some(tr("the other vault is not a .tkeys vault").to_string()),
            Err(crypto::CryptoError::UnsupportedVersion(_)) => self.err = Some(tr("the other vault uses a newer format version").to_string()),
            Err(crypto::CryptoError::Kdf) => self.err = Some(tr("could not read the other vault").to_string()),
        }
    }

    /// Abre o outro cofre com a senha digitada (Argon2id) fora da UI; a senha sai do estado e morre com o job.
    fn merge_other_open(&mut self, ctx: &egui::Context) {
        if self.merge_password.is_empty() {
            self.merge_error = Some(tr("enter the other vault's password").into());
            return;
        }
        let path = self.merge_path.trim().to_string();
        let password = Zeroizing::new(std::mem::take(&mut self.merge_password));
        self.merge_error = None;
        self.merge_open = false;
        self.start_job(ctx, tr("opening the other vault…"), Job::MergeOtherOpen { path, password });
    }

    /// Calcula a junção fora da UI: o cofre aberto vai clonado e o outro só para leitura. Nada é adotado até a
    /// confirmação do resumo.
    fn start_merge(&mut self, ctx: &egui::Context, path: &str, other: serde_json::Value) {
        let Some(base) = self.raw.clone() else {
            return;
        };
        self.merge_started_version = self.state_version;
        self.start_job(ctx, tr("merging the other vault…"), Job::MergeOther { path: path.to_string(), base, other });
    }

    /// Aplica o plano no cofre ABERTO com UMA gravação; a seleção é limpa (a lista muda). O outro arquivo não é
    /// tocado.
    fn merge_apply(&mut self) {
        // `take`: o cofre juntado sai do plano sem uma cópia inteira (num cofre grande o clone travaria a janela).
        let Some(plan) = self.merge_plan.take() else {
            return;
        };
        self.merge_path.clear();
        if plan.version != self.state_version {
            self.err = Some(tr("the vault changed while the summary was open; start again").into());
            return;
        }
        if self.persist(plan.merged) {
            self.clear_selection();
            self.notice(tr("merged: the other vault's items are in this vault").to_string());
        }
        // `persist` já pôs o motivo em `err`; o plano não fica pendurado em nenhum dos caminhos.
    }

    /// Abre o form em modo "novo item" já com o tipo escolhido no seletor do "+". Se há pasta
    /// selecionada nos chips, o item já nasce nela (como o oficial faz no filtro atual). O **item
    /// livre** é uma nota que abre com um campo personalizado vazio.
    fn open_add_form(&mut self, pick: NewKind) {
        self.form_edit_id = None;
        self.form_kind = pick.kind();
        self.close_form_buffers();
        if pick == NewKind::FreeItem {
            self.form_custom.push(FormCustomField { id: String::new(), name: String::new(), value: String::new(), hidden: false, revealed: false });
        }
        self.add_folder_id = self.folder_filter.clone();
        self.form_scroll_seq += 1;
        self.form_open = true;
    }

    /// Abre o form carregando o item do tipo que ele tem. O tipo vira um seletor quando o `kind` do arquivo
    /// é conhecido (a conversão acontece ao salvar); com `kind` desconhecido fica o crachá fixo, como antes.
    fn open_edit_form(&mut self, id: &str) {
        let Some(full) = self.raw.as_ref().and_then(|r| vault::item_full(r, id)) else {
            return;
        };
        self.form_kind = full.kind;
        self.form_edit_id = Some(id.to_string());
        self.close_form_buffers();
        // O `item_full` mapeia `kind` desconhecido para nota; o tipo CRU decide se há seletor (e é o alvo
        // inicial dele).
        self.form_target_kind = self.raw.as_ref().and_then(|raw| item_wire_kind(raw, id));
        self.add_folder_id = self.items.iter().find(|i| i.id == id).and_then(|i| i.folder_id.clone());
        self.add_name = self.items.iter().find(|i| i.id == id).map(|i| i.name.clone()).unwrap_or_default();
        self.add_notes = full.notes;
        // Item sem login (nota/cartão/identidade): os campos do login abrem vazios.
        let vazio = vault::LoginFull { username: String::new(), password: String::new(), totp: String::new(), url: String::new() };
        let login = full.login.as_ref().unwrap_or(&vazio);
        self.add_user = login.username.clone();
        self.add_pass = login.password.clone();
        self.add_totp = login.totp.clone();
        self.add_url = login.url.clone();
        if let Some(c) = full.card {
            self.add_cardholder = c.cardholder;
            self.add_brand = c.brand.clone();
            // O número abre JÁ em blocos (o Android formata sempre — o pedido C.1 "aparece em
            // blocos" vale para a edição também; o cofre guarda só os dígitos e o save normaliza).
            self.add_number = card::group(&c.number);
            self.add_exp = c.exp;
            self.add_code = c.code;
            // A bandeira é "automática" se veio vazia ou se é a que a detecção daria (o número pode
            // trocá-la); digitada de outro jeito, fica (o `brandAuto` do Android no load).
            let detectada = card::brand_of(&c.number).map(|b| b.label());
            self.brand_auto = c.brand.trim().is_empty() || detectada == Some(c.brand.trim());
        }
        if let Some(i) = full.identity {
            self.add_first = i.first_name;
            self.add_last = i.last_name;
            self.add_email = i.email;
            self.add_phone = i.phone;
            self.add_address = i.address;
        }
        self.form_custom = full
            .custom_fields
            .into_iter()
            .map(|f| FormCustomField { id: f.id, name: f.name, value: f.value, hidden: f.hidden, revealed: false })
            .collect();
        self.form_scroll_seq += 1;
        self.form_open = true;
    }

    fn close_form(&mut self) {
        self.form_open = false;
        self.form_edit_id = None;
        self.close_form_buffers();
    }

    /// Exclusão lógica (lixeira do oficial).
    fn delete_item(&mut self, id: &str) {
        let Some(mut next) = self.raw.clone() else {
            return;
        };
        if vault::delete_login(&mut next, id) && self.persist(next) {
            // O item apagado pela linha pode estar marcado: a seleção não guarda id que saiu da lista.
            if self.selection.contains(id) {
                self.selection.toggle(id);
                self.selection_anchor = None;
                if self.selection.is_empty() {
                    self.batch_delete_ask = None;
                }
            }
        }
    }

    // ── onda 23: favorito, lixeira, export ──────────────────────────────

    /// Liga/desliga o ★ do item. O oficial não tem `toggleFavorite`: o ★ do
    /// editor passa por `updateItem`, que grava `updatedAt` — `set_favorite`
    /// faz o mesmo (ver `vault.rs`).
    fn toggle_favorite(&mut self, id: &str) {
        let Some(current) = self.items.iter().find(|i| i.id == id).map(|i| i.favorite) else {
            return;
        };
        let Some(mut next) = self.raw.clone() else {
            return;
        };
        if vault::set_favorite(&mut next, id, !current) {
            self.persist(next);
        }
    }

    /// Restaura um item da lixeira (o `restoreItem` do oficial).
    fn restore_item(&mut self, id: &str) {
        let Some(mut next) = self.raw.clone() else {
            return;
        };
        let name = item_name(&next, id);
        if vault::restore_item(&mut next, id) && self.persist(next) {
            let msg = format!("{name} — {}", tr("restored"));
            self.notice(msg);
        }
    }

    /// Exclui de vez (o `deleteForever` do oficial, que pede confirmação).
    fn purge_item(&mut self, id: &str) {
        let Some(mut next) = self.raw.clone() else {
            return;
        };
        if vault::delete_forever(&mut next, id) && self.persist(next) {
            self.purge_ask = None;
            let msg = tr("deleted forever").to_string();
            self.notice(msg);
        }
    }

    /// Export em CLARO: monta o texto aqui (barato) e manda a GRAVAÇÃO pra
    /// thread — destino em rede/OneDrive trava como qualquer escrita.
    fn run_export(&mut self, ctx: &egui::Context) {
        let target = self.export_path.trim().to_string();
        if target.is_empty() {
            self.err = Some(tr("choose where to save the export").into());
            return;
        }
        if same_path(&target, self.path.trim()) {
            self.err = Some(tr("Do not save over the open vault; choose another file.").into());
            return;
        }
        let Some(raw) = self.raw.as_ref() else {
            return;
        };
        let text = match self.export_kind {
            ExportKind::Json => export::export_json(raw),
            ExportKind::Csv => export::export_csv(raw),
        };
        self.export_open = false;
        self.start_job(ctx, tr("working…"), Job::WriteExport { target, text });
    }

    // ── unidade 6: export da seleção para um cofre NOVO ─────────────────

    /// "Export to vault…": abre o "Salvar como" nativo. O diálogo das senhas só abre com um caminho escolhido
    /// (cancelar não faz nada). Um job ou um seletor em andamento bloqueiam o clique.
    fn export_vault_ask(&mut self, ctx: &egui::Context) {
        if self.job_label.is_some() || self.pickers.busy() {
            return;
        }
        let dialog = self.file_dialog().add_filter("Cofre LocalKeys (.tkeys)", &["tkeys"]).set_file_name("exported-vault.tkeys");
        let _ = self.pickers.ask(
            ctx,
            pickers::Ask::Save(dialog),
            Box::new(|app, paths| {
                if let Some(path) = paths.first() {
                    app.export_vault_chosen(path.display().to_string());
                }
            }),
        );
    }

    /// Caminho escolhido no "Salvar como" (o nome do cofre novo é o do arquivo): abre o diálogo das senhas com o
    /// destino à mostra. Caminho vazio (seletor cancelado) não faz nada.
    fn export_vault_chosen(&mut self, path: String) {
        if path.trim().is_empty() {
            return;
        }
        self.export_vault_path = path;
        drop(Zeroizing::new(std::mem::take(&mut self.export_vault_pass)));
        drop(Zeroizing::new(std::mem::take(&mut self.export_vault_confirm)));
        self.export_vault_reveal = false;
        self.export_vault_err = None;
        self.export_vault_open = true;
    }

    /// Valida as duas senhas e manda o trabalho pesado pra thread: a regra do núcleo (`vault_from_items`), a cifra
    /// com a senha nova e a gravação. A seleção é lida AGORA; o cofre aberto não é tocado.
    fn run_export_vault(&mut self, ctx: &egui::Context) {
        if self.export_vault_pass.is_empty() {
            self.export_vault_err = Some(tr("the password cannot be empty").into());
            return;
        }
        if self.export_vault_pass != self.export_vault_confirm {
            self.export_vault_err = Some(tr("the passwords do not match").into());
            return;
        }
        let target = self.export_vault_path.trim().to_string();
        if target.is_empty() {
            self.export_vault_err = Some(tr("choose where to save the new vault").into());
            return;
        }
        if same_path(&target, self.path.trim()) {
            self.export_vault_err = Some(tr("Do not save over the open vault; choose another file.").into());
            return;
        }
        let Some(raw) = self.raw.clone() else {
            return;
        };
        let ids: Vec<String> = self.selection.ids().map(str::to_string).collect();
        // A senha sai do estado já: o job recebe uma cópia que se apaga sozinha quando ele termina. A confirmação
        // também sai do heap (o `clear` mantinha os bytes no buffer).
        let password = Zeroizing::new(std::mem::take(&mut self.export_vault_pass));
        let _confirmation = Zeroizing::new(std::mem::take(&mut self.export_vault_confirm));
        self.export_vault_reveal = false;
        self.export_vault_open = false;
        self.export_vault_err = None;
        self.start_job(ctx, tr("creating the new vault…"), Job::ExportVault { target, raw, ids, password, params: self.export_vault_kdf });
    }

    // ── onda 6: importação ──────────────────────────────────────────────

    /// Manda ler/decifrar/parsear o arquivo escolhido pra thread (PBKDF2 600k e
    /// o keepass levam SEGUNDOS). O `push_items` + `persist` ficam no retorno —
    /// o relatório (importados/pulados) abre numa janela própria.
    fn run_import(&mut self, ctx: &egui::Context) {
        let path = self.import_path.trim().to_string();
        if path.is_empty() {
            self.err = Some(tr("choose the file to import").into());
            return;
        }
        // A senha do arquivo FICA no campo (se o import falhar por caminho
        // errado, o usuário não redigita): vai pra thread uma cópia que se
        // apaga sozinha.
        let password = Zeroizing::new(self.import_password.clone());
        self.start_job(ctx, tr("importing…"), Job::Import { kind: self.import_kind, path, password });
    }

    // ── onda 6: troca de senha mestra ───────────────────────────────────

    fn change_master(&mut self, ctx: &egui::Context) {
        if self.chg_new.is_empty() {
            self.err = Some(tr("the new master password cannot be empty").into());
            return;
        }
        if self.chg_new != self.chg_confirm {
            self.err = Some(tr("the passwords do not match").into());
            return;
        }
        // A senha nova recifra o ARQUIVO: a ordem importa, então nada pode estar pendente quando o job lê o
        // disco (a espera é a mesma do fechamento; esta operação já é bloqueante pelo Argon2id).
        if !self.flush_saves() {
            // O arquivo no disco está atrás da memória: recifrá-lo perderia a edição no trancar que vem depois.
            let detail = self.save_err.clone().unwrap_or_default();
            self.err = Some(format!("{}: {detail}", tr("the master password was not changed: the vault could not be saved")));
            return;
        }
        // A troca reserva a fila de gravação: uma edição feita durante o job não pode mandar um retrato com a
        // chave ANTIGA depois do arquivo recifrado.
        self.write_wait = Some(WriteWait::Rekey);
        // Os campos ficam preenchidos (erro de digitação na senha atual é
        // comum); as cópias vão pra thread sob `Zeroizing`.
        self.start_job(
            ctx,
            tr("changing the master password…"),
            Job::ChangeMaster {
                path: self.path.trim().to_string(),
                old: Zeroizing::new(self.chg_old.clone()),
                new: Zeroizing::new(self.chg_new.clone()),
            },
        );
    }

    // ── onda 6: anexos ──────────────────────────────────────────────────

    /// Lê os arquivos de origem e codifica em base64 — NA THREAD: `fs::read`
    /// de arquivo grande/rede trava. O cap de `MAX_ATTACHMENT_BYTES` é checado
    /// lá antes de ler. O blob do cofre já cifra tudo.
    ///
    /// onda 24 — MULTI-arquivos: no Windows o `pick_files` abre o picker com
    /// multi-seleção; no Linux o campo accepta caminhos separados por `;`.
    /// Como o mecanismo de jobs é UM por vez, o primeiro arquivo abre o job e
    /// o resto espera na fila (`attach_queue`), consumida a cada resultado.
    fn add_attachment_from(&mut self, item_id: &str, ctx: &egui::Context) {
        // Seletor nativo multi-seleção (src/pickers.rs): a resposta chega num frame posterior.
        // Cancelou (paths vazios): fora do Windows cai no campo de caminhos digitados
        // (`;`-separados), o fallback de sempre; no Windows, onde o campo nem existe, só não
        // anexa nada.
        let _ = self.pickers.ask(ctx, pickers::Ask::Files(self.file_dialog()), Self::attach_then(item_id, ctx));
    }

    /// A closure que o seletor de anexos roda num frame posterior: o id do item (ou `FORM_ATTACH`)
    /// e o mapeamento `PathBuf → String` num lugar só — produção e teste usam esta mesma função.
    fn attach_then(item_id: &str, ctx: &egui::Context) -> pickers::Then {
        let item = item_id.to_string();
        let ctx = ctx.clone();
        Box::new(move |app, paths| app.attachments_chosen(&item, paths.into_iter().map(|p| p.display().to_string()).collect(), &ctx))
    }

    /// Sequência comum dos anexos: os caminhos do seletor, ou — vazios — os
    /// digitados no campo. Antes de ler, calcula o tamanho previsto do cofre
    /// (unidade 8): acima do teto, um diálogo de Continuar/Cancelar vem primeiro.
    /// O primeiro arquivo abre o job; o resto espera na fila (`attach_queue`).
    fn attachments_chosen(&mut self, item_id: &str, mut sources: Vec<String>, ctx: &egui::Context) {
        if sources.is_empty() && (item_id == FORM_ATTACH || !HAS_TYPED_ATTACH_PATH) {
            // O formulário não tem campo de caminho, e no Windows também não há (a UI do campo
            // depende de `HAS_TYPED_ATTACH_PATH`): cancelar o seletor só não anexa nada.
            return;
        }
        if sources.is_empty() {
            sources = split_attachment_paths(&self.attach_path);
        }
        if sources.is_empty() {
            // Fora do Windows o campo digitado vazio continua merecendo o aviso: é a única fonte.
            self.err = Some(tr("choose the attachment file").into());
            return;
        }
        // O aviso de tamanho vem DEPOIS da leitura (o cap de 10 MiB por anexo atua primeiro); aqui só zera a
        // confirmação da seleção anterior.
        self.attach_warn_confirmed = false;
        self.begin_attachments(item_id, sources, ctx);
    }

    /// O anexo lido (o cap de 10 MiB já passou): calcula o previsto e, se passar do teto e esta seleção ainda não
    /// foi confirmada, segura o anexo para o modal em vez de guardar/gravar.
    fn on_attachment_read(&mut self, read: AttachmentRead, ctx: &egui::Context) {
        let predicted = self.predicted_size_with(&read);
        if !self.attach_warn_confirmed && size_limit::exceeds_warn_limit(predicted) {
            self.attach_warn = Some(AttachWarning { read, predicted });
            return;
        }
        self.apply_attachment(read);
        self.continua_fila_anexos(ctx);
    }

    /// O tamanho previsto depois deste anexo: o do cofre aberto (guardado ao abrir/salvar) + o dos pendentes do
    /// formulário + o lido — tudo em bytes crus, a fórmula é a do núcleo.
    fn predicted_size_with(&self, read: &AttachmentRead) -> u64 {
        let mut extra: Vec<u64> = Vec::new();
        // Só o formulário tem anexos PENDENTES; num item existente, os anexos dele já estão dentro do arquivo aberto.
        if read.item_id == FORM_ATTACH {
            extra.extend(self.form_attachments.iter().map(|attachment| attachment.size as u64));
        }
        extra.push(read.size as u64);
        size_limit::predicted_vault_bytes(self.vault_bytes, extra)
    }

    /// Começa a leitura dos anexos escolhidos (o primeiro já, o resto na fila).
    fn begin_attachments(&mut self, item_id: &str, mut sources: Vec<String>, ctx: &egui::Context) {
        let primeiro = sources.remove(0);
        self.attach_queue = sources.into_iter().map(|source| (item_id.to_string(), source)).collect();
        self.start_job(ctx, tr("reading file…"), Job::ReadAttachment { item_id: item_id.to_string(), source: primeiro });
    }

    /// Continua a fila de anexos multi-selecionados (um job por vez) — chamada
    /// depois de cada `AttachmentRead` aplicado ou recusado, dentro do frame
    /// em que o resultado chegou.
    fn continua_fila_anexos(&mut self, ctx: &egui::Context) {
        if self.attach_queue.is_empty() {
            return;
        }
        let (item_id, source) = self.attach_queue.remove(0);
        self.start_job(ctx, tr("reading file…"), Job::ReadAttachment { item_id, source });
    }

    /// Decodifica o base64 do anexo e grava no destino escolhido — na thread
    /// (`fs::write` em pasta de rede tem a mesma lentidão da leitura).
    fn save_attachment(&mut self, item_id: &str, attachment_id: &str, ctx: &egui::Context) {
        let Some((name, b64)) = self.raw.as_ref().and_then(|r| vault::attachment_data(r, item_id, attachment_id)) else {
            self.err = Some(tr("attachment not found").into());
            return;
        };
        // Seletor nativo "salvar como" com o nome do anexo (src/pickers.rs);
        // cancelou → cai no campo de destino digitado, o fallback de sempre.
        let ctx2 = ctx.clone();
        let _ = self.pickers.ask(
            ctx,
            pickers::Ask::Save(self.file_dialog().set_file_name(name)),
            Box::new(move |app, paths| {
                let target = paths.first().map(|p| p.display().to_string()).unwrap_or_else(|| app.attach_path.trim().to_string());
                if target.is_empty() {
                    app.err = Some(tr("choose where to save the attachment").into());
                    return;
                }
                app.start_job(&ctx2, tr("working…"), Job::SaveAttachment { target, data_b64: b64 });
            }),
        );
    }

    // ── feedback ────────────────────────────────────────────────────────

    /// "copiado" — o toast mostra `✓ Copiar — <o quê>`.
    fn copied(&mut self, what: &str) {
        let msg = format!("{} — {what}", tr("Copy"));
        self.notice(msg);
    }

    /// Toast do rodapé (3,5 s): um canal só pra todo feedback.
    fn notice(&mut self, msg: String) {
        self.toast = Some((msg, std::time::Instant::now()));
    }

    /// Rodapé: card do job em andamento (spinner + rótulo) e o toast, ambos
    /// centrados embaixo — o desenho do `toast`/`progress_notice` do local-pdf,
    /// com um cartão invertido em relação ao tema.
    fn footer(&mut self, ctx: &egui::Context) {
        let skin = Skin::from_visuals(&ctx.style_of(ctx.theme()).visuals);
        let screen = ctx.viewport_rect();
        // A base é o TOPO do rodapé (a barra da seleção/contagem), não o pé da janela: o toast
        // desenhado em cima do rodapé cobria os botões quando a barra quebrava em duas linhas.
        let mut bottom = self.footer_rect.map_or(screen.bottom() - 18.0, |rodape| rodape.top() - 8.0);
        if let Some(label) = self.job_label {
            let area = egui::Area::new(egui::Id::unique("job-notice"))
                .order(egui::Order::Tooltip)
                .pivot(egui::Align2::CENTER_BOTTOM)
                .fixed_pos(egui::pos2(screen.center().x, bottom))
                .show(ctx, |ui| {
                    egui::Frame::NONE
                        .fill(skin.inverted_fill)
                        .corner_radius(egui::CornerRadius::same(10))
                        .inner_margin(egui::Margin::symmetric(16, 10))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.add(egui::Spinner::new().color(skin.inverted_text));
                                ui.label(egui::RichText::new(label).color(skin.inverted_text));
                            });
                        });
                });
            bottom = area.response.rect.top() - 8.0;
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        let Some((msg, at)) = self.toast.clone() else {
            return;
        };
        if at.elapsed() > TOAST_LIFETIME {
            self.toast = None;
            return;
        }
        let desenhar_toast = |ctx: &egui::Context| {
            egui::Area::new(egui::Id::unique("toast"))
                .order(egui::Order::Tooltip)
                .pivot(egui::Align2::CENTER_BOTTOM)
                .fixed_pos(egui::pos2(screen.center().x, bottom))
                .show(ctx, |ui| {
                    egui::Frame::NONE
                        .fill(skin.inverted_fill)
                        .corner_radius(egui::CornerRadius::same(8))
                        .inner_margin(egui::Margin::symmetric(16, 10))
                        .show(ui, |ui| {
                            // Um toast curto não pode impor largura ao próximo.
                            ui.set_max_width((screen.width() - 64.0).clamp(1.0, 560.0));
                            // O ✓ é o ícone da suíte (o glyph não existe nas fontes embutidas).
                            ui.horizontal(|ui| {
                                ui.add(craft_icons::ui::image(ui, craft_icons::Icon::Check).tint(skin.inverted_text));
                                ui.add(egui::Label::new(egui::RichText::new(msg).color(skin.inverted_text)).wrap());
                            });
                        });
                })
        };
        // O `InnerResponse` da área só interessa ao teste (o retângulo do cartão); no app ele é
        // descartado pelo próprio `show`.
        #[cfg(test)]
        pintura::toast(ctx, desenhar_toast(ctx).response.rect);
        #[cfg(not(test))]
        desenhar_toast(ctx);
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }

    // ── jobs (onda 17) ──────────────────────────────────────────────────

    /// Manda o job pra thread e fica devendo o resultado. Um job por vez: os
    /// gatilhos só chamam isto com `job_label` vazio.
    fn start_job(&mut self, ctx: &egui::Context, label: &'static str, job: Job) {
        let (tx, rx) = std::sync::mpsc::channel();
        // Cada job tem a sua geração: cancelar um diálogo incrementa a atual, e o resultado que chegar depois é
        // descartado (rede fora do ar pode levar minutos).
        self.job_generation = self.job_generation.wrapping_add(1);
        // O `Context` é Send+Sync: a thread chama `request_repaint()` no fim e
        // o resultado aparece sem o usuário mexer no mouse.
        let writing = job.writes_a_file().then(|| self.file_jobs.clone());
        jobs::spawn(job, self.job_generation, tx, ctx.clone(), writing);
        self.job_rx = Some(rx);
        self.job_label = Some(label);
        self.err = None;
        ctx.request_repaint();
    }

    /// Drena o canal no início do frame e aplica o que chegou. O canal é
    /// `take`-ado pra soltar o borrow antes de mexer no estado.
    fn poll_jobs(&mut self, ctx: &egui::Context) {
        let Some(rx) = self.job_rx.take() else {
            return;
        };
        let (results, closed) = jobs::drain(&rx);
        for sent in results {
            // Resultado de uma geração antiga (o usuário cancelou): ignora.
            if sent.generation == self.job_generation {
                self.apply_job(sent.result, ctx);
            }
        }
        if closed {
            // Thread terminou sem resultado (spawn falhou / panic): não deixa o
            // spinner girando pra sempre. Um resultado que já disparou OUTRO job
            // (fila de anexos, junção) deixou um canal novo — aí não há "sem resultado".
            if self.job_rx.is_none() && self.job_label.take().is_some() {
                // A password change that never ran wrote nothing: without this the vault would refuse every change.
                if matches!(self.write_wait, Some(WriteWait::Rekey)) && !self.save_busy_now() {
                    self.write_wait = None;
                }
                self.err = Some(tr("the operation ended without a result").into());
            }
        } else if self.job_rx.is_none() {
            // Um `apply_job` pode ter começado o próximo job: o canal novo é dele, não este.
            self.job_rx = Some(rx);
        }
    }

    /// Aplica o resultado do job — aqui (e só aqui) o estado do app muda.
    /// `ctx` entra pra fila de anexos multi-selecionados poder disparar o
    /// job seguinte no mesmo frame (`start_job` repinta).
    fn apply_job(&mut self, result: JobResult, ctx: &egui::Context) {
        self.job_label = None;
        match result {
            JobResult::Unlocked(Ok(unlocked)) => {
                let Unlocked { path, raw, session, quick, file_bytes, known, base, cleanup } = unlocked;
                self.vault_bytes = file_bytes;
                if quick {
                    self.store_quick_key(&session);
                }
                self.path = path.clone();
                self.adopt(session, raw);
                self.disk_known = Some(known);
                self.disk_base = Some(*base);
                remember_last_path(&self.state_file, &path);
                self.quick_ativa = self.path_has_stored_key();
                // Nothing pending found is news too: a warning learned earlier (the mark went in the meantime) goes.
                match cleanup {
                    Some(opened) => self.queue_rekey_cleanup(path.clone(), opened),
                    None => self.check_rekey_pending(),
                }
            }
            JobResult::Unlocked(Err(e)) => self.err = Some(self.job_error(e)),
            JobResult::Created(Ok(created)) => {
                let Created { path, file, raw, session, quick } = created;
                // Gravação atômica aqui: poucos KB e é ela que decide se o
                // cofre novo é adotado (disco e memória não divergem).
                match create_over(std::path::Path::new(&path), &file) {
                    Ok(()) => {
                        self.vault_bytes = file.len() as u64;
                        if quick {
                            self.store_quick_key(&session);
                        }
                        self.path = path.clone();
                        let base = disk_merge::Base::of(&raw);
                        self.adopt(session, raw);
                        self.disk_known = Some(vault_file::Known::of(&file));
                        self.disk_base = Some(base);
                        remember_last_path(&self.state_file, &path);
                    }
                    Err(e) => self.err = Some(e),
                }
            }
            JobResult::Created(Err(e)) => self.err = Some(self.job_error(e)),
            JobResult::MasterChanged(Ok(renewed)) => {
                // Trancou com a troca em curso: nada é gravado (o disco continua com a senha antiga).
                if !matches!(self.write_wait, Some(WriteWait::Rekey)) {
                    return;
                }
                let Renewed { path, file } = renewed;
                // A gravação do arquivo recifrado vai para a thread do save (cofre grande) e o `lock()` espera
                // o resultado: só tranca quando o arquivo novo está no disco.
                let write = save::Write { body: save::Body::Rekeyed(file), targets: vec![PathBuf::from(path)], verify: false, guard: None };
                self.enqueue_special(write, WriteWait::Rekey);
            }
            JobResult::MasterChanged(Err(e)) => {
                // A fila volta a aceitar saves: o cofre continua com a senha antiga.
                self.write_wait = None;
                self.err = Some(self.job_error(e));
            }
            JobResult::Imported(Ok(imported)) => {
                let Some(mut next) = self.raw.clone() else {
                    return;
                };
                let count = imported.items.len();
                vault::push_items(&mut next, imported.items);
                if self.persist(next) {
                    self.import_report = Some((count, imported.skipped));
                    self.import_open = false;
                    self.import_path.clear();
                    self.import_password.clear();
                }
            }
            JobResult::Imported(Err(e)) => self.err = Some(self.job_error(e)),
            JobResult::AttachmentRead(Ok(read)) => self.on_attachment_read(read, ctx),
            JobResult::AttachmentRead(Err(e)) => {
                self.err = Some(self.job_error(e));
                // Um arquivo ruim não para a fila — os próximos seguem.
                self.continua_fila_anexos(ctx);
            }
            JobResult::AttachmentSaved(Ok(target)) => {
                self.err = None;
                let msg = format!("{}: {target}", tr("Save"));
                self.notice(msg);
            }
            JobResult::AttachmentSaved(Err(e)) => self.err = Some(self.job_error(e)),
            JobResult::Exported(Ok(target)) => {
                self.err = None;
                let msg = format!("{}: {target}", tr("exported"));
                self.notice(msg);
            }
            JobResult::Exported(Err(e)) => self.err = Some(self.job_error(e)),
            JobResult::VaultExported(Ok(target)) => {
                self.err = None;
                let msg = format!("{}: {target}", tr("new vault saved"));
                self.notice(msg);
            }
            JobResult::VaultExported(Err(e)) => self.err = Some(self.job_error(e)),
            JobResult::MergeOtherOpened(Ok(opened)) => {
                if self.raw.is_none() {
                    return;
                }
                self.start_merge(ctx, &opened.path, opened.raw);
            }
            // A chave da sessão não serviu e a senha digitada também não: o diálogo continua com o motivo.
            JobResult::MergeOtherOpened(Err(JobError::WrongPassword)) => {
                if self.raw.is_none() {
                    return;
                }
                drop(Zeroizing::new(std::mem::take(&mut self.merge_password)));
                self.merge_error = Some(tr("wrong password or corrupted/tampered file").to_string());
                self.merge_open = true;
            }
            JobResult::MergeOtherOpened(Err(e)) => self.err = Some(self.job_error(e)),
            JobResult::MergeOtherReady(Ok(ready)) => {
                // O cofre pode ter trancado enquanto a junção rodava: aí o plano não vale mais.
                if self.raw.is_none() {
                    return;
                }
                self.err = None;
                self.merge_plan =
                    Some(MergePlan { other_path: ready.path, merged: ready.merged, summary: ready.summary, version: self.merge_started_version });
            }
            JobResult::MergeOtherReady(Err(e)) => self.err = Some(self.job_error(e)),
        }
    }

    fn apply_attachment(&mut self, read: AttachmentRead) {
        if read.item_id == FORM_ATTACH {
            self.form_attachments.push(read);
            return;
        }
        let AttachmentRead { item_id, name, mime, size, data_b64 } = read;
        let Some(mut next) = self.raw.clone() else {
            return;
        };
        if vault::add_attachment(&mut next, &item_id, &name, mime, &data_b64) {
            if self.persist(next) {
                let msg = format!("{name} — {}", human_size(size));
                self.notice(msg);
            }
        } else {
            self.err = Some(tr("could not attach to the item").into());
        }
    }

    /// Erro de job → texto pro `self.err` (o que é traduzível volta como
    /// variante porque a thread não conhece o idioma).
    fn job_error(&self, e: JobError) -> String {
        match e {
            JobError::Msg(msg) => msg,
            JobError::WrongPassword => tr("wrong password or corrupted/tampered file").to_string(),
            JobError::AttachmentTooBig { name } => {
                format!("{name}: {}", tr("attachment too large (max 10 MiB — the whole vault is rewritten on every save)"))
            }
            JobError::VaultExport(error) => export_vault_error_text(&error),
            JobError::OtherNotVault => tr("the other vault is not a .tkeys vault").to_string(),
            JobError::CouldNotReadOther => tr("could not read the other vault").to_string(),
            JobError::OtherUnsupportedVersion => tr("the other vault uses a newer format version").to_string(),
            JobError::OtherInvalid => tr("the other vault is not a valid vault").to_string(),
            JobError::MergeOther(error) => merge_other_error_text(&error),
        }
    }
}

/// Linha da lista (owned antes do UI: nenhum borrow de `self.items` nas
/// closures) — com a ordenação de renderização aplicada em cima.
struct Row {
    id: String,
    name: String,
    kind: vault::ItemKind,
    /// Resumo da linha por tipo (usuário, bandeira e final, nome da pessoa, começo da nota).
    summary: Option<String>,
    username: Option<String>,
    totp: Option<String>,
    favorite: bool,
}

impl KeysApp {
    // ── onda 23: diálogos ───────────────────────────────────────────────

    /// Form de adição/edição por tipo: campos do tipo, notas, pasta, anexos e campos personalizados. O tipo
    /// do item novo vem do seletor do "+" (crachá fixo). Na edição de um item de tipo conhecido ele vira um
    /// seletor — os campos mostrados continuam os do item e a conversão acontece ao salvar; com `kind`
    /// desconhecido no arquivo, crachá fixo como antes.
    fn form_modal(&mut self, ctx: &egui::Context) {
        if !self.form_open {
            return;
        }
        // Colagem de otpauth:// aplicada FORA do TextEdit (trocar o buffer dentro do `changed` do
        // campo quebra o cursor — o paste seguinte entraria no meio da chave).
        if let Some(raw) = self.totp_pending.take()
            && let otpauth::ParseResult::Ok(p) = otpauth::parse(&raw)
        {
            self.apply_parsed_totp(p);
        }
        let kind = self.form_kind;
        let title = if self.form_edit_id.is_some() { tr("Edit") } else { tr("Add") };
        let mut cancel = false;
        let mut add_file = false;
        let mut ask_qr_file = false;
        let mut paste_qr_image = false;
        let mut add_field = false;
        let mut add_doc: Option<String> = None;
        let mut remove_field: Option<usize> = None;
        let mut copy_value: Option<(String, String)> = None;
        let resp = egui::Modal::new(egui::Id::unique("form")).frame(modal_frame(ctx)).show(ctx, |ui| {
            begin_dialog(ui);
            // Topo do conteúdo do modal: a altura da rolagem é o que sobra da janela depois do que
            // fica fixo em volta (medido daqui até o começo do miolo e do rodapé fixo abaixo).
            let topo_conteudo = ui.cursor().top();
            // O modal é centrado no tamanho do quadro ANTERIOR e o `ScrollArea` mede a altura
            // disponível nesse mesmo retângulo. Declarar aqui o espaço que resta até o fim da janela
            // melhora o deslize de abertura (o miolo não fica encolhido pelo retângulo do quadro
            // anterior), mas não o elimina: num formulário alto a altura ainda sai menor, limitada
            // pelo topo do quadro anterior, e assenta nos quadros seguintes.
            ui.set_max_height(ui.ctx().content_rect().bottom() - topo_conteudo);
            dialog_width(ui, 400.0);
            ui.heading(title);
            ui.add_space(4.0);
            match self.form_target_kind {
                // Item existente de tipo conhecido: o tipo pode ser trocado. Trocar aqui só marca o alvo —
                // a conversão (regra do núcleo) acontece no Salvar, junto com as edições, numa gravação só.
                Some(target) => {
                    let mut type_changed = false;
                    ui.horizontal(|ui| {
                        let label = ui.label(tr("Type"));
                        egui::ComboBox::from_id_salt("form-tipo")
                            .width(220.0)
                            .selected_text(format!("{} {}", kind_icon(target), kind_label(target)))
                            .show_ui(ui, |ui| {
                                for option in [vault::ItemKind::Login, vault::ItemKind::Note, vault::ItemKind::Card, vault::ItemKind::Identity] {
                                    type_changed |= ui
                                        .selectable_value(
                                            &mut self.form_target_kind,
                                            Some(option),
                                            format!("{} {}", kind_icon(option), kind_label(option)),
                                        )
                                        .changed();
                                }
                            })
                            .response
                            .labelled_by(label.id);
                    });
                    // A mensagem da última gravação recusada é do tipo que a pessoa tinha escolhido: trocar de tipo
                    // a torna obsoleta (ela some junto).
                    if type_changed {
                        self.form_err = None;
                    }
                }
                // Item novo (o tipo veio do "+") ou `kind` desconhecido no arquivo: crachá fixo, como antes.
                None => {
                    ui.label(
                        egui::RichText::new(format!("{} {}", kind_icon(kind), tr_fmt("Type: {kind}", &[("kind", kind_label(kind))]))).small().weak(),
                    );
                }
            }
            ui.add_space(8.0);
            let alvo = self.form_target_kind;
            // Os avisos da troca de tipo ficam FIXOS acima da rolagem (revisão 2 do 030, item B): dentro
            // da rolagem eles sumiam num formulário alto e a pessoa salvava sem reler. Corpo normal (o
            // `.small()` do print do 027 não era legível). Nada some em silêncio: os campos que o tipo
            // novo não tem viram campos personalizados.
            if let Some(target) = alvo
                && target != kind
            {
                let skin = Skin::of(ui);
                ui.label(
                    egui::RichText::new(tr(
                        "Fields that do not exist in the new type become custom fields when you save; hidden fields stay hidden. The fields of the new type only appear after you save and reopen the item.",
                    ))
                    .color(skin.warn),
                );
                // O TOTP não dá para "levar" como campo oculto e continuar gerando código: o item deixa de
                // gerar. Só avisa quando é o caso do item aberto (mesmo corpo do aviso acima).
                if kind == vault::ItemKind::Login && target != vault::ItemKind::Login && !self.add_totp.trim().is_empty() {
                    ui.label(
                        egui::RichText::new(tr("The TOTP secret becomes a hidden field, and this item stops generating codes."))
                            .color(skin.warn),
                    );
                }
                ui.add_space(6.0);
            }
            // O miolo rola só o que sobra na janela: o que já foi desenhado fixo acima (cabeçalho,
            // linha do tipo e avisos da troca), a moldura do modal, o rodapé fixo (erro + botões) e um
            // respiro para não encostar nas bordas. Antes era um "180" chutado: com o erro/avisos ele
            // estourava a janela (o rodapé saía por baixo) e, sem eles, o chute deixava o último
            // botão do miolo cortado na dobra (1000×720).
            let altura_acima = ui.cursor().top() - topo_conteudo;
            // A linha de erro (quando há) mora fixa abaixo do miolo: o espaço dela é medido no mesmo
            // estilo e na mesma largura em que é desenhada, senão um erro comprido empurra o rodapé
            // para fora da janela.
            let altura_erro = if let Some(error) = &self.form_err {
                let texto = format!("{}: {error}", tr("Error"));
                let font = egui::TextStyle::Body.resolve(ui.style());
                let galley = ui.painter().layout(texto, font, Skin::of(ui).danger, ui.available_width());
                6.0 + galley.size().y + 2.0
            } else {
                0.0
            };
            let teto_miolo =
                (ui.ctx().content_rect().height() - MODAL_VERTICAL_MARGIN - WINDOW_MARGIN - altura_acima - FORM_FOOTER_HEIGHT - altura_erro)
                    .max(120.0);
            // O teclado do miolo só age quando o formulário é o diálogo do topo e nada está por cima:
            // o popup de um combo (Type/Folder) e a paleta (Ctrl+K) são
            // `Area`s que não entram no `top_modal_layer` (a oferta do atualizador é um modal e entra). Para os popups, `Popup::is_any_open` lê a
            // MEMÓRIA (do quadro anterior), e não o `ctx.any_popup_open()` que o teclado da lista usa
            // em `selection_ui.rs`: lá ele roda depois dos popups do passe; aqui, antes de eles serem
            // desenhados.
            let no_topo =
                ctx.memory(|mem| mem.top_modal_layer()) == Some(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("form")));
            let teclado_do_miolo = no_topo && !egui::Popup::is_any_open(ctx) && !self.palette.is_open();
            // Salt novo por abertura: o estado da rolagem persistia por id e o Edit de OUTRO item
            // reabria na rolagem do formulário anterior (D04 do teste independente).
            // `animated(false)`: o novo offset é aplicado direto no fim do passe (e pintado no quadro
            // seguinte), sem interpolar até 0,3 s — uma tecla, um passo fixo. A roda continua com a
            // física do egui.
            let miolo =
                egui::ScrollArea::vertical().id_salt(format!("form-miolo-{}", self.form_scroll_seq)).animated(false).max_height(teto_miolo);
            let desenhar_miolo = |ui: &mut egui::Ui| {
                // Teclado do miolo. PageUp/PageDown rolam sempre — o `TextEdit` não usa essas teclas.
                // Com um campo de texto focado, Home/End e as setas ficam com ele: movem o cursor
                // (num campo de várias linhas, Home/End vão ao começo/fim da LINHA, não do texto; as
                // setas andam no texto). Home/End rolam quando o foco não é de texto; as setas, só
                // sem foco nenhum, porque com um botão focado o egui as usa para navegar entre
                // widgets. Só sem modificador (Ctrl+End, Shift+Home etc. não são rolagem daqui).
                let texto_focado = ui.ctx().text_edit_focused();
                let sem_foco = ui.memory(|mem| mem.focused()).is_none();
                let (page_down, page_up, home, end, seta_baixo, seta_cima) = ui.input(|i| {
                    let rola = teclado_do_miolo && i.modifiers.is_none();
                    (
                        rola && i.key_pressed(egui::Key::PageDown),
                        rola && i.key_pressed(egui::Key::PageUp),
                        rola && i.key_pressed(egui::Key::Home),
                        rola && i.key_pressed(egui::Key::End),
                        rola && i.key_pressed(egui::Key::ArrowDown),
                        rola && i.key_pressed(egui::Key::ArrowUp),
                    )
                });
                let passo_pagina = teto_miolo * 0.9;
                let passo_linha = ui.spacing().interact_size.y + 8.0;
                let mut delta = 0.0;
                if page_down {
                    delta -= passo_pagina;
                }
                if page_up {
                    delta += passo_pagina;
                }
                if !texto_focado && sem_foco {
                    if seta_baixo {
                        delta -= passo_linha;
                    }
                    if seta_cima {
                        delta += passo_linha;
                    }
                }
                if delta != 0.0 {
                    // Sem animação: uma tecla = um passo, e o deslocamento é o mesmo no app e no teste.
                    ui.scroll_with_delta_animation(egui::vec2(0.0, delta), egui::style::ScrollAnimation::none());
                }
                if !texto_focado && home {
                    // O cursor está no começo do miolo: alinhar o topo = voltar ao topo.
                    ui.scroll_to_cursor(Some(egui::Align::TOP));
                }
                // Os campos encolhem com o diálogo (a coluna dos rótulos fica com ~110).
                let field = (ui.available_width() - 110.0).clamp(140.0, 280.0);
                egui::Grid::new("form-grid").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
                    let label = ui.label(tr("Title"));
                    ui.add(line(&mut self.add_name).desired_width(field)).labelled_by(label.id);
                    ui.end_row();

                    match kind {
                        vault::ItemKind::Login => {
                            let label = ui.label(tr("Username"));
                            ui.add(line(&mut self.add_user).desired_width(field)).labelled_by(label.id);
                            ui.end_row();

                            let label = ui.label(tr("Password"));
                            ui.horizontal(|ui| {
                                ui.add(line(&mut self.add_pass).password(!self.reveal_form).desired_width(field - 28.0)).labelled_by(label.id);
                                // 👁 reveal: o campo volta a ocultar ao fechar.
                                if ghost(ui, if self.reveal_form { "🙈" } else { "👁" }).on_hover_text(tr("Show/hide")).clicked() {
                                    self.reveal_form = !self.reveal_form;
                                }
                            });
                            ui.end_row();

                            let label = ui.label(tr("URL"));
                            ui.add(line(&mut self.add_url).hint_text("https://…").desired_width(field)).labelled_by(label.id);
                            ui.end_row();

                            let label = ui.label(tr("TOTP"));
                            ui.vertical(|ui| {
                                // A chave base32 é segredo de longo prazo: o campo nasce mascarado.
                                ui.horizontal(|ui| {
                                    let edit = ui
                                        .add(
                                            line(&mut self.add_totp)
                                                .hint_text(tr("base32 (optional)"))
                                                .password(!self.reveal_totp)
                                                .desired_width(field - 28.0),
                                        )
                                        .labelled_by(label.id);
                                    if ghost(ui, if self.reveal_totp { "🙈" } else { "👁" }).on_hover_text(tr("Show/hide")).clicked() {
                                        self.reveal_totp = !self.reveal_totp;
                                    }
                                    // Colar um otpauth:// aplica no próximo quadro (fora do widget):
                                    // grava só a chave e preenche nome e usuário VAZIOS (nunca
                                    // sobrescreve) — o applyTotp do Android. O link vale de qualquer
                                    // posição do campo: colar sobre uma chave antiga troca a chave.
                                    if edit.changed() {
                                        self.totp_warn = None;
                                        self.totp_pending = None;
                                        if let Some(link) = otpauth_tail(&self.add_totp) {
                                            self.totp_pending = Some(link.to_string());
                                        }
                                    }
                                });
                                // Abaixo do campo: o motivo do erro, ou o código atual com contagem.
                                let texto = self.add_totp.trim().to_string();
                                if !texto.is_empty() {
                                    match otpauth::parse(&texto) {
                                        otpauth::ParseResult::Ok(p) => {
                                            if let Ok(code) = totp::now(&p.secret) {
                                                let (a, b) = code.code.split_at(3);
                                                let preview = tr_fmt("current code: {code}", &[("code", &format!("{a} {b}"))]);
                                                ui.label(
                                                    egui::RichText::new(format!("{} · {}{}", preview, code.seconds_remaining, tr("s")))
                                                        .monospace()
                                                        .strong(),
                                                );
                                                // A contagem precisa de quadros para andar.
                                                ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
                                            }
                                            if let Some(warn) = &self.totp_warn {
                                                ui.label(egui::RichText::new(warn).small().color(Skin::of(ui).warn));
                                            }
                                        }
                                        otpauth::ParseResult::Invalid(reason) => {
                                            if let Some(msg) = totp_error_text(reason) {
                                                ui.label(egui::RichText::new(msg).small().color(Skin::of(ui).danger));
                                            }
                                        }
                                    }
                                }
                                // QR: de um arquivo escolhido ou da imagem na área de transferência.
                                ui.horizontal_wrapped(|ui| {
                                    if ghost(ui, tr("Read QR from image…")).clicked() {
                                        ask_qr_file = true;
                                    }
                                    if ghost(ui, tr("Paste image")).clicked() {
                                        paste_qr_image = true;
                                    }
                                });
                            });
                            ui.end_row();
                        }
                        vault::ItemKind::Card => {
                            let label = ui.label(tr("Cardholder"));
                            ui.add(line(&mut self.add_cardholder).desired_width(field)).labelled_by(label.id);
                            ui.end_row();

                            // Bandeira: a detecção pelo número só preenche campo vazio ou preenchido
                            // por ela mesma; digitada pela pessoa, fica.
                            let label = ui.label(tr("Brand"));
                            let edit = ui
                                .add(line(&mut self.add_brand).hint_text(tr("Detected from the number; type to change it.")).desired_width(field))
                                .labelled_by(label.id);
                            if edit.changed() {
                                self.brand_auto = self.add_brand.trim().is_empty();
                            }
                            ui.end_row();

                            // Número: o campo mostra blocos de 4 (Amex 4-6-5) — só exibição, o cofre
                            // guarda só os dígitos (o core normaliza na gravação). O aviso de Luhn
                            // aparece com 13+ dígitos e NÃO bloqueia o salvar.
                            let label = ui.label(tr("Number"));
                            ui.vertical(|ui| {
                                let edit = ui.add(line(&mut self.add_number).desired_width(field)).labelled_by(label.id);
                                if edit.changed() {
                                    let cru = self.add_number.chars().count();
                                    self.add_number = card::group(&self.add_number);
                                    cursor_do_fim(ui.ctx(), edit.id, cru, self.add_number.chars().count());
                                    if self.brand_auto || self.add_brand.trim().is_empty() {
                                        self.add_brand = card::brand_of(&self.add_number).map_or_else(String::new, |b| b.label().to_string());
                                        self.brand_auto = true;
                                    }
                                }
                                if card::luhn_warning(&self.add_number) {
                                    ui.label(
                                        egui::RichText::new(tr("This number fails the card check (Luhn). Check for a typo; you can still save."))
                                            .small()
                                            .color(Skin::of(ui).warn),
                                    );
                                }
                            });
                            ui.end_row();

                            let label = ui.label(tr("Expiry (MM/YY)"));
                            let edit = ui.add(line(&mut self.add_exp).desired_width(field)).labelled_by(label.id);
                            if edit.changed() {
                                let cru = self.add_exp.chars().count();
                                self.add_exp = card::expiry(&self.add_exp);
                                cursor_do_fim(ui.ctx(), edit.id, cru, self.add_exp.chars().count());
                            }
                            ui.end_row();

                            // CVV oculto, como a senha (👈 revela; o campo volta a ocultar ao fechar).
                            let label = ui.label(tr("Security code"));
                            ui.horizontal(|ui| {
                                let edit =
                                    ui.add(line(&mut self.add_code).password(!self.reveal_code).desired_width(field - 28.0)).labelled_by(label.id);
                                if edit.changed() {
                                    self.add_code = card::cvv(&self.add_code);
                                }
                                if ghost(ui, if self.reveal_code { "🙈" } else { "👁" }).on_hover_text(tr("Show/hide")).clicked() {
                                    self.reveal_code = !self.reveal_code;
                                }
                            });
                            ui.end_row();
                        }
                        vault::ItemKind::Identity => {
                            let label = ui.label(tr("First name"));
                            ui.add(line(&mut self.add_first).desired_width(field)).labelled_by(label.id);
                            ui.end_row();

                            let label = ui.label(tr("Last name"));
                            ui.add(line(&mut self.add_last).desired_width(field)).labelled_by(label.id);
                            ui.end_row();

                            let label = ui.label(tr("E-mail"));
                            ui.add(line(&mut self.add_email).desired_width(field)).labelled_by(label.id);
                            ui.end_row();

                            let label = ui.label(tr("Phone"));
                            ui.add(line(&mut self.add_phone).desired_width(field)).labelled_by(label.id);
                            ui.end_row();

                            let label = ui.label(tr("Address"));
                            ui.add(block(&mut self.add_address).desired_width(field).desired_rows(2)).labelled_by(label.id);
                            ui.end_row();
                        }
                        vault::ItemKind::Note => {}
                    }

                    // Nota: o texto É o item (label e altura próprios); nos outros tipos é complemento.
                    let notes_label = if kind == vault::ItemKind::Note { tr("Note") } else { tr("Notes") };
                    let notes_rows = if kind == vault::ItemKind::Note { 6 } else { 3 };
                    let label = ui.label(notes_label);
                    ui.add(block(&mut self.add_notes).desired_width(field).desired_rows(notes_rows)).labelled_by(label.id);
                    ui.end_row();

                    // onda 24 — pasta do item: "Sem pasta" + existentes.
                    // Pastas owned antes da closure (nenhum borrow de raw).
                    let label = ui.label(tr("Folder"));
                    let pastas = self.raw.as_ref().map(vault::folders).unwrap_or_default();
                    let pasta_sel = pastas
                        .iter()
                        .find(|p| Some(&p.id) == self.add_folder_id.as_ref())
                        .map(|p| p.name.clone())
                        .unwrap_or_else(|| tr("No folder").to_string());
                    egui::ComboBox::from_id_salt("form-pasta")
                        .width(field)
                        .selected_text(pasta_sel)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut self.add_folder_id, None, tr("No folder"));
                            for p in &pastas {
                                ui.selectable_value(&mut self.add_folder_id, Some(p.id.clone()), &p.name);
                            }
                        })
                        .response
                        .labelled_by(label.id);
                    ui.end_row();

                    // Anexos já na criação: os arquivos ficam na lista e entram no item ao salvar.
                    ui.label(tr("Attachments"));
                    ui.vertical(|ui| {
                        let mut remove = None;
                        for (i, a) in self.form_attachments.iter().enumerate() {
                            ui.horizontal(|ui| {
                                ui.label(format!("{} — {}", a.name, human_size(a.size)));
                                if craft_icons::ui::button(ui, Icon::Delete, tr("Delete attachment")).clicked() {
                                    remove = Some(i);
                                }
                            });
                        }
                        if let Some(i) = remove {
                            self.form_attachments.remove(i);
                        }
                        if pill(ui, tr("Add attachment"), false).clicked() {
                            add_file = true;
                        }
                    });
                    ui.end_row();
                });
                // Atalhos de documento da identidade (abaixo dos campos fixos): cada um cria um campo
                // personalizado com o nome já posto e o valor livre; "Documento (outro)" deixa o nome
                // vazio para a pessoa escrever (os chips do `DocumentShortcuts` do Android).
                if kind == vault::ItemKind::Identity {
                    ui.add_space(8.0);
                    ui.label(egui::RichText::new(tr("Add a document")).small().weak());
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        for nome in [tr("CPF"), tr("RG"), tr("CNH"), tr("Date of birth"), tr("Passport")] {
                            if ghost(ui, nome).clicked() {
                                add_doc = Some(nome.to_string());
                            }
                        }
                        if ghost(ui, tr("Document (other)")).clicked() {
                            add_doc = Some(String::new());
                        }
                    });
                }
                // Força ao vivo (zxcvbn) — só no login (o único tipo com senha). A linha da barra é
                // reservada MESMO sem senha: se ela entrasse só ao digitar, o miolo ficaria mais alto
                // e o diálogo cresceria (e subiria, recentralizado) na primeira letra. Sem senha a
                // linha fica vazia, com a mesma altura da barra (`interact_size.y`).
                if kind == vault::ItemKind::Login {
                    ui.add_space(8.0);
                    if self.add_pass.is_empty() {
                        ui.allocate_space(egui::vec2(ui.available_width(), ui.spacing().interact_size.y));
                    } else {
                        let strength = generator::password_strength(&self.add_pass, &[self.add_name.as_str()]);
                        // O rótulo FORA da barra (o texto dentro cortava no print do 027): barra à
                        // esquerda, palavra ao lado em corpo normal.
                        ui.horizontal(|ui| {
                            // O rótulo medido no estilo em que é DESENHADO (corpo, com a palavra
                            // traduzida — revisão 2, item F): medir "excellent" fixo no estilo de
                            // botão deixava barra larga demais (ou estreita demais) nos outros idiomas.
                            let largura_rotulo = text_width(ui, strength_label(strength.score), egui::TextStyle::Body) + 10.0;
                            ui.add(
                                egui::ProgressBar::new((f32::from(strength.score) + 1.0) / 5.0)
                                    .desired_width((ui.available_width() - largura_rotulo).max(120.0))
                                    .fill(strength_color(strength.score)),
                            )
                            .on_hover_text(tr_fmt("zxcvbn: 10^{guesses} guesses", &[("guesses", &format!("{:.1}", strength.guesses_log10))]));
                            ui.label(egui::RichText::new(strength_label(strength.score)).strong());
                        });
                    }
                }

                // ── campos personalizados (todos os tipos) ─────────────────────
                ui.add_space(8.0);
                ui.separator();
                ui.add_space(6.0);
                ui.label(egui::RichText::new(tr("Custom fields")).small().weak());
                ui.add_space(4.0);
                let skin = Skin::of(ui);
                for (i, f) in self.form_custom.iter_mut().enumerate() {
                    egui::Frame::NONE
                        .fill(skin.field)
                        .stroke(egui::Stroke::new(1.0_f32, skin.border))
                        .corner_radius(egui::CornerRadius::same(6))
                        .inner_margin(egui::Margin::symmetric(10, 8))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            let label = ui.label(tr("Name"));
                            ui.add(line(&mut f.name).desired_width(field)).labelled_by(label.id);
                            ui.add_space(4.0);
                            let label = ui.label(tr("Value"));
                            ui.horizontal(|ui| {
                                // Oculto: o valor sai mascarado, com 👁 para revelar e cópia direta.
                                // CPF (campo com esse nome): formata 000.000.000-00 ao digitar — outro
                                // formato colado fica como veio (`cpf::format` devolve o cru).
                                let edit = ui
                                    .add(line(&mut f.value).password(f.hidden && !f.revealed).desired_width(if f.hidden {
                                        field - 84.0
                                    } else {
                                        field
                                    }))
                                    .labelled_by(label.id);
                                if edit.changed() && !f.hidden && cpf::is_cpf_field(&f.name) {
                                    let cru = f.value.chars().count();
                                    f.value = cpf::format(&f.value);
                                    cursor_do_fim(ui.ctx(), edit.id, cru, f.value.chars().count());
                                }
                                if f.hidden {
                                    if ghost(ui, if f.revealed { "🙈" } else { "👁" }).on_hover_text(tr("Show/hide")).clicked() {
                                        f.revealed = !f.revealed;
                                    }
                                    if ghost(ui, tr("Copy")).on_hover_text(tr("Copy")).clicked() {
                                        copy_value = Some((f.name.clone(), f.value.clone()));
                                    }
                                }
                            });
                            if !f.hidden && cpf::is_cpf_field(&f.name) && cpf::warning(&f.value) {
                                ui.label(
                                    egui::RichText::new(tr("The CPF check digits don't match. Check for a typo; you can still save."))
                                        .small()
                                        .color(Skin::of(ui).warn),
                                );
                            }
                            ui.add_space(2.0);
                            ui.horizontal(|ui| {
                                ui.checkbox(&mut f.hidden, tr("Hidden"));
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if craft_icons::ui::button(ui, Icon::Delete, tr("Remove field")).clicked() {
                                        remove_field = Some(i);
                                    }
                                });
                            });
                        });
                    ui.add_space(6.0);
                }
                if pill(ui, tr("Add field"), false).clicked() {
                    add_field = true;
                }
                // Folga no fim do miolo: o anel de foco do último botão (2 pt para fora + a espessura
                // do traço) não pode encostar na borda inferior da rolagem quando ela chega ao fim.
                ui.add_space(4.0);
                if !texto_focado && end {
                    // O cursor está no fim do miolo: alinhar embaixo = rolar até o fim.
                    ui.scroll_to_cursor(Some(egui::Align::BOTTOM));
                }
                // Foco que chega pelo teclado (Tab/Shift+Tab) a um widget do miolo fora do recorte:
                // centraliza. As condições dizem o que precisa ser verdade, não "se é do miolo":
                // - a camada do widget focado tem de ser a do `ui` do miolo (um item do popup de um
                //   combo, por exemplo, foca em outra camada — não pode mexer no formulário atrás);
                // - `interact_rect != rect` significa "recortado por alguma rolagem" (o rodapé fixo
                //   não é recortado, e não pode ser centralizado);
                // - e só quando ele está fora da área visível (4 pt de folga) — campos já à vista não
                //   dão salto. O clique não conta.
                if !ui.input(|i| i.pointer.any_down())
                    && let Some(id) = ui.memory(|mem| mem.focused())
                    && let Some(foco) = ui.ctx().read_response(id)
                    && foco.gained_focus()
                    && foco.layer_id == ui.layer_id()
                    && foco.interact_rect != foco.rect
                    && !ui.clip_rect().expand(4.0).contains_rect(foco.rect)
                {
                    foco.scroll_to_me_animation(Some(egui::Align::Center), egui::style::ScrollAnimation::none());
                }
            };
            // O `ScrollAreaOutput` só interessa ao teste (para saber o viewport); no app ele é
            // descartado pelo próprio `show`.
            #[cfg(test)]
            let saida = miolo.show(ui, desenhar_miolo);
            #[cfg(not(test))]
            miolo.show(ui, desenhar_miolo);
            #[cfg(test)]
            pintura::viewport(
                ui.ctx(),
                // `inner_rect` é o retângulo antes do encolhimento. No eixo vertical o visível é o
                // mínimo com o conteúdo (`auto_shrink`); no horizontal, sem rolagem habilitada, a
                // área segue o conteúdo.
                egui::Rect::from_min_size(saida.inner_rect.min, egui::vec2(saida.content_size.x, saida.inner_rect.height().min(saida.content_size.y))),
            );
            // A conversão recusada aparece aqui, no próprio modal — a linha de erro da tela de trás fica
            // coberta enquanto o formulário está aberto.
            if let Some(error) = &self.form_err {
                ui.add_space(6.0);
                ui.label(egui::RichText::new(format!("{}: {error}", tr("Error"))).color(Skin::of(ui).danger));
            }
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                // Atalho pro gerador (abre por cima deste modal) — só no login, que tem senha.
                if kind == vault::ItemKind::Login && pill(ui, tr("Generate"), false).clicked() {
                    self.gen_open = true;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let can_save = !self.add_name.trim().is_empty();
                    let saved = ui.add_enabled_ui(can_save, |ui| pill(ui, tr("Save"), true)).inner.clicked();
                    if saved {
                        self.save_form();
                    }
                    if pill(ui, tr("Cancel"), false).clicked() {
                        cancel = true;
                    }
                });
            });
        });
        if add_file {
            self.add_attachment_from(FORM_ATTACH, ctx);
        }
        if ask_qr_file {
            self.add_totp_from_file(ctx);
        }
        if paste_qr_image {
            self.paste_totp_image();
        }
        if let Some(i) = remove_field {
            self.form_custom.remove(i);
        }
        if add_field {
            self.form_custom.push(FormCustomField { id: String::new(), name: String::new(), value: String::new(), hidden: false, revealed: false });
        }
        if let Some(nome) = add_doc {
            self.form_custom.push(FormCustomField { id: String::new(), name: nome, value: String::new(), hidden: false, revealed: false });
        }
        if let Some((nome, valor)) = copy_value
            && clipboard::copy_secret(valor, &self.clearing).is_ok()
        {
            self.copied(&nome);
        }
        if cancel || self.modal_should_close(ctx, &resp) {
            self.close_form();
        }
    }

    /// Seletor de tipo do "+": Login, Cartão, Identidade, Nota e Item livre (uma nota que abre com um
    /// campo personalizado vazio). O formulário abre já com o tipo escolhido.
    fn new_kind_modal(&mut self, ctx: &egui::Context) {
        if !self.new_kind_open {
            return;
        }
        let mut pick: Option<NewKind> = None;
        let resp = egui::Modal::new(egui::Id::unique("novo-tipo")).frame(modal_frame(ctx)).show(ctx, |ui| {
            begin_dialog(ui);
            dialog_width(ui, 300.0);
            ui.heading(tr("New item"));
            ui.add_space(10.0);
            for pick_kind in [NewKind::Login, NewKind::Card, NewKind::Identity, NewKind::Note, NewKind::FreeItem] {
                if ui.button(format!("{}  {}", pick_kind.icon(), pick_kind.label())).clicked() {
                    pick = Some(pick_kind);
                }
                ui.add_space(2.0);
            }
        });
        if let Some(pick) = pick {
            self.new_kind_open = false;
            self.open_add_form(pick);
        } else if self.modal_should_close(ctx, &resp) {
            self.new_kind_open = false;
        }
    }

    /// "Novo cofre" por cima de um arquivo que já existe: só troca depois do Replace.
    fn create_replace_modal(&mut self, ctx: &egui::Context) {
        if !self.create_replace_ask {
            return;
        }
        let mut replace = false;
        let mut cancel = false;
        let resp = egui::Modal::new(egui::Id::unique("create-replace")).frame(modal_frame(ctx)).show(ctx, |ui| {
            begin_dialog(ui);
            dialog_width(ui, 320.0);
            ui.heading(tr("New vault"));
            ui.add_space(8.0);
            ui.label(tr("A vault already exists at this path. Replace it?"));
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if pill_danger(ui, tr("Replace")).clicked() {
                    replace = true;
                }
                if pill(ui, tr("Cancel"), false).clicked() {
                    cancel = true;
                }
            });
        });
        if replace {
            self.start_create(ctx);
        } else if cancel || self.modal_should_close(ctx, &resp) {
            self.create_replace_ask = false;
        }
    }

    /// Confirmação da exclusão (vai pra lixeira, mas não sem querer).
    fn delete_modal(&mut self, ctx: &egui::Context) {
        let Some((id, name)) = self.delete_ask.clone() else {
            return;
        };
        let mut confirm = false;
        let mut cancel = false;
        let resp = egui::Modal::new(egui::Id::unique("delete")).frame(modal_frame(ctx)).show(ctx, |ui| {
            begin_dialog(ui);
            dialog_width(ui, 320.0);
            ui.heading(tr("Delete"));
            ui.add_space(8.0);
            ui.strong(&name);
            ui.label(egui::RichText::new(tr("The item goes to the Trash, where you can restore it.")).weak());
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if pill_danger(ui, tr("Confirm")).clicked() {
                    confirm = true;
                }
                if pill(ui, tr("Cancel"), false).clicked() {
                    cancel = true;
                }
            });
        });
        if confirm {
            self.delete_item(&id);
            self.delete_ask = None;
        } else if cancel || self.modal_should_close(ctx, &resp) {
            self.delete_ask = None;
        }
    }

    /// Importação (KeePass/Bitwarden/CSV) — senha do arquivo com 👁.
    fn import_modal(&mut self, ctx: &egui::Context) {
        if !self.import_open {
            return;
        }
        let busy = self.job_label.is_some();
        let mut cancel = false;
        let mut run = false;
        let resp = egui::Modal::new(egui::Id::unique("import")).frame(modal_frame(ctx)).show(ctx, |ui| {
            begin_dialog(ui);
            dialog_width(ui, 380.0);
            ui.heading(tr("Import"));
            ui.add_space(8.0);
            // Duas linhas: os três rótulos juntos estouram a largura.
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.import_kind, ImportKind::Kdbx, tr("KeePass (.kdbx)"));
                ui.selectable_value(&mut self.import_kind, ImportKind::Bitwarden, tr("Bitwarden (encrypted export)"));
            });
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.import_kind, ImportKind::Csv, tr("CSV (Chrome/Edge/LastPass/1Password)"));
            });
            ui.add_space(10.0);
            let field = (ui.available_width() - 150.0).clamp(120.0, 214.0);
            egui::Grid::new("import-grid").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
                let label = ui.label(tr("File"));
                ui.horizontal(|ui| {
                    ui.add(line(&mut self.import_path).hint_text("C:\\...\\export").desired_width(field)).labelled_by(label.id);
                    if ui.button("…").on_hover_text(tr("Choose file…")).clicked() {
                        // Seletor nativo (src/pickers.rs); resposta num frame posterior.
                        let kind = self.import_kind;
                        let dialog = match kind {
                            ImportKind::Kdbx => self.file_dialog().add_filter("KeePass (.kdbx)", &["kdbx"]),
                            ImportKind::Bitwarden => self.file_dialog().add_filter("Bitwarden (.json)", &["json"]),
                            ImportKind::Csv => self.file_dialog().add_filter("CSV (.csv)", &["csv"]),
                        };
                        let _ = self.pickers.ask(
                            ui.ctx(),
                            pickers::Ask::File(dialog),
                            Box::new(|app, paths| {
                                if let Some(p) = paths.first() {
                                    app.import_path = p.display().to_string();
                                }
                            }),
                        );
                    }
                });
                ui.end_row();
                // CSV é texto claro; kdbx e Bitwarden cifrado
                // precisam da senha do arquivo.
                if self.import_kind != ImportKind::Csv {
                    let label = ui.label(tr("File password"));
                    ui.horizontal(|ui| {
                        ui.add(line(&mut self.import_password).password(!self.reveal_import).desired_width(field)).labelled_by(label.id);
                        if ghost(ui, if self.reveal_import { "🙈" } else { "👁" }).on_hover_text(tr("Show/hide")).clicked() {
                            self.reveal_import = !self.reveal_import;
                        }
                    });
                    ui.end_row();
                }
            });
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                let ready = !busy && !self.import_path.trim().is_empty();
                if ui.add_enabled_ui(ready, |ui| pill(ui, tr("Import"), true)).inner.clicked() {
                    run = true;
                }
                if pill(ui, tr("Cancel"), false).clicked() {
                    cancel = true;
                }
            });
        });
        if run {
            self.run_import(ctx);
        } else if cancel || self.modal_should_close(ctx, &resp) {
            self.import_open = false;
            self.import_path.clear();
            self.import_password.clear();
            self.reveal_import = false;
        }
    }

    /// Relatório da importação (importados / pulados card-identity).
    fn report_modal(&mut self, ctx: &egui::Context) {
        let Some((imported, skipped)) = self.import_report else {
            return;
        };
        let mut close = false;
        let resp = egui::Modal::new(egui::Id::unique("import-report")).frame(modal_frame(ctx)).show(ctx, |ui| {
            begin_dialog(ui);
            dialog_width(ui, 300.0);
            ui.heading(tr("Import"));
            ui.add_space(8.0);
            ui.label(tr_n(imported as u64, "{n} item imported", "{n} items imported"));
            if skipped > 0 {
                ui.label(
                    egui::RichText::new(tr_n(
                        skipped as u64,
                        "{n} card/identity skipped — Local Keys keeps logins and notes",
                        "{n} cards/identities skipped — Local Keys keeps logins and notes",
                    ))
                    .small()
                    .weak(),
                );
            }
            ui.add_space(12.0);
            if pill(ui, tr("Close"), true).clicked() {
                close = true;
            }
        });
        if close || self.modal_should_close(ctx, &resp) {
            self.import_report = None;
        }
    }

    /// Gerador de senha/passphrase + medidor de força.
    fn generator_modal(&mut self, ctx: &egui::Context) {
        if !self.gen_open {
            return;
        }
        let mut close = false;
        let mut generate = false;
        let resp = egui::Modal::new(egui::Id::unique("generator")).frame(modal_frame(ctx)).show(ctx, |ui| {
            begin_dialog(ui);
            dialog_width(ui, 360.0);
            ui.heading(tr("Generator"));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.gen_passphrase, false, tr("Password"));
                ui.selectable_value(&mut self.gen_passphrase, true, tr("Passphrase"));
            });
            ui.add_space(8.0);
            if self.gen_passphrase {
                ui.add(egui::Slider::new(&mut self.gen_pp.words, 3..=12).text(tr("Words")));
                ui.horizontal(|ui| {
                    let label = ui.label(tr("Separator"));
                    ui.add(line(&mut self.gen_pp.separator).desired_width(56.0)).labelled_by(label.id);
                });
                ui.checkbox(&mut self.gen_pp.capitalize, tr("Capitalize"));
                ui.checkbox(&mut self.gen_pp.include_number, tr("Include number"));
            } else {
                ui.add(egui::Slider::new(&mut self.gen_pw.length, 4..=128).text(tr("Length")));
                ui.checkbox(&mut self.gen_pw.lowercase, tr("Lowercase"));
                ui.checkbox(&mut self.gen_pw.uppercase, tr("Uppercase"));
                ui.checkbox(&mut self.gen_pw.digits, tr("Digits"));
                ui.checkbox(&mut self.gen_pw.symbols, tr("Symbols"));
            }
            ui.add_space(10.0);
            if pill(ui, tr("Generate"), true).clicked() {
                generate = true;
            }
            if !self.gen_result.is_empty() {
                ui.add_space(10.0);
                ui.add(line(&mut self.gen_result).desired_width(320.0).font(egui::TextStyle::Monospace));
                ui.horizontal(|ui| {
                    if ghost(ui, tr("Copy")).clicked() && clipboard::copy_secret(self.gen_result.clone(), &self.clearing).is_ok() {
                        self.copied(tr("Generator"));
                    }
                    // "Usar" só faz sentido com o form aberto — é ele que
                    // recebe a senha gerada.
                    if self.form_open && ghost(ui, tr("Use")).clicked() {
                        self.add_pass = self.gen_result.clone();
                        self.gen_result.clear();
                        close = true;
                    }
                });
            }
            ui.add_space(12.0);
            if pill(ui, tr("Close"), false).clicked() {
                close = true;
            }
        });
        if generate {
            let made = if self.gen_passphrase { generator::generate_passphrase(&self.gen_pp) } else { generator::generate_password(&self.gen_pw) };
            match made {
                Ok(s) => {
                    self.gen_result = s;
                    self.err = None;
                }
                Err(e) => self.err = Some(e),
            }
        }
        if close || self.modal_should_close(ctx, &resp) {
            self.gen_open = false;
            self.gen_result.clear();
        }
    }

    /// Troca de senha mestra (Argon2id 2× — roda na thread do job).
    fn change_modal(&mut self, ctx: &egui::Context) {
        if !self.change_open {
            return;
        }
        let busy = self.job_label.is_some();
        let mut cancel = false;
        let mut confirm = false;
        let resp = egui::Modal::new(egui::Id::unique("change-master")).frame(modal_frame(ctx)).show(ctx, |ui| {
            begin_dialog(ui);
            dialog_width(ui, 360.0);
            ui.heading(tr("Change master password"));
            ui.add_space(10.0);
            let field = (ui.available_width() - 130.0).clamp(120.0, 220.0);
            egui::Grid::new("change-grid").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
                let label = ui.label(tr("Current password"));
                ui.add(line(&mut self.chg_old).password(true).desired_width(field)).labelled_by(label.id);
                ui.end_row();
                let label = ui.label(tr("New password"));
                ui.add(line(&mut self.chg_new).password(true).desired_width(field)).labelled_by(label.id);
                ui.end_row();
                let label = ui.label(tr("Confirm new password"));
                ui.add(line(&mut self.chg_confirm).password(true).desired_width(field)).labelled_by(label.id);
                ui.end_row();
            });
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                let ready = !busy && !self.chg_new.is_empty();
                if ui.add_enabled_ui(ready, |ui| pill(ui, tr("Confirm"), true)).inner.clicked() {
                    confirm = true;
                }
                if pill(ui, tr("Cancel"), false).clicked() {
                    cancel = true;
                }
            });
        });
        if confirm {
            self.change_master(ctx);
        } else if cancel || self.modal_should_close(ctx, &resp) {
            self.change_open = false;
            self.chg_old.clear();
            self.chg_new.clear();
            self.chg_confirm.clear();
        }
    }

    /// Anexos do item: listar/salvar os existentes e anexar um novo.
    fn attachments_modal(&mut self, ctx: &egui::Context) {
        let Some(item_id) = self.attach_item.clone() else {
            return;
        };
        let ready = self.job_label.is_none();
        let item_name = self.items.iter().find(|i| i.id == item_id).map(|i| i.name.clone()).unwrap_or_default();
        // Owned antes do UI: nenhum borrow de self.raw na closure.
        // Separa vivos (para exibir) de deletados (lixeira).
        let mut atts: Vec<(String, String, u64)> = Vec::new();
        let mut trashed: Vec<(String, String, u64)> = Vec::new();
        if let Some(list) = self
            .raw
            .as_ref()
            .and_then(|r| r.get("items"))
            .and_then(|i| i.as_array())
            .and_then(|arr| arr.iter().find(|it| it.get("id").and_then(|v| v.as_str()) == Some(item_id.as_str())))
            .and_then(|item| item.get("attachments"))
            .and_then(|a| a.as_array())
        {
            for a in list {
                let id = a.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
                let name = a.get("name").and_then(|v| v.as_str()).unwrap_or("anexo").to_string();
                let size = a.get("size").and_then(|v| v.as_u64()).unwrap_or(0);
                let deleted = a.get("deletedAt").map(|v| !v.is_null()).unwrap_or(false);
                if deleted {
                    trashed.push((id, name, size));
                } else {
                    atts.push((id, name, size));
                }
            }
        }
        let mut close = false;
        let mut add = false;
        let mut save: Option<String> = None;
        let mut del: Option<String> = None;
        let mut restore: Option<String> = None;
        let mut del_forever: Option<String> = None;
        let mut ask: Option<String> = None;
        let keep_ask = self.att_purge_ask.clone();
        let resp = egui::Modal::new(egui::Id::unique("attachments")).frame(modal_frame(ctx)).show(ctx, |ui| {
            begin_dialog(ui);
            dialog_width(ui, 380.0);
            // Título e nomes quebram linha: sem isso o diálogo fica mais largo que a janela e
            // desloca para a esquerda, cortando a borda.
            ui.add(egui::Label::new(egui::RichText::new(format!("{} — {item_name}", tr("Attachments"))).text_style(egui::TextStyle::Heading)).wrap());
            ui.add_space(8.0);
            if atts.is_empty() {
                ui.label(egui::RichText::new(tr("no attachments")).weak());
            } else {
                for (att_id, name, size) in &atts {
                    let size_text = human_size(*size as usize);
                    let save_label = tr("Save");
                    // Tamanho + Salvar + excluir, com o espaço entre eles e uma folga para o botão de ícone.
                    let actions_width = text_width(ui, &size_text, egui::TextStyle::Small)
                        + text_width(ui, save_label, egui::TextStyle::Button)
                        + 28.0
                        + ui.spacing().interact_size.x
                        + ui.spacing().item_spacing.x * 3.0
                        + 8.0;
                    attachment_row(ui, name, false, actions_width, |ui| {
                        ui.label(egui::RichText::new(size_text).small().weak());
                        if ui.add_enabled_ui(ready, |ui| pill(ui, save_label, false)).inner.clicked() {
                            save = Some(att_id.clone());
                        }
                        // onda 24 — excluir anexo: sem confirmação (o
                        // arquivo original continua no disco), mas com o
                        // mesmo gate do resto (nenhum persist durante job).
                        if ui.add_enabled_ui(ready, |ui| craft_icons::ui::button(ui, Icon::Delete, tr("Delete attachment"))).inner.clicked() {
                            del = Some(att_id.clone());
                        }
                    });
                    ui.add_space(4.0);
                }
            }
            // Lixeira de anexos — anexos excluídos ficam aqui até serem
            // restaurados ou excluídos de vez (padrão do item, onda 23).
            if !trashed.is_empty() {
                ui.add_space(8.0);
                ui.separator();
                ui.add_space(4.0);
                ui.label(egui::RichText::new(format!("🗑 {}", tr("Trash"))).small().weak());
                ui.add_space(4.0);
                for (att_id, name, size) in &trashed {
                    let size_text = human_size(*size as usize);
                    let restore_label = tr("Restore");
                    // Tamanho + Restaurar + excluir para sempre, com o espaço entre eles e uma folga.
                    let actions_width = text_width(ui, &size_text, egui::TextStyle::Small)
                        + text_width(ui, restore_label, egui::TextStyle::Body)
                        + ui.spacing().interact_size.x * 2.0
                        + ui.spacing().item_spacing.x * 3.0
                        + 8.0;
                    // Excluir de vez pergunta antes (o mesmo padrão do "Delete forever" de um item da lixeira).
                    let asking = keep_ask.as_deref() == Some(att_id.as_str());
                    let actions_width = if asking {
                        actions_width.max(
                            text_width(ui, tr("Confirm"), egui::TextStyle::Body)
                                + text_width(ui, tr("Cancel"), egui::TextStyle::Body)
                                + ui.spacing().interact_size.x * 2.0
                                + ui.spacing().item_spacing.x * 3.0
                                + 8.0,
                        )
                    } else {
                        actions_width
                    };
                    attachment_row(ui, name, true, actions_width, |ui| {
                        if asking {
                            if ui.add_enabled_ui(ready, |ui| pill_danger(ui, tr("Confirm"))).inner.clicked() {
                                del_forever = Some(att_id.clone());
                            }
                            if pill(ui, tr("Cancel"), false).clicked() {
                                ask = Some(String::new());
                            }
                            return;
                        }
                        ui.label(egui::RichText::new(size_text).small().weak());
                        if ui.add_enabled_ui(ready, |ui| ghost(ui, restore_label)).inner.clicked() {
                            restore = Some(att_id.clone());
                        }
                        if ui.add_enabled_ui(ready, |ui| craft_icons::ui::button(ui, Icon::Delete, tr("Delete forever"))).inner.clicked() {
                            ask = Some(att_id.clone());
                        }
                    });
                }
            }
            ui.add_space(10.0);
            ui.separator();
            ui.add_space(6.0);
            // No Linux o(s) caminho(s) são digitados (sem gtk no AppImage),
            // MULTI: separados por `;` — o Windows tem picker nativo.
            if HAS_TYPED_ATTACH_PATH {
                ui.horizontal(|ui| {
                    ui.label(tr("File"));
                    ui.add(line(&mut self.attach_path).hint_text("C:\\...\\arquivo1;arquivo2").desired_width(ui.available_width().max(120.0)));
                });
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.add_enabled_ui(ready, |ui| pill(ui, tr("Add attachment"), true)).inner.clicked() {
                    add = true;
                }
                if pill(ui, tr("Close"), false).clicked() {
                    close = true;
                }
            });
        });
        if let Some(att_id) = save {
            self.save_attachment(&item_id, &att_id, ctx);
        } else if let Some(att_id) = del {
            // onda 24 — excluir anexo (padrão clone → mutação → persist).
            let Some(mut next) = self.raw.clone() else {
                return;
            };
            if vault::delete_attachment(&mut next, &item_id, &att_id) {
                self.persist(next);
            }
        } else if let Some(att_id) = restore {
            let Some(mut next) = self.raw.clone() else {
                return;
            };
            if vault::restore_attachment(&mut next, &item_id, &att_id) {
                self.persist(next);
            }
        } else if let Some(att_id) = del_forever {
            self.att_purge_ask = None;
            let Some(mut next) = self.raw.clone() else {
                return;
            };
            if vault::delete_attachment_forever(&mut next, &item_id, &att_id) {
                self.persist(next);
            }
        } else if let Some(id) = ask {
            // "" = cancelar o "excluir de vez" deste anexo.
            self.att_purge_ask = if id.is_empty() { None } else { Some(id) };
        } else if add {
            self.add_attachment_from(&item_id, ctx);
        } else if close || self.modal_should_close(ctx, &resp) {
            self.attach_item = None;
            self.att_purge_ask = None;
            self.attach_path.clear();
        }
    }

    /// "Nova pasta": mini modal com campo de nome + criar (`vault::add_folder`).
    fn new_folder_modal(&mut self, ctx: &egui::Context) {
        if !self.folder_new_open {
            return;
        }
        let busy = self.job_label.is_some();
        let mut cria = false;
        let mut cancela = false;
        let resp = egui::Modal::new(egui::Id::unique("nova-pasta")).frame(modal_frame(ctx)).show(ctx, |ui| {
            begin_dialog(ui);
            dialog_width(ui, 320.0);
            ui.heading(tr("New folder"));
            ui.add_space(8.0);
            ui.add(line(&mut self.folder_new).hint_text(tr("Folder name")).desired_width(290.0));
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                let pronto = !busy && !self.folder_new.trim().is_empty();
                if ui.add_enabled_ui(pronto, |ui| pill(ui, tr("Add"), true)).inner.clicked() {
                    cria = true;
                }
                if pill(ui, tr("Cancel"), false).clicked() {
                    cancela = true;
                }
            });
        });
        if cria {
            self.create_folder();
            self.folder_new_open = false;
        } else if cancela || self.modal_should_close(ctx, &resp) {
            self.folder_new_open = false;
            self.folder_new.clear();
        }
    }

    /// Cria a pasta do buffer `folder_new` (padrão clone → mutação → persist).
    fn create_folder(&mut self) {
        let nome = self.folder_new.trim().to_string();
        if nome.is_empty() {
            return;
        }
        let Some(mut next) = self.raw.clone() else {
            return;
        };
        vault::add_folder(&mut next, &nome);
        if self.persist(next) {
            self.folder_new.clear();
        }
    }

    /// Aviso de tamanho do cofre ao anexar (unidade 8): não bloqueia — Continuar lê os anexos escolhidos, Cancelar
    /// não anexa nada. O teto e a medição estão em [`size_limit`].
    fn attach_size_modal(&mut self, ctx: &egui::Context) {
        let Some(warning) = self.attach_warn.as_ref() else {
            return;
        };
        let predicted = human_size(warning.predicted as usize);
        let mut proceed = false;
        let mut cancel = false;
        let resp = egui::Modal::new(egui::Id::unique("attach-size")).frame(modal_frame(ctx)).show(ctx, |ui| {
            begin_dialog(ui);
            dialog_width(ui, 420.0);
            ui.add(egui::Label::new(egui::RichText::new(tr("Large vault")).text_style(egui::TextStyle::Heading)).wrap());
            ui.add_space(8.0);
            ui.add(
                egui::Label::new(tr_fmt(
                    "After saving, this vault will be about {size}. Saving a vault this big uses a lot of memory and can take a moment.",
                    &[("size", &predicted)],
                ))
                .wrap(),
            );
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if pill(ui, tr("Continue"), true).clicked() {
                    proceed = true;
                }
                if pill(ui, tr("Cancel"), false).clicked() {
                    cancel = true;
                }
            });
        });
        if proceed {
            if let Some(warning) = self.attach_warn.take() {
                // Um "Continuar" vale para o resto da seleção múltipla: os próximos anexos entram sem outro aviso.
                self.attach_warn_confirmed = true;
                self.apply_attachment(warning.read);
                self.continua_fila_anexos(ctx);
            }
        } else if cancel || self.modal_should_close(ctx, &resp) {
            // Cancelar descarta o anexo lido E a fila: o resto da seleção não entra sem o usuário ver.
            self.attach_warn = None;
            self.attach_queue.clear();
        }
    }

    /// Gerenciar pastas: criar, renomear (inline) e excluir. Excluir NÃO pede
    /// confirmação — os itens ficam no cofre, só perdem a pasta (o
    /// `delete_folder` limpa o `folderId` deles).
    fn folders_modal(&mut self, ctx: &egui::Context) {
        if !self.folders_open {
            return;
        }
        let busy = self.job_label.is_some();
        // Owned antes do UI — nenhuma closure pega emprestado o `self.raw`.
        let pastas = self.raw.as_ref().map(vault::folders).unwrap_or_default();
        let mut cria = false;
        let mut inicia_rename: Option<String> = None;
        let mut confirma_rename: Option<String> = None;
        let mut cancela_rename = false;
        let mut deleta: Option<String> = None;
        let mut fecha = false;
        let resp = egui::Modal::new(egui::Id::unique("pastas")).frame(modal_frame(ctx)).show(ctx, |ui| {
            begin_dialog(ui);
            dialog_width(ui, 340.0);
            ui.heading(tr("Folders"));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.add(line(&mut self.folder_new).hint_text(tr("Folder name")).desired_width(234.0));
                if ui.add_enabled_ui(!busy && !self.folder_new.trim().is_empty(), |ui| pill(ui, tr("Add"), true)).inner.clicked() {
                    cria = true;
                }
            });
            ui.add_space(6.0);
            if pastas.is_empty() {
                ui.label(egui::RichText::new(tr("No folder")).weak());
            } else {
                egui::ScrollArea::vertical().max_height(240.0).show(ui, |ui| {
                    for p in &pastas {
                        ui.horizontal(|ui| {
                            if Some(&p.id) == self.folder_edit_id.as_ref() {
                                // Renomear: campo inline + confirmar/cancelar.
                                ui.add(line(&mut self.folder_edit_name).desired_width(196.0));
                                if ui
                                    .add_enabled_ui(!busy && !self.folder_edit_name.trim().is_empty(), |ui| pill(ui, tr("Save"), true))
                                    .inner
                                    .clicked()
                                {
                                    confirma_rename = Some(p.id.clone());
                                }
                                if craft_icons::ui::close_button(ui, tr("Cancel")).clicked() {
                                    cancela_rename = true;
                                }
                            } else {
                                ui.label(&p.name);
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if ui.add_enabled_ui(!busy, |ui| craft_icons::ui::button(ui, Icon::Delete, tr("Delete folder"))).inner.clicked() {
                                        deleta = Some(p.id.clone());
                                    }
                                    if ui.add_enabled_ui(!busy, |ui| ghost(ui, "✏")).inner.on_hover_text(tr("Rename folder")).clicked() {
                                        inicia_rename = Some(p.id.clone());
                                    }
                                });
                            }
                        });
                        ui.separator();
                    }
                });
            }
            ui.add_space(10.0);
            if pill(ui, tr("Close"), false).clicked() {
                fecha = true;
            }
        });
        // Ações fora da closure, uma por vez (o usuário clicou num só).
        if cria {
            self.create_folder();
        }
        if let Some(id) = inicia_rename {
            self.folder_edit_name = pastas.iter().find(|p| p.id == id).map(|p| p.name.clone()).unwrap_or_default();
            self.folder_edit_id = Some(id);
        }
        if cancela_rename {
            self.folder_edit_id = None;
            self.folder_edit_name.clear();
        }
        if let Some(id) = confirma_rename {
            let nome = self.folder_edit_name.trim().to_string();
            let Some(mut next) = self.raw.clone() else {
                return;
            };
            if vault::rename_folder(&mut next, &id, &nome) && self.persist(next) {
                self.folder_edit_id = None;
                self.folder_edit_name.clear();
            }
        }
        if let Some(id) = deleta {
            let Some(mut next) = self.raw.clone() else {
                return;
            };
            if vault::delete_folder(&mut next, &id) {
                // Se a pasta excluída era a do filtro, volta pra "todas" (e a escolha é lembrada).
                if self.folder_filter.as_deref() == Some(id.as_str()) {
                    self.set_folder_filter(None);
                }
                self.folder_edit_id = None;
                self.folder_edit_name.clear();
                self.persist(next);
            }
        }
        if fecha || self.modal_should_close(ctx, &resp) {
            self.folders_open = false;
            self.folder_edit_id = None;
            self.folder_edit_name.clear();
        }
    }

    /// Lixeira: lista os itens com `deletedAt`, com Restaurar e Excluir de vez.
    ///
    /// O oficial não tem "esvaziar lixeira": o que existe é `deleteForever`
    /// por item (com `confirm()`), então é isso que o app oferece — sem
    /// inventar ação em massa.
    fn trash_modal(&mut self, ctx: &egui::Context) {
        if !self.trash_open {
            return;
        }
        let rows = self.raw.as_ref().map(vault::trashed_items).unwrap_or_default();
        let mut close = false;
        let mut restore: Option<String> = None;
        let mut purge: Option<String> = None;
        let mut ask: Option<String> = None;
        let keep_ask = self.purge_ask.clone();
        let resp = egui::Modal::new(egui::Id::unique("trash")).frame(modal_frame(ctx)).show(ctx, |ui| {
            begin_dialog(ui);
            dialog_width(ui, 420.0);
            ui.heading(tr("Trash"));
            ui.add_space(8.0);
            if rows.is_empty() {
                ui.label(egui::RichText::new(tr("trash is empty")).weak());
            } else {
                egui::ScrollArea::vertical().max_height(280.0).show(ui, |ui| {
                    for row in &rows {
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.strong(&row.name);
                                ui.label(egui::RichText::new(date_from_ms(row.deleted_at)).small().weak());
                            });
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if keep_ask.as_deref() == Some(row.id.as_str()) {
                                    if pill_danger(ui, tr("Confirm")).clicked() {
                                        purge = Some(row.id.clone());
                                    }
                                    if pill(ui, tr("Cancel"), false).clicked() {
                                        ask = Some(String::new());
                                    }
                                } else {
                                    if ghost(ui, tr("Delete forever")).clicked() {
                                        ask = Some(row.id.clone());
                                    }
                                    if ghost(ui, tr("Restore")).clicked() {
                                        restore = Some(row.id.clone());
                                    }
                                }
                            });
                        });
                        ui.separator();
                    }
                });
            }
            ui.add_space(10.0);
            if pill(ui, tr("Close"), false).clicked() {
                close = true;
            }
        });
        if let Some(id) = restore {
            self.restore_item(&id);
        } else if let Some(id) = purge {
            self.purge_item(&id);
        } else if let Some(id) = ask {
            // "" = cancelar o "excluir de vez" deste item.
            self.purge_ask = if id.is_empty() { None } else { Some(id) };
        }
        if close || self.modal_should_close(ctx, &resp) {
            self.trash_open = false;
            self.purge_ask = None;
        }
    }

    /// Seletor nativo "salvar como" para a cópia sincronizada (nome do cofre atual já sugerido).
    fn pick_sync_copy_target(&mut self, ctx: &egui::Context) {
        let nome =
            std::path::Path::new(self.path.trim()).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "cofre.tkeys".into());
        let dialog = self.file_dialog().add_filter("Cofre LocalKeys (.tkeys)", &["tkeys"]).set_file_name(nome);
        let _ = self.pickers.ask(
            ctx,
            pickers::Ask::Save(dialog),
            Box::new(|app, paths| {
                if let Some(p) = paths.first() {
                    app.carry_vault_to(p);
                }
            }),
        );
    }

    /// Seletor nativo da outra cópia para a sincronização.
    fn pick_sync_other(&mut self, ctx: &egui::Context) {
        let dialog = self.file_dialog().add_filter("Cofre LocalKeys (.tkeys)", &["tkeys"]);
        let _ = self.pickers.ask(
            ctx,
            pickers::Ask::File(dialog),
            Box::new(|app, paths| {
                if let Some(p) = paths.first() {
                    app.sync_with_other(&p.display().to_string());
                }
            }),
        );
    }

    /// Resumo da sincronização ANTES de gravar (adicionados, atualizados, lixeira, restaurados,
    /// empates, pastas — e o que vai para a outra cópia). Nada é gravado sem o botão.
    fn sync_modal(&mut self, ctx: &egui::Context) {
        if !self.sync_open {
            return;
        }
        // Como no resumo da junção: só o resumo e o caminho saem por cópia; o cofre juntado fica emprestado.
        let Some(plan) = self.sync_plan.as_ref() else {
            self.sync_open = false;
            return;
        };
        let s = plan.summary;
        let other_path = plan.other_path.clone();
        let mut grava = false;
        let mut fecha = false;
        // A gravação das duas cópias roda na thread do save: com ela em curso o botão não dispara outra.
        let busy = self.write_wait.is_some();
        let resp = egui::Modal::new(egui::Id::unique("sync")).frame(modal_frame(ctx)).show(ctx, |ui| {
            begin_dialog(ui);
            dialog_width(ui, 400.0);
            ui.heading(tr("Sync with another copy"));
            ui.add_space(4.0);
            ui.add(egui::Label::new(egui::RichText::new(&other_path).small().weak()).truncate());
            ui.add_space(8.0);
            if s.nothing_changes() {
                ui.label(egui::RichText::new(tr("Nothing to sync: the copies are already identical.")).weak());
            } else {
                // Do ponto de vista do cofre atual…
                let linhas = [
                    (s.added, tr_n(s.added, "{n} item added from the other copy", "{n} items added from the other copy")),
                    (s.updated, tr_n(s.updated, "{n} item updated (the other copy was newer)", "{n} items updated (the other copy was newer)")),
                    (s.trashed, tr_n(s.trashed, "{n} item moved to the trash by the other copy", "{n} items moved to the trash by the other copy")),
                    (s.restored, tr_n(s.restored, "{n} item restored from the trash", "{n} items restored from the trash")),
                    (s.conflicts, tr_n(s.conflicts, "{n} tie: this vault keeps its item", "{n} ties: this vault keeps its item")),
                    (s.folders_added, tr_n(s.folders_added, "{n} folder added", "{n} folders added")),
                ];
                for (n, texto) in linhas {
                    if n > 0 {
                        ui.label(texto);
                    }
                }
                ui.add_space(6.0);
                ui.separator();
                ui.add_space(6.0);
                // …e o que a outra cópia ganha.
                let outras = [
                    (s.to_other, tr_n(s.to_other, "{n} item goes to the other copy", "{n} items go to the other copy")),
                    (s.folders_to_other, tr_n(s.folders_to_other, "{n} folder goes to the other copy", "{n} folders go to the other copy")),
                ];
                for (n, texto) in outras {
                    if n > 0 {
                        ui.label(egui::RichText::new(texto).weak());
                    }
                }
                ui.add_space(6.0);
                ui.label(egui::RichText::new(tr("After saving, both copies are identical.")).small().weak());
            }
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if s.nothing_changes() {
                    if pill(ui, tr("Close"), true).clicked() {
                        fecha = true;
                    }
                } else {
                    let ready = !busy;
                    if ui.add_enabled_ui(ready, |ui| pill(ui, tr("Save to both copies"), true)).inner.clicked() {
                        grava = true;
                    }
                    // Com a gravação das duas cópias em curso, fechar deixaria o disco à frente da memória:
                    // o botão espera o resultado (a gravação é curta e o modal fecha sozinho no ok).
                    if ui.add_enabled_ui(ready, |ui| pill(ui, tr("Cancel"), false)).inner.clicked() {
                        fecha = true;
                    }
                }
            });
        });
        if grava {
            self.sync_apply();
        } else if !busy && (fecha || self.modal_should_close(ctx, &resp)) {
            self.sync_open = false;
            self.sync_plan = None;
        }
    }

    /// Diálogo da senha do OUTRO cofre (a chave da sessão não o abriu): campo oculto com 👁, erro dentro, Abrir.
    fn merge_password_modal(&mut self, ctx: &egui::Context) {
        if !self.merge_open {
            return;
        }
        let busy = self.job_label.is_some();
        let mut open = false;
        let mut cancel = false;
        let resp = egui::Modal::new(egui::Id::unique("merge-password")).frame(modal_frame(ctx)).show(ctx, |ui| {
            begin_dialog(ui);
            dialog_width(ui, 380.0);
            ui.heading(tr("Open the other vault"));
            ui.add_space(4.0);
            ui.add(egui::Label::new(egui::RichText::new(caminho_do_meio(&self.merge_path, 56)).weak()).wrap());
            ui.add_space(8.0);
            let field = (ui.available_width() - 130.0).clamp(120.0, 220.0);
            ui.horizontal(|ui| {
                let label = ui.label(tr("Password"));
                ui.add(line(&mut self.merge_password).password(!self.merge_reveal).desired_width(field - 28.0)).labelled_by(label.id);
                if ghost(ui, if self.merge_reveal { "🙈" } else { "👁" }).on_hover_text(tr("Show/hide")).clicked() {
                    self.merge_reveal = !self.merge_reveal;
                }
            });
            if let Some(error) = &self.merge_error {
                ui.add_space(6.0);
                ui.label(egui::RichText::new(error).small().color(Skin::of(ui).danger));
            }
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                let ready = !busy && !self.merge_password.is_empty();
                if ui.add_enabled_ui(ready, |ui| pill(ui, tr("Open"), true)).inner.clicked() {
                    open = true;
                }
                // Cancelar fecha SEMPRE: com o outro cofre numa pasta de rede fora do ar, o job pode demorar minutos e
                // o modal bloqueia o app. O resultado que chegar depois é descartado pela geração do job.
                if pill(ui, tr("Cancel"), false).clicked() {
                    cancel = true;
                }
            });
        });
        if open {
            self.merge_other_open(ctx);
        } else if cancel || self.modal_should_close(ctx, &resp) {
            self.cancel_merge_password();
        }
    }

    /// Fecha o diálogo da senha do outro cofre e invalida o job que estiver rodando para ele: o resultado tardio não
    /// reabre o diálogo nem abre o resumo.
    fn cancel_merge_password(&mut self) {
        self.merge_open = false;
        self.merge_path.clear();
        drop(Zeroizing::new(std::mem::take(&mut self.merge_password)));
        self.merge_reveal = false;
        self.merge_error = None;
        if self.job_label.is_some() {
            self.job_generation = self.job_generation.wrapping_add(1);
            self.job_label = None;
        }
    }

    /// Resumo da junção ANTES de gravar: itens que entram, duplicados (mesmo id), já presentes e pastas. O outro
    /// arquivo nunca é gravado; confirmar grava o cofre aberto UMA vez.
    fn merge_summary_modal(&mut self, ctx: &egui::Context) {
        // Um empréstimo só: o plano carrega o cofre juntado inteiro e cloná-lo a cada quadro trava a janela num
        // cofre grande. O que é copiado aqui é o resumo (trivial) e o caminho do outro cofre.
        let Some(plan) = self.merge_plan.as_ref() else {
            return;
        };
        let s = plan.summary;
        let other_path = plan.other_path.clone();
        // "Nada a juntar": o resultado é o próprio cofre aberto (itens já presentes não mudam nada; uma pasta
        // "unida" que nenhum item usava também não).
        let nothing = self.raw.as_ref() == Some(&plan.merged);
        let mut merge = false;
        let mut close = false;
        let resp = egui::Modal::new(egui::Id::unique("merge-other")).frame(modal_frame(ctx)).show(ctx, |ui| {
            begin_dialog(ui);
            dialog_width(ui, 400.0);
            ui.heading(tr("Merge another vault"));
            ui.add_space(4.0);
            // O caminho em corpo normal (o `.small()` do print do 027 ficava ilegível), com reticência no
            // meio para o nome do arquivo sobreviver em janela estreita.
            ui.add(egui::Label::new(egui::RichText::new(caminho_do_meio(&other_path, 56)).weak()).wrap());
            ui.add_space(8.0);
            if nothing {
                ui.label(egui::RichText::new(tr("Nothing to merge: this vault already has everything from the other vault.")).weak());
            } else {
                let linhas = [
                    (s.added as u64, tr_n(s.added as u64, "{n} item added from the other vault", "{n} items added from the other vault")),
                    (
                        s.collisions as u64,
                        tr_n(s.collisions as u64, "{n} item kept as a duplicate (same id)", "{n} items kept as duplicates (same id)"),
                    ),
                    (s.already_present as u64, tr_n(s.already_present as u64, "{n} item was already here", "{n} items were already here")),
                    (
                        s.content_already_present as u64,
                        tr_n(
                            s.content_already_present as u64,
                            "{n} item was already here under another id",
                            "{n} items were already here under another id",
                        ),
                    ),
                    (
                        s.folders_added as u64,
                        tr_n(s.folders_added as u64, "{n} folder added from the other vault", "{n} folders added from the other vault"),
                    ),
                    (
                        s.folders_merged as u64,
                        tr_n(
                            s.folders_merged as u64,
                            "{n} folder united with a folder of this vault",
                            "{n} folders united with folders of this vault",
                        ),
                    ),
                ];
                for (n, texto) in linhas {
                    if n > 0 {
                        ui.label(texto);
                    }
                }
                ui.add_space(6.0);
                // Nota em corpo normal (o `.small()` não era legível no print do 027).
                ui.label(egui::RichText::new(tr("The other vault is only read; this vault is saved once.")).weak());
            }
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if nothing {
                    if pill(ui, tr("Close"), true).clicked() {
                        close = true;
                    }
                } else {
                    if pill(ui, tr("Merge"), true).clicked() {
                        merge = true;
                    }
                    if pill(ui, tr("Cancel"), false).clicked() {
                        close = true;
                    }
                }
            });
        });
        if merge {
            self.merge_apply();
        } else if close || self.modal_should_close(ctx, &resp) {
            self.merge_plan = None;
            self.merge_path.clear();
        }
    }

    /// Export em claro (JSON/CSV) — aviso forte antes de gravar.
    fn export_modal(&mut self, ctx: &egui::Context) {
        if !self.export_open {
            return;
        }
        let busy = self.job_label.is_some();
        let mut cancel = false;
        let mut run = false;
        let resp = egui::Modal::new(egui::Id::unique("export")).frame(modal_frame(ctx)).show(ctx, |ui| {
            begin_dialog(ui);
            dialog_width(ui, 420.0);
            ui.heading(tr("Export"));
            ui.add_space(8.0);
            // Aviso FORTE: o export não tem cifra nenhuma.
            egui::Frame::NONE
                .fill(theme::export_warning_fill())
                .corner_radius(egui::CornerRadius::same(6))
                .inner_margin(egui::Margin::symmetric(10, 8))
                .show(ui, |ui| {
                    ui.label(
                        egui::RichText::new(tr(
                            "WARNING: the export is UNENCRYPTED — any app can read it. Use it only to migrate, then delete the file.",
                        ))
                        .color(Skin::of(ui).danger),
                    );
                });
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.export_kind, ExportKind::Json, tr("JSON (vault in the clear)"));
                ui.selectable_value(&mut self.export_kind, ExportKind::Csv, tr("CSV (spreadsheet)"));
            });
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let label = ui.label(tr("File"));
                ui.add(line(&mut self.export_path).hint_text(format!("C:\\...\\cofre.{}", self.export_kind.ext())).desired_width(230.0))
                    .labelled_by(label.id);
                if ui.button("…").on_hover_text(tr("Choose file…")).clicked() {
                    let kind = self.export_kind;
                    let dialog = self.file_dialog().add_filter("Cofre em claro", &[kind.ext()]).set_file_name(format!("cofre.{}", kind.ext()));
                    let _ = self.pickers.ask(
                        ui.ctx(),
                        pickers::Ask::Save(dialog),
                        Box::new(|app, paths| {
                            if let Some(p) = paths.first() {
                                app.export_path = p.display().to_string();
                            }
                        }),
                    );
                }
            });
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                let ready = !busy && !self.export_path.trim().is_empty();
                if ui.add_enabled_ui(ready, |ui| pill(ui, tr("Export"), true)).inner.clicked() {
                    run = true;
                }
                if pill(ui, tr("Cancel"), false).clicked() {
                    cancel = true;
                }
            });
        });
        if run {
            self.run_export(ctx);
        } else if cancel || self.modal_should_close(ctx, &resp) {
            self.export_open = false;
        }
    }

    /// Diálogo do cofre NOVO da seleção (unidade 6): o destino escolhido no "Salvar como" (só leitura — o nome do
    /// cofre é o do arquivo) e a senha pedida duas vezes. Erros de validação aparecem DENTRO do diálogo.
    fn export_vault_modal(&mut self, ctx: &egui::Context) {
        if !self.export_vault_open {
            return;
        }
        let busy = self.job_label.is_some();
        let mut create = false;
        let mut cancel = false;
        let mut passwords_edited = false;
        let resp = egui::Modal::new(egui::Id::unique("export-vault")).frame(modal_frame(ctx)).show(ctx, |ui| {
            begin_dialog(ui);
            dialog_width(ui, 420.0);
            ui.heading(tr("Export to vault"));
            ui.add_space(8.0);
            ui.add(
                egui::Label::new(tr(
                    "The selected items go to a NEW encrypted vault (.tkeys). Only the folders they use go with them; attachments travel inside.",
                ))
                .wrap(),
            );
            ui.add_space(10.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(egui::RichText::new(tr("File")).strong());
                ui.add(egui::Label::new(egui::RichText::new(&self.export_vault_path).monospace()).wrap());
            });
            ui.add_space(10.0);
            // Campos em linhas horizontais (como o diálogo da senha do outro cofre): dentro de um `Grid` o `TextEdit`
            // recebia largura zero e colapsava num quadradinho (24 px no teste de 480 px).
            let field = (ui.available_width() - 130.0).clamp(120.0, 260.0);
            ui.horizontal(|ui| {
                let label = ui.label(tr("Password"));
                let response = ui.add(line(&mut self.export_vault_pass).password(!self.export_vault_reveal).desired_width(field - 28.0));
                passwords_edited |= response.labelled_by(label.id).changed();
                if ghost(ui, if self.export_vault_reveal { "🙈" } else { "👁" }).on_hover_text(tr("Show/hide")).clicked() {
                    self.export_vault_reveal = !self.export_vault_reveal;
                }
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let label = ui.label(tr("Confirm password"));
                let response = ui.add(line(&mut self.export_vault_confirm).password(!self.export_vault_reveal).desired_width(field - 28.0));
                passwords_edited |= response.labelled_by(label.id).changed();
            });
            // O slot do erro reserva SEMPRE uma linha: o caso comum (senhas vazias/diferentes) não
            // muda a altura do modal. Medido no harness, sem o slot: a linha de erro entrava na altura
            // do modal centralizado, os campos subiam 1 px e os botões desciam 19 px. Quando a mensagem
            // precisa de mais linhas, o slot cresce até a altura real do texto (medida no mesmo estilo e
            // na mesma largura) e o diálogo cresce junto, cerca de 10 px por linha; a galeria desenhada é
            // a mesma — nada é cortado. Na janela mínima (260 px de conteúdo) as quatro mensagens cabem
            // em uma linha nos idiomas do app; o ramo de duas linhas é guarda para mensagens futuras.
            // Editar as senhas limpa o erro do envio anterior.
            ui.add_space(6.0);
            let error_width = ui.available_width();
            let error_line = ui.text_style_height(&egui::TextStyle::Small);
            let error_galley = self
                .export_vault_err
                .as_ref()
                .map(|error| ui.painter().layout(error.clone(), egui::TextStyle::Small.resolve(ui.style()), Skin::of(ui).danger, error_width));
            let error_height = error_galley.as_ref().map_or(error_line, |galeria| galeria.size().y.max(error_line));
            let (slot, _) = ui.allocate_exact_size(egui::vec2(error_width, error_height), egui::Sense::hover());
            if let Some(galeria) = error_galley {
                let mut linha = ui.new_child(egui::UiBuilder::new().max_rect(slot).layout(egui::Layout::top_down(egui::Align::Min)));
                // O clip é o herdado do diálogo; a altura reservada já é a da galeria desenhada.
                linha.set_clip_rect(ui.clip_rect());
                linha.add(egui::Label::new(egui::WidgetText::Galley(galeria)));
                #[cfg(test)]
                pintura::erro_do_export(ui.ctx(), slot);
            }
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                let ready = !busy && !self.export_vault_path.trim().is_empty();
                if ui.add_enabled_ui(ready, |ui| pill(ui, tr("Create vault"), true)).inner.clicked() {
                    create = true;
                }
                if pill(ui, tr("Cancel"), false).clicked() {
                    cancel = true;
                }
            });
        });
        // Editar qualquer uma das senhas invalida o erro do envio anterior (o "não conferem" some
        // assim que a pessoa começa a corrigir; o próximo Create valida de novo).
        if passwords_edited {
            self.export_vault_err = None;
        }
        if create {
            self.run_export_vault(ctx);
        } else if cancel || self.modal_should_close(ctx, &resp) {
            self.export_vault_open = false;
            drop(Zeroizing::new(std::mem::take(&mut self.export_vault_pass)));
            drop(Zeroizing::new(std::mem::take(&mut self.export_vault_confirm)));
            self.export_vault_reveal = false;
            self.export_vault_err = None;
        }
    }
}

impl KeysApp {
    /// `ModalResponse::should_close`, com uma exceção: um clique na barra da suíte (lupa, tema,
    /// engrenagem) cai no véu do modal — a barra está na camada de fundo e o véu cobre ela — mas
    /// não é um clique "fora do diálogo" para a pessoa: não fecha o diálogo. O botão também não
    /// dispara (o véu consome o clique antes de a barra vê-lo). A posição vem do próprio backdrop
    /// (`interact_pointer_pos`): um clique por acessibilidade não tem ponteiro e não pode ser
    /// confundido com um clique na barra só porque o ponteiro parou ali.
    fn modal_should_close<T>(&self, ctx: &egui::Context, resp: &egui::ModalResponse<T>) -> bool {
        let clique_na_barra = resp.backdrop_response.clicked()
            && resp.backdrop_response.interact_pointer_pos().is_some_and(|pos| self.top_bar_rect.is_some_and(|barra| barra.contains(pos)));
        let clique_fora = resp.backdrop_response.clicked() && !clique_na_barra;
        // Mesma ordem do `ModalResponse::should_close`: um clique que fecha não consome o Esc.
        if clique_fora || resp.response.should_close() {
            return true;
        }
        // O Esc só é consumido pelo modal do topo.
        resp.is_top_modal && !resp.any_popup_open && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
    }

    /// Um quadro da interface: o `eframe::App::ui` e os testes de UI (`ui_tests.rs`) chamam isto.
    fn frame(&mut self, ui: &mut egui::Ui) {
        let ctx = &ui.ctx().clone();
        // A gravação pedida fora do quadro (o "Save" de tentar de novo, o fechamento) avisa a UI por aqui.
        self.app_ctx = ctx.clone();
        #[cfg(test)]
        pintura::limpar(ctx);
        // Fechar (X) minimiza pra bandeja — SÓ no Windows, onde há bandeja.
        // (No Linux o X fecha de verdade.) Sem lock ao esconder: o cofre fica
        // destrancado na memória (decisão do app — PC da própria pessoa).
        // IMPORTANTE: isto precisa rodar ANTES de qualquer processamento, senão
        // modais/jobs podem engolir o close_requested.
        #[cfg(windows)]
        if ctx.input(|i| i.viewport().close_requested()) {
            let quitting = self.quit.load(Ordering::Relaxed);
            if !quitting {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                // Fechar esconde a janela: a seleção da lista não fica esperando na memória.
                self.clear_selection();
                winctl::hide();
                return; // não processa o resto do frame
            }
        }

        // "Sair" da bandeja (ou o X, onde não há bandeja): encerra pelo caminho limpo, com a janela visível. Antes
        // de fechar a gravação é feita AGORA: se o cofre continua sujo, o fechamento é cancelado e o aviso de não
        // salvo oferece "Quit without saving" — perder a edição é escolha explícita, não efeito colateral.
        let close_requested = ctx.input(|i| i.viewport().close_requested());
        if self.quit.load(Ordering::Relaxed) || close_requested {
            if self.force_quit || self.flush_saves() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                return;
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.quit.store(false, Ordering::Relaxed);
            self.quit_blocked = true;
            // The offer of an update would cover the warning.
            self.updater.dismiss_offer();
        }

        self.updater.tick(ctx);
        // Seletor nativo (src/pickers.rs): consome as respostas que chegaram
        // da thread (ela acorda este frame com request_repaint).
        for picked in self.pickers.take() {
            // A pasta do arquivo escolhido é o ponto de partida do próximo seletor. Só na sessão
            // destrancada: uma resposta que chega depois de trancar não repovoa a memória da sessão.
            if !self.locked() {
                self.remember_picked_dir(&picked.paths);
            }
            (picked.then)(self, picked.paths);
        }
        self.poll_jobs(ctx);
        // Gravação do cofre (fora da thread da interface): o resultado aplica a versão salva e segue a fila.
        self.poll_writes();
        // The vault on screen changed (picked, opened, or typed and the field left): what the disk says about a
        // pending clean-up is read again, off this thread. Not while the path is being typed, not at every frame.
        self.poll_rekey_check();
        if !self.path_editing && self.rekey_checked.as_deref() != Some(self.path.trim()) {
            self.check_rekey_pending();
        }
        self.path_editing = false;
        // Ctrl+K: a paleta (o Keys não dá outro uso ao atalho).
        if craft_palette::Palette::shortcut_pressed(ctx) {
            self.palette.toggle();
        }

        // Check pedido ("Verificar atualizações"): nada encontrado/erro vira
        // toast; release nova abre o prompt do updater lá embaixo.
        // Com as Configurações abertas o resultado aparece nelas (shell.rs), não no toast.
        match self.updater.status().clone() {
            _ if self.settings_open => {}
            craft_update::updater::Status::UpToDate => {
                self.toast = Some((tr("up to date").to_string(), std::time::Instant::now()));
                self.updater.dismiss_status();
            }
            craft_update::updater::Status::Failed(e) => {
                self.toast = Some((e, std::time::Instant::now()));
                self.updater.dismiss_status();
            }
            _ => {}
        }

        // Bandeja (Windows): descobre o HWND o quanto antes (a thread do tray
        // precisa dele pra ShowWindow com a janela oculta).
        #[cfg(windows)]
        winctl::discover();

        // TOTP visível → repaint pra contagem andar (barato: 2×/s).
        let tem_totp = self.items.iter().any(|i| i.totp.is_some());
        if tem_totp {
            ctx.request_repaint_after(std::time::Duration::from_millis(500));
        }

        // Job pesado em andamento: drena o que a thread devolveu e mantém o
        // spinner animado (a thread avisa no fim, mas o giro precisa de frames).
        if self.job_label.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }

        // O rodapé só existe na tela destrancada: zera o retângulo medido no quadro anterior.
        self.footer_rect = None;

        let topo = egui::containers::Panel::top("topo").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.strong("Local Keys");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| self.shell_buttons(ui));
            });
        });
        // A barra da suíte é da camada de fundo: com um modal aberto o véu (Foreground) cobre ela,
        // e um clique ali é do véu — não pode fechar o diálogo (`modal_should_close`).
        self.top_bar_rect = Some(topo.response.rect);

        egui::CentralPanel::default().show(ui, |ui| {
            if self.locked() {
                self.locked_ui(ui, ctx);
            } else {
                self.unlocked_ui(ui, ctx);
            }
        });

        // ── diálogos (egui::Modal: bloqueia o fundo; Esc/clique fora fecham) ──
        // A ordem é a de empilhamento: o seletor de tipo abre o form, o form abre o gerador.
        self.new_kind_modal(ctx);
        self.form_modal(ctx);
        self.delete_modal(ctx);
        self.create_replace_modal(ctx);
        self.batch_delete_modal(ctx);
        self.import_modal(ctx);
        self.report_modal(ctx);
        self.generator_modal(ctx);
        self.change_modal(ctx);
        self.attachments_modal(ctx);
        self.attach_size_modal(ctx);
        self.folders_modal(ctx);
        self.new_folder_modal(ctx);
        self.trash_modal(ctx);
        self.export_modal(ctx);
        self.export_vault_modal(ctx);
        self.sync_modal(ctx);
        self.merge_password_modal(ctx);
        self.merge_summary_modal(ctx);

        self.settings_modal(ctx);
        self.palette_ui(ctx);

        // The update card (craft_update), over everything: the offer is a modal, an update under way a strip in the
        // corner. The close it asks for goes by the way of Exit, and waits while something is open (`closing.rs`).
        self.update_step(ctx, craft_update::updater::Updater::show_if);

        // rodapé: progresso do job (card + spinner) e o toast, centro embaixo
        self.footer(ctx);
    }
}

impl eframe::App for KeysApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.frame(ui);
    }

    /// The vault's last changes, before Windows ends the process (`closing.rs`).
    fn on_session_end(&mut self, ending: &eframe::SessionEnding) {
        self.session_ending(ending.phase);
    }
}

impl Drop for KeysApp {
    /// Fechar o app com gravação em curso/adiada não pode perder a última edição nem deixar o arquivo pela
    /// metade: a mesma espera do `flush_saves` roda aqui. O `atomic_write` é tmp + rename, então um processo
    /// morto no meio da gravação deixa o `.tkeys` antigo intacto (e, no máximo, um `.tmp` órfão) — nunca um
    /// cofre pela metade.
    fn drop(&mut self) {
        // "Quit without saving" é escolha explícita: o último save não roda de novo por baixo dela.
        if !self.force_quit {
            self.flush_saves();
        }
    }
}

impl KeysApp {
    fn locked_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        // Job rodando (Argon2id): destrancar/criar ficam desabilitados.
        let busy = self.job_label.is_some();
        ui.heading(tr("Vault"));
        ui.add_space(10.0);
        // Os campos encolhem com a janela (340 pt é a largura mínima) e nunca passam de 260.
        let field = (ui.available_width() - 150.0).clamp(120.0, 260.0);

        // Enter só destranca com o foco na senha mestra (nos outros campos ele não faz nada de novo).
        let mut master_enter = false;
        egui::Grid::new("unlock").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
            let label = ui.label(".tkeys");
            ui.horizontal(|ui| {
                let typed = ui.add(line(&mut self.path).hint_text("C:\\...\\cofre.tkeys").desired_width(field)).labelled_by(label.id);
                self.path_editing |= typed.has_focus();
                if ui.button("…").on_hover_text(tr("Choose file…")).clicked() {
                    let dialog = self.file_dialog().add_filter("Cofre LocalKeys (.tkeys)", &["tkeys"]);
                    let _ = self.pickers.ask(
                        ui.ctx(),
                        pickers::Ask::File(dialog),
                        Box::new(|app, paths| {
                            if let Some(p) = paths.first() {
                                app.path = p.display().to_string();
                                app.quick_ativa = app.path_has_stored_key();
                            }
                        }),
                    );
                }
            });
            ui.end_row();

            let label = ui.label(tr("Master password"));
            let master_field = ui.add(line(&mut self.master).password(true).desired_width(field)).labelled_by(label.id);
            master_enter = master_field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            ui.end_row();
        });

        ui.add_space(4.0);
        #[cfg(windows)]
        ui.checkbox(&mut self.quick_unlock, tr("Quick unlock on this PC"));
        #[cfg(not(windows))]
        let _ = &self.quick_unlock; // campo existe, UI não (stub desligado)
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let ready = !busy && !self.path.trim().is_empty() && !self.master.is_empty();
            if ui.add_enabled_ui(ready, |ui| pill(ui, tr("Unlock"), true)).inner.clicked()
                || (!busy && !self.palette.is_open() && master_enter && !self.master.is_empty())
            {
                self.unlock(ctx);
            }
        });

        if let Some(e) = &self.err {
            ui.add_space(4.0);
            ui.label(egui::RichText::new(format!("{}: {e}", tr("Error"))).color(Skin::of(ui).danger));
        }
        if self.rekey_pending.as_deref() == Some(self.path.trim()) {
            ui.add_space(4.0);
            self.rekey_warning_ui(ui);
        }

        ui.add_space(18.0);
        ui.separator();
        ui.add_space(18.0);

        // ── novo cofre ─────────────────────────────────────────────────
        ui.heading(tr("New vault"));
        ui.add_space(6.0);
        egui::Grid::new("new").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
            let label = ui.label(".tkeys");
            ui.horizontal(|ui| {
                let typed = ui.add(line(&mut self.path).hint_text("C:\\...\\novo-cofre.tkeys").desired_width(field)).labelled_by(label.id);
                self.path_editing |= typed.has_focus();
                if ui.button("…").on_hover_text(tr("Choose file…")).clicked() {
                    let dialog = self.file_dialog().add_filter("Cofre LocalKeys (.tkeys)", &["tkeys"]).set_file_name("novo-cofre.tkeys");
                    let _ = self.pickers.ask(
                        ui.ctx(),
                        pickers::Ask::Save(dialog),
                        Box::new(|app, paths| {
                            if let Some(p) = paths.first() {
                                app.path = p.display().to_string();
                            }
                        }),
                    );
                }
            });
            ui.end_row();
            let label = ui.label(tr("Master password"));
            ui.add(line(&mut self.new_master).password(true).desired_width(field)).labelled_by(label.id);
            ui.end_row();
            let label = ui.label(tr("Confirm password"));
            ui.add(line(&mut self.new_confirm).password(true).desired_width(field)).labelled_by(label.id);
            ui.end_row();
        });
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            let ready = !busy && !self.path.trim().is_empty() && !self.new_master.is_empty();
            if ui.add_enabled_ui(ready, |ui| pill(ui, tr("New vault"), true)).inner.clicked() {
                self.create(ctx);
            }
        });
    }

    fn unlocked_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let skin = Skin::of(ui);
        // Dados owned antes do UI (nenhum borrow de self.raw nas closures).
        let mut rows: Vec<Row> = self
            .items
            .iter()
            .filter(|i| self.in_view(i))
            .map(|i| Row {
                id: i.id.clone(),
                name: i.name.clone(),
                kind: i.kind,
                summary: i.summary.clone(),
                username: i.username.clone(),
                totp: i.totp.clone(),
                favorite: i.favorite,
            })
            .collect();
        // Ordenação SÓ de renderização (não regrava nada): favoritos primeiro
        // e, dentro do grupo, nome ascendente — o mesmo sort do VaultScreen do
        // oficial (`Number(b.favorite) - Number(a.favorite) || nome`).
        rows.sort_by(|a, b| b.favorite.cmp(&a.favorite).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));

        // Os botões primeiro (à direita); o caminho ocupa o que sobra e corta com "…" na janela estreita.
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if pill(ui, tr("Add"), true).clicked() {
                    self.new_kind_open = true;
                }
                if pill(ui, tr("Lock"), false).clicked() {
                    self.request_lock();
                }
                // O que se faz de vez em quando com o cofre aberto (e é sensível) fica no ⋯, fora da linha do dia a dia.
                // Popup::menu (e não MenuButton): o teclado completo funciona nele — as setas movem o
                // destaque e Enter/Espaço ACIONAM o item (no MenuButton o destaque andava e nada
                // ativava; mão na massa do cofre rico, pedido 030).
                let more = ui.add(egui::Button::image(craft_icons::ui::image(ui, craft_icons::Icon::More)).frame_when_inactive(false));
                more.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), tr("More actions")));
                let _ = egui::Popup::menu(&more).show(|ui| {
                    // O close em CADA item: por MOUSE o egui fecha a popup no clique, mas por TECLADO
                    // (Enter/Espaço) não existe clique — sem o close o menu ficava aberto ATRÁS do
                    // modal que o item abriu (D06 do teste independente).
                    if ui.button(format!("{}…", tr("Import"))).clicked() {
                        ui.close();
                        self.import_open = true;
                        self.reveal_import = false;
                    }
                    if ui.button(format!("{}…", tr("Export"))).clicked() {
                        ui.close();
                        self.export_path.clear();
                        self.export_open = true;
                    }
                    ui.separator();
                    if ui.button(format!("{}…", tr("Change master password"))).clicked() {
                        ui.close();
                        self.change_open = true;
                    }
                    ui.separator();
                    // fase D — sincronização, sempre manual
                    if ui.button(format!("{}…", tr("Save a copy to a synced folder"))).clicked() {
                        ui.close();
                        self.pick_sync_copy_target(ui.ctx());
                    }
                    if ui.button(format!("{}…", tr("Sync with another copy"))).clicked() {
                        ui.close();
                        self.pick_sync_other(ui.ctx());
                    }
                    if ui.button(format!("{}…", tr("Merge another vault"))).clicked() {
                        ui.close();
                        self.pick_merge_other(ui.ctx());
                    }
                });
                more.on_hover_text(tr("More actions"));
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add(egui::Label::new(egui::RichText::new(&self.path).strong()).truncate()).on_hover_text(&self.path);
                });
            });
        });

        ui.add_space(2.0);
        // Ferramentas do dia a dia (importar, exportar e trocar a senha mestra moram no ⋯ do cabeçalho). Criar pasta
        // fica dentro de Pastas (o campo do topo da janela) e na paleta.
        ui.horizontal_wrapped(|ui| {
            if ghost(ui, tr("Generator")).clicked() {
                self.gen_open = true;
            }
            if ghost(ui, tr("Trash")).clicked() {
                self.trash_open = true;
                self.purge_ask = None;
            }
            if ghost(ui, tr("Folders")).clicked() {
                self.folders_open = true;
                self.folder_edit_id = None;
                self.folder_edit_name.clear();
            }
        });

        // Chips de pasta: "Todas" (i18n) + cada pasta. Seleção = filtro imediato da lista. Um chip
        // jamais é mais largo que a linha: nome longo trunca com reticências (e o nome inteiro vai no
        // tooltip) — sem isso ele infla a largura da UI inteira e a barra de seleção e a busca saem
        // da janela (D02 do teste independente).
        let mut chips: Vec<(Option<String>, String)> = vec![(None, tr("All").to_string())];
        for f in self.raw.as_ref().map(vault::folders).unwrap_or_default() {
            chips.push((Some(f.id), f.name));
        }
        ui.horizontal_wrapped(|ui| {
            let largura_linha = ui.available_width();
            for (id, nome) in &chips {
                let ativa = self.folder_filter.as_deref() == id.as_deref();
                let ink = if ativa { skin.accent } else { skin.muted };
                let chip = ghost_ink_elided(ui, nome, nome, ink, largura_linha);
                if chip.clicked() {
                    self.set_folder_filter(id.clone());
                }
                // O tooltip quebra o nome em linhas curtas: uma "palavra" de 100+ caracteres abria num tooltip
                // largo e saía pela borda da janela de 480 px quando o chip está à direita.
                chip.on_hover_text(tooltip_curto(nome, 32));
            }
        });

        ui.add_space(4.0);
        // "Filtrar (n)" com os chips dos filtros ligados ao lado; a busca fica na linha de baixo para os
        // chips quebrarem linha na janela estreita sem empurrá-la para fora.
        let filtros_antes = self.filters;
        ui.horizontal_wrapped(|ui| {
            let ligados = self.filters.active_count();
            let rotulo = if ligados > 0 { tr_fmt("Filter ({n})", &[("n", &ligados.to_string())]) } else { tr("Filter").to_string() };
            let ink = if ligados > 0 { skin.accent } else { skin.muted };
            let botao = ghost_ink(ui, &rotulo, ink);
            let mut rascunho = self.filters;
            let _ = egui::Popup::from_toggle_button_response(&botao)
                .gap(4.0)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .frame(modal_frame(ui.ctx()))
                .show(|ui| {
                    ui.set_min_width(200.0);
                    ui.label(egui::RichText::new(tr("Type")).small().weak());
                    for kind in [
                        filters::KindFilter::All,
                        filters::KindFilter::Logins,
                        filters::KindFilter::Notes,
                        filters::KindFilter::Cards,
                        filters::KindFilter::Identities,
                    ] {
                        ui.radio_value(&mut rascunho.kind, kind, filter_kind_label(kind));
                    }
                    ui.add_space(6.0);
                    ui.separator();
                    ui.add_space(4.0);
                    ui.label(egui::RichText::new(tr("Show only")).small().weak());
                    ui.checkbox(&mut rascunho.only.totp, tr("With TOTP"));
                    ui.checkbox(&mut rascunho.only.attachments, tr("With attachments"));
                    ui.checkbox(&mut rascunho.only.favorites, tr("Favorites"));
                    ui.add_space(6.0);
                    ui.separator();
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        if ui.add_enabled(!rascunho.is_clear(), egui::Button::new(tr("Clear"))).clicked() {
                            rascunho.clear();
                        }
                        // Fecha o popup sem precisar clicar fora (o "Pronto" do Android).
                        if ui.button(tr("Done")).clicked() {
                            ui.close();
                        }
                    });
                });
            self.filters = rascunho;
            // Cada filtro ligado é um chip com ×: o clique desliga SÓ aquele, sem abrir o popup.
            let mut desligar = None;
            for chip in self.filters.active_chips() {
                let nome = match chip {
                    filters::Chip::Kind(kind) => filter_kind_label(kind),
                    filters::Chip::Totp => tr("With TOTP"),
                    filters::Chip::Attachments => tr("With attachments"),
                    filters::Chip::Favorites => tr("Favorites"),
                };
                let acessivel = tr_fmt("Remove filter {name}", &[("name", nome)]);
                if ghost_ink_named(ui, &format!("{nome} ×"), &acessivel, skin.muted).clicked() {
                    desligar = Some(chip);
                }
            }
            if let Some(chip) = desligar {
                self.filters.remove(chip);
            }
            // Trocar o filtro troca a lista: a seleção antiga não vale para a nova.
            if self.filters != filtros_antes {
                self.reset_selection_for_filter_change();
            }
        });
        let mut busca_mudou = false;
        // O "×" fica DENTRO do véu: com um modal aberto ele está morto (o clique só fecha o modal) e,
        // por ser um glifo quase preto, parecia desenhado por cima do véu com cor cheia (D05 do teste
        // independente — medido: a tinta crua 29,43,34 vira 20,25,22 sob o véu de 39%, mas continua
        // parecendo "acesa"). Escondido com modal aberta, o sintoma some e a linha não muda de layout.
        let modal_aberta = self.any_modal_open();
        ui.horizontal(|ui| {
            busca_mudou = ui.add(line(&mut self.search).hint_text(tr("Search…")).desired_width(ui.available_width() - 24.0)).changed();
            // Botão "X" pra limpar a busca sem precisar de backspace.
            if !modal_aberta && !self.search.is_empty() && craft_icons::ui::close_button(ui, tr("Clear")).clicked() {
                self.search.clear();
                busca_mudou = true;
            }
        });
        if busca_mudou {
            self.reset_selection_for_filter_change();
        }
        ui.add_space(6.0);

        self.rekey_warning_ui(ui);
        // A gravação do cofre falhou e a mudança continua só na memória: o aviso fica enquanto o cofre estiver
        // sujo (independe do `err`, que outras ações limpam) e a pessoa tenta de novo daqui.
        if let Some(save_error) = self.save_err.clone().filter(|_| self.is_dirty()) {
            ui.label(egui::RichText::new(tr("Unsaved changes")).strong().color(skin.danger));
            ui.label(egui::RichText::new(save_error).small().color(skin.danger));
            ui.horizontal(|ui| {
                if self.write_wait.is_none() && pill(ui, tr("Save"), true).clicked() {
                    self.disk_merge_streak = 0;
                    self.request_save();
                }
                if self.lock_blocked && pill(ui, tr("Lock without saving"), false).clicked() {
                    self.lock();
                }
                if self.quit_blocked && pill(ui, tr("Quit without saving"), false).clicked() {
                    self.force_quit = true;
                    self.quit.store(true, Ordering::Relaxed);
                }
            });
            ui.add_space(6.0);
        } else {
            self.quit_blocked = false;
            self.lock_blocked = false;
        }
        // "Saving…" só quando a gravação demora: sem isso, a de cofre pequeno piscaria a cada edição.
        let writing = self.save_busy_now();
        if writing {
            let since = *self.write_started.get_or_insert_with(std::time::Instant::now);
            let wait = std::time::Duration::from_millis(300);
            if since.elapsed() >= wait {
                ui.label(egui::RichText::new(tr("Saving…")).small().weak());
            } else {
                ctx.request_repaint_after(wait.saturating_sub(since.elapsed()));
            }
        } else {
            self.write_started = None;
        }
        if let Some(e) = &self.err {
            ui.label(egui::RichText::new(format!("{}: {e}", tr("Error"))).color(skin.danger));
            ui.add_space(6.0);
        }

        // `rows` já é a lista visível (busca, filtros e pasta aplicados por `in_view`): a ordem dela é a que o Shift
        // e o Ctrl+A usam.
        let view: Vec<&Row> = rows.iter().collect();
        let visible_ids: Vec<String> = view.iter().map(|row| row.id.clone()).collect();

        // Item 030-2: o limite superior da área da lista fica EXPLÍCITO — a linha cortada pelo rolamento
        // aparece entre a régua e o rodapé (dentro da área dela), não como uma lasca solta sob a busca.
        // A régua é SEMPRE desenhada (revisão 2, item E: sumia quando a lista ficava vazia e a lista
        // pulava 3 px ao digitar) e é só PINTURA, sem nó de acessibilidade: `Role::Separator` não
        // existe no accesskit 0.25.1 e um Splitter habilitado anunciaria um divisor redimensionável
        // que não redimensiona nada. O rótulo "Item list" mora no CONTÊINER das linhas, logo abaixo.
        ui.add_space(2.0);
        let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), egui::Sense::hover());
        ui.painter().hline(rect.x_range(), rect.center().y, ui.visuals().widgets.noninteractive.bg_stroke);

        // O rodapé (a barra da seleção ou a contagem) reserva o espaço dele ANTES da lista: com muitos itens o
        // `ScrollArea` tomava toda a altura e a barra desenhada depois caía fora da janela. O painel de baixo mede
        // a barra; a lista rola só no que sobra. A folga no topo (8) é para a linha cortada pelo rolamento não
        // encostar na contagem (pedido 030, item 2).
        // Item 030-3: com um diálogo modal aberto o rodapé SAI DA FRENTE — invisível e inerte. O espaço
        // continua reservado (o layout não muda de um quadro para o outro) e os widgets saem da árvore
        // de acessibilidade: nem a contagem nem a barra pingam atrás do diálogo.
        // (O `modal_aberta` já veio computado lá em cima, para o "×" da busca.)
        let footer = egui::containers::Panel::bottom("selection_footer")
            .resizable(false)
            .frame(egui::Frame::NONE.inner_margin(egui::Margin { left: 0, right: 0, top: 8, bottom: 4 }))
            .show(ui, |ui| {
                if modal_aberta {
                    ui.set_invisible();
                }
                if self.selection.is_empty() {
                    // O rodapé conta o cofre inteiro (não o que o popup/busca deixou na tela).
                    ui.label(egui::RichText::new(format!("{}: {}", tr("Items"), self.items.len())).small().weak());
                } else {
                    self.selection_bar(ui);
                }
            });
        // O toast é desenhado ACIMA deste painel (ver `footer`): em janela estreita a barra da
        // seleção quebra em duas linhas e o aviso cobria "Clear selection" por 3,5 s.
        self.footer_rect = Some(footer.response.rect);

        if view.is_empty() {
            if self.items.is_empty() {
                ui.label(egui::RichText::new(tr("empty — copy something")).weak());
            } else {
                // Há itens no cofre, mas os filtros/busca/pasta escondem todos: diz o porquê e oferece o
                // "Limpar" (some quando nada está escondendo — aí é só a pasta vazia, com os chips acima).
                let (por_filtro, por_busca, por_pasta) = (!self.filters.is_clear(), !self.search.is_empty(), self.folder_filter.is_some());
                let motivo = match (por_filtro, por_busca, por_pasta) {
                    (true, false, false) => tr("No items match these filters"),
                    (false, true, false) => tr("No items match the search"),
                    (false, false, true) => tr("No items in this folder"),
                    _ => tr("No items match the search, folder and filters"),
                };
                ui.label(egui::RichText::new(motivo).weak());
                if (por_filtro || por_busca || por_pasta) && ghost(ui, tr("Clear")).clicked() {
                    self.filters.clear();
                    self.search.clear();
                    self.set_folder_filter(None);
                }
            }
        } else {
            egui::ScrollArea::vertical().show(ui, |ui| {
                // O contêiner das linhas é o nó nomeado da lista (revisão 2, item E): o leitor de
                // tela anuncia a LISTA ("Item list") com as linhas dentro; a régua acima é pintura
                // decorativa, sem nó.
                let linhas = ui.vertical(|ui| {
                    for row in view {
                        let selected = self.selection.contains(&row.id);
                        // A linha marcada NÃO é lavada em nenhum tema (revisão 2, item A: o modelo do teste
                        // é gama e qualquer lavado muda o fundo sob o subtítulo fraco; o destaque é a barra
                        // + contorno, pintados fora do Frame). O estado de seleção vai também na árvore de
                        // acessibilidade pelo `selectable_label`.
                        let fill =
                            if selected { crate::theme::selected_row_fill(skin.accent, ui.visuals().dark_mode) } else { egui::Color32::TRANSPARENT };
                        let linha = egui::Frame::NONE
                            .fill(fill)
                            .corner_radius(egui::CornerRadius::same(6))
                            .inner_margin(egui::Margin::symmetric(5, 3))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    // ★ agora é BOTÃO: liga/desliga o favorito (o oficial
                                    // faz isso pelo editor, que passa no updateItem).
                                    let star = if row.favorite { "★" } else { "☆" };
                                    let star_ink = if row.favorite { skin.accent } else { skin.muted };
                                    if ghost_ink(ui, star, star_ink).on_hover_text(tr("Favorite")).clicked() {
                                        self.toggle_favorite(&row.id);
                                    }
                                    ui.vertical(|ui| {
                                        let title = ui.selectable_label(
                                            selected,
                                            egui::RichText::new(format!("{} {}", kind_icon(row.kind), row.name)).strong(),
                                        );
                                        if title.clicked() {
                                            let modifiers = ui.input(|i| i.modifiers);
                                            self.row_click(&row.id, &visible_ids, modifiers);
                                        }
                                        if let Some(s) = &row.summary {
                                            ui.label(egui::RichText::new(s).small().weak());
                                        }
                                        // TOTP ao vivo: código + contagem (o repaint de
                                        // 500ms já está ligado quando há algum).
                                        if let Some(secret) = &row.totp {
                                            // Base32 crua ou link `otpauth://` gravado: o código sai do `secret` do
                                            // link, como no formulário e no Android.
                                            match totp_list_code(secret) {
                                                Ok(code) => {
                                                    ui.horizontal(|ui| {
                                                        ui.label(egui::RichText::new(code.code.clone()).monospace().strong());
                                                        ui.label(
                                                            egui::RichText::new(format!("{}{}", code.seconds_remaining, tr("s"))).small().weak(),
                                                        );
                                                        if ghost(ui, tr("TOTP")).on_hover_text(tr("Copy")).clicked() {
                                                            // código é efêmero, mas marcar
                                                            // exclusão de histórico não custa
                                                            if clipboard::copy_secret(code.code, &self.clearing).is_ok() {
                                                                self.copied(&row.name);
                                                            }
                                                        }
                                                    });
                                                }
                                                Err(Some(text)) => {
                                                    ui.label(egui::RichText::new(text).small().color(skin.danger));
                                                }
                                                // Segredo vazio não tem o que explicar.
                                                Err(None) => {}
                                            }
                                        }
                                        // Ações do item: ghost buttons (transparentes até
                                        // o hover), como no local-pdf. Copiar usuário/senha
                                        // só existe em login (os outros tipos não têm).
                                        ui.horizontal_wrapped(|ui| {
                                            if row.kind == vault::ItemKind::Login
                                                && row.username.is_some()
                                                && ghost(ui, tr("Username")).on_hover_text(tr("Copy")).clicked()
                                                && let Some((user, _, _)) = self.raw.as_ref().and_then(|r| vault::login_triple(r, &row.id))
                                            {
                                                // usuário não é segredo: cópia simples
                                                if arboard::Clipboard::new().and_then(|mut c| c.set_text(user)).is_ok() {
                                                    self.copied(&row.name);
                                                }
                                            }
                                            if row.kind == vault::ItemKind::Login
                                                && ghost(ui, tr("Password")).on_hover_text(tr("Copy")).clicked()
                                                && let Some((_, pass, _)) = self.raw.as_ref().and_then(|r| vault::login_triple(r, &row.id))
                                                && clipboard::copy_secret(pass, &self.clearing).is_ok()
                                            {
                                                self.copied(&row.name);
                                            }
                                            if ghost(ui, tr("Attachments")).clicked() {
                                                self.attach_item = Some(row.id.clone());
                                                self.attach_path.clear();
                                            }
                                            if ghost(ui, tr("Edit")).clicked() {
                                                self.open_edit_form(&row.id);
                                            }
                                            if ghost(ui, tr("Delete"))
                                                .on_hover_text(tr("The item goes to the Trash, where you can restore it."))
                                                .clicked()
                                            {
                                                // Confirmação: exclusão é reversível só na
                                                // lixeira — clique sem querer não apaga.
                                                self.delete_ask = Some((row.id.clone(), row.name.clone()));
                                            }
                                        });
                                    });
                                });
                            });
                        if selected {
                            // O contorno e a barra de fora do Frame: o `Frame::stroke` entra na conta da
                            // margem e a linha marcada crescia 2 px (marcar/desmarcar mexia a lista toda).
                            let rect = linha.response.rect;
                            ui.painter().rect_stroke(rect, 6.0, crate::theme::selected_row_stroke(skin.accent), egui::StrokeKind::Inside);
                            let barra = egui::Rect::from_min_size(rect.left_top() + egui::vec2(1.0, 4.0), egui::vec2(3.0, rect.height() - 8.0));
                            ui.painter().rect_filled(barra, 2.0, crate::theme::selected_row_bar(skin.accent));
                        }
                        ui.separator();
                    }
                });
                linhas.response.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::List, true, tr("Item list")));
            });
        }
        // O teclado da seleção é lido DEPOIS dos popups deste quadro (o ⋯, os filtros e o menu de mover do rodapé):
        // o `any_popup_open` do egui só enxerga o popup que já se desenhou no pass atual.
        self.selection_keys(ctx, &visible_ids);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The copy of the app that tries the OpenGL driver runs `main` down to that line, so nothing may come
    /// before it: the single-instance lock, there, would call the window of the app that is open.
    #[test]
    fn main_answers_the_opengl_probe_first() {
        assert_eq!(craft_platform::graphics::main_answers_first(include_str!("main.rs")), Ok(()));
    }

    /// Each line of the message, in each language.
    #[test]
    fn the_message_of_a_window_that_never_opens_is_translated() {
        for code in i18n::LANGUAGES {
            i18n::set_language(code);
            let _ = FailureText::default().translated(|source| {
                assert!(code == "en" || i18n::tr_text(source) != source, "{code}: no translation of {source:?}");
                String::new()
            });
        }
        i18n::set_language("en");
    }

    /// The language of the settings holds before there is a window: for the message above, the tray menu and the
    /// first frame. The record goes to the settings folder, and nowhere without one.
    #[test]
    fn the_launch_speaks_the_language_of_the_settings() {
        let folder = std::env::temp_dir().join("local-keys-launch");
        for (code, title, add) in [("pt-br", "O {app} não abriu", "Adicionar"), ("en", "{app} could not start", "Add")] {
            let prefs = Prefs::new(code, craft_icons::ThemeMode::System);
            let launch = format!("{:?}", launch(craft_platform::graphics::answer_opengl_probe(), &prefs, &folder));
            assert!(launch.contains(title), "{code}: {launch}");
            assert!(launch.contains("graphics.log"), "{launch}");
            assert!(launch.contains("OpenGlProbe"), "{launch}");
            assert_eq!(i18n::tr("Add"), add);
        }
        let prefs = Prefs::new("en", craft_icons::ThemeMode::System);
        let relative = format!("{:?}", launch(craft_platform::graphics::answer_opengl_probe(), &prefs, Path::new("local-keys")));
        assert!(!relative.contains("graphics.log"), "a relative folder leaves the file wherever the app was started from: {relative}");
    }

    /// A second start asks the first one to show itself and goes no further; the first asks nothing. Tried on
    /// the function and not on the program: run without the guard, the program would open its window.
    #[cfg(windows)]
    #[test]
    fn a_second_start_calls_the_first() {
        let folder = std::env::temp_dir().join(format!("local-keys-instance-{}", std::process::id()));
        let flag = folder.join("show.flag");
        let first = single_instance(&folder);
        assert!(matches!(first, Instance::First(Some(_))));
        assert!(!flag.exists(), "the first start called itself");
        assert!(matches!(single_instance(&folder), Instance::Second));
        assert!(flag.exists(), "the first was not called");
        drop(first);
        assert!(matches!(single_instance(&folder), Instance::First(Some(_))), "the lock ends with its holder");
        std::fs::remove_dir_all(&folder).expect("temp dir");
    }

    /// The last vault's path is written beside `state.json` and renamed over it: a hard link to the old file still
    /// has the old text, which a write in place would have changed.
    #[test]
    fn the_last_vault_is_remembered_in_a_whole_file() {
        let folder = std::env::temp_dir().join(format!("local-keys-state-{}", std::process::id()));
        let (file, link) = (folder.join("state.json"), folder.join("link.json"));
        remember_last_path(&file, "first.tkeys");
        std::fs::hard_link(&file, &link).expect("a link to the old file");
        remember_last_path(&file, "second.tkeys");
        assert!(std::fs::read_to_string(&file).expect("the new file").contains("second.tkeys"));
        assert!(std::fs::read_to_string(&link).expect("the old file").contains("first.tkeys"), "the file was written in place");
        std::fs::remove_dir_all(&folder).expect("temp dir");
    }

    #[cfg(windows)]
    #[test]
    fn the_tray_glyph_has_every_size_and_contrasts_with_the_taskbar() {
        assert_eq!(TRAY_ART.check(), Ok(()));
    }

    /// O `.tkeys` do argv vira o cofre da tela de desbloqueio; flags e outros arquivos não.
    #[test]
    fn argv_reconhece_o_caminho_tkeys() {
        assert_eq!(vault_from_args(["C:/cofres/meu.tkeys"]), Some("C:/cofres/meu.tkeys".to_string()));
        assert_eq!(vault_from_args(["/home/a/Meu Cofre.TKEYS"]), Some("/home/a/Meu Cofre.TKEYS".to_string()));
        // o primeiro `.tkeys` vence; o que vem antes e não é cofre é ignorado
        assert_eq!(vault_from_args(["--x", "nota.txt", "a.tkeys", "b.tkeys"]), Some("a.tkeys".to_string()));
        // sem cofre: nada (a tela abre no último usado)
        assert_eq!(vault_from_args(Vec::<String>::new()), None);
        assert_eq!(vault_from_args(["nota.txt", "tkeys", "a.tkeys.bak"]), None);
    }

    /// Trancar o cofre zera os filtros da lista (o próximo abre sem filtro nenhum ligado).
    #[test]
    fn lock_clears_the_list_filters() {
        let mut app = KeysApp::bare(Prefs::default());
        app.filters = filters::Filters { kind: filters::KindFilter::Cards, only: filters::Only { favorites: true, totp: true, attachments: false } };
        app.selection.toggle("a");
        app.selection_anchor = Some("a".into());
        assert!(!app.filters.is_clear());
        app.lock();
        assert!(app.filters.is_clear(), "trancar deixa os filtros limpos");
        assert!(app.selection.is_empty(), "trancar limpa a seleção da lista");
        assert!(app.selection_anchor.is_none());
    }

    /// O tooltip de um nome muito longo quebra em linhas curtas, sem partir um caractere de acento ou emoji.
    #[test]
    fn o_tooltip_de_nome_longo_quebra_em_linhas_curtas() {
        let nome = "Pasta de arquivamento do departamento de transporte e logística 🚗".repeat(3);
        let texto = tooltip_curto(&nome, 32);
        for linha in texto.lines() {
            assert!(linha.chars().count() <= 32, "linha com {} caracteres", linha.chars().count());
        }
        assert_eq!(texto.lines().count(), 7, "198 caracteres em linhas de 32");
        assert_eq!(nome.replace('\n', ""), texto.replace('\n', ""), "o tooltip não perde nem repete caractere");
        assert_eq!(tooltip_curto("Curta", 32), "Curta", "nome curto fica inteiro");
    }

    /// O caminho dos diálogos de junção fica legível: cabe, inteiro; não cabe, corta NO MEIO
    /// (unidade+usuário de um lado, nome do arquivo do outro) — o `.truncate()` do egui cortava
    /// no fim, exatamente onde está o nome do arquivo (pedido 030, item 1).
    #[test]
    fn o_caminho_longo_corta_no_meio_e_o_curto_fica_inteiro() {
        let curto = r"C:\cofres\meu.tkeys";
        assert_eq!(caminho_do_meio(curto, 56), curto, "caminho curto não se mexe");

        let longo = r"C:\Users\Hades\AppData\Local\Temp\opencode\keys-prints-030\cofre-outro.tkeys";
        let resumido = caminho_do_meio(longo, 56);
        assert!(resumido.chars().count() <= 56, "o resumido passa do orçamento: {resumido}");
        assert!(resumido.contains('…'), "o resumido não tem reticência: {resumido}");
        assert!(resumido.starts_with(r"C:\Users"), "o resumido perdeu o começo: {resumido}");
        assert!(resumido.ends_with("cofre-outro.tkeys"), "o resumido perdeu o nome do arquivo: {resumido}");
        assert!(!resumido.contains("opencode"), "o resumido mantém o meio que devia cortar: {resumido}");

        // o orçamento mínimo corta no fim, sempre dentro do pedido
        for orcamento in 1..=56 {
            let resumido = caminho_do_meio(longo, orcamento);
            assert!(resumido.chars().count() <= orcamento, "orçamento {orcamento}: '{resumido}' tem {} caracteres", resumido.chars().count());
        }
    }

    /// `--finish-update` (o helper de update do Windows, tratado antes de tudo) não é cofre, mesmo
    /// com o caminho da instalação do lado.
    #[test]
    fn argv_do_finish_update_fica_intacto() {
        assert_eq!(vault_from_args(["--finish-update"]), None);
        assert_eq!(vault_from_args(["--finish-update", "C:/Program Files/Local Keys/local-keys.exe"]), None);
    }

    /// A data da lixeira é o único uso de calendário do app (sem crate de
    /// data): confere epoch, virada de ano e um dia comum.
    #[test]
    fn data_da_lixeira_sai_em_dd_mm_aaaa() {
        assert_eq!(date_from_ms(0), "01/01/1970");
        assert_eq!(date_from_ms(1_704_067_200_000), "01/01/2024");
        assert_eq!(date_from_ms(1_700_000_000_000), "14/11/2023");
        // 29/02 de um ano bissexto
        assert_eq!(date_from_ms(1_709_164_800_000), "29/02/2024");
    }

    /// Linux: múltiplos caminhos de anexo chegam separados por `;` — separa,
    /// apara espaços e descarta os vazios (campos tipo "  ;  " viram nada).
    #[test]
    fn caminhos_linux_de_anexos_separam_por_ponto_e_virgula() {
        assert_eq!(split_attachment_paths(" /a/b.png ; /c/d.pdf;;  ; "), vec!["/a/b.png", "/c/d.pdf"]);
        assert!(split_attachment_paths("").is_empty());
        assert!(split_attachment_paths("   ;  ;").is_empty());
        assert_eq!(split_attachment_paths("só-um"), vec!["só-um".to_string()]);
    }

    /// O id do item RECÉM-criado é o primeiro id que não existia antes do
    /// `add_login` (que gera o id internamente).
    #[test]
    fn id_do_item_novo_eh_o_diff_de_ids() {
        let raw = serde_json::json!({ "items": [ { "id": "a" }, { "id": "b" } ] });
        let antes = item_ids(&raw);
        assert_eq!(antes, vec!["a".to_string(), "b".to_string()]);
        assert_eq!(novo_item_id(&raw, &antes), None);

        let raw = serde_json::json!({ "items": [ { "id": "a" }, { "id": "novo" } ] });
        assert_eq!(novo_item_id(&raw, &["a".into()]), Some("novo".to_string()));

        // Vault sem `items`: nada a achar, e não explode.
        assert_eq!(novo_item_id(&serde_json::json!({ "items": [] }), &[]), None);
    }
}
