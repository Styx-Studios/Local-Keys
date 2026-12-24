//! Gravação do cofre FORA da thread da interface (item 5): serializar, selar e o `atomic_write` do `.tkeys`
//! rodam numa thread própria, uma gravação por vez.
//!
//! Regras do módulo:
//! - A thread só recebe dados prontos ([`Write`]): o `serde_json::Value` do retrato e a cópia de escrita da
//!   chave ([`localkeys_core::crypto::SaveKey`]) — **nunca a senha**. Ela não conhece o `KeysApp`.
//! - Quem chama mantém **um pedido em andamento**: o segundo só começa depois do [`Done`] do primeiro, então
//!   dois saves nunca abrem o mesmo arquivo ao mesmo tempo.
//! - O resultado volta por canal e a thread acorda a UI com `request_repaint()`; o [`Tag`] diz de quem é.
//! - A chave do pedido se apaga (`Zeroizing`) assim que o retrato é selado: a gravação em si não segura
//!   segredo nenhum.
//!
//! O que NÃO vem pra cá: a criação de cofre novo (arquivo de poucos bytes) e o journal do keyring — os dois
//! continuam como estavam.

use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Condvar, Mutex};

use localkeys_core::disk_merge::Base;
use localkeys_core::rekey::{self, RekeyCleanup};
use localkeys_core::vault_file::{self, Known, SaveError};
use localkeys_core::{crypto::SaveKey, vault};

/// De quem é o resultado: o save do cofre aberto (com a versão da memória retratada) ou uma ordem especial
/// (trocar a senha, sincronizar, copiar). `epoch` identifica a SESSÃO do cofre: um resultado de um cofre que
/// já foi trancado/trocado chega com a época antiga e é ignorado.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tag {
    Snapshot {
        epoch: u64,
        version: u64,
    },
    /// Sincronizar ou copiar: o resultado só vale na sessão que pediu.
    Special {
        epoch: u64,
    },
    /// A troca de senha: o arquivo recifrado. Mesmo de uma sessão antiga, o resultado ok ainda invalida a chave
    /// do desbloqueio rápido (ela vem do salt antigo).
    Rekey {
        epoch: u64,
    },
    /// The clean-up a master-password change left unfinished ([`Body::CleanUp`]). Its result is about the disk,
    /// not a session: it counts whichever vault is open when it comes back.
    CleanUp,
}

/// O conteúdo do arquivo.
pub enum Body {
    /// Retrato do cofre: serializa e sela na thread com a cópia da chave (que morre depois do selo).
    Vault { raw: serde_json::Value, key: SaveKey },
    /// The vault already sealed under a NEW master password (the change re-encrypts it in its job). Its file is
    /// saved with [`rekey::save_rekeyed`]: the `.bak` becomes a copy of it, never the old-password file.
    Rekeyed(Vec<u8>),
    /// Not a write of the vault: the clean-up a master-password change left unfinished, with the bytes of the vault
    /// that just opened (`rekey::resolve_pending`). It goes through this thread because it writes beside the vault:
    /// it never runs together with a save or with the next password change, which waits its turn here.
    CleanUp(Vec<u8>),
}

/// Uma gravação: o conteúdo e os destinos, na ordem.
pub struct Write {
    pub body: Body,
    pub targets: Vec<PathBuf>,
    /// Confere cada arquivo gravado lendo de volta e comparando byte a byte (o "a cópia abre" da sincronização).
    pub verify: bool,
    /// The open vault's file among the targets, with what this session last read or wrote there: that target is
    /// refused if another program changed it. A [`Body::Vault`] goes through [`vault_file::save_vault`], which
    /// keeps the previous (verified) state as `.bak`; a [`Body::Rekeyed`] goes through [`rekey::save_rekeyed`]
    /// whether guarded or not, which makes the `.bak` a copy of the new vault. Filled by the app when the write
    /// leaves the queue, so it is always the latest fingerprint, never the one of when the write was queued.
    pub guard: Option<Guard>,
}

/// The open vault's file and what is known to be in it. `None`: nothing, so no check; an ordinary save then
/// makes no `.bak`, while a master-password change still rewrites or deletes it.
#[derive(Clone, Debug)]
pub struct Guard {
    pub path: PathBuf,
    pub expect: Option<Known>,
}

/// Why a write failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WriteError {
    /// The open vault's file changed on disk since this session read or wrote it: nothing was written. For
    /// the save of the open vault the app then joins that version into memory and saves again
    /// (`KeysApp::absorb_disk_change`); a special order (sync, password change) shows the error.
    ChangedOnDisk,
    Failed(String),
}

impl WriteError {
    /// What the window shows (translated on the interface thread).
    pub fn message(&self) -> String {
        match self {
            WriteError::ChangedOnDisk => crate::i18n::tr(CHANGED_ON_DISK).to_string(),
            WriteError::Failed(message) => message.clone(),
        }
    }
}

/// The message of [`WriteError::ChangedOnDisk`]: the English source of the i18n catalogues (a constant, so
/// the catalogue test in `i18n.rs` checks it by name).
pub const CHANGED_ON_DISK: &str = "the vault file changed on disk (another program or another copy wrote it), so it was not overwritten; your changes are still here: save a copy to another file, or lock without saving and open the vault again";

/// What the window says when the save found the vault changed on disk and joined that version with the
/// changes made here (`disk_merge`), then saved the result; the counts of what came in follow.
pub const DISK_MERGED: &str =
    "the vault file had changed on disk (another copy or another program wrote it); it was merged with your changes and saved";

/// The start of the refusal when the version on disk could not be joined (the reason follows).
pub const DISK_NOT_MERGED: &str = "the vault file changed on disk and was not overwritten";

/// The end of that refusal: the changes are still in memory, and the way to keep both versions.
pub const DISK_WAY_OUT: &str = "your changes are still here: use “Save a copy to a synced folder…” to keep them in another file, then “Merge another vault…” to bring in the version on disk";

/// The way out when the file kept changing while it was saved: wait, or take the changes to another file and
/// sync the two.
pub const DISK_WAY_OUT_BUSY: &str = "your changes are still here: wait for the other copy to finish writing and press Save again, or use “Save a copy to a synced folder…” and then “Sync with another copy…” with the file on disk";

/// What the window says while the clean-up after a master-password change is unfinished (the reasons follow).
pub const REKEY_PENDING: &str = "the master password was changed, but files beside the vault may still open with the old password and could not be removed; Local Keys tries again each time this vault is unlocked, or you can delete them yourself";

/// What the window says when the disk shows a password change's clean-up unfinished and this run of the app has
/// no detail of the last try (it was restarted since).
pub const REKEY_PENDING_ON_DISK: &str = "the clean-up after a master password change of this vault is not finished: a file beside it may still open with the old password; unlock the vault for Local Keys to try again";

/// What the window says when a master-password change wrote the vault but could not read it back to check it
/// (the reason follows): the old-password backup was kept on purpose, so it must not be deleted yet.
pub const REKEY_UNVERIFIED: &str = "the vault was saved with the new master password but could not be checked; the backup with the old password was kept: open the vault with the new password before deleting it";

/// O resultado de uma gravação: o tamanho do arquivo (o último, quando a ordem grava mais de um).
pub struct Done {
    pub tag: Tag,
    pub result: Result<u64, WriteError>,
    /// The fingerprint of the bytes written (every target gets the same bytes): what the open vault's file
    /// now holds when it was one of the targets.
    pub known: Option<Known>,
    /// The fingerprint of the vault written ([`Body::Vault`] only): the base of the next join with a version
    /// changed on disk.
    pub base: Option<Base>,
    /// How far the clean-up of a master-password change got, at the change ([`Body::Rekeyed`]) or later, at an
    /// unlock ([`Body::CleanUp`]; `None` there: nothing was pending): the window must say when a file beside the
    /// vault may still open with the old password.
    pub rekey: Option<RekeyCleanup>,
}

struct InFlight {
    tag: Tag,
    rx: Receiver<Done>,
}

/// O canal do pedido em andamento. Um por app (`KeysApp::write`), usado só na thread da interface.
pub struct Writer {
    inflight: Option<InFlight>,
    gate: Arc<Gate>,
}

impl Writer {
    pub fn new() -> Self {
        Self { inflight: None, gate: Arc::new(Gate::default()) }
    }

    /// Um pedido por vez: o chamador garante que [`Self::poll`] já devolveu o anterior.
    pub fn start(&mut self, write: Write, tag: Tag, ctx: egui::Context) -> Result<(), String> {
        // A vault under a new key is the password change's alone: its result handling (quick-unlock key, the
        // clean-up warning) lives under `Tag::Rekey`.
        debug_assert!(
            !matches!(write.body, Body::Rekeyed(_)) || matches!(tag, Tag::Rekey { .. }),
            "a re-encrypted vault must be written as a password change"
        );
        debug_assert!(matches!(write.body, Body::CleanUp(_)) == matches!(tag, Tag::CleanUp), "a clean-up goes with its own tag");
        let (tx, rx) = std::sync::mpsc::channel();
        let gate = self.gate.clone();
        let spawned = std::thread::Builder::new().name("keys-save".into()).spawn(move || {
            let done = match run(write, &gate) {
                Ok(ran) => Done { tag, result: Ok(ran.size), known: Some(ran.known), base: ran.base, rekey: ran.rekey },
                Err(error) => Done { tag, result: Err(error), known: None, base: None, rekey: None },
            };
            let _ = tx.send(done);
            ctx.request_repaint();
        });
        spawned.map_err(|error| format!("não deu para subir a thread da gravação: {error}"))?;
        self.inflight = Some(InFlight { tag, rx });
        Ok(())
    }

    /// O resultado do pedido em andamento, se já chegou (sem bloquear).
    pub fn poll(&mut self) -> Option<Done> {
        let inflight = self.inflight.as_ref()?;
        match inflight.rx.try_recv() {
            Ok(done) => {
                self.inflight = None;
                Some(done)
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => None,
            // Thread morreu sem mandar o resultado (falha ao subir é outro caminho): não deixa a UI esperando.
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                let tag = inflight.tag;
                self.inflight = None;
                Some(Done {
                    tag, result: Err(WriteError::Failed("a gravação terminou sem resultado".into())), known: None, base: None, rekey: None
                })
            }
        }
    }

    /// Espera o pedido em andamento terminar (a espera do fechamento do app e das operações transacionais).
    /// Sem pedido, devolve `None`. A thread sempre manda um resultado; se ela morreu, o canal fecha e o erro
    /// volta na hora.
    pub fn wait(&mut self) -> Option<Done> {
        let inflight = self.inflight.take()?;
        match inflight.rx.recv() {
            Ok(done) => Some(done),
            Err(_) => Some(Done {
                tag: inflight.tag,
                result: Err(WriteError::Failed("a gravação terminou sem resultado".into())),
                known: None,
                base: None,
                rekey: None,
            }),
        }
    }

    /// [`Self::wait`] for no longer than `limit`. `None` also when the time ran out: the request goes on, and its
    /// result still comes.
    pub fn wait_for(&mut self, limit: std::time::Duration) -> Option<Done> {
        let inflight = self.inflight.as_ref()?;
        match inflight.rx.recv_timeout(limit) {
            Ok(done) => {
                self.inflight = None;
                Some(done)
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => None,
            // The thread is gone without an answer: `poll` says so.
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => self.poll(),
        }
    }

    pub fn is_busy(&self) -> bool {
        self.inflight.is_some()
    }

    /// Ponto de teste: a próxima gravação para antes do `atomic_write` até o teste liberar. Só existe nos
    /// testes — sem `armed`, o `checkpoint` da thread é uma função que volta na hora.
    #[cfg(test)]
    pub(crate) fn hold_next(&self, count: usize) -> Hold {
        let mut state = self.gate.lock();
        state.armed += count;
        Hold { gate: self.gate.clone() }
    }

    /// A gravação está parada no ponto de espera do teste?
    #[cfg(test)]
    pub(crate) fn held_for_test(&self) -> bool {
        self.gate.lock().held
    }
}

impl Default for Writer {
    fn default() -> Self {
        Self::new()
    }
}

/// What a write that succeeded leaves for the interface thread. For a [`Body::CleanUp`], which writes no vault,
/// `size` is 0 and `known` is the bytes that opened: the window reads neither for that tag, only `rekey`.
struct Ran {
    size: u64,
    known: Known,
    base: Option<Base>,
    rekey: Option<RekeyCleanup>,
}

fn run(write: Write, gate: &Gate) -> Result<Ran, WriteError> {
    let mut base = None;
    let mut new_key = false;
    let sealed = match write.body {
        Body::CleanUp(opened) => {
            gate.checkpoint();
            let mut cleanup = None;
            for target in &write.targets {
                if let Some(done) = rekey::resolve_pending(target, &opened) {
                    cleanup = Some(done);
                }
            }
            return Ok(Ran { size: 0, known: Known::of(&opened), base: None, rekey: cleanup });
        }
        Body::Rekeyed(file) => {
            new_key = true;
            file
        }
        Body::Vault { mut raw, key } => {
            // The digest of exactly what is written goes into the root: a faithful desktop write.
            base = Some(localkeys_core::disk_merge::seal_digest(&mut raw));
            let bytes = serde_json::to_vec(&raw).map_err(|error| WriteError::Failed(error.to_string()))?;
            let sealed = key.seal(&bytes).map_err(|error| WriteError::Failed(error.to_string()))?;
            drop(bytes);
            // A chave morre AQUI: a parte lenta (gravar centenas de MB) não segura segredo nenhum.
            drop(key);
            sealed
        }
    };
    gate.checkpoint();
    let mut size = 0;
    let mut cleanup: Option<RekeyCleanup> = None;
    for target in &write.targets {
        let guarded = write.guard.as_ref().filter(|guard| &guard.path == target);
        match guarded {
            // A new master password: no file under the old one may stay beside the vault, guarded or not.
            _ if new_key => match rekey::save_rekeyed(target, &sealed, guarded.and_then(|guard| guard.expect.as_ref())) {
                // A change has one target; an unfinished clean-up is never hidden behind a finished one.
                Ok(rekeyed) => {
                    if matches!(cleanup, None | Some(RekeyCleanup::Done)) {
                        cleanup = Some(rekeyed.cleanup);
                    }
                }
                Err(SaveError::ChangedOnDisk) => return Err(WriteError::ChangedOnDisk),
                Err(SaveError::Io(message)) => return Err(WriteError::Failed(message)),
            },
            Some(guard) => match vault_file::save_vault(target, &sealed, guard.expect.as_ref()) {
                Ok(_) => {}
                Err(SaveError::ChangedOnDisk) => return Err(WriteError::ChangedOnDisk),
                Err(SaveError::Io(message)) => return Err(WriteError::Failed(message)),
            },
            None => vault::atomic_write(target, &sealed).map_err(WriteError::Failed)?,
        }
        if write.verify {
            let written = std::fs::read(target).map_err(|error| WriteError::Failed(format!("falha ao ler '{}': {error}", target.display())))?;
            if written != sealed {
                return Err(WriteError::Failed(format!("a cópia '{}' não confere com o que foi gravado", target.display())));
            }
        }
        size = sealed.len() as u64;
    }
    Ok(Ran { size, known: Known::of(&sealed), base, rekey: cleanup })
}

/// O portão do teste (e um no-op em produção): a gravação para antes do `atomic_write` enquanto o teste
/// segura, para provar que a interface continua andando com o save em curso.
#[derive(Default)]
struct Gate {
    state: Mutex<GateState>,
    cv: Condvar,
}

#[derive(Default)]
struct GateState {
    armed: usize,
    held: bool,
    released: usize,
}

impl Gate {
    fn lock(&self) -> std::sync::MutexGuard<'_, GateState> {
        self.state.lock().unwrap_or_else(|poison| poison.into_inner())
    }

    fn checkpoint(&self) {
        let mut state = self.lock();
        if state.armed == 0 {
            return;
        }
        state.armed -= 1;
        state.held = true;
        self.cv.notify_all();
        while state.released == 0 {
            state = self.cv.wait(state).unwrap_or_else(|poison| poison.into_inner());
        }
        state.released -= 1;
        state.held = false;
        self.cv.notify_all();
    }
}

#[cfg(test)]
pub(crate) struct Hold {
    gate: Arc<Gate>,
}

#[cfg(test)]
impl Hold {
    /// Espera a gravação chegar no ponto de espera (com prazo: um teste que nunca chega ali falha, não trava).
    pub(crate) fn wait_until_held(&self) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        let mut state = self.gate.lock();
        while !state.held {
            assert!(std::time::Instant::now() < deadline, "a gravação não chegou no ponto de espera no prazo");
            state = self.gate.cv.wait_timeout(state, std::time::Duration::from_millis(20)).unwrap_or_else(|poison| poison.into_inner()).0;
        }
    }

    pub(crate) fn release(&self) {
        let mut state = self.gate.lock();
        state.released += 1;
        self.gate.cv.notify_all();
    }
}

#[cfg(test)]
impl Drop for Hold {
    /// Soltar o `Hold` libera a gravação (um teste que falha antes do `release` não deixa a thread presa).
    fn drop(&mut self) {
        self.release();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn save_key() -> SaveKey {
        localkeys_core::crypto::create_vault_with("qa", b"{}", localkeys_core::crypto::KdfParams { m_cost: 8, t_cost: 1, p_cost: 1 })
            .expect("sessão de teste")
            .1
            .save_key()
    }

    fn dir(name: &str) -> PathBuf {
        crate::scratch::folder(name)
    }

    /// A thread grava o retrato selado; o resultado traz o tamanho do arquivo e a chave do pedido já morreu.
    #[test]
    fn uma_gravacao_sela_e_grava_na_thread() {
        let dir = dir("thread");
        std::fs::create_dir_all(&dir).expect("pasta do teste");
        let path = dir.join("cofre.tkeys");
        let mut writer = Writer::new();
        let raw = serde_json::json!({"version": 1, "folders": [], "items": []});
        writer
            .start(
                Write { body: Body::Vault { raw, key: save_key() }, targets: vec![path.clone()], verify: false, guard: None },
                Tag::Snapshot { epoch: 1, version: 7 },
                egui::Context::default(),
            )
            .expect("sobe a thread");
        let done = writer.wait().expect("resultado");
        assert_eq!(done.tag, Tag::Snapshot { epoch: 1, version: 7 });
        let size = done.result.expect("grava");
        assert_eq!(std::fs::read(&path).expect("arquivo").len() as u64, size);
        assert!(!writer.is_busy());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Gravação que falha (pasta que não existe) volta como erro e não deixa `.tmp` para trás.
    #[test]
    fn gravacao_que_falha_volta_com_erro() {
        let dir = dir("falha");
        let path = dir.join("sem-pasta").join("cofre.tkeys");
        let mut writer = Writer::new();
        let raw = serde_json::json!({"version": 1, "folders": [], "items": []});
        writer
            .start(
                Write { body: Body::Vault { raw, key: save_key() }, targets: vec![path], verify: false, guard: None },
                Tag::Special { epoch: 0 },
                egui::Context::default(),
            )
            .expect("sobe a thread");
        let done = writer.wait().expect("resultado");
        assert_eq!(done.tag, Tag::Special { epoch: 0 });
        assert!(done.result.is_err(), "sem pasta não grava");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A thread that is gone without an answer ends the wait at once, as a failure, and the next write can start.
    #[test]
    fn a_dead_thread_ends_the_wait_with_a_limit() {
        let mut writer = Writer::new();
        let (gone, rx) = std::sync::mpsc::channel();
        drop(gone);
        writer.inflight = Some(InFlight { tag: Tag::Special { epoch: 3 }, rx });
        let started = std::time::Instant::now();
        let done = writer.wait_for(std::time::Duration::from_secs(60)).expect("an answer");
        assert!(started.elapsed() < std::time::Duration::from_secs(30));
        assert_eq!(done.tag, Tag::Special { epoch: 3 });
        assert!(done.result.is_err() && !writer.is_busy());
        assert!(writer.wait_for(std::time::Duration::from_secs(60)).is_none(), "nothing to wait for");
    }

    /// O portão segura a gravação até o `release` (é o que o teste de UI usa para provar que a janela anda
    /// com o save em curso).
    #[test]
    fn o_portao_segura_a_gravacao_ate_o_release() {
        let dir = dir("portao");
        std::fs::create_dir_all(&dir).expect("pasta do teste");
        let path = dir.join("cofre.tkeys");
        let mut writer = Writer::new();
        let hold = writer.hold_next(1);
        let raw = serde_json::json!({"version": 1, "folders": [], "items": []});
        writer
            .start(
                Write { body: Body::Vault { raw, key: save_key() }, targets: vec![path.clone()], verify: false, guard: None },
                Tag::Special { epoch: 0 },
                egui::Context::default(),
            )
            .expect("sobe a thread");
        hold.wait_until_held();
        assert!(!path.exists(), "a gravação espera o teste liberar");
        assert!(writer.is_busy());
        hold.release();
        assert!(writer.wait().is_some_and(|done| done.result.is_ok()));
        assert!(path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A vault under a new key sent as anything but a password change is a bug caught in debug builds.
    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "a re-encrypted vault must be written as a password change")]
    fn a_rekeyed_body_outside_a_password_change_is_refused() {
        let write = Write { body: Body::Rekeyed(Vec::new()), targets: Vec::new(), verify: false, guard: None };
        let _ = Writer::new().start(write, Tag::Special { epoch: 0 }, egui::Context::default());
    }

    /// A conferência de cópia compara o arquivo lido de volta com o que foi gravado.
    #[test]
    fn a_conferencia_aceita_o_arquivo_gravado() {
        let dir = dir("verify");
        std::fs::create_dir_all(&dir).expect("pasta do teste");
        let path = dir.join("copia.tkeys");
        let mut writer = Writer::new();
        let raw = serde_json::json!({"version": 1, "folders": [], "items": []});
        writer
            .start(
                Write { body: Body::Vault { raw, key: save_key() }, targets: vec![path], verify: true, guard: None },
                Tag::Special { epoch: 0 },
                egui::Context::default(),
            )
            .expect("sobe a thread");
        assert!(writer.wait().is_some_and(|done| done.result.is_ok()));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
