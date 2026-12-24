//! Trabalho pesado FORA da thread da UI (onda 17 — mesmo desenho do lab-image/
//! lab-player): a thread faz o trabalho caro (Argon2id, PBKDF2 600k, keepass,
//! `fs::read` de arquivo em rede/OneDrive) e devolve **dados prontos** pelo
//! canal; no fim acorda a UI com `ctx.request_repaint()`.
//!
//! Regra do módulo: a thread nunca toca o estado do app (`&mut KeysApp`) — o
//! `JobResult` carrega só o que o `update` precisa pra adotar (sessão, JSON do
//! cofre, itens do import…). Sem lock, sem corrida com o frame.
//!
//! O que NÃO vem pra cá (e por quê): `atomic_write` do cofre ABERTO (gravar o cofre já cifrado são poucos KB e o
//! retorno precisa decidir o estado na hora — falhou a gravação, o app NÃO muda) e o desbloqueio rápido do boot
//! (`crypto::open_with_key` não roda KDF: é AEAD de poucos KB). O cofre EXPORTADO é a exceção: ele carrega anexos e
//! pode ir pra rede/OneDrive, então montar o JSON, cifrar (Argon2id) e gravar acontecem na thread, como os outros
//! exports.

use localkeys_core::merge_other;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender};

use zeroize::Zeroizing;

use crate::{ImportKind, bitwarden_encrypted, bwdecrypt, crypto, import, kdbx, mime_by_ext, vault, vault_export};

/// Cap de anexo do app: 10 MiB. O cofre INTEIRO é regravado (e recifrado) a
/// cada save e o anexo viaja em base64 dentro do JSON — um anexo grande infla
/// toda gravação. O LocalKeys oficial não tem esse limite; aqui é decisão do
/// app (o limite é checado por `metadata()` ANTES de ler o arquivo).
pub const MAX_ATTACHMENT_BYTES: u64 = 10 * 1024 * 1024;

/// O que rodar na thread. Tudo que é segredo viaja dentro de `Zeroizing`.
pub enum Job {
    Unlock {
        path: String,
        password: Zeroizing<String>,
        /// Estado do checkbox "desbloqueio rápido" no momento do clique.
        quick: bool,
    },
    Create {
        path: String,
        password: Zeroizing<String>,
        quick: bool,
    },
    ChangeMaster {
        path: String,
        old: Zeroizing<String>,
        new: Zeroizing<String>,
    },
    Import {
        kind: ImportKind,
        path: String,
        password: Zeroizing<String>,
    },
    ReadAttachment {
        item_id: String,
        source: String,
    },
    SaveAttachment {
        target: String,
        data_b64: String,
    },
    /// Export em claro (JSON/CSV): o texto já está pronto, mas o destino pode
    /// ser rede/OneDrive — gravar aqui evita travar a janela.
    WriteExport {
        target: String,
        text: String,
    },
    /// Cofre NOVO a partir da seleção (unidade 6): monta o JSON com os itens escolhidos e as pastas que eles usam,
    /// cifra com a senha nova (Argon2id) e grava. O cofre inteiro vai por valor (o chamador já o clonou) e a senha
    /// viaja em `Zeroizing`: nada de segredo fica no `Job` depois de rodar.
    ExportVault {
        target: String,
        raw: serde_json::Value,
        ids: Vec<String>,
        password: Zeroizing<String>,
        params: crypto::KdfParams,
    },
    /// Abre o cofre DIFERENTE (somente leitura) com a senha digitada, para juntá-lo ao aberto. O Argon2id roda fora
    /// da UI; a senha viaja em `Zeroizing` e morre com o job.
    MergeOtherOpen {
        path: String,
        password: Zeroizing<String>,
    },
    /// Calcula a junção de outro cofre no aberto (regra do núcleo em `merge_other`): num cofre grande o JSON inteiro
    /// custa, então roda fora da UI. Nenhum arquivo é gravado nem alterado.
    MergeOther {
        path: String,
        base: serde_json::Value,
        other: serde_json::Value,
    },
}

impl Job {
    /// The job writes a file the person asked for: closing the app before it ends would leave none, or half of one.
    pub fn writes_a_file(&self) -> bool {
        match self {
            Job::SaveAttachment { .. } | Job::WriteExport { .. } | Job::ExportVault { .. } => true,
            Job::Unlock { .. }
            | Job::Create { .. }
            | Job::ChangeMaster { .. }
            | Job::Import { .. }
            | Job::ReadAttachment { .. }
            | Job::MergeOtherOpen { .. }
            | Job::MergeOther { .. } => false,
        }
    }
}

/// Cofre destrancado pronto pra `adopt` — nada de estado do app aqui.
pub struct Unlocked {
    pub path: String,
    pub raw: serde_json::Value,
    pub session: crypto::SessionKey,
    pub quick: bool,
    /// Tamanho do arquivo lido: o aviso de tamanho ao anexar usa esse número em vez de um `metadata` na UI.
    pub file_bytes: u64,
    /// The fingerprint of the bytes that just decrypted: the baseline the first save compares the file with.
    pub known: localkeys_core::vault_file::Known,
    /// The base of the three-way join with a version changed on disk (computed here, off the interface thread).
    pub base: Box<localkeys_core::disk_merge::Base>,
    /// The bytes that opened, when a mark of an unfinished master-password change sits beside the vault: the
    /// window queues the clean-up with them on the write thread (`None`: no mark).
    pub cleanup: Option<Vec<u8>>,
}

/// Cofre novo: o `.tkeys` já cifrado (a gravação fica na UI).
pub struct Created {
    pub path: String,
    pub file: Vec<u8>,
    pub raw: serde_json::Value,
    pub session: crypto::SessionKey,
    pub quick: bool,
}

/// Cofre recifrado com a senha nova (a gravação fica na UI).
pub struct Renewed {
    pub path: String,
    pub file: Vec<u8>,
}

/// Itens já convertidos pro schema do vault — `vault::push_items` aceita.
pub struct Imported {
    pub items: Vec<serde_json::Value>,
    pub skipped: usize,
}

/// Anexo lido e codificado, pronto pro `vault::add_attachment`.
pub struct AttachmentRead {
    pub item_id: String,
    pub name: String,
    pub mime: &'static str,
    pub size: usize,
    pub data_b64: String,
}

/// O outro cofre decifrado, pronto para a junção (somente leitura).
pub struct OpenedOther {
    pub path: String,
    pub raw: serde_json::Value,
}

/// O cofre juntado + o resumo (a gravação fica na UI, uma só).
pub struct MergeReady {
    pub path: String,
    pub merged: serde_json::Value,
    pub summary: merge_other::MergeSummary,
}

/// Erro de job. A thread não conhece o idioma: o que é traduzível volta como
/// variante e a UI resolve com a chave i18n.
pub enum JobError {
    /// Mensagem pronta em PT (leitura/parse/gravação), como no resto do app.
    Msg(String),
    /// Senha errada / arquivo adulterado → `Key::WrongPassword`.
    WrongPassword,
    /// Anexo acima do cap → `Key::AttachmentTooBig`.
    AttachmentTooBig { name: String },
    /// A seleção do export não virou cofre novo (regra do núcleo): a UI traduz por variante.
    VaultExport(vault_export::ExportVaultError),
    /// O outro cofre escolhido para juntar não é um `.tkeys` (magic/estrutura).
    OtherNotVault,
    /// Não foi possível LER o outro cofre (sumiu, sem permissão, pasta de rede fora do ar) — a mensagem do SO fica
    /// fora da tela; a UI diz o que fazer.
    CouldNotReadOther,
    /// O outro cofre usa uma versão de formato que este build não conhece.
    OtherUnsupportedVersion,
    /// O outro cofre decifrou mas não é um cofre válido (JSON que não parseia).
    OtherInvalid,
    /// A junção foi recusada pela regra do núcleo; a UI traduz por variante.
    MergeOther(merge_other::MergeOtherError),
}

impl From<String> for JobError {
    fn from(msg: String) -> Self {
        JobError::Msg(msg)
    }
}

/// Resultado de um job — exatamente um por job.
pub enum JobResult {
    Unlocked(Result<Unlocked, JobError>),
    Created(Result<Created, JobError>),
    MasterChanged(Result<Renewed, JobError>),
    Imported(Result<Imported, JobError>),
    AttachmentRead(Result<AttachmentRead, JobError>),
    /// `Ok(destino)` quando o anexo foi gravado.
    AttachmentSaved(Result<String, JobError>),
    /// `Ok(destino)` quando o export foi gravado.
    Exported(Result<String, JobError>),
    /// `Ok(destino)` quando o cofre NOVO (`.tkeys`) foi gravado.
    VaultExported(Result<String, JobError>),
    /// O outro cofre abriu (somente leitura) e está pronto para a junção.
    MergeOtherOpened(Result<OpenedOther, JobError>),
    /// O cofre juntado + o resumo, prontos para a tela confirmar e gravar.
    MergeOtherReady(Result<MergeReady, JobError>),
}

/// Um resultado de job com a GERAÇÃO de quem o pediu. A UI guarda a geração do job atual: um resultado de uma
/// geração antiga (o usuário cancelou e o job da rede terminou depois) chega, mas é descartado.
pub struct Sent {
    pub generation: u64,
    pub result: JobResult,
}

/// Sobe a thread do job. `ctx` é um clone do `egui::Context` (Send+Sync): o
/// `request_repaint` no fim do trabalho é o que faz a UI acordar sem input.
/// `writing` is let go when the work is done, or when no thread could start.
pub fn spawn(job: Job, generation: u64, tx: Sender<Sent>, ctx: egui::Context, writing: Option<Arc<()>>) {
    let spawned = std::thread::Builder::new().name("keys-job".into()).spawn(move || {
        let result = run(job);
        drop(writing);
        let _ = tx.send(Sent { generation, result });
        ctx.request_repaint();
    });
    if let Err(e) = spawned {
        // Sem thread o `tx` morre junto: o `drain` vê o canal fechado e limpa
        // o spinner (o app não fica girando pra sempre).
        eprintln!("job: não deu para subir a thread: {e}");
    }
}

/// Drena o canal sem bloquear. Devolve os resultados prontos e se o canal já
/// fechou (thread terminou — normalmente depois de mandar o resultado).
pub fn drain(rx: &Receiver<Sent>) -> (Vec<Sent>, bool) {
    let mut out = Vec::new();
    loop {
        match rx.try_recv() {
            Ok(sent) => out.push(sent),
            Err(std::sync::mpsc::TryRecvError::Empty) => return (out, false),
            Err(std::sync::mpsc::TryRecvError::Disconnected) => return (out, true),
        }
    }
}

fn run(job: Job) -> JobResult {
    match job {
        Job::Unlock { path, password, quick } => JobResult::Unlocked(unlock(&path, &password, quick)),
        Job::Create { path, password, quick } => JobResult::Created(create(&path, &password, quick)),
        Job::ChangeMaster { path, old, new } => JobResult::MasterChanged(change_master(&path, &old, &new)),
        Job::Import { kind, path, password } => JobResult::Imported(import(&kind, &path, &password)),
        Job::ReadAttachment { item_id, source } => JobResult::AttachmentRead(read_attachment(item_id, &source)),
        Job::SaveAttachment { target, data_b64 } => JobResult::AttachmentSaved(save_attachment(target, &data_b64)),
        Job::WriteExport { target, text } => JobResult::Exported(write_export(target, &text)),
        Job::ExportVault { target, raw, ids, password, params } => JobResult::VaultExported(export_vault(target, &raw, &ids, &password, params)),
        Job::MergeOtherOpen { path, password } => JobResult::MergeOtherOpened(open_other(&path, &password)),
        Job::MergeOther { path, base, other } => JobResult::MergeOtherReady(join_other(path, &base, &other)),
    }
}

fn crypto_err(e: crypto::CryptoError) -> JobError {
    match e {
        crypto::CryptoError::Decrypt => JobError::WrongPassword,
        other => JobError::Msg(other.to_string()),
    }
}

/// Lê o arquivo AQUI (OneDrive/pasta de rede trava igual ao Explorer) e roda o
/// Argon2id — os ~300 ms que antes congelavam a janela.
fn unlock(path: &str, password: &str, quick: bool) -> Result<Unlocked, JobError> {
    let file = std::fs::read(path).map_err(|e| JobError::Msg(format!("{path}: {e}")))?;
    let (plaintext, session) = crypto::open_vault(password, &file).map_err(crypto_err)?;
    let raw = serde_json::from_slice::<serde_json::Value>(&plaintext).map_err(|_| JobError::Msg("vault não é JSON válido".into()))?;
    let base = Box::new(localkeys_core::disk_merge::Base::of(&raw));
    // The file just decrypted, so it is a good vault: an unfinished clean-up of a password change uses it, on the
    // write thread (in turn with the saves and with a password change still being written).
    let cleanup = localkeys_core::rekey::has_mark(std::path::Path::new(path)).then(|| file.clone());
    Ok(Unlocked {
        cleanup,
        path: path.to_string(),
        raw,
        session,
        quick,
        file_bytes: file.len() as u64,
        known: localkeys_core::vault_file::Known::of(&file),
        base,
    })
}

/// Deriva a chave e devolve o `.tkeys` cifrado pronto; a gravação atômica fica
/// no retorno (poucos KB — e é ela que decide se o app adota o cofre novo).
fn create(path: &str, password: &str, quick: bool) -> Result<Created, JobError> {
    let (file, session) = crypto::create_vault(password, vault::EMPTY_VAULT.as_bytes()).map_err(crypto_err)?;
    let raw = serde_json::from_str::<serde_json::Value>(vault::EMPTY_VAULT).map_err(|e| JobError::Msg(format!("semente do cofre inválida: {e}")))?;
    Ok(Created { path: path.to_string(), file, raw, session, quick })
}

/// Argon2id 2× (decifra com a antiga, recifra com a nova): ~600 ms fora da UI.
fn change_master(path: &str, old: &str, new: &str) -> Result<Renewed, JobError> {
    if new.is_empty() {
        return Err(JobError::Msg("a nova master password não pode ser vazia".into()));
    }
    let file = std::fs::read(path).map_err(|e| JobError::Msg(format!("falha ao ler '{path}': {e}")))?;
    let renewed = crypto::change_password(old, new, &file).map_err(crypto_err)?;
    Ok(Renewed { path: path.to_string(), file: renewed })
}

/// Lê e decifra/parseia o arquivo escolhido. É o job mais caro: PBKDF2 com
/// 600k iterações (Bitwarden) e o Argon2id interno do keepass levam segundos.
fn import(kind: &ImportKind, path: &str, password: &str) -> Result<Imported, JobError> {
    let (items, skipped) = match kind {
        ImportKind::Kdbx => kdbx::import(path, password).map(|entries| (import::kdbx_to_items(&entries), 0))?,
        ImportKind::Bitwarden => {
            let text = std::fs::read_to_string(path).map_err(|e| format!("falha ao ler '{path}': {e}"))?;
            // Export cifrado: decifra ANTES de mapear (o parse espera o mesmo
            // JSON claro do export não-cifrado).
            let clear = if bitwarden_encrypted(&text) { bwdecrypt::decrypt_export(&text, password)? } else { text };
            let report = import::parse_bitwarden_json(&clear)?;
            (report.items, report.skipped_card_identity)
        }
        ImportKind::Csv => {
            let text = std::fs::read_to_string(path).map_err(|e| format!("falha ao ler '{path}': {e}"))?;
            (import::parse_csv_items(&text), 0)
        }
    };
    Ok(Imported { items, skipped })
}

/// `metadata()` antes de ler: um anexo de 2 GB é recusado sem tocar o conteúdo.
fn read_attachment(item_id: String, source: &str) -> Result<AttachmentRead, JobError> {
    use base64::Engine as _;

    let name = file_name_of(source);
    let meta = std::fs::metadata(source).map_err(|e| JobError::Msg(format!("falha ao ler '{source}': {e}")))?;
    if too_big(meta.len()) {
        return Err(JobError::AttachmentTooBig { name });
    }
    let bytes = std::fs::read(source).map_err(|e| JobError::Msg(format!("falha ao ler '{source}': {e}")))?;
    let data_b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
    Ok(AttachmentRead { item_id, name, mime: mime_by_ext(source), size: bytes.len(), data_b64 })
}

/// Writes beside the target and renames over it, as the vault is written: a full disk or a process that ends halfway
/// leaves the old file, and a write that fails leaves no copy of a secret behind.
fn write_whole(target: &str, bytes: &[u8]) -> Result<(), JobError> {
    vault::atomic_write(std::path::Path::new(target), bytes).map_err(|e| JobError::Msg(format!("falha ao gravar '{target}': {e}")))
}

/// Decodifica o base64 e grava — a escrita em pasta de rede também trava.
fn save_attachment(target: String, data_b64: &str) -> Result<String, JobError> {
    use base64::Engine as _;

    let bytes = base64::engine::general_purpose::STANDARD.decode(data_b64).map_err(|_| JobError::Msg("anexo com base64 inválido".into()))?;
    write_whole(&target, &bytes)?;
    Ok(target)
}

/// Grava o texto do export (já pronto) no destino escolhido.
fn write_export(target: String, text: &str) -> Result<String, JobError> {
    write_whole(&target, text.as_bytes())?;
    Ok(target)
}

/// O cofre NOVO da seleção (unidade 6): a regra do núcleo escolhe os itens/pastas, o `create_vault_with` cifra com a
/// senha nova e o `atomic_write` grava (tmp + rename; a exportação nunca toca o cofre aberto).
fn export_vault(target: String, raw: &serde_json::Value, ids: &[String], password: &str, params: crypto::KdfParams) -> Result<String, JobError> {
    let json = vault_export::vault_from_items(raw, ids).map_err(JobError::VaultExport)?;
    let (file, _session) = crypto::create_vault_with(password, json.as_bytes(), params).map_err(crypto_err)?;
    vault::atomic_write(std::path::Path::new(&target), &file).map_err(JobError::Msg)?;
    Ok(target)
}

/// Abre o outro cofre (junção da unidade 7) com a senha digitada: lê, roda o Argon2id e parseia. O arquivo não é
/// alterado.
fn open_other(path: &str, password: &str) -> Result<OpenedOther, JobError> {
    let file = std::fs::read(path).map_err(|_| JobError::CouldNotReadOther)?;
    let plain = match crypto::open_vault(password, &file) {
        Ok((plain, _)) => plain,
        Err(crypto::CryptoError::BadFormat) => return Err(JobError::OtherNotVault),
        Err(crypto::CryptoError::UnsupportedVersion(_)) => return Err(JobError::OtherUnsupportedVersion),
        Err(error) => return Err(crypto_err(error)),
    };
    let raw = serde_json::from_slice(&plain).map_err(|_| JobError::OtherInvalid)?;
    Ok(OpenedOther { path: path.to_string(), raw })
}

/// Junta o outro cofre no aberto pela regra do núcleo; devolve o cofre novo + o resumo. Nada é gravado.
fn join_other(path: String, base: &serde_json::Value, other: &serde_json::Value) -> Result<MergeReady, JobError> {
    let (merged, summary) = merge_other::merge_other(base, other).map_err(JobError::MergeOther)?;
    Ok(MergeReady { path, merged, summary })
}

/// Nome do arquivo pro anexo (o caminho inteiro não vai pro cofre).
fn file_name_of(path: &str) -> String {
    std::path::Path::new(path).file_name().and_then(|n| n.to_str()).map(str::to_string).unwrap_or_else(|| "anexo".to_string())
}

/// Regra do cap, isolada pra ter teste sem tocar em disco.
fn too_big(len: u64) -> bool {
    len > MAX_ATTACHMENT_BYTES
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A adoção vive no `KeysApp` (precisa de janela/eframe), então o que se
    /// testa aqui é o mecanismo puro: o canal entrega o resultado, sinaliza o
    /// fim e a thread do job realmente devolve dados prontos.
    #[test]
    fn drain_entrega_o_resultado_e_sinaliza_o_fim() {
        let (tx, rx) = std::sync::mpsc::channel();
        let (done, closed) = drain(&rx);
        assert!(done.is_empty());
        assert!(!closed);

        let sent = tx.send(Sent { generation: 3, result: JobResult::MasterChanged(Ok(Renewed { path: "cofre.tkeys".into(), file: vec![1, 2, 3] })) });
        assert!(sent.is_ok());

        let (done, closed) = drain(&rx);
        assert_eq!(done.len(), 1);
        assert_eq!(done[0].generation, 3, "a geração vem junto do resultado");
        assert!(!closed);

        drop(tx);
        let (done, closed) = drain(&rx);
        assert!(done.is_empty());
        assert!(closed, "canal sem remetente tem de ser reportado como fechado");
    }

    #[test]
    fn ler_o_outro_cofre_que_sumiu_e_um_erro_proprio() {
        // Caminho que não existe (nem pasta): a leitura falha e o motivo NÃO é a mensagem do SO com o caminho.
        let missing = crate::scratch::folder("que-nao-existe").join("cofre.tkeys");
        let _ = std::fs::remove_file(&missing);
        let error = open_other(&missing.display().to_string(), "senha").err().expect("ler o que não existe falha");
        assert!(matches!(error, JobError::CouldNotReadOther), "erro próprio, não a mensagem crua do SO");
    }

    #[test]
    fn spawn_devolve_o_resultado_pelo_canal() {
        let dir = crate::scratch::folder("job");
        let _ = std::fs::create_dir_all(&dir);
        let target = dir.join("anexo.bin");
        let target_str = target.display().to_string();

        let (tx, rx) = std::sync::mpsc::channel();
        spawn(
            Job::SaveAttachment {
                target: target_str.clone(),
                data_b64: "aGk=".into(), // "hi"
            },
            1,
            tx,
            egui::Context::default(),
            None,
        );
        let result = rx.recv_timeout(std::time::Duration::from_secs(10));
        match result {
            Ok(Sent { generation: 1, result: JobResult::AttachmentSaved(Ok(written)) }) => assert_eq!(written, target_str),
            Ok(_) => panic!("job devolveu a variante errada"),
            Err(e) => panic!("job não respondeu: {e}"),
        }
        assert_eq!(std::fs::read(&target).ok().as_deref(), Some(b"hi".as_slice()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Closing the app over any of these would leave no file.
    #[test]
    fn the_jobs_that_write_a_file_say_so() {
        let target = String::new;
        assert!(Job::SaveAttachment { target: target(), data_b64: String::new() }.writes_a_file());
        assert!(Job::WriteExport { target: target(), text: String::new() }.writes_a_file());
        assert!(!Job::ReadAttachment { item_id: String::new(), source: target() }.writes_a_file());
    }

    /// An attachment and an export replace the file whole: a hard link to the old one still has the old text, which a
    /// write in place would have changed. One that fails leaves the old file, and no copy of a secret beside it.
    #[test]
    fn an_attachment_and_an_export_never_write_over_the_file() {
        let writes: [fn(String) -> Result<String, JobError>; 2] = [|target| save_attachment(target, "aGk="), |target| write_export(target, "hi")];
        for write in writes {
            let folder = crate::scratch::folder("replaced");
            std::fs::create_dir_all(&folder).expect("temp dir");
            let (file, link) = (folder.join("out.txt"), folder.join("link.txt"));
            std::fs::write(&file, "old").expect("the old file");
            std::fs::hard_link(&file, &link).expect("a link to it");
            assert!(write(file.display().to_string()).is_ok());
            assert_eq!(std::fs::read(&file).expect("the file"), b"hi");
            assert_eq!(std::fs::read(&link).expect("the old file"), b"old", "the file was written in place");
            // A folder where the file goes: refused, and nothing stays beside it.
            let refused = folder.join("folder");
            std::fs::create_dir_all(refused.join("inside")).expect("temp dir");
            assert!(write(refused.display().to_string()).is_err());
            assert_eq!(std::fs::read_dir(&folder).expect("the folder").count(), 3, "something was left beside the file");
        }
    }

    #[test]
    fn cap_de_anexo_aceita_o_limite_e_recusa_acima() {
        assert!(!too_big(0));
        assert!(!too_big(MAX_ATTACHMENT_BYTES));
        assert!(too_big(MAX_ATTACHMENT_BYTES + 1));
    }

    #[test]
    fn anexo_pequeno_e_lido_e_codificado() {
        let dir = crate::scratch::folder("anexo");
        let _ = std::fs::create_dir_all(&dir);
        let src = dir.join("nota.txt");
        assert!(std::fs::write(&src, b"oi").is_ok());

        match read_attachment("item-1".into(), &src.display().to_string()) {
            Ok(read) => {
                assert_eq!(read.item_id, "item-1");
                assert_eq!(read.name, "nota.txt");
                assert_eq!(read.mime, "text/plain");
                assert_eq!(read.size, 2);
                assert_eq!(read.data_b64, "b2k=");
            }
            Err(_) => panic!("anexo pequeno deveria ser lido"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
