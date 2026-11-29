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
}

/// O conteúdo do arquivo.
pub enum Body {
    /// Retrato do cofre: serializa e sela na thread com a cópia da chave (que morre depois do selo).
    Vault { raw: serde_json::Value, key: SaveKey },
    /// Bytes já selados por quem pediu (a troca de senha recifra no job e devolve o arquivo).
    Sealed(Vec<u8>),
}

/// Uma gravação: o conteúdo e os destinos, na ordem.
pub struct Write {
    pub body: Body,
    pub targets: Vec<PathBuf>,
    /// Confere cada arquivo gravado lendo de volta e comparando byte a byte (o "a cópia abre" da sincronização).
    pub verify: bool,
}

/// O resultado de uma gravação: o tamanho do arquivo (o último, quando a ordem grava mais de um).
pub struct Done {
    pub tag: Tag,
    pub result: Result<u64, String>,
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
        let (tx, rx) = std::sync::mpsc::channel();
        let gate = self.gate.clone();
        let spawned = std::thread::Builder::new().name("keys-save".into()).spawn(move || {
            let result = run(write, &gate);
            let _ = tx.send(Done { tag, result });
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
                Some(Done { tag, result: Err("a gravação terminou sem resultado".into()) })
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
            Err(_) => Some(Done { tag: inflight.tag, result: Err("a gravação terminou sem resultado".into()) }),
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

fn run(write: Write, gate: &Gate) -> Result<u64, String> {
    let sealed = match write.body {
        Body::Sealed(file) => file,
        Body::Vault { raw, key } => {
            let bytes = serde_json::to_vec(&raw).map_err(|error| error.to_string())?;
            let sealed = key.seal(&bytes).map_err(|error| error.to_string())?;
            drop(bytes);
            // A chave morre AQUI: a parte lenta (gravar centenas de MB) não segura segredo nenhum.
            drop(key);
            sealed
        }
    };
    gate.checkpoint();
    let mut size = 0;
    for target in &write.targets {
        vault::atomic_write(target, &sealed)?;
        if write.verify {
            let written = std::fs::read(target).map_err(|error| format!("falha ao ler '{}': {error}", target.display()))?;
            if written != sealed {
                return Err(format!("a cópia '{}' não confere com o que foi gravado", target.display()));
            }
        }
        size = sealed.len() as u64;
    }
    Ok(size)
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
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        std::env::temp_dir().join(format!("localkeys-save-{name}-{nanos}"))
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
                Write { body: Body::Vault { raw, key: save_key() }, targets: vec![path.clone()], verify: false },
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
                Write { body: Body::Vault { raw, key: save_key() }, targets: vec![path], verify: false },
                Tag::Special { epoch: 0 },
                egui::Context::default(),
            )
            .expect("sobe a thread");
        let done = writer.wait().expect("resultado");
        assert_eq!(done.tag, Tag::Special { epoch: 0 });
        assert!(done.result.is_err(), "sem pasta não grava");
        let _ = std::fs::remove_dir_all(&dir);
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
                Write { body: Body::Vault { raw, key: save_key() }, targets: vec![path.clone()], verify: false },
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
                Write { body: Body::Vault { raw, key: save_key() }, targets: vec![path], verify: true },
                Tag::Special { epoch: 0 },
                egui::Context::default(),
            )
            .expect("sobe a thread");
        assert!(writer.wait().is_some_and(|done| done.result.is_ok()));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
