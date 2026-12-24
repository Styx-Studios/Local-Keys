//! Testes de UI sem janela (egui_kittest) da casca da suíte: o botão de tema, a engrenagem, a lupa, as
//! Configurações e a paleta. Nenhum teste toca o config.json real nem a rede.

use std::path::{Path, PathBuf};

use craft_icons::ThemeMode;
use egui::accesskit::{Role, Toggled};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

use crate::prefs::Prefs;

use crate::{FormCustomField, KeysApp, NewKind};

/// What an update, an exit and the end of the Windows session do with work that is not saved.
mod closing;

/// Pasta temporária própria do teste (o `config.json` e o `state.json` de teste vão para lá).
fn scratch(name: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    std::env::temp_dir().join(format!("local-keys-ui-{name}-{nanos}"))
}

fn app(name: &str, prefs: Prefs) -> KeysApp {
    let mut app = KeysApp::bare(prefs);
    // Nunca o config/state do usuário: cada `cargo test` trocaria o último cofre aberto.
    app.config_file = scratch(name).join("config.json");
    app.state_file = scratch(name).join("state.json");
    app
}

/// Um cofre destrancado com itens (favorito ★, não favorito ☆, com TOTP), para os testes verem a tela de verdade.
fn unlocked(name: &str, prefs: Prefs) -> KeysApp {
    let mut app = app(name, prefs);
    let mut raw: serde_json::Value = serde_json::from_str(crate::vault::EMPTY_VAULT).expect("cofre vazio");
    for (item, user, totp) in [("192.168.1.34", "taylor", ""), ("account.matrix.org", "hades66669", "JBSWY3DPEHPK3PXP"), ("1lib.sk", "hades", "")] {
        let form = crate::vault::LoginForm { name: item, username: user, password: "x", totp, url: "", notes: "" };
        crate::vault::add_login(&mut raw, form);
    }
    raw["items"][0]["favorite"] = serde_json::Value::Bool(true);
    app.path = "C:\\Users\\qa\\Desktop\\meu-cofre.tkeys".into();
    app.adopt(crate::crypto::test_session(), raw);
    app
}

/// Um cofre destrancado com um item de CADA tipo (login com TOTP, cartão, identidade, nota), para os
/// testes dos resumos da lista e da edição por tipo.
fn unlocked_kinds(name: &str, prefs: Prefs) -> KeysApp {
    let mut app = app(name, prefs);
    let mut raw: serde_json::Value = serde_json::from_str(crate::vault::EMPTY_VAULT).expect("cofre vazio");
    crate::vault::add_login(
        &mut raw,
        crate::vault::LoginForm { name: "Gmail", username: "joao", password: "x", totp: "JBSWY3DPEHPK3PXP", url: "", notes: "" },
    );
    crate::vault::add_card(
        &mut raw,
        crate::vault::CardForm {
            name: "Nubank",
            cardholder: "João da Silva",
            brand: "Elo",
            number: "6362 9700-0045 7013",
            exp: "01/2027",
            code: "123",
            notes: "",
        },
    );
    crate::vault::add_identity(
        &mut raw,
        crate::vault::IdentityForm {
            name: "Documentos",
            first_name: "João",
            last_name: "Silva",
            email: "joao.silva@exemplo.com",
            phone: "+55 11 90000-0000",
            address: "Rua A, 123",
            notes: "",
        },
    );
    crate::vault::add_note(&mut raw, crate::vault::NoteForm { name: "Lista do mercado", notes: "\n   \ncomprar pão\nlevar o note" });
    app.path = "C:\\Users\\qa\\Desktop\\meu-cofre.tkeys".into();
    app.adopt(crate::crypto::test_session(), raw);
    app
}

/// Um cofre destrancado com [count] logins: a lista fica mais alta que a janela.
fn unlocked_with(count: usize, name: &str, prefs: Prefs) -> KeysApp {
    let mut app = app(name, prefs);
    let mut raw: serde_json::Value = serde_json::from_str(crate::vault::EMPTY_VAULT).expect("cofre vazio");
    for i in 0..count {
        let nome = format!("conta-{i:02}.exemplo.com");
        let form = crate::vault::LoginForm { name: &nome, username: "joao", password: "x", totp: "", url: "", notes: "" };
        crate::vault::add_login(&mut raw, form);
    }
    app.path = "C:\\Users\\qa\\Desktop\\meu-cofre.tkeys".into();
    app.adopt(crate::crypto::test_session(), raw);
    app
}

/// O id do item pelo nome (os helpers de cofre criam com id gerado).
fn item_id(app: &KeysApp, name: &str) -> String {
    app.raw
        .as_ref()
        .and_then(|r| r.get("items"))
        .and_then(|i| i.as_array())
        .and_then(|arr| arr.iter().find(|it| it.get("name").and_then(|v| v.as_str()) == Some(name)))
        .and_then(|it| it.get("id"))
        .and_then(|v| v.as_str())
        .expect("item existe")
        .to_string()
}

/// O texto de um nó: o rótulo, ou o valor quando o texto mora lá (TextRun carrega no valor).
fn node_text(node: &egui_kittest::Node<'_>) -> String {
    if let Some(label) = node.accesskit_node().label() {
        return label.to_string();
    }
    node.accesskit_node().data().value().unwrap_or_default().to_string()
}

// O kittest falha se algum texto da tela cair numa fonte sem o glyph (a "caixinha"): é o guarda dos emojis.
fn harness_wh(app: KeysApp, width: f32, height: f32) -> Harness<'static, KeysApp> {
    Harness::builder().with_size(egui::vec2(width, height)).with_step_dt(1.0 / 60.0).build_ui_state(
        |ui, app: &mut KeysApp| {
            egui_extras::install_image_loaders(ui.ctx());
            // O idioma vale por thread (a interface roda numa só): cada teste fixa o seu a cada quadro.
            crate::i18n::set_language(&app.prefs.language);
            crate::theme::apply(ui.ctx(), app.prefs.mode());
            app.frame(ui);
        },
        app,
    )
}

fn harness_sized(app: KeysApp, width: f32) -> Harness<'static, KeysApp> {
    harness_wh(app, width, 640.0)
}

fn harness(app: KeysApp) -> Harness<'static, KeysApp> {
    harness_sized(app, 480.0)
}

/// Os botões só-ícone da barra de cima, da esquerda para a direita: lupa, tema, engrenagem.
fn bar_buttons(harness: &Harness<'_, KeysApp>) -> Vec<egui::Rect> {
    let mut rects: Vec<egui::Rect> =
        harness.get_all_by_role(Role::Button).map(|node| node.rect()).filter(|rect| rect.min.y < 40.0 && rect.width() < 40.0).collect();
    rects.sort_by(|a, b| a.min.x.total_cmp(&b.min.x));
    rects
}

fn click_at(harness: &mut Harness<'_, KeysApp>, pos: egui::Pos2) {
    let push = |harness: &mut Harness<'_, KeysApp>, event: egui::Event| harness.input_mut().events.push(event);
    push(harness, egui::Event::PointerMoved(pos));
    harness.run_steps(1);
    let button = egui::PointerButton::Primary;
    push(harness, egui::Event::PointerButton { pos, button, pressed: true, modifiers: egui::Modifiers::default() });
    harness.run_steps(1);
    push(harness, egui::Event::PointerButton { pos, button, pressed: false, modifiers: egui::Modifiers::default() });
    harness.run_steps(2);
}

/// Deixa o ponteiro em cima do botão com esse rótulo (o hover do pill é pintado no quadro seguinte).
fn hover_label(harness: &mut Harness<'_, KeysApp>, label: &str) {
    let pos = {
        let node = harness.get_by_label(label);
        node.rect().center()
    };
    harness.input_mut().events.push(egui::Event::PointerMoved(pos));
    harness.run_steps(2);
}

fn click_bar(harness: &mut Harness<'_, KeysApp>, index: usize) {
    let rects = bar_buttons(harness);
    assert_eq!(rects.len(), 3, "a barra tem lupa, tema e engrenagem: {rects:?}");
    click_at(harness, rects[index].center());
}

const SEARCH: usize = 0;
const THEME: usize = 1;
const GEAR: usize = 2;

fn press(harness: &mut Harness<'_, KeysApp>, key: egui::Key, modifiers: egui::Modifiers) {
    for pressed in [true, false] {
        harness.input_mut().events.push(egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers });
    }
    harness.run_steps(2);
}

/// Como [`press`], mas anunciando o estado dos modificadores como o backend do SO faz
/// (`Event::ModifiersChanged`): o app lê `input.modifiers`, não o modificador do evento da tecla.
fn press_with(harness: &mut Harness<'_, KeysApp>, key: egui::Key, modifiers: egui::Modifiers) {
    harness.input_mut().events.push(egui::Event::ModifiersChanged(modifiers));
    press(harness, key, modifiers);
    harness.input_mut().events.push(egui::Event::ModifiersChanged(egui::Modifiers::NONE));
    harness.run_steps(1);
}

/// O clique numa linha da lista, com os modificadores do Ctrl/Shift (o mesmo caminho do ponteiro).
fn click_row(harness: &mut Harness<'_, KeysApp>, name: &str, modifiers: egui::Modifiers) {
    {
        let node = harness.get_by_label_contains(name);
        node.click_modifiers(modifiers);
    }
    harness.run_steps(2);
}

/// Um cofre destrancado com uma pasta a mais (os testes de mover para pasta).
fn unlocked_folder(name: &str, folder: &str, prefs: Prefs) -> KeysApp {
    let mut app = unlocked(name, prefs);
    let mut raw = app.raw.clone().expect("cofre aberto");
    crate::vault::add_folder(&mut raw, folder);
    app.adopt(crate::crypto::test_session(), raw);
    app
}

/// Um cofre destrancado com uma pasta e TODOS os itens já nela (o teste de mover para a pasta em que já estão).
fn unlocked_in_folder(name: &str, folder: &str, prefs: Prefs) -> (KeysApp, String) {
    let mut app = unlocked(name, prefs);
    let mut raw = app.raw.clone().expect("cofre aberto");
    crate::vault::add_folder(&mut raw, folder);
    let folder_id = crate::vault::folders(&raw).into_iter().next().map(|f| f.id).expect("pasta criada");
    if let Some(items) = raw.get_mut("items").and_then(serde_json::Value::as_array_mut) {
        for item in items {
            item["folderId"] = serde_json::Value::String(folder_id.clone());
        }
    }
    app.adopt(crate::crypto::test_session(), raw);
    (app, folder_id)
}

/// O item de um menu (a pasta tem o mesmo nome do chip da toolbar; o do popup é o último da árvore).
fn click_menu_item(harness: &mut Harness<'_, KeysApp>, label: &str) {
    {
        let node = harness.get_all_by_label(label).last().expect("item do menu");
        node.click();
    }
    harness.run_steps(2);
}

/// Clica no BOTÃO com esse rótulo (quando o mesmo texto também é título/heading, como no modal de exportar).
fn click_labelled_button(harness: &mut Harness<'_, KeysApp>, label: &str) {
    {
        let node = harness
            .get_all_by_label(label)
            .find(|node| node.accesskit_node().role() == Role::Button)
            .unwrap_or_else(|| panic!("botão '{label}' não encontrado"));
        node.click();
    }
    harness.run_steps(2);
}

/// Grava o cofre do app no caminho de teste e devolve a contagem de gravações (a base do "uma gravação só").
/// O save roda na thread do cofre (item 5): o `flush_saves` é a mesma espera do fechamento, então o arquivo
/// já está no disco quando o helper volta.
fn persist_now(app: &mut KeysApp) -> usize {
    let raw = app.raw.clone().expect("cofre aberto");
    assert!(app.persist(raw), "o cofre de teste grava: {:?}", app.err);
    app.flush_saves();
    assert!(app.err.is_none(), "o cofre de teste grava: {:?}", app.err);
    app.persist_count
}

/// Espera a gravação do cofre (a thread real) terminar: o teste lê/adota o arquivo depois disto.
fn wait_writes(app: &mut KeysApp) {
    app.flush_saves();
}

/// O mesmo dentro do harness: espera a gravação e roda um quadro para a tela refletir o resultado.
fn wait_writes_in(harness: &mut Harness<'_, KeysApp>) {
    harness.state_mut().flush_saves();
    harness.run_steps(1);
}

/// What [`vault_read_only`] locks so the atomic replace fails: on Windows the vault file itself (a read-only
/// target refuses the rename); on Unix the rename ignores the target's mode, so the vault's folder is locked.
fn write_lock_target(path: &Path) -> &Path {
    if cfg!(unix) { path.parent().expect("pasta do cofre") } else { path }
}

/// Faz a gravação do cofre falhar (a substituição atômica do save é recusada) e devolve as permissões
/// originais, para restaurar quando o teste quiser a gravação de novo.
fn vault_read_only(path: &Path) -> std::fs::Permissions {
    let target = write_lock_target(path);
    let original = std::fs::metadata(target).expect("metadata do alvo").permissions();
    let mut read_only = original.clone();
    read_only.set_readonly(true);
    std::fs::set_permissions(target, read_only).expect("alvo só leitura");
    original
}

/// Restaura as permissões que o [`vault_read_only`] devolveu.
fn vault_writable(path: &Path, original: std::fs::Permissions) {
    std::fs::set_permissions(write_lock_target(path), original).expect("alvo de novo gravável");
}

/// Espera o job (thread real) terminar e drena o resultado, com prazo — o job acorda a UI com `request_repaint`.
fn wait_for_job(harness: &mut Harness<'_, KeysApp>) {
    // O clique que dispara o job é processado no frame: roda um par de frames ANTES de esperar o `job_label`.
    harness.run_steps(2);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while harness.state().job_label.is_some() {
        assert!(std::time::Instant::now() < deadline, "o job não terminou no prazo");
        std::thread::sleep(std::time::Duration::from_millis(20));
        harness.step();
    }
    harness.run_steps(2);
}

fn shot(harness: &mut Harness<'_, KeysApp>, name: &str) {
    if std::env::var_os("LOCALKEYS_QA_RENDER").is_none() {
        return;
    }
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/qa-casca");
    if std::fs::create_dir_all(&directory).is_err() {
        return;
    }
    if let Ok(image) = harness.render() {
        let _ = image.save(directory.join(format!("{name}.png")));
    }
}

/// O botão de tema da barra gira Automático -> Claro -> Escuro -> Automático e grava a escolha.
#[test]
fn the_theme_button_cycles_the_three_modes() {
    let mut harness = harness(app("theme", Prefs::default()));
    assert_eq!(harness.state().prefs.mode(), ThemeMode::System);
    click_bar(&mut harness, THEME);
    assert_eq!(harness.state().prefs.mode(), ThemeMode::Light);
    click_bar(&mut harness, THEME);
    assert_eq!(harness.state().prefs.mode(), ThemeMode::Dark);
    click_bar(&mut harness, THEME);
    assert_eq!(harness.state().prefs.mode(), ThemeMode::System);
    // Cada troca foi gravada: o arquivo de teste (nunca o real) guarda o modo atual.
    let saved = Prefs::load_from(&harness.state().config_file);
    assert_eq!(saved.mode(), ThemeMode::System);
}

/// Uma preferência de tema gravada por versões antigas (id que a casca não conhece) abre no Automático.
#[test]
fn an_old_theme_id_falls_back_to_automatic() {
    let dir = scratch("old-theme");
    std::fs::create_dir_all(&dir).expect("temp dir");
    let file = dir.join("config.json");
    std::fs::write(&file, r#"{"theme":"PunkPrincess","lang":"En"}"#).expect("write config");
    let prefs = Prefs::load_from(&file);
    assert_eq!(prefs.mode(), ThemeMode::System);
    assert_eq!(prefs.language, "en");
}

/// A engrenagem abre as Configurações; lá o idioma troca e o tema vira pelas três opções.
#[test]
fn the_gear_opens_settings_with_language_and_theme() {
    let mut harness = harness(app("gear", Prefs::new("en", ThemeMode::Dark)));
    click_bar(&mut harness, GEAR);
    assert!(harness.state().settings_open);
    harness.get_by_label("About Local Keys");
    shot(&mut harness, "settings-dark");
    harness.get_by_label("Light").click();
    harness.run_steps(2);
    assert_eq!(harness.state().prefs.mode(), ThemeMode::Light);
    shot(&mut harness, "settings-light");
    harness.get_by_label("Automatic").click();
    harness.run_steps(2);
    assert_eq!(harness.state().prefs.mode(), ThemeMode::System);
    // O idioma sai da barra e mora aqui: o combo troca para o português.
    harness.get_by_role(Role::ComboBox).click();
    harness.run_steps(2);
    harness.get_by_label("Português (Brasil)").click();
    harness.run_steps(2);
    assert_eq!(harness.state().prefs.language, "pt-br");
    harness.get_by_label("Sobre o Local Keys");
    // Esc fecha a janela.
    press(&mut harness, egui::Key::Escape, egui::Modifiers::NONE);
    assert!(!harness.state().settings_open);
}

/// A engrenagem abre as Configurações; a caixa "Check for updates at startup" vem marcada e, desmarcada,
/// desliga e grava a verificação do arranque (o check manual continua no mesmo diálogo).
#[test]
fn unchecking_the_startup_update_check_turns_it_off() {
    let mut harness = harness(app("startup-check", Prefs::new("en", ThemeMode::Dark)));
    click_bar(&mut harness, GEAR);
    {
        let checkbox = harness.get_by_label("Check for updates at startup");
        assert_eq!(checkbox.accesskit_node().data().toggled(), Some(Toggled::True), "ligada por padrão");
        checkbox.click_accesskit();
    }
    harness.run_steps(2);
    assert_eq!(harness.get_by_label("Check for updates at startup").accesskit_node().data().toggled(), Some(Toggled::False));
    assert!(!harness.state().prefs.check_updates_at_startup);
    // O caminho de gravação é o mesmo do idioma e do tema: o config.json de teste guarda a escolha.
    let saved = Prefs::load_from(&harness.state().config_file);
    assert!(!saved.check_updates_at_startup);
    // O "Check for Updates…" continua disponível para a verificação manual.
    harness.get_by_label("Check for Updates…");
}

/// A lupa e o Ctrl+K abrem a paleta; Enter roda o comando escolhido.
#[test]
fn the_search_icon_and_ctrl_k_open_the_palette_and_run_a_command() {
    let mut harness = harness(app("palette", Prefs::new("en", ThemeMode::Light)));
    assert!(!harness.state().palette.is_open());
    click_bar(&mut harness, SEARCH);
    assert!(harness.state().palette.is_open());
    shot(&mut harness, "palette-light");
    press(&mut harness, egui::Key::Escape, egui::Modifiers::NONE);
    assert!(!harness.state().palette.is_open());

    press(&mut harness, egui::Key::K, egui::Modifiers::COMMAND);
    assert!(harness.state().palette.is_open());
    harness.input_mut().events.push(egui::Event::Text("about".into()));
    harness.run_steps(2);
    press(&mut harness, egui::Key::Enter, egui::Modifiers::NONE);
    assert!(!harness.state().palette.is_open());
    assert!(harness.state().settings_open, "About abre as Configurações");
}

/// Com o cofre trancado a paleta oferece só destrancar, configurações, atualizações, sobre e sair.
#[test]
fn a_locked_vault_gets_no_vault_commands_in_the_palette() {
    let app = app("locked", Prefs::default());
    assert!(app.locked());
    let ids: Vec<String> = app.commands().into_iter().map(|command| command.id).collect();
    for id in &ids {
        let allowed = id == "vault.unlock" || id.starts_with("settings.") || id.starts_with("help.") || id == "app.exit";
        assert!(allowed, "comando fora do conjunto do cofre trancado: {id}");
    }
    for needed in ["vault.unlock", "settings.open", "help.updates", "help.about", "app.exit"] {
        assert!(ids.iter().any(|id| id == needed), "falta {needed}");
    }
    // Sem caminho nem senha, destrancar aparece mas não roda.
    let unlock = app.commands().into_iter().find(|command| command.id == "vault.unlock").expect("unlock is listed");
    assert!(!unlock.enabled);
}

/// "Exit" na paleta pede o encerramento pelo caminho da bandeja (a flag que o frame vira em Close).
#[test]
fn exit_in_the_palette_raises_the_quit_flag() {
    let mut harness = harness(app("exit", Prefs::new("en", ThemeMode::Dark)));
    press(&mut harness, egui::Key::K, egui::Modifiers::COMMAND);
    harness.input_mut().events.push(egui::Event::Text("exit".into()));
    harness.run_steps(2);
    press(&mut harness, egui::Key::Enter, egui::Modifiers::NONE);
    assert!(harness.state().quit.load(std::sync::atomic::Ordering::Relaxed));
}

/// Os três botões da barra continuam inteiros (sem cobrir "Local Keys") na largura estreita.
#[test]
fn the_top_bar_fits_a_narrow_window() {
    let mut harness = harness_sized(app("narrow", Prefs::new("pt-br", ThemeMode::Light)), 340.0);
    harness.run_steps(2);
    let rects = bar_buttons(&harness);
    assert_eq!(rects.len(), 3);
    for rect in &rects {
        assert!(rect.max.x <= 340.0 && rect.min.x >= 0.0, "botão fora da janela: {rect:?}");
    }
    shot(&mut harness, "narrow-light");
}

/// Na largura mínima os campos da tela de destrancar cabem na janela.
#[test]
fn the_unlock_fields_fit_the_narrow_window() {
    let mut harness = harness_sized(app("unlock-narrow", Prefs::new("pt-br", ThemeMode::Light)), 340.0);
    harness.run_steps(2);
    let fields: Vec<egui::Rect> =
        harness.get_all_by_role(Role::TextInput).chain(harness.get_all_by_role(Role::PasswordInput)).map(|node| node.rect()).collect();
    assert_eq!(fields.len(), 5, "dois caminhos e três senhas: {fields:?}");
    for rect in &fields {
        assert!(rect.min.x >= 0.0 && rect.max.x <= 340.0, "campo fora da janela: {rect:?}");
    }
}

/// A verificação do arranque obedece à opção de Configurações: ligada por padrão, não roda quando a
/// pessoa a desliga. (A decisão é testada isolada: chamá-la de verdade dispara uma consulta de rede.)
#[test]
fn the_startup_update_check_follows_the_preference() {
    let prefs = Prefs::new("en", ThemeMode::Dark);
    assert!(KeysApp::wants_the_startup_update_check(&prefs), "desligada por padrão");
    let prefs = Prefs { check_updates_at_startup: false, ..prefs };
    assert!(!KeysApp::wants_the_startup_update_check(&prefs), "rodaria com a opção desligada");
}

/// Os campos de senha se anunciam pelo rótulo (leitor de tela).
#[test]
fn the_password_fields_have_names() {
    let harness = harness(app("unlock-names", Prefs::new("en", ThemeMode::Dark)));
    let names: Vec<String> = harness.get_all_by_role(Role::PasswordInput).map(|node| node.accesskit_node().label().unwrap_or_default()).collect();
    assert_eq!(names.len(), 3);
    assert!(names.iter().all(|name| !name.is_empty()), "campo de senha sem nome: {names:?}");
}

/// Com o cofre aberto, a paleta inteira fica dentro da janela estreita do teste (o caso do print de
/// 2026-11-20), nos dois eixos.
#[test]
fn the_palette_fits_a_narrow_window_over_the_vault() {
    const HEIGHT: f64 = 640.0;
    for width in [340.0, 500.0] {
        let mut harness = harness_sized(unlocked("palette-narrow", Prefs::new("en", ThemeMode::Dark)), width);
        harness.run_steps(2);
        click_bar(&mut harness, SEARCH);
        let rows: Vec<egui::Rect> = harness.get_all_by_role(Role::ListBoxOption).map(|node| node.rect()).collect();
        assert!(!rows.is_empty());
        for rect in &rows {
            assert!(
                rect.min.x >= 0.0 && rect.max.x <= width && rect.min.y >= 0.0 && rect.max.y <= HEIGHT as f32,
                "linha da paleta fora da janela de {width}: {rect:?}"
            );
        }
    }
}

/// Na largura mínima o caminho do cofre corta antes do "Lock" em vez de passar por baixo dele.
#[test]
fn the_vault_path_stops_before_the_buttons() {
    let mut harness = harness_sized(unlocked("path-narrow", Prefs::new("en", ThemeMode::Light)), 340.0);
    harness.run_steps(2);
    let path = harness.get_by_label_contains("meu-cofre.tkeys").rect();
    let lock = harness.get_by_label("Lock").rect();
    assert!(path.max.x <= lock.min.x, "o caminho {path:?} passa por baixo do Lock {lock:?}");
}

/// O ⋯ do cabeçalho do cofre (o único botão só-ícone da linha do caminho).
fn click_more(harness: &mut Harness<'_, KeysApp>) {
    let rect = harness
        .get_all_by_role(Role::Button)
        .map(|node| node.rect())
        .find(|rect| rect.min.y > 40.0 && rect.min.y < 80.0 && rect.width() < 40.0)
        .expect("o ⋯ está no cabeçalho do cofre");
    click_at(harness, rect.center());
}

/// Importar, exportar e trocar a senha mestra saem da linha de ferramentas e moram no ⋯; criar pasta fica em Pastas.
#[test]
fn rare_vault_actions_live_in_the_more_menu() {
    let mut harness = harness_sized(unlocked("more", Prefs::new("en", ThemeMode::Light)), 340.0);
    harness.run_steps(2);
    for gone in ["Import", "Export", "Change master password", "New folder"] {
        assert!(harness.query_by_label(gone).is_none(), "{gone} ainda está na linha de ferramentas");
    }
    click_more(&mut harness);
    harness.get_by_label("Import…");
    harness.get_by_label("Export…");
    harness.get_by_label("Merge another vault…");
    harness.get_by_label("Change master password…").click();
    harness.run_steps(2);
    assert!(harness.state().change_open);
}

/// Todo diálogo do cofre SEM área de rolagem cabe na janela do teste (340×640): nenhum controle passa
/// da borda em nenhum dos dois eixos. Os formulários de item (que rolam) ficam no teste irmão
/// [`every_form_dialog_keeps_its_chrome_in_the_narrow_window`].
#[test]
fn every_dialog_fits_the_narrow_window() {
    type Open = fn(&mut KeysApp);
    let dialogs: [(&str, Open); 9] = [
        ("new-kind", |app| app.new_kind_open = true),
        ("generator", |app| app.gen_open = true),
        ("change", |app| app.change_open = true),
        ("import", |app| app.import_open = true),
        ("export", |app| app.export_open = true),
        ("folders", |app| app.folders_open = true),
        ("new-folder", |app| app.folder_new_open = true),
        ("trash", |app| app.trash_open = true),
        ("sync", |app| {
            app.sync_plan = Some(crate::SyncPlan {
                other_path: r"C:\Users\joao\OneDrive\cofre.tkeys".into(),
                merged: app.raw.clone().expect("cofre"),
                summary: crate::merge::MergeSummary { added: 1, to_other: 1, ..Default::default() },
                version: app.state_version,
            });
            app.sync_open = true;
        }),
    ];
    const WIDTH: f64 = 340.0;
    const HEIGHT: f64 = 640.0;
    for (name, open) in dialogs {
        let mut app = unlocked("dialogs", Prefs::new("pt-br", ThemeMode::Dark));
        open(&mut app);
        let mut harness = harness_sized(app, WIDTH as f32);
        harness.run_steps(3);
        shot(&mut harness, &format!("dialog-{name}-340"));
        for node in harness.root().children_recursive() {
            let Some(rect) = node.accesskit_node().bounding_box() else { continue };
            if rect.width() > 0.0 {
                assert!(
                    rect.x0 >= 0.0 && rect.x1 <= WIDTH && rect.y0 >= 0.0 && rect.y1 <= HEIGHT,
                    "{name}: {:?} fora da janela: {rect:?}",
                    node.accesskit_node().role()
                );
            }
        }
    }
}

/// Os formulários de item (login, cartão, identidade, nota, item livre) têm área central com rolagem:
/// o conteúdo que passa da dobra existe no LAYOUT além da borda da janela (o ScrollArea pinta só o
/// viewport), então aqui valem duas regras: largura para todos os nós, e altura para o que fica FORA
/// da rolagem — o título, o crachá do tipo e os botões Salvar/Cancelar, que precisam estar sempre à vista.
#[test]
fn every_form_dialog_keeps_its_chrome_in_the_narrow_window() {
    type Open = fn(&mut KeysApp);
    // (nome do print, rótulo do crachá do tipo — o teste roda em pt-br)
    let forms: [(&str, &str, Open); 7] = [
        ("add", "Tipo: Login", |app| app.open_add_form(NewKind::Login)),
        ("add-with-attachments", "Tipo: Login", |app| {
            app.open_add_form(NewKind::Login);
            for name in ["contrato-assinado-2026.pdf", "chave-de-recuperacao.txt"] {
                app.form_attachments.push(pending(name));
            }
        }),
        ("card", "Tipo: Cartão", |app| app.open_add_form(NewKind::Card)),
        ("card-custom", "Tipo: Cartão", |app| {
            app.open_add_form(NewKind::Card);
            app.add_number = "6362970000457013".into();
            app.add_exp = "01/2027".into();
            app.form_custom.push(FormCustomField {
                id: String::new(),
                name: "PIN do cartão".into(),
                value: "1234".into(),
                hidden: true,
                revealed: false,
            });
        }),
        ("identity", "Tipo: Identidade", |app| app.open_add_form(NewKind::Identity)),
        ("note", "Tipo: Nota", |app| app.open_add_form(NewKind::Note)),
        ("free-item", "Tipo: Nota", |app| app.open_add_form(NewKind::FreeItem)),
    ];
    const WIDTH: f64 = 340.0;
    const HEIGHT: f64 = 640.0;
    for (name, badge_label, open) in forms {
        let mut app = unlocked("forms", Prefs::new("pt-br", ThemeMode::Dark));
        open(&mut app);
        let mut harness = harness_sized(app, WIDTH as f32);
        harness.run_steps(3);
        shot(&mut harness, &format!("form-{name}-340"));
        for node in harness.root().children_recursive() {
            let Some(rect) = node.accesskit_node().bounding_box() else { continue };
            if rect.width() > 0.0 {
                assert!(rect.x0 >= 0.0 && rect.x1 <= WIDTH, "{name}: nó fora da largura: {rect:?}");
            }
        }
        // O que fica fora da rolagem (título, crachá do tipo, Salvar, Cancelar) cabe na altura — o
        // conteúdo além da dobra é que rola (só existe além da borda no layout, invisível). Valem TODOS
        // os nós com esses rótulos (o "Adicionar" da barra de fundo entra junto, e também precisa caber).
        for label in ["Adicionar", "Salvar", "Cancelar"] {
            for node in harness.get_all_by_label(label) {
                let rect = node.rect();
                assert!(rect.min.y >= 0.0 && rect.max.y <= HEIGHT as f32, "{name}: {label} fora da janela: {rect:?}");
            }
        }
        let badge = harness.get_by_label_contains(badge_label).rect();
        assert!(badge.min.y >= 0.0 && badge.max.y <= HEIGHT as f32, "{name}: crachá {badge_label} fora da janela: {badge:?}");
    }
}

/// Edição com a troca de tipo pendente (os dois avisos) e uma mensagem de erro: os avisos ficam FIXOS
/// acima da rolagem, então têm de estar no viewport mesmo com o formulário alto, e na janela mínima
/// (340×640) os botões Salvar/Cancelar têm de continuar à vista — a rolagem cobre só o que sobra
/// (revisão 2 do 030, item B).
#[test]
fn the_change_type_form_keeps_its_buttons_in_the_narrow_window() {
    let mut app = unlocked_kinds("change-narrow", Prefs::new("pt-br", ThemeMode::Dark));
    let id = item_id(&app, "Gmail");
    app.open_edit_form(&id);
    app.form_target_kind = Some(crate::vault::ItemKind::Note);
    app.form_err = Some("a gravação falhou".into());
    let mut harness = harness_sized(app, 340.0);
    harness.run_steps(3);
    shot(&mut harness, "form-change-narrow");
    for node in harness.root().children_recursive() {
        let Some(rect) = node.accesskit_node().bounding_box() else { continue };
        if rect.width() > 0.0 {
            assert!(rect.x0 >= 0.0 && rect.x1 <= 340.0, "nó fora da largura: {rect:?}");
        }
    }
    // O aviso da troca de tipo é fixo acima da rolagem: o nó dele tem de estar dentro do viewport
    // (antes, dentro da rolagem, ele sumia num formulário alto).
    let aviso = harness.get_by_label_contains("viram campos personalizados").rect();
    assert!(aviso.min.y >= 0.0 && aviso.max.y <= 640.0, "aviso da troca de tipo fora do viewport: {aviso:?}");
    for label in ["Salvar", "Cancelar"] {
        for node in harness.get_all_by_label(label) {
            let rect = node.rect();
            assert!(rect.min.y >= 0.0 && rect.max.y <= 640.0, "{label} fora da janela: {rect:?}");
        }
    }
}

/// O painel de anexos de um item (aberto pela lista) com nome longo, anexos vivos e apagados: na janela de
/// 500 px e na mínima de 340, título, nomes, tamanho e todos os botões ficam inteiros e dentro da janela,
/// em todos os idiomas do app (os rótulos mudam de tamanho). Na janela larga, cada anexo continua numa
/// linha só (nome ao lado dos botões).
#[test]
fn the_attachments_panel_fits_the_narrow_window() {
    const HEIGHT: f64 = 640.0;
    const ITEM: &str = "Intranet corporativa do grupo com um nome bem comprido";
    const NAMES: [&str; 2] = ["foto-do-documento-de-identidade-2026-frente.jpg", "nota.txt"];
    const TRASHED: &str = "relatorio-anual-assinado-e-carimbado-pelo-contador.pdf";
    // (idioma, título, [Salvar, Excluir anexo, Restaurar, Excluir de vez, Adicionar anexo])
    const LANGS: [(&str, &str, [&str; 5]); 3] = [
        ("en", "Attachments", ["Save", "Delete attachment", "Restore", "Delete forever", "Add attachment"]),
        ("pt-br", "Anexos", ["Salvar", "Excluir anexo", "Restaurar", "Excluir de vez", "Adicionar anexo"]),
        ("es", "Adjuntos", ["Guardar", "Eliminar adjunto", "Restaurar", "Eliminar para siempre", "Añadir adjunto"]),
    ];
    for (lang, title, [save, del, restore, del_forever, add_label]) in LANGS {
        for width in [900.0, 500.0, 340.0] {
            let mut app = app("attachments", Prefs::new(lang, ThemeMode::Dark));
            let mut raw: serde_json::Value = serde_json::from_str(crate::vault::EMPTY_VAULT).expect("cofre vazio");
            crate::vault::add_login(&mut raw, crate::vault::LoginForm { name: ITEM, username: "joao", password: "x", totp: "", url: "", notes: "" });
            let item = raw.get_mut("items").and_then(|i| i.get_mut(0)).expect("item");
            item["attachments"] = serde_json::json!([
                { "id": "a1", "name": NAMES[0], "size": 2048 },
                { "id": "a2", "name": NAMES[1], "size": 12 },
                { "id": "a3", "name": TRASHED, "size": 4096, "deletedAt": 10 }
            ]);
            app.path = "C:\\Users\\qa\\Desktop\\meu-cofre.tkeys".into();
            app.adopt(crate::crypto::test_session(), raw);
            let id = item_id(&app, ITEM);
            app.attach_item = Some(id);
            let mut harness = harness_sized(app, width as f32);
            harness.run_steps(3);
            let case = format!("{lang}/{width}");
            shot(&mut harness, &format!("attachments-panel-{lang}-{width}"));
            let inside = |what: &str, rect: egui::Rect| {
                assert!(rect.min.x >= 0.0 && rect.max.x <= width as f32, "{case}: {what} cortado: {rect:?}");
            };
            inside("título", harness.get_by_label_contains(&format!("{title} — {ITEM}")).rect());
            for name in NAMES {
                let nodes: Vec<_> = harness.get_all_by_label(name).collect();
                assert!(!nodes.is_empty(), "{case}: nome {name} sumiu (truncado demais)");
                for node in &nodes {
                    inside(&format!("nome {name}"), node.rect());
                }
            }
            inside(&format!("nome {TRASHED}"), harness.get_by_label(TRASHED).rect());
            // Um botão por anexo vivo, mais um por anexo na lixeira.
            for (label, expected) in [(save, 2), (del, 2), (restore, 1), (del_forever, 1)] {
                let nodes: Vec<_> = harness.get_all_by_label(label).collect();
                assert_eq!(nodes.len(), expected, "{case}: quantidade de botões {label}");
                for node in &nodes {
                    inside(&format!("botão {label}"), node.rect());
                }
            }
            let add = harness.get_by_label(add_label).rect();
            inside(add_label, add);
            assert!(add.max.y <= HEIGHT as f32, "{case}: fora da altura");
            if width > 500.0 {
                // Janela larga: nome e botões dividem a mesma linha (o tamanho é só para a ordem).
                for (index, name, label) in [(0, NAMES[0], save), (1, NAMES[1], del), (0, TRASHED, restore)] {
                    let text = harness.get_by_label(name).rect();
                    let button = harness.get_all_by_label(label).nth(index).expect("botão").rect();
                    assert!(
                        text.top() <= button.bottom() && button.top() <= text.bottom(),
                        "{case}: {name} e {label} não estão na mesma linha: {text:?} {button:?}"
                    );
                }
            }
        }
    }
}

/// No Windows, cancelar o seletor no diálogo de anexos de um item JÁ SALVO não é erro: nada é anexado,
/// o diálogo continua aberto e a lista de itens não anda (o "Error: choose the attachment file" era
/// desenhado acima dela). O teste abre o diálogo pelo estado (`attach_item`, como o teste do painel),
/// NÃO clica em "Add attachment" — o clique dispararia o rfd real numa thread — e entrega a resposta
/// vazia pela mesma closure (`attach_then`) e pela mesma fila que a thread do `pickers` usa
/// (`push_for_test`), que o frame consome pelo `take`.
#[cfg(windows)]
#[test]
fn cancelling_the_picker_in_a_saved_item_attachments_dialog_is_not_an_error() {
    let mut app = unlocked("attach-cancel", Prefs::new("en", ThemeMode::Dark));
    let id = item_id(&app, "account.matrix.org");
    app.attach_item = Some(id.clone());
    let mut harness = harness(app);
    harness.run_steps(3);
    // Outra linha da lista (o título do diálogo também contém o nome do item deste teste).
    let row_before = harness.get_by_label_contains("192.168.1.34").rect();
    assert!(harness.state().err.is_none(), "o diálogo abre sem erro: {:?}", harness.state().err);

    // A closure que o `add_attachment_from` entrega ao seletor, com a escolha vazia (cancelou).
    let ctx = harness.ctx.clone();
    let then = KeysApp::attach_then(&id, &ctx);
    harness.state().pickers.push_for_test(crate::pickers::Picked { paths: Vec::new(), then });
    harness.run_steps(2);

    assert!(harness.state().err.is_none(), "cancelar o seletor no item salvo não é erro: {:?}", harness.state().err);
    assert!(harness.state().attach_item.is_some(), "o diálogo de anexos continua aberto");
    let row_after = harness.get_by_label_contains("192.168.1.34").rect();
    assert_eq!(row_before, row_after, "a lista de itens não pode mudar de posição/altura");
}

/// Espelho fora do Windows: ali o campo de caminho digitado é a única fonte, então cancelar o seletor
/// com o campo vazio continua sendo erro do usuário — o aviso aparece e a lista de itens desce uma
/// linha. Mesmo fluxo do teste do Windows (sem clicar em "Add attachment"); este não roda no CI do
/// Windows, só no de Linux/macOS.
#[cfg(not(windows))]
#[test]
fn cancelling_the_picker_with_an_empty_typed_path_in_a_saved_item_still_reports_the_error() {
    let mut app = unlocked("attach-cancel-empty", Prefs::new("en", ThemeMode::Dark));
    let id = item_id(&app, "account.matrix.org");
    app.attach_item = Some(id.clone());
    app.attach_path.clear();
    let mut harness = harness(app);
    harness.run_steps(3);
    let row_before = harness.get_by_label_contains("192.168.1.34").rect();
    assert!(harness.state().err.is_none(), "o diálogo abre sem erro: {:?}", harness.state().err);

    let ctx = harness.ctx.clone();
    let then = KeysApp::attach_then(&id, &ctx);
    harness.state().pickers.push_for_test(crate::pickers::Picked { paths: Vec::new(), then });
    harness.run_steps(2);

    let err = harness.state().err.clone().expect("com o campo vazio fora do Windows o aviso aparece");
    assert!(err.contains("choose the attachment file"), "mensagem inesperada: {err:?}");
    let row_after = harness.get_by_label_contains("192.168.1.34").rect();
    assert!(row_after.top() > row_before.top(), "o aviso desloca a lista: {row_before:?} -> {row_after:?}");
}

/// O nó com o foco do teclado neste estado (a árvore do accesskit marca um só).
fn focused_node<'a>(harness: &'a Harness<'_, KeysApp>) -> Option<egui_kittest::Node<'a>> {
    harness.root().children_recursive().find(|node| node.is_focused())
}

/// Os rótulos e traços que desenharam o contorno de foco no último passe (o teste sem janela não vê
/// pixels).
fn focus_rings(harness: &Harness<'_, KeysApp>) -> Vec<(String, egui::Stroke)> {
    crate::pintura::indicadores(&harness.ctx)
}

/// Onde ficou a área visível da rolagem do formulário no último passe (o retângulo já encolhido para
/// o conteúdo, não o teto do `ScrollArea`).
fn form_viewport(harness: &Harness<'_, KeysApp>) -> egui::Rect {
    crate::pintura::viewport_do_form(&harness.ctx).expect("o formulário desenhou a rolagem")
}

/// O retângulo do modal do formulário de item (a `Area` do `egui::Modal`), do último passe.
fn form_modal_rect(harness: &Harness<'_, KeysApp>) -> egui::Rect {
    harness.ctx.memory(|mem| mem.area_rect(egui::Id::unique("form"))).expect("o modal do formulário")
}

/// Roda do mouse [notches] vezes sobre [pos]: com passo negativo o conteúdo sobe (rola para o fim).
fn wheel(harness: &mut Harness<'_, KeysApp>, pos: egui::Pos2, notches: usize, step: f32) {
    harness.input_mut().events.push(egui::Event::PointerMoved(pos));
    harness.run_steps(1);
    for _ in 0..notches {
        harness.input_mut().events.push(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, step),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::default(),
        });
    }
    harness.run_steps(notches);
}

/// Um formulário de criar login com [campos] personalizados (mais alto que a janela), em 480×640.
fn tall_login_form_with(name: &str, campos: usize) -> KeysApp {
    let mut app = unlocked(name, Prefs::new("en", ThemeMode::Dark));
    app.open_add_form(NewKind::Login);
    // Com título o Save fica habilitado (e entra na ordem do Tab).
    app.add_name = "Conta de teste".into();
    for i in 0..campos {
        app.form_custom.push(FormCustomField {
            id: String::new(),
            name: format!("Campo {i}"),
            value: format!("valor {i}"),
            hidden: false,
            revealed: false,
        });
    }
    app
}

/// O caso usual: dois campos personalizados.
fn tall_login_form(name: &str) -> KeysApp {
    tall_login_form_with(name, 2)
}

/// Os botões desenhados à mão (pill/ghost): só eles dependem do app para mostrar o foco.
const HAND_DRAWN: [&str; 5] = ["Add attachment", "Add field", "Generate", "Save", "Cancel"];

/// O Tab percorre o formulário inteiro, do primeiro campo ao Cancel: cada passo fica dentro da
/// janela, e os botões desenhados à mão (Save, Cancel, anexo e "Add field") mostram o contorno de
/// foco — antes só o campo Type tinha contorno.
#[test]
fn tab_walks_the_whole_form_and_every_button_shows_the_focus_ring() {
    let mut harness = harness(tall_login_form("form-tab"));
    harness.run_steps(3);
    let janela = harness.ctx.content_rect();

    let mut vistos: Vec<String> = Vec::new();
    for step in 0..40 {
        press(&mut harness, egui::Key::Tab, egui::Modifiers::NONE);
        let node = focused_node(&harness).unwrap_or_else(|| panic!("passo {step}: o Tab perdeu o foco (vistos: {vistos:?})"));
        let rotulo = node_text(&node);
        let rect = node.rect();
        assert!(janela.contains_rect(rect), "passo {step}: {rotulo:?} focado fora da janela: {rect:?}");
        if HAND_DRAWN.contains(&rotulo.as_str()) {
            let aneis = focus_rings(&harness);
            let traco = aneis.iter().find(|(label, _)| label == &rotulo).map(|(_, traco)| *traco);
            let traco = traco.unwrap_or_else(|| panic!("passo {step}: {rotulo:?} focado sem indicador de foco (aneis: {aneis:?})"));
            // O diálogo engrossa a `selection.stroke` para 1,5 pt (`begin_dialog`); a cor é a
            // `accent_text` do tema (tinta do item marcado e dos anéis), a mesma do traço de seleção
            // dos campos.
            let selecao = harness.ctx.style_of(harness.ctx.theme()).visuals.selection.stroke;
            assert_eq!(
                traco,
                egui::Stroke::new(1.5, selecao.color),
                "passo {step}: o anel de {rotulo:?} não usa o traço de seleção dos campos: {traco:?} vs 1,5×{:?}",
                selecao.color
            );
        }
        vistos.push(rotulo.clone());
        if rotulo == "Cancel" {
            break;
        }
    }
    for label in HAND_DRAWN {
        assert!(vistos.iter().any(|v| v == label), "o Tab não chegou em {label:?}: {vistos:?}");
    }
}

/// PageDown, End, Home e as setas rolam o miolo do formulário (antes só a roda rolava): provado pelo
/// lugar de um campo, não por estado interno. A fixture é alta de propósito para PageDown e End
/// darem em lugares diferentes.
#[test]
fn the_form_scrolls_with_page_home_end_and_arrows() {
    let mut harness = harness(tall_login_form_with("form-keys", 4));
    harness.run_steps(3);
    let viewport = form_viewport(&harness);
    let topo = harness.get_by_label("Title").rect().top();
    let fim = harness.get_by_label("Add field").rect().bottom();
    assert!(fim > viewport.bottom(), "o formulário tem de passar da dobra para haver o que rolar: Add field em {fim}");

    press(&mut harness, egui::Key::PageDown, egui::Modifiers::NONE);
    let apos_pagedown = harness.get_by_label("Title").rect().top();
    assert!(apos_pagedown < topo - 100.0, "PageDown não rolou: Title de {topo} para {apos_pagedown}");

    press(&mut harness, egui::Key::Home, egui::Modifiers::NONE);
    let apos_home = harness.get_by_label("Title").rect().top();
    assert!((apos_home - topo).abs() <= 1.0, "Home não voltou ao topo: Title em {apos_home} (era {topo})");

    press(&mut harness, egui::Key::End, egui::Modifiers::NONE);
    let apos_end = harness.get_by_label("Title").rect();
    assert!(apos_end.bottom() <= viewport.top() + 1.0, "End não rolou até o fim: Title em {apos_end:?}, viewport até {viewport:?}");
    // End foi além do PageDown (a fixture passa da dobra o bastante).
    assert!(apos_end.top() < apos_pagedown - 50.0, "End e PageDown deram no mesmo lugar: {apos_end:?} vs Title em {apos_pagedown}");

    press(&mut harness, egui::Key::Home, egui::Modifiers::NONE);
    let apos_home = harness.get_by_label("Title").rect().top();
    assert!((apos_home - topo).abs() <= 1.0, "Home não voltou ao topo depois do End: Title em {apos_home}");

    press(&mut harness, egui::Key::ArrowDown, egui::Modifiers::NONE);
    let apos_seta = harness.get_by_label("Title").rect().top();
    assert!(apos_seta < topo - 20.0, "a seta para baixo não rolou: Title de {topo} para {apos_seta}");

    press(&mut harness, egui::Key::ArrowUp, egui::Modifiers::NONE);
    let apos_seta = harness.get_by_label("Title").rect().top();
    assert!((apos_seta - topo).abs() <= 1.0, "a seta para cima não voltou: Title em {apos_seta}");

    // Com um botão focado (não é campo de texto), um modificador não é rolagem do miolo.
    harness.get_by_label("Save").focus();
    harness.run_steps(2);
    press_with(&mut harness, egui::Key::End, egui::Modifiers::COMMAND);
    let apos_ctrl_end = harness.get_by_label("Title").rect().top();
    assert!((apos_ctrl_end - topo).abs() <= 1.0, "Ctrl+End rolou o miolo: Title de {topo} para {apos_ctrl_end}");

    // Com o gerador por cima, as teclas não rolam o formulário escondido atrás do véu.
    harness.state_mut().gen_open = true;
    harness.run_steps(2);
    let antes_gerador = harness.get_by_label("Title").rect().top();
    press(&mut harness, egui::Key::PageDown, egui::Modifiers::NONE);
    let com_gerador = harness.get_by_label("Title").rect().top();
    assert!((com_gerador - antes_gerador).abs() <= 1.0, "o PageDown rolou o formulário por baixo do gerador: {antes_gerador} -> {com_gerador}");
}

/// As teclas de rolagem do formulário não vazam por cima de um popup de combo, da paleta (Ctrl+K) ou
/// do prompt do atualizador: esses diálogos são `Area`s que não entram no `top_modal_layer`. Sem
/// nenhum deles por cima, a mesma tecla rola (para o teste não passar no vazio).
#[test]
fn form_scroll_keys_do_not_leak_through_popups_or_the_palette() {
    let mut app = tall_login_form("form-sobreposto");
    // Sem o arquivo do launcher: o prompt do atualizador pode abrir (receita do teste da seleção).
    app.pin_updater_for_test(scratch("form-sobreposto-pins").join("pins.json"));
    let mut harness = harness(app);
    harness.run_steps(3);
    let topo = harness.get_by_label("Title").rect().top();

    // Combo Folder aberto: End não rola o miolo por baixo da lista.
    harness.get_by_label("Folder").click();
    harness.run_steps(2);
    assert!(egui::Popup::is_any_open(&harness.ctx), "o combo Folder não abriu");
    press(&mut harness, egui::Key::End, egui::Modifiers::NONE);
    let depois_popup = harness.get_by_label("Title").rect().top();
    assert!((depois_popup - topo).abs() <= 1.0, "End rolou o miolo por baixo do popup do combo: {topo} -> {depois_popup}");
    press(&mut harness, egui::Key::Escape, egui::Modifiers::NONE);
    harness.run_steps(2);
    assert!(!egui::Popup::is_any_open(&harness.ctx), "o popup do combo não fechou");

    // Paleta (Ctrl+K) por cima: PageDown não rola o miolo.
    press(&mut harness, egui::Key::K, egui::Modifiers::COMMAND);
    harness.run_steps(2);
    assert!(harness.state().palette.is_open(), "a paleta não abriu");
    press(&mut harness, egui::Key::PageDown, egui::Modifiers::NONE);
    let depois_paleta = harness.get_by_label("Title").rect().top();
    assert!((depois_paleta - topo).abs() <= 1.0, "PageDown rolou o miolo por baixo da paleta: {topo} -> {depois_paleta}");
    press(&mut harness, egui::Key::K, egui::Modifiers::COMMAND);
    harness.run_steps(2);
    assert!(!harness.state().palette.is_open(), "a paleta não fechou");

    // Sem nada por cima, a mesma tecla rola o miolo (a fixture não pode ter encolhido a ponto de não
    // haver o que rolar).
    press(&mut harness, egui::Key::PageDown, egui::Modifiers::NONE);
    let rolou = harness.get_by_label("Title").rect().top();
    assert!(rolou < topo - 100.0, "sem popup/paleta o PageDown tinha de rolar: Title de {topo} para {rolou}");

    // Prompt do atualizador (uma `Area` do craft_update) por cima: PageDown não rola o miolo. Antes,
    // volta ao topo e confere que voltou — senão o PageDown não teria para onde ir e o passo passaria
    // no vazio.
    press(&mut harness, egui::Key::Home, egui::Modifiers::NONE);
    let no_topo = harness.get_by_label("Title").rect().top();
    assert!((no_topo - topo).abs() <= 1.0, "o Home não voltou ao topo: Title em {no_topo} (topo {topo})");
    harness.state_mut().updater.offer(fake_release());
    harness.run_steps(2);
    assert!(harness.state().updater.prompt_open(), "o prompt do atualizador não abriu");
    let antes_prompt = harness.get_by_label("Title").rect().top();
    press(&mut harness, egui::Key::PageDown, egui::Modifiers::NONE);
    let com_prompt = harness.get_by_label("Title").rect().top();
    assert!((com_prompt - antes_prompt).abs() <= 1.0, "PageDown rolou o miolo por baixo do prompt do atualizador: {antes_prompt} -> {com_prompt}");
}

/// Tabular um formulário que cabe inteiro não rola nada: o foco só puxa a rolagem quando o widget
/// está fora da área visível.
#[test]
fn tabbing_through_a_short_form_does_not_scroll() {
    let mut app = unlocked("form-curto", Prefs::new("en", ThemeMode::Dark));
    app.open_add_form(NewKind::Note);
    app.add_name = "Recado".into();
    let mut harness = harness(app);
    harness.run_steps(3);
    // O viewport é o retângulo já encolhido para o conteúdo (não o teto do `ScrollArea`).
    let viewport = form_viewport(&harness);
    assert!(viewport.height() < 400.0, "o viewport do formulário curto devia encolher para o conteúdo: {viewport:?}");
    let topo = harness.get_by_label("Title").rect().top();
    let mut ultimo = String::new();
    for _ in 0..12 {
        press(&mut harness, egui::Key::Tab, egui::Modifiers::NONE);
        let node = focused_node(&harness).expect("o Tab perde o foco no formulário curto");
        ultimo = node_text(&node);
        if ultimo == "Cancel" {
            break;
        }
    }
    assert_eq!(ultimo, "Cancel", "o Tab tem de chegar ao Cancel");
    let depois = harness.get_by_label("Title").rect().top();
    assert!((depois - topo).abs() <= 1.0, "tabular um formulário que cabe inteiro rolou: Title de {topo} para {depois}");
}

/// Focar pelo Tab um campo que está fora da dobra traz o campo para dentro da área visível da
/// rolagem (antes a rolagem não acompanhava o foco): cada passo focado fica no viewport do miolo, e
/// o conteúdo sobe no caminho até os campos de baixo. Na volta, Shift+Tab também traz para dentro.
#[test]
fn tabbing_to_a_field_below_the_fold_brings_it_into_the_scroll_viewport() {
    let mut harness = harness(tall_login_form("form-focus-follow"));
    harness.run_steps(3);
    let viewport = form_viewport(&harness);
    let janela = harness.ctx.content_rect();
    let topo_inicial = harness.get_by_label("Title").rect().top();
    // Só o rodapé fixo (Generate/Save/Cancel) vive fora da rolagem; todo o resto tem de estar dentro.
    // A tolerância é a mesma folga de 4 pt do app: um widget rente à borda não dá salto de rolagem.
    let rodape = ["Generate", "Save", "Cancel"];
    let dentro = |rect: egui::Rect| viewport.expand(4.0).contains_rect(rect);

    // Campos que já estão à vista não podem dar salto: no topo, o Tab até o "Add attachment" (que já
    // está na vista) não pode mexer a rolagem. É o que pega o "centraliza qualquer foco".
    let mut chegou_anexo = false;
    for _ in 0..30 {
        press(&mut harness, egui::Key::Tab, egui::Modifiers::NONE);
        let node = focused_node(&harness).expect("o Tab perdeu o foco antes do Add attachment");
        if node_text(&node) == "Add attachment" {
            chegou_anexo = true;
            break;
        }
    }
    assert!(chegou_anexo, "o Tab não chegou ao Add attachment");
    let apos_visivel = harness.get_by_label("Title").rect().top();
    assert!((apos_visivel - topo_inicial).abs() <= 1.0, "tabular campos já visíveis rolou o miolo: Title de {topo_inicial} para {apos_visivel}");

    let mut vistos: Vec<String> = Vec::new();
    for step in 0..40 {
        press(&mut harness, egui::Key::Tab, egui::Modifiers::NONE);
        let node = focused_node(&harness).unwrap_or_else(|| panic!("passo {step}: o Tab perdeu o foco (vistos: {vistos:?})"));
        let rotulo = node_text(&node);
        let rect = node.rect();
        assert!(janela.contains_rect(rect), "passo {step}: {rotulo:?} fora da janela: {rect:?}");
        if !rodape.contains(&rotulo.as_str()) {
            assert!(dentro(rect), "passo {step}: {rotulo:?} focado fora da área visível da rolagem: {rect:?} vs {viewport:?}");
        }
        vistos.push(rotulo.clone());
        if rotulo == "Cancel" {
            break;
        }
    }
    let topo_final = harness.get_by_label("Title").rect().top();
    assert!(topo_final < topo_inicial - 50.0, "o conteúdo não subiu ao descer o foco: Title de {topo_inicial} para {topo_final}");

    // Na volta (Shift+Tab), do Cancel com o miolo no topo: o "Add field", que está abaixo da dobra,
    // tem de ser trazido para dentro da área visível.
    press(&mut harness, egui::Key::Home, egui::Modifiers::NONE);
    let mut trouxe_add_field = false;
    for _ in 0..3 {
        press(&mut harness, egui::Key::Tab, egui::Modifiers::SHIFT);
        // O Shift+Tab aplica o foco no quadro seguinte (o egui guarda o anterior até o próximo
        // passe para o `gained_focus` funcionar); mais um quadro para a rolagem ser pintada.
        harness.run_steps(1);
        let node = focused_node(&harness).expect("o Shift+Tab perdeu o foco");
        let rotulo = node_text(&node);
        if !rodape.contains(&rotulo.as_str()) {
            assert!(dentro(node.rect()), "Shift+Tab: {rotulo:?} fora da área visível: {:?} vs {viewport:?}", node.rect());
            trouxe_add_field |= rotulo == "Add field";
        }
    }
    assert!(trouxe_add_field, "o Shift+Tab não chegou ao Add field");
}

/// A 1000×720 internos do harness (a janela real tem a barra de título), um formulário de criar item
/// com cinco anexos pendentes: logo ao abrir, antes de rolar, o botão de anexo já está inteiro dentro
/// da área visível da rolagem e o rodapé dentro da janela; a roda desce até o "Add field" (que
/// responde ao clique) e volta ao topo.
#[test]
fn the_five_attachment_form_is_reachable_at_1000x720() {
    let mut app = unlocked("form-720", Prefs::new("en", ThemeMode::Dark));
    // Identidade é o tipo mais alto (cinco campos + endereço em duas linhas): o pior caso.
    app.open_add_form(NewKind::Identity);
    app.add_name = "Documentos".into();
    for nome in ["contrato-assinado-2026.pdf", "chave-de-recuperacao.txt", "foto-frente.jpg", "foto-verso.jpg", "laudo.pdf"] {
        app.form_attachments.push(pending(nome));
    }
    let mut harness = harness_wh(app, 1000.0, 720.0);
    harness.run_steps(3);
    let janela = harness.ctx.content_rect();
    let viewport = form_viewport(&harness);
    assert!(janela.contains_rect(viewport), "a rolagem do formulário saiu da janela: {viewport:?}");

    // Logo ao abrir (antes de rolar), o botão de anexo inteiro dentro da vista.
    let anexo = harness.get_by_label("Add attachment").rect();
    assert!(viewport.contains_rect(anexo), "o botão de anexo fica cortado na dobra: {anexo:?} vs viewport {viewport:?}");
    for label in ["Save", "Cancel"] {
        let rect = harness.get_by_label(label).rect();
        assert!(janela.contains_rect(rect), "o rodapé {label} saiu da janela: {rect:?}");
    }

    // A roda rola até o fim: "Add field" inteiro na área visível e respondendo ao clique.
    let topo = harness.get_by_label("Title").rect().top();
    wheel(&mut harness, viewport.center(), 20, -30.0);
    let campo = harness.get_by_label("Add field").rect();
    assert!(viewport.contains_rect(campo), "Add field fora da vista depois da roda: {campo:?} vs viewport {viewport:?}");
    // O anel de foco (2 pt para fora + a espessura do traço) também fica inteiro no fim da rolagem.
    // A clipagem vertical é a da vista; na horizontal o miolo usa o recorte da moldura, mais largo.
    let anel_v = egui::Rect::from_min_max(egui::pos2(campo.left(), campo.top() - 3.0), egui::pos2(campo.right(), campo.bottom() + 3.0));
    assert!(
        anel_v.top() >= viewport.top() - 0.5 && anel_v.bottom() <= viewport.bottom() + 0.5,
        "o anel do Add field é cortado no fim da rolagem: {anel_v:?} vs viewport {viewport:?}"
    );
    let antes = harness.state().form_custom.len();
    harness.get_by_label("Add field").click();
    harness.run_steps(2);
    assert_eq!(harness.state().form_custom.len(), antes + 1, "o Add field alcançado pela roda não respondeu ao clique");

    // A roda volta ao topo.
    wheel(&mut harness, viewport.center(), 40, 30.0);
    let voltou = harness.get_by_label("Title").rect().top();
    assert!((voltou - topo).abs() <= 1.0, "a roda não voltou ao topo: Title de {topo} para {voltou}");
}

/// A barra de força do login não pode redimensionar nem recentralizar o diálogo: a linha dela é
/// reservada no miolo mesmo sem senha. Antes, a primeira letra digitada fazia o modal crescer e
/// subir (recentralizado), levando os botões junto.
#[test]
fn the_login_form_does_not_resize_when_the_password_strength_bar_appears() {
    let mut app = unlocked("form-forca", Prefs::new("en", ThemeMode::Dark));
    app.open_add_form(NewKind::Login);
    app.add_name = "Conta".into();
    let mut harness = harness(app);
    harness.run_steps(3);
    let modal_antes = form_modal_rect(&harness);
    let save_antes = harness.get_by_label("Save").rect();
    let titulo_antes = harness.get_by_label("Title").rect();

    harness.state_mut().add_pass = "x".into();
    harness.run_steps(2);
    assert_eq!(harness.get_all_by_role(Role::ProgressIndicator).count(), 1, "a barra de força não apareceu com a senha");

    let modal_depois = form_modal_rect(&harness);
    let save_depois = harness.get_by_label("Save").rect();
    let titulo_depois = harness.get_by_label("Title").rect();
    assert_eq!(modal_antes, modal_depois, "o modal mudou de tamanho/posição quando a barra de força apareceu");
    assert_eq!(save_antes, save_depois, "o Save mudou de lugar quando a barra de força apareceu");
    assert_eq!(titulo_antes, titulo_depois, "o miolo rolou quando a barra de força apareceu");
}

/// Um anexo já lido do disco, à espera no formulário.
fn pending(name: &str) -> crate::jobs::AttachmentRead {
    crate::jobs::AttachmentRead { item_id: crate::FORM_ATTACH.into(), name: name.into(), mime: "text/plain", size: 1, data_b64: "QQ==".into() }
}

/// O anexo escolhido no formulário entra no item já na criação (antes, só dava para anexar depois de salvar).
#[test]
fn a_new_item_is_saved_with_the_attachments_chosen_in_the_form() {
    let mut app = unlocked("form-attach", Prefs::new("pt-br", ThemeMode::Dark));
    let dir = scratch("form-attach");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    app.open_add_form(NewKind::Login);
    app.add_name = "com anexo".into();
    app.form_attachments.push(pending("nota.txt"));
    app.save_form();
    assert!(!app.form_open, "o formulário fecha ao salvar: {:?}", app.err);
    assert!(app.form_attachments.is_empty(), "a lista do formulário é esvaziada");
    let raw = app.raw.as_ref().expect("cofre aberto");
    let item = raw["items"].as_array().expect("itens").iter().find(|i| i["name"] == "com anexo").expect("o item novo");
    let atts = item["attachments"].as_array().expect("anexos");
    assert_eq!(atts.len(), 1);
    assert_eq!(atts[0]["name"], "nota.txt");
    assert_eq!(atts[0]["dataB64"], "QQ==");
    // A gravação saiu da thread: espera o resultado e confere o arquivo REABERTO.
    wait_writes(&mut app);
    assert!(std::path::Path::new(&app.path).exists(), "o cofre foi gravado em disco");
    let disco = abrir_tkeys(app.session.as_ref().expect("sessão"), Path::new(&app.path));
    let item = disco["items"].as_array().expect("itens").iter().find(|i| i["name"] == "com anexo").expect("o item novo no arquivo");
    assert_eq!(item["attachments"].as_array().map(Vec::len), Some(1), "o anexo está no arquivo gravado");
}

/// O "+" pergunta o tipo ANTES de abrir o formulário: Login, Cartão, Identidade, Nota e Item livre.
/// Escolher Cartão abre o form do tipo (sem os campos de login).
#[test]
fn the_add_button_asks_the_type_before_the_form() {
    let mut harness = harness(unlocked("new-kind", Prefs::new("en", ThemeMode::Dark)));
    harness.get_by_label("Add").click();
    harness.run_steps(2);
    assert!(harness.state().new_kind_open);
    assert!(!harness.state().form_open, "o form só abre depois da escolha");
    harness.get_by_label("New item");
    for label in ["Login", "Card", "Identity", "Note", "Free item"] {
        harness.get_by_label_contains(label);
    }
    // escolher Cartão abre o formulário do tipo
    harness.get_by_label_contains("Card").click();
    harness.run_steps(2);
    assert!(!harness.state().new_kind_open);
    assert!(harness.state().form_open);
    assert_eq!(harness.state().form_kind, crate::vault::ItemKind::Card);
    // o crachá fixo do tipo e os campos do cartão (titular, bandeira, número, validade, código)
    harness.get_by_label_contains("Type: Card");
    harness.get_by_label("Cardholder");
    harness.get_by_label("Brand");
    harness.get_by_label("Number");
    harness.get_by_label("Expiry (MM/YY)");
    harness.get_by_label("Security code");
}

/// Criar de cada tipo grava o shape certo no cofre (o mesmo que o Android lê): cartão com número só em
/// dígitos e validade MM/AA, identidade nos cinco campos, nota sem login — e o item livre é uma nota com
/// um campo personalizado.
#[test]
fn creating_each_kind_stores_the_right_shape() {
    let mut app = unlocked("kinds", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("kinds");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();

    app.open_add_form(NewKind::Card);
    app.add_name = "Itaú".into();
    app.add_cardholder = "João".into();
    app.add_brand = "Mastercard".into();
    app.add_number = "5555 5555 5555 4444".into();
    app.add_exp = "0330".into();
    app.add_code = "12a4".into();
    app.save_form();
    assert!(!app.form_open, "salvou o cartão: {:?}", app.err);

    app.open_add_form(NewKind::Identity);
    app.add_name = "Passaporte".into();
    app.add_first = "Ana".into();
    app.add_last = "Souza".into();
    app.add_email = "ana@exemplo.com".into();
    app.add_phone = "11 91234-5678".into();
    app.add_address = "Rua B, 45".into();
    app.save_form();

    app.open_add_form(NewKind::Note);
    app.add_name = "Recados".into();
    app.add_notes = "levar o note".into();
    app.save_form();

    // item livre: nota que abre com um campo personalizado vazio
    app.open_add_form(NewKind::FreeItem);
    assert_eq!(app.form_custom.len(), 1, "o campo vazio já vem aberto");
    app.add_name = "Chaves do apartamento".into();
    app.form_custom[0].name = "portão".into();
    app.form_custom[0].value = "9090".into();
    app.form_custom[0].hidden = true;
    app.save_form();
    wait_writes(&mut app);

    let raw = app.raw.as_ref().expect("cofre");
    let acha = |nome: &str| raw["items"].as_array().expect("itens").iter().find(|i| i["name"] == nome).expect(nome);
    let card = acha("Itaú");
    assert_eq!(card["kind"], "card");
    assert_eq!(card["card"]["number"], "5555555555554444", "número: só dígitos");
    assert_eq!(card["card"]["exp"], "03/30", "validade vira MM/AA");
    assert_eq!(card["card"]["code"], "124", "código: só dígitos");
    assert!(card.get("login").is_none(), "cartão não carrega login");
    let ident = acha("Passaporte");
    assert_eq!(ident["kind"], "identity");
    assert_eq!(ident["identity"]["firstName"], "Ana");
    assert_eq!(ident["identity"]["address"], "Rua B, 45");
    let note = acha("Recados");
    assert_eq!(note["kind"], "note");
    assert_eq!(note["notes"], "levar o note");
    let free = acha("Chaves do apartamento");
    assert_eq!(free["kind"], "note", "item livre é uma nota");
    assert_eq!(free["customFields"][0]["name"], "portão");
    assert_eq!(free["customFields"][0]["hidden"], true);
    assert!(std::path::Path::new(&app.path).exists(), "o cofre foi gravado em disco");
}

/// O aviso que acompanha a troca de tipo (o texto do `tr("…")` em `main.rs`).
const CONVERSION_WARNING: &str = "Fields that do not exist in the new type become custom fields when you save; hidden fields stay hidden. The fields of the new type only appear after you save and reopen the item.";

/// A segunda frase do aviso, só quando o item tem segredo TOTP e o tipo novo não é login.
const TOTP_WARNING: &str = "The TOTP secret becomes a hidden field, and this item stops generating codes.";

/// O item do cofre pelo id (o `raw` em memória, que o `persist` espelha no disco).
fn item_by_id<'a>(app: &'a KeysApp, id: &str) -> &'a serde_json::Value {
    app.raw.as_ref().expect("cofre").get("items").and_then(|i| i.as_array()).and_then(|items| items.iter().find(|it| it["id"] == id)).expect("item")
}

/// O mesmo item, mutável (o teste prepara o cofre antes de abrir o formulário).
fn item_by_id_mut<'a>(app: &'a mut KeysApp, id: &str) -> &'a mut serde_json::Value {
    app.raw
        .as_mut()
        .expect("cofre")
        .get_mut("items")
        .and_then(|i| i.as_array_mut())
        .and_then(|items| items.iter_mut().find(|it| it["id"] == id))
        .expect("item")
}

/// O valor que o seletor de tipo mostra (o `current_text_value` do ComboBox no AccessKit).
fn selector_text(harness: &Harness<'_, KeysApp>) -> String {
    let combo = harness.get_by_label("Type");
    assert_eq!(combo.accesskit_node().role(), Role::ComboBox, "o tipo da edição é um seletor");
    combo.accesskit_node().data().value().unwrap_or_default().to_string()
}

/// Fecha o popup do seletor de tipo com Esc. O CLIQUE fora (na seção "Custom fields") deixou de ser
/// viável sem rolar: a seção mora DENTRO da rolagem do formulário e, na janela do harness (480×640),
/// fica além da dobra — o clique no retângulo dela não alcança o widget de verdade (foi por isso que
/// este helper trocou o clique por Esc na rodada anterior). O teste
/// `changing_a_login_to_a_note_moves_the_login_fields_to_custom_fields` mantém o caminho DA MÃO:
/// rola o formulário até a seção e fecha com clique fora dela.
fn close_type_popup(harness: &mut Harness<'_, KeysApp>) {
    // O Esc fecha só a popup do seletor: o formulário ignora Esc enquanto há popup aberto.
    press(harness, egui::Key::Escape, egui::Modifiers::NONE);
}

/// Na edição o tipo vira um seletor com as quatro opções, começando no tipo atual do item.
#[test]
fn editing_shows_a_type_selector_with_the_current_type() {
    let mut app = unlocked_kinds("edit-selector", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("edit-selector");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    let id = item_id(&app, "Nubank");
    let mut harness = harness(app);
    harness.run_steps(2);
    harness.state_mut().open_edit_form(&id);
    harness.run_steps(2);
    let atual = selector_text(&harness);
    assert!(atual.contains("Card"), "o seletor começa no tipo atual: {atual}");
    // os campos do próprio tipo carregam — o número JÁ em blocos (C.1 vale na edição)
    assert_eq!(harness.state().add_number, "6362 9700 0045 7013", "abre a edição com blocos de 4");
    // as quatro opções estão no popup (o clique de ponteiro não chega ao combo dentro do Modal no
    // kittest — o combo de pasta, que já existia, tem o mesmo comportamento; a ativação por AccessKit
    // é o caminho do leitor de tela e abre o mesmo popup)
    harness.get_by_label("Type").click_accesskit();
    harness.run_steps(2);
    for option in ["🔑 Login", "📝 Note", "💳 Card", "👤 Identity"] {
        harness.get_by_label(option);
    }
    shot(&mut harness, "edit-type-selector");
}

/// Login → nota e salvar: o `kind` vira nota, o objeto `login` sai e os campos dele nascem como campos
/// personalizados (senha e TOTP ocultos). A lista passa a tratar o item como nota.
#[test]
fn changing_a_login_to_a_note_moves_the_login_fields_to_custom_fields() {
    let mut app = unlocked_kinds("change-note", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("change-note");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    let id = item_id(&app, "Gmail");
    item_by_id_mut(&mut app, &id)["updatedAt"] = serde_json::json!(1);
    let mut harness = harness(app);
    harness.run_steps(2);
    harness.state_mut().open_edit_form(&id);
    harness.run_steps(2);
    harness.get_by_label("Type").click_accesskit();
    harness.run_steps(2);
    harness.get_by_label("📝 Note").click_accesskit();
    harness.run_steps(2);
    assert_eq!(harness.state().form_kind, crate::vault::ItemKind::Login, "os campos do formulário continuam os do item");
    // O TOTP do Gmail vira campo oculto e o item deixa de gerar código: a frase própria aparece ANTES de salvar.
    assert!(harness.query_by_label(TOTP_WARNING).is_some(), "o aviso do TOTP aparece com segredo e tipo novo sem login");
    // Fecha a popup com um CLIQUE FORA, como a mão faz (revisão 2, item 4): rola o formulário até a
    // seção "Custom fields" (mora dentro da rolagem, além da dobra em 480×640) e clica nela — o
    // primeiro clique fora de um popup só fecha o popup, sem chegar ao widget de baixo.
    let secao = harness.get_by_label("Custom fields").rect();
    harness.input_mut().events.push(egui::Event::PointerMoved(egui::pos2(170.0, 300.0)));
    harness.run_steps(1);
    for _ in 0..14 {
        harness.input_mut().events.push(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -30.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::default(),
        });
    }
    harness.run_steps(14);
    let rolada = harness.get_by_label("Custom fields").rect();
    assert!(rolada.top() < secao.top(), "o formulário não rolou até a seção: {secao:?} → {rolada:?}");
    let janela = harness.ctx.content_rect();
    assert!(janela.contains_rect(rolada), "a seção rolada saiu da janela: {rolada:?}");
    harness.get_by_label("Custom fields").click();
    harness.run_steps(2);
    harness.get_by_label("Save").click();
    harness.run_steps(2);
    assert!(!harness.state().form_open, "salvou: {:?}", harness.state().err);
    let raw = harness.state().raw.as_ref().expect("cofre");
    let it = raw["items"].as_array().expect("itens").iter().find(|i| i["id"] == id.as_str()).expect("item");
    assert_eq!(it["kind"], "note");
    assert!(it.get("login").is_none(), "o objeto login saiu do item");
    let campos = it["customFields"].as_array().expect("campos extras");
    let campo = |nome: &str| campos.iter().find(|c| c["name"] == nome).unwrap_or_else(|| panic!("campo {nome}: {campos:?}"));
    assert_eq!(campo("Username")["value"], "joao");
    assert_eq!(campo("Password")["value"], "x");
    assert_eq!(campo("Password")["hidden"], true, "a senha continua oculta");
    assert_eq!(campo("TOTP")["hidden"], true, "o segredo TOTP continua oculto");
    assert!(campos.iter().all(|c| c["name"] != "URL"), "URL vazia não vira campo: {campos:?}");
    assert_ne!(it["updatedAt"], serde_json::json!(1), "a gravação carimba updatedAt");
    // a lista já mostra o item sob o tipo novo
    assert_eq!(harness.state().items.iter().find(|i| i.id == id).expect("item na lista").kind, crate::vault::ItemKind::Note);
}

/// Cartão → login e salvar: o objeto `card` sai, os campos dele viram campos personalizados ("Card number"
/// com nome próprio, oculto) e o item passa a ser um login sem objeto — os campos do tipo novo aparecem
/// vazios ao reabrir.
#[test]
fn changing_a_card_to_a_login_moves_the_card_fields_to_custom_fields() {
    let mut app = unlocked_kinds("change-card-login", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("change-card-login");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    let id = item_id(&app, "Nubank");
    let mut harness = harness(app);
    harness.run_steps(2);
    harness.state_mut().open_edit_form(&id);
    harness.run_steps(2);
    assert!(harness.query_by_label(TOTP_WARNING).is_none(), "cartão não tem segredo TOTP");
    harness.get_by_label("Type").click_accesskit();
    harness.run_steps(2);
    harness.get_by_label("🔑 Login").click_accesskit();
    harness.run_steps(2);
    close_type_popup(&mut harness);
    harness.get_by_label("Save").click();
    harness.run_steps(2);
    assert!(!harness.state().form_open, "salvou: {:?}", harness.state().err);
    let it = item_by_id(harness.state(), &id);
    assert_eq!(it["kind"], "login");
    assert!(it.get("card").is_none(), "o objeto card saiu do item");
    assert!(it.get("login").is_none(), "o tipo novo nasce sem objeto; os campos dele aparecem vazios ao reabrir");
    let campos = it["customFields"].as_array().expect("campos extras");
    let campo = |nome: &str| campos.iter().find(|c| c["name"] == nome).unwrap_or_else(|| panic!("campo {nome}: {campos:?}"));
    assert_eq!(campo("Cardholder")["value"], "João da Silva");
    assert_eq!(campo("Brand")["value"], "Elo");
    assert_eq!(campo("Card number")["value"], "6362970000457013", "o número do cartão tem nome próprio");
    assert_eq!(campo("Card number")["hidden"], true, "o número continua oculto");
    assert_eq!(campo("Expiry (MM/YY)")["value"], "01/2027");
    assert_eq!(campo("Security code")["hidden"], true, "o código continua oculto");
}

/// Trocar o tipo e voltar ao original antes de salvar não converte nada: o item sai como entrou.
#[test]
fn going_back_to_the_original_type_before_saving_keeps_the_item() {
    let mut app = unlocked_kinds("change-back", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("change-back");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    let id = item_id(&app, "Gmail");
    item_by_id_mut(&mut app, &id)["updatedAt"] = serde_json::json!(1);
    let login_antes = item_by_id(&app, &id)["login"].clone();
    let mut harness = harness(app);
    harness.run_steps(2);
    harness.state_mut().open_edit_form(&id);
    harness.run_steps(2);
    harness.get_by_label("Type").click_accesskit();
    harness.run_steps(2);
    harness.get_by_label("📝 Note").click_accesskit();
    harness.run_steps(2);
    assert!(harness.query_by_label(CONVERSION_WARNING).is_some(), "o aviso aparece com o tipo diferente: {:?}", harness.state().form_target_kind);
    // O popup aberto por AccessKit não fecha na escolha (o fechamento é do clique de ponteiro), então a
    // volta ao original escolhe a opção no MESMO popup.
    assert!(harness.query_by_label("🔑 Login").is_some(), "o popup do seletor continua aberto");
    harness.get_by_label("🔑 Login").click_accesskit();
    harness.run_steps(2);
    assert!(harness.query_by_label(CONVERSION_WARNING).is_none(), "voltou ao original: o aviso some");
    close_type_popup(&mut harness);
    harness.get_by_label("Save").click();
    harness.run_steps(2);
    assert!(!harness.state().form_open, "salvou: {:?}", harness.state().err);
    let it = item_by_id(harness.state(), &id);
    assert_eq!(it["kind"], "login");
    assert!(it.get("customFields").is_none(), "nenhum campo extra nasceu: {it}");
    assert_eq!(it["login"], login_antes, "o objeto login atravessou intacto");
    assert_ne!(it["updatedAt"], serde_json::json!(1), "a gravação aconteceu (não foi só fechar o formulário)");
}

/// Item de `kind` desconhecido: sem seletor, o tipo fica fixo como antes e o arquivo não perde o valor.
#[test]
fn an_unknown_kind_has_no_type_selector() {
    let mut app = unlocked_kinds("unknown-kind", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("unknown-kind");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    let id = item_id(&app, "Gmail");
    item_by_id_mut(&mut app, &id)["kind"] = serde_json::json!("passkey");
    let mut harness = harness(app);
    harness.run_steps(2);
    harness.state_mut().open_edit_form(&id);
    harness.run_steps(2);
    assert!(harness.query_by_label("Type").is_none(), "sem seletor de tipo para kind desconhecido");
    harness.get_by_label_contains("Type: Note"); // o crachá fixo de hoje
    assert_eq!(harness.state().form_kind, crate::vault::ItemKind::Note);
    harness.get_by_label("Save").click();
    harness.run_steps(2);
    assert!(!harness.state().form_open, "salvou: {:?}", harness.state().err);
    assert_eq!(item_by_id(harness.state(), &id)["kind"], "passkey", "o kind do arquivo não é reescrito");
}

/// O aviso de conversão aparece só enquanto o tipo escolhido é diferente do original.
#[test]
fn the_conversion_warning_shows_only_for_a_different_type() {
    let mut app = unlocked_kinds("change-warning", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("change-warning");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    let id = item_id(&app, "Nubank");
    let mut harness = harness(app);
    harness.run_steps(2);
    harness.state_mut().open_edit_form(&id);
    harness.run_steps(2);
    assert!(harness.query_by_label(CONVERSION_WARNING).is_none(), "no tipo atual não há aviso");
    harness.get_by_label("Type").click_accesskit();
    harness.run_steps(2);
    harness.get_by_label("👤 Identity").click_accesskit();
    harness.run_steps(2);
    assert!(harness.query_by_label(CONVERSION_WARNING).is_some(), "o aviso aparece com o tipo diferente: {:?}", harness.state().form_target_kind);
    // mesmo popup (a escolha por AccessKit não o fecha): volta ao cartão, o aviso some.
    harness.get_by_label("💳 Card").click_accesskit();
    harness.run_steps(2);
    assert!(harness.query_by_label(CONVERSION_WARNING).is_none(), "voltou ao original: o aviso some");
}

/// O aviso do TOTP depende do ITEM, não do seletor: login sem segredo só leva o aviso comum.
#[test]
fn the_totp_warning_needs_a_totp_secret() {
    let mut app = unlocked("change-no-totp", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("change-no-totp");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    let id = item_id(&app, "192.168.1.34");
    let mut harness = harness(app);
    harness.run_steps(2);
    harness.state_mut().open_edit_form(&id);
    harness.run_steps(2);
    harness.get_by_label("Type").click_accesskit();
    harness.run_steps(2);
    harness.get_by_label("📝 Note").click_accesskit();
    harness.run_steps(2);
    assert!(harness.query_by_label(CONVERSION_WARNING).is_some(), "o aviso comum aparece com o tipo diferente");
    assert!(harness.query_by_label(TOTP_WARNING).is_none(), "sem segredo TOTP não há o que avisar");
}

/// Conversão que o núcleo recusa: mensagem traduzida, nada gravado (o arquivo fica byte a byte igual) e o
/// formulário continua aberto no tipo original.
#[test]
fn a_failed_conversion_keeps_the_form_open_and_saves_nothing() {
    let mut app = unlocked_kinds("change-fail", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("change-fail");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    let id = item_id(&app, "Gmail");
    // um campo que o núcleo não sabe converter, com valor: o `login` não pode virar campo extra
    item_by_id_mut(&mut app, &id)["login"]["passkeyId"] = serde_json::json!("abc");
    app.toggle_favorite(&id); // grava o cofre em disco, já com o campo desconhecido
    wait_writes(&mut app);
    let antes = std::fs::read(&app.path).expect("cofre em disco");
    let mut harness = harness(app);
    harness.run_steps(2);
    harness.state_mut().open_edit_form(&id);
    harness.run_steps(2);
    harness.state_mut().add_name = "Gmail editado".into();
    harness.get_by_label("Type").click_accesskit();
    harness.run_steps(2);
    harness.get_by_label("📝 Note").click_accesskit();
    harness.run_steps(2);
    close_type_popup(&mut harness);
    harness.get_by_label("Save").click();
    harness.run_steps(2);
    assert!(harness.state().form_open, "o erro mantém o formulário aberto");
    harness.get_by_label_contains("cannot change type"); // a mensagem traduzida (inglês no teste)
    assert!(selector_text(&harness).contains("Login"), "o seletor volta ao tipo original");
    assert_eq!(harness.state().add_name, "Gmail editado", "a edição do usuário continua no formulário");
    let it = item_by_id(harness.state(), &id);
    assert_eq!(it["kind"], "login", "o item em memória fica intacto");
    assert_eq!(it["name"], "Gmail", "a edição não foi aplicada");
    assert_eq!(std::fs::read(&harness.state().path).expect("cofre em disco"), antes, "o arquivo não foi regravado");
    // A mensagem é do tipo que a pessoa escolheu: trocar de tipo a apaga (não fica obsoleta na tela).
    assert!(harness.state().form_err.is_some());
    if harness.query_by_label("👤 Identity").is_none() {
        harness.get_by_label("Type").click_accesskit();
        harness.run_steps(2);
    }
    harness.get_by_label("👤 Identity").click_accesskit();
    harness.run_steps(2);
    assert!(harness.state().form_err.is_none(), "trocar o tipo limpa a mensagem obsoleta");
    assert!(harness.query_by_label_contains("cannot change type").is_none(), "a linha do erro some junto");
    assert_eq!(harness.state().add_name, "Gmail editado", "trocar o tipo não descarta a edição do usuário");
}

/// Gravação que falha depois de uma edição COM troca de tipo: a conversão fica aplicada na MEMÓRIA, o cofre
/// continua sujo, o erro volta para a tela, o arquivo antigo fica intacto — e a segunda tentativa (o "Save" que
/// a linha do erro oferece, com o arquivo liberado) grava o item convertido.
#[test]
fn a_failed_save_with_a_pending_conversion_keeps_the_vault_dirty_and_retries() {
    let mut app = unlocked_kinds("change-save-fail", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("change-save-fail");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    persist_now(&mut app);
    let antes = std::fs::read(&app.path).expect("cofre em disco");
    // O arquivo vira só leitura: a substituição atômica falha.
    let original = vault_read_only(Path::new(&app.path));
    let id = item_id(&app, "Gmail");
    let mut harness = harness(app);
    harness.run_steps(2);
    harness.state_mut().open_edit_form(&id);
    harness.run_steps(2);
    harness.get_by_label("Type").click_accesskit();
    harness.run_steps(2);
    harness.get_by_label("📝 Note").click_accesskit();
    harness.run_steps(2);
    close_type_popup(&mut harness);
    harness.get_by_label("Save").click();
    harness.run_steps(2);
    wait_writes_in(&mut harness);
    assert!(!harness.state().form_open, "o formulário fecha: a mudança já está na memória");
    assert!(harness.state().save_err.is_some(), "o erro da gravação aparece na tela");
    assert!(harness.state().is_dirty(), "a conversão aplicada continua por gravar");
    assert_eq!(item_by_id(harness.state(), &id)["kind"], "note", "a memória fica com o tipo novo");
    assert_eq!(std::fs::read(&harness.state().path).expect("cofre em disco"), antes, "o arquivo antigo fica intacto");
    // Liberado o arquivo, o "Save" da linha do erro grava a conversão.
    harness.get_by_label("Save");
    vault_writable(Path::new(&harness.state().path), original);
    click_labelled_button(&mut harness, "Save");
    wait_writes_in(&mut harness);
    assert!(!harness.state().is_dirty(), "a segunda tentativa grava");
    let disco = abrir_tkeys(harness.state().session.as_ref().expect("sessão"), Path::new(&harness.state().path));
    let item = disco["items"].as_array().expect("itens").iter().find(|item| item["id"] == id.as_str()).expect("o item no arquivo");
    assert_eq!(item["kind"], "note", "o arquivo reaberto tem o tipo convertido");
}

/// Gravação que falha numa edição COMUM: a edição fica na memória e o cofre sujo, o erro volta para a tela, o
/// arquivo antigo fica intacto, e a segunda tentativa grava a edição.
#[test]
fn a_failed_save_of_a_plain_edit_keeps_the_vault_dirty_and_retries() {
    let mut app = unlocked("plain-save-fail", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("plain-save-fail");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    persist_now(&mut app);
    let antes = std::fs::read(&app.path).expect("cofre em disco");
    // O arquivo vira só leitura: a substituição atômica falha.
    let original = vault_read_only(Path::new(&app.path));
    let id = item_id(&app, "192.168.1.34");
    let mut harness = harness(app);
    harness.run_steps(2);
    harness.state_mut().open_edit_form(&id);
    harness.run_steps(2);
    harness.state_mut().add_name = "192.168.1.34 editado".into();
    harness.state_mut().save_form();
    harness.run_steps(2);
    wait_writes_in(&mut harness);
    assert!(!harness.state().form_open, "o formulário fecha: a edição já está na memória");
    assert!(harness.state().save_err.is_some(), "o erro da gravação aparece na tela");
    assert!(harness.state().is_dirty(), "a edição continua por gravar");
    assert_eq!(item_by_id(harness.state(), &id)["name"], "192.168.1.34 editado", "a edição fica na memória");
    assert_eq!(std::fs::read(&harness.state().path).expect("cofre em disco"), antes, "o arquivo antigo fica intacto");
    // Liberado o arquivo, o "Save" da linha do erro grava a edição.
    vault_writable(Path::new(&harness.state().path), original);
    click_labelled_button(&mut harness, "Save");
    wait_writes_in(&mut harness);
    assert!(!harness.state().is_dirty(), "a segunda tentativa grava");
    let disco = abrir_tkeys(harness.state().session.as_ref().expect("sessão"), Path::new(&harness.state().path));
    let item = disco["items"].as_array().expect("itens").iter().find(|item| item["id"] == id.as_str()).expect("o item no arquivo");
    assert_eq!(item["name"], "192.168.1.34 editado", "o arquivo reaberto tem a edição");
}

/// Campo personalizado com a chave "Oculto": o valor sai mascarado (👁 revela), o botão de copiar
/// leva o valor real para a área de transferência e salvar grava `hidden: true`.
#[test]
fn a_hidden_custom_field_masks_reveals_and_copies() {
    let mut app = unlocked("custom-hidden", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("custom-hidden");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    app.open_add_form(NewKind::FreeItem);
    app.add_name = "Recado".into();
    let f = app.form_custom.first_mut().expect("item livre abre com um campo");
    f.name = "pin".into();
    f.value = "1234".into();
    f.hidden = true;
    let mut harness = harness(app);
    harness.run_steps(2);
    // oculto: o valor sai mascarado, com 👁 para revelar e cópia ao lado
    assert_eq!(harness.get_by_label("Value").accesskit_node().role(), Role::PasswordInput);
    harness.get_by_label("👁").click();
    harness.run_steps(2);
    assert_eq!(harness.get_by_label("Value").accesskit_node().role(), Role::TextInput, "revelado");
    harness.get_by_label("Hidden");
    // copiar de verdade: o valor oculto (mascarado ou revelado) vai para a área de transferência.
    // O app copia direto no clipboard do SO (o harness não intercepta); no Windows dá para conferir
    // o conteúdo — no Linux de CI, sem clipboard, o clique roda e a cópia falha em silêncio.
    harness.get_by_label("Copy").click();
    harness.run_steps(2);
    #[cfg(windows)]
    {
        let copied = clipboard_win::get_clipboard_string().unwrap_or_default();
        assert_eq!(copied, "1234", "o valor oculto copiado para a área de transferência");
    }
    // salvar grava o campo como oculto no cofre
    harness.get_by_label("Save").click();
    harness.run_steps(2);
    assert!(!harness.state().form_open, "salvou: {:?}", harness.state().err);
    let raw = harness.state().raw.as_ref().expect("cofre");
    let it = raw["items"].as_array().expect("itens").iter().find(|i| i["name"] == "Recado").expect("item");
    assert_eq!(it["kind"], "note");
    let campos = it["customFields"].as_array().expect("campos");
    assert_eq!(campos.len(), 1);
    assert_eq!(campos[0]["name"], "pin");
    assert_eq!(campos[0]["value"], "1234");
    assert_eq!(campos[0]["hidden"], true);
}

/// Espaço sobrando nos campos não chega ao cofre: o save trima o que o Android trima (usuário, titular,
/// bandeira, os cinco da identidade; notas só o fim) e NUNCA a senha.
#[test]
fn saving_trims_the_fields_like_the_android() {
    let mut app = unlocked("trims", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("trims");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();

    app.open_add_form(NewKind::Card);
    app.add_name = "  Itaú  ".into();
    app.add_cardholder = "  João da Silva  ".into();
    app.add_brand = "  Mastercard  ".into();
    app.add_number = "5555555555554444".into();
    app.save_form();

    app.open_add_form(NewKind::Identity);
    app.add_name = "Passaporte".into();
    app.add_first = "  Ana  ".into();
    app.add_last = "  Souza  ".into();
    app.add_email = "  ana@exemplo.com  ".into();
    app.add_phone = "  11 91234-5678  ".into();
    app.add_address = "  Rua B, 45  ".into();
    app.add_notes = "  recado  \n  segunda linha  \n\n".into();
    app.save_form();

    app.open_add_form(NewKind::Login);
    app.add_name = "Gmail 2".into();
    app.add_user = "  joao  ".into();
    app.add_pass = "  senha com espaços  ".into();
    app.save_form();

    let raw = app.raw.as_ref().expect("cofre");
    let acha = |nome: &str| raw["items"].as_array().expect("itens").iter().find(|i| i["name"] == nome).expect(nome);
    let card = acha("Itaú");
    assert_eq!(card["card"]["cardholder"], "João da Silva");
    assert_eq!(card["card"]["brand"], "Mastercard");
    let ident = acha("Passaporte");
    assert_eq!(ident["identity"]["firstName"], "Ana");
    assert_eq!(ident["identity"]["lastName"], "Souza");
    assert_eq!(ident["identity"]["email"], "ana@exemplo.com");
    assert_eq!(ident["identity"]["phone"], "11 91234-5678");
    assert_eq!(ident["identity"]["address"], "Rua B, 45");
    // notas: só o fim (o começo fica como digitado, o `trimEnd` do Android)
    assert_eq!(ident["notes"], "  recado  \n  segunda linha");
    let login = acha("Gmail 2");
    assert_eq!(login["login"]["username"], "joao");
    assert_eq!(login["login"]["password"], "  senha com espaços  ", "a senha nunca é trimada");
}

/// A linha da lista mostra o resumo do tipo: usuário, bandeira e `•••• 1234`, nome completo, começo da
/// nota — e o "Com TOTP" do popup Filtrar continua servindo com itens de qualquer tipo na tela.
#[test]
fn the_list_shows_the_right_summary_per_kind() {
    let mut harness = harness(unlocked_kinds("summaries", Prefs::new("en", ThemeMode::Dark)));
    harness.run_steps(2);
    harness.get_by_label_contains("joao");
    harness.get_by_label_contains("Elo  •••• 7013");
    harness.get_by_label_contains("João Silva");
    harness.get_by_label_contains("comprar pão");
    // o ícone do tipo acompanha o nome na linha
    harness.get_by_label_contains("💳 Nubank");
    // o filtro "Com TOTP" esconde o que não tem segredo (cartão, identidade, nota) e mantém o login
    harness.get_by_label("Filter").click();
    harness.run_steps(2);
    harness.get_by_label("With TOTP").click();
    harness.run_steps(2);
    assert_eq!(harness.query_all_by_label_contains("••••").count(), 0, "cartão escondido");
    assert_eq!(harness.query_all_by_label_contains("comprar pão").count(), 0, "nota escondida");
    harness.get_by_label_contains("joao");
}

/// O botão "Filtrar" abre o popup; tipo e "mostrar só" se combinam com E, o botão mostra quantos filtros
/// estão ligados e "Limpar" volta a lista inteira.
#[test]
fn the_filter_popup_combines_filters_shows_the_count_and_clears() {
    use localkeys_core::filters::KindFilter;

    let mut harness = harness(unlocked_kinds("filters", Prefs::new("en", ThemeMode::Dark)));
    harness.run_steps(2);
    assert!(harness.state().filters.is_clear());

    // Só o tipo: mostra o cartão, esconde o login.
    harness.get_by_label("Filter").click();
    harness.run_steps(2);
    harness.get_by_label("Cards").click();
    harness.run_steps(2);
    assert_eq!(harness.state().filters.kind, KindFilter::Cards);
    harness.get_by_label_contains("Nubank");
    assert_eq!(harness.query_all_by_label_contains("Gmail").count(), 0, "login fora do tipo");

    // Combina tipo + "Com TOTP": cartão não tem TOTP, então some — e o botão mostra 2.
    harness.get_by_label("With TOTP").click();
    harness.run_steps(2);
    assert_eq!(harness.state().filters.active_count(), 2);
    harness.get_by_label("Filter (2)");
    assert_eq!(harness.query_all_by_label_contains("Nubank").count(), 0, "cartão sem TOTP");

    // Troca o tipo para Logins: o login com TOTP volta (2 filtros ainda).
    harness.get_by_label("Logins").click();
    harness.run_steps(2);
    assert_eq!(harness.state().filters.active_count(), 2);
    harness.get_by_label_contains("Gmail");

    // Limpar zera tudo e a lista volta inteira.
    harness.get_by_label("Clear").click();
    harness.run_steps(2);
    assert!(harness.state().filters.is_clear());
    harness.get_by_label("Filter");
    harness.get_by_label_contains("Nubank");
    harness.get_by_label_contains("comprar pão");
}

/// Os chips dos filtros ligados: o × desliga SÓ aquele filtro (sem abrir o popup), a contagem do botão
/// cai e a lista atualiza; o outro filtro continua ligado.
#[test]
fn the_filter_chips_remove_one_filter_without_opening_the_popup() {
    let mut harness = harness(unlocked("chips", Prefs::new("en", ThemeMode::Dark)));
    harness.run_steps(2);
    harness.get_by_label("Filter").click();
    harness.run_steps(2);
    harness.get_by_label("Cards").click();
    harness.run_steps(2);
    harness.get_by_label("Favorites").click();
    harness.run_steps(2);
    // "Done" fecha o popup. A lista fica vazia (não há cartão favorito).
    harness.get_by_label("Done").click();
    harness.run_steps(2);
    assert!(harness.query_by_label("Done").is_none(), "o popup fechou");
    harness.get_by_label("Remove filter Cards");
    harness.get_by_label("Remove filter Favorites");
    harness.get_by_label_contains("No items match these filters");

    // O × do tipo desliga só o tipo: favoritos fica e o item favorito volta.
    harness.get_by_label("Remove filter Cards").click();
    harness.run_steps(2);
    let filtros = harness.state().filters;
    assert_eq!(filtros.kind, localkeys_core::filters::KindFilter::All);
    assert!(filtros.only.favorites, "o outro filtro continua ligado");
    assert_eq!(filtros.active_count(), 1);
    harness.get_by_label("Filter (1)");
    harness.get_by_label_contains("192.168.1.34");
    assert!(harness.query_by_label("Remove filter Cards").is_none(), "o chip do tipo sumiu");
    harness.get_by_label("Remove filter Favorites");
}

/// O estado vazio diz a causa real: só busca, só pasta, ou mais de uma coisa.
#[test]
fn the_empty_list_names_the_real_cause() {
    let mut app = unlocked_kinds("empty-cause", Prefs::new("en", ThemeMode::Dark));
    app.search = "zzz-nada-assim".into();
    let mut harness = harness(app);
    harness.run_steps(2);
    harness.get_by_label_contains("No items match the search");
    assert_eq!(harness.query_all_by_label_contains("filters").count(), 0, "não culpa filtros que não existem");

    harness.state_mut().folder_filter = Some("pasta-inexistente".into());
    harness.run_steps(2);
    harness.get_by_label_contains("No items match the search, folder and filters");

    harness.state_mut().search.clear();
    harness.run_steps(2);
    harness.get_by_label_contains("No items in this folder");
}

/// O popup Filtrar acha "Com anexos" e "Favoritos" de verdade na lista.
#[test]
fn the_filter_popup_finds_attachments_and_favorites() {
    let mut app = unlocked("filters-only", Prefs::new("en", ThemeMode::Dark));
    let id = item_id(&app, "1lib.sk");
    let raw = app.raw.as_mut().expect("cofre");
    assert!(crate::vault::add_attachment(raw, &id, "nota.txt", "text/plain", "QQ=="), "anexa");
    app.items = crate::vault::items_view(app.raw.as_ref().expect("cofre"));

    let mut harness = harness(app);
    harness.run_steps(2);
    harness.get_by_label("Filter").click();
    harness.run_steps(2);
    harness.get_by_label("With attachments").click();
    harness.run_steps(2);
    harness.get_by_label_contains("1lib.sk");
    assert_eq!(harness.query_all_by_label_contains("192.168.1.34").count(), 0, "sem anexo, escondido");

    // Troca para Favoritos: o item com anexo (não favorito) some e sobra o favorito.
    harness.get_by_label("With attachments").click();
    harness.run_steps(2);
    harness.get_by_label("Favorites").click();
    harness.run_steps(2);
    harness.get_by_label_contains("192.168.1.34");
    assert_eq!(harness.query_all_by_label_contains("1lib.sk").count(), 0, "não favorito, escondido");
}

/// Filtros escondendo tudo num cofre com itens: mensagem própria (+ Limpar), e o rodapé "Items:" conta
/// o cofre inteiro, não a lista filtrada.
#[test]
fn filtered_out_shows_the_message_and_the_footer_counts_the_whole_vault() {
    let mut harness = harness(unlocked_kinds("empty-filter", Prefs::new("en", ThemeMode::Dark)));
    harness.run_steps(2);
    harness.get_by_label("Items: 4");

    harness.get_by_label("Filter").click();
    harness.run_steps(2);
    harness.get_by_label("Cards").click();
    harness.run_steps(2);
    harness.get_by_label("With TOTP").click();
    harness.run_steps(2);
    harness.get_by_label("Filter (2)").click(); // fecha o popup: sobra o Limpar do estado vazio
    harness.run_steps(2);
    harness.get_by_label_contains("No items match these filters");
    harness.get_by_label("Items: 4");

    harness.get_by_label("Clear").click();
    harness.run_steps(2);
    assert!(harness.state().filters.is_clear());
    assert_eq!(harness.query_all_by_label_contains("No items match these filters").count(), 0);
    harness.get_by_label_contains("Nubank");
}

/// Um cofre com duas pastas ("Trabalho", "Pessoal") e um login em cada, para o teste da pasta lembrada.
/// Devolve o cofre e os ids das pastas, na ordem em que foram criadas.
fn folders_vault() -> (serde_json::Value, String, String) {
    let mut raw: serde_json::Value = serde_json::from_str(crate::vault::EMPTY_VAULT).expect("cofre vazio");
    crate::vault::add_folder(&mut raw, "Trabalho");
    crate::vault::add_folder(&mut raw, "Pessoal");
    for (name, user) in [("github", "hades"), ("banco", "joao")] {
        let form = crate::vault::LoginForm { name, username: user, password: "x", totp: "", url: "", notes: "" };
        crate::vault::add_login(&mut raw, form);
    }
    let folders = crate::vault::folders(&raw);
    let (work, home) = (folders[0].id.clone(), folders[1].id.clone());
    for (name, folder) in [("github", &work), ("banco", &home)] {
        let id = crate::vault::items_view(&raw).into_iter().find(|item| item.name == name).expect("item do cofre").id;
        assert!(crate::vault::set_item_folder(&mut raw, &id, Some(folder)), "item entra na pasta");
    }
    (raw, work, home)
}

/// O app destrancado nesse cofre (o config.json de teste vai para o scratch).
fn opened(name: &str, prefs: Prefs, raw: serde_json::Value) -> KeysApp {
    let mut app = app(name, prefs);
    app.path = "C:\\Users\\qa\\Desktop\\meu-cofre.tkeys".into();
    app.adopt(crate::crypto::test_session(), raw);
    app
}

/// A lista abre na pasta escolhida da última vez, não em "Todas": só os itens dela aparecem, e trocar de pasta
/// (ou voltar para "Todas") grava a escolha no config.json.
#[test]
fn the_list_opens_in_the_remembered_folder() {
    let (raw, work, home) = folders_vault();
    let mut harness = harness(opened("folder-memory", Prefs::new("en", ThemeMode::Dark).with_folder(&work), raw));
    harness.run_steps(2);
    assert_eq!(harness.state().folder_filter.as_deref(), Some(work.as_str()), "abriu na pasta lembrada");
    harness.get_by_label("Trabalho"); // o chip da pasta lembrada está na barra
    harness.get_by_label_contains("github");
    assert_eq!(harness.query_all_by_label_contains("banco").count(), 0, "item da outra pasta escondido");

    // Clicar em outra pasta filtra por ela e grava no config.json de teste.
    harness.get_by_label("Pessoal").click();
    harness.run_steps(2);
    assert_eq!(harness.state().folder_filter.as_deref(), Some(home.as_str()), "trocou para a pasta clicada");
    harness.get_by_label_contains("banco");
    assert_eq!(harness.query_all_by_label_contains("github").count(), 0, "a troca de pasta filtra a lista");
    assert_eq!(Prefs::load_from(&harness.state().config_file).folder.as_deref(), Some(home.as_str()), "a escolha foi gravada");

    // "Todas" também é uma escolha: volta a listar tudo e é gravada como tal.
    harness.get_by_label("All").click();
    harness.run_steps(2);
    assert_eq!(harness.state().folder_filter, None, "voltou para todas");
    harness.get_by_label_contains("github");
    harness.get_by_label_contains("banco");
    assert_eq!(Prefs::load_from(&harness.state().config_file).folder, None, "todas foi gravado");
}

/// Pasta lembrada que não existe no cofre aberto (apagada aqui ou em outro aparelho) cai em "Todas" — e a
/// preferência fica como estava: reabrir o cofre que tem essa pasta volta para ela.
#[test]
fn a_remembered_folder_that_is_gone_opens_in_all() {
    let (raw, _, _) = folders_vault();
    let prefs = Prefs::new("en", ThemeMode::Dark).with_folder("pasta-apagada");
    let mut app = app("folder-gone", prefs.clone());
    // O config.json como ficou da sessão anterior: abrir o cofre não pode reescrevê-lo.
    prefs.save_to(&app.config_file).expect("config do teste");
    app.path = "C:\\Users\\qa\\Desktop\\meu-cofre.tkeys".into();
    app.adopt(crate::crypto::test_session(), raw);

    let mut harness = harness(app);
    harness.run_steps(2);
    assert_eq!(harness.state().folder_filter, None, "pasta inexistente caiu em todas");
    harness.get_by_label_contains("github");
    harness.get_by_label_contains("banco");
    assert_eq!(
        Prefs::load_from(&harness.state().config_file).folder.as_deref(),
        Some("pasta-apagada"),
        "a preferência fica como estava (só a lista caiu em todas)"
    );
}

/// Gravar uma sincronização em que a pasta do filtro não existe mais no cofre mesclado cai em "Todas" pela
/// preferência (como no Android), em vez de deixar o filtro apontando para uma pasta que o cofre não tem.
#[test]
fn a_sync_that_loses_the_filtered_folder_falls_back_to_all() {
    let (raw, work, _) = folders_vault();
    let mut app = opened("sync-folder-gone", Prefs::new("en", ThemeMode::Dark).with_folder(&work), raw);
    assert_eq!(app.folder_filter.as_deref(), Some(work.as_str()), "abriu na pasta lembrada");
    let dir = scratch("sync-folder-gone");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("a.tkeys").display().to_string();
    app.persist(app.raw.clone().expect("cofre"));
    wait_writes(&mut app);

    // O cofre mesclado sem a pasta do filtro (a outra cópia apagou a pasta).
    let mut merged = app.raw.clone().expect("cofre");
    merged["folders"].as_array_mut().expect("pastas").retain(|folder| folder["id"] != work.as_str());
    let other_path = dir.join("other.tkeys");
    tkeys_com(app.session.as_ref().expect("sessão"), &merged, &other_path);
    app.sync_plan = Some(crate::SyncPlan {
        other_path: other_path.display().to_string(),
        merged,
        summary: crate::merge::MergeSummary { added: 1, ..Default::default() },
        version: app.state_version,
    });
    app.sync_open = true;

    let mut harness = harness(app);
    harness.run_steps(2);
    harness.get_by_label("Save to both copies").click();
    harness.run_steps(2);
    // A gravação das duas cópias roda na thread do save: a adoção do cofre juntado chega com o resultado.
    harness.state_mut().flush_saves();
    harness.run_steps(1);
    assert_eq!(harness.state().folder_filter, None, "a pasta sumiu do cofre mesclado: caiu em todas");
    assert_eq!(Prefs::load_from(&harness.state().config_file).folder, None, "a preferência acompanhou");
    harness.get_by_label_contains("github");
    harness.get_by_label_contains("banco");
}

/// As capturas do popup Filtrar (com tipo e "mostrar só" ligados) e do cartão com a bandeira detectada
/// digitando o número, claro e escuro, 340 e 1100. Só renderiza com `LOCALKEYS_QA_RENDER=1`.
#[test]
fn filter_shots() {
    for (width, label) in [(340.0, "340"), (1100.0, "1100")] {
        for (appearance, name) in [(ThemeMode::Light, "light"), (ThemeMode::Dark, "dark")] {
            let mut harness = harness_sized(unlocked_kinds("shots-filter", Prefs::new("en", appearance)), width);
            harness.run_steps(2);
            harness.get_by_label("Filter").click();
            harness.run_steps(2);
            harness.get_by_label("Logins").click();
            harness.run_steps(2);
            harness.get_by_label("With TOTP").click();
            harness.run_steps(2);
            shot(&mut harness, &format!("filter-popup-{name}-{label}"));
        }
    }
}

/// As capturas dos chips dos filtros (dois ligados, popup fechado para os chips e a lista aparecerem),
/// claro e escuro, 340 e 1100. Só renderiza com `LOCALKEYS_QA_RENDER=1`.
#[test]
fn filter_chips_shots() {
    for (width, label) in [(340.0, "340"), (1100.0, "1100")] {
        for (appearance, name) in [(ThemeMode::Light, "light"), (ThemeMode::Dark, "dark")] {
            let mut harness = harness_sized(unlocked_kinds("shots-chips", Prefs::new("en", appearance)), width);
            harness.run_steps(2);
            harness.get_by_label("Filter").click();
            harness.run_steps(2);
            harness.get_by_label("Logins").click();
            harness.run_steps(2);
            harness.get_by_label("With TOTP").click();
            harness.run_steps(2);
            harness.get_by_label("Filter (2)").click(); // fecha o popup
            harness.run_steps(2);
            harness.get_by_label("Remove filter Logins");
            harness.get_by_label("Remove filter With TOTP");
            shot(&mut harness, &format!("filter-chips-{name}-{label}"));
        }
    }
}

/// As capturas da fase A (pedido 022): seletor de tipo, formulários de cada tipo e a lista com os
/// quatro tipos — claro e escuro, na largura mínima (340) e numa larga (1100). Só renderiza com
/// `LOCALKEYS_QA_RENDER=1` (o CI roda sem).
#[test]
fn kind_shots() {
    for (width, label) in [(340.0, "340"), (1100.0, "1100")] {
        for (appearance, name) in [(ThemeMode::Light, "light"), (ThemeMode::Dark, "dark")] {
            // seletor de tipo do "+"
            let mut harness = harness_sized(unlocked("shots-kind", Prefs::new("en", appearance)), width);
            harness.run_steps(2);
            harness.get_by_label("Add").click();
            harness.run_steps(2);
            shot(&mut harness, &format!("kind-picker-{name}-{label}"));

            // formulário de cartão (com campo personalizado oculto)
            let mut app = unlocked("shots-kind", Prefs::new("en", appearance));
            app.open_add_form(NewKind::Card);
            app.add_name = "Nubank".into();
            app.add_cardholder = "João da Silva".into();
            app.add_brand = "Elo".into();
            app.add_number = "6362970000457013".into();
            app.add_exp = "01/2027".into();
            app.form_custom.push(FormCustomField { id: String::new(), name: "PIN".into(), value: "1234".into(), hidden: true, revealed: false });
            let mut harness = harness_sized(app, width);
            harness.run_steps(2);
            shot(&mut harness, &format!("kind-form-card-{name}-{label}"));

            // formulário de identidade
            let mut app = unlocked("shots-kind", Prefs::new("en", appearance));
            app.open_add_form(NewKind::Identity);
            app.add_name = "Documentos".into();
            app.add_first = "João".into();
            app.add_last = "Silva".into();
            let mut harness = harness_sized(app, width);
            harness.run_steps(2);
            shot(&mut harness, &format!("kind-form-identity-{name}-{label}"));

            // item livre (nota com o campo personalizado aberto) e nota
            let mut app = unlocked("shots-kind", Prefs::new("en", appearance));
            app.open_add_form(NewKind::FreeItem);
            app.add_name = "Keys of the apartment".into();
            let mut harness = harness_sized(app, width);
            harness.run_steps(2);
            shot(&mut harness, &format!("kind-form-free-{name}-{label}"));
            let mut app = unlocked("shots-kind", Prefs::new("en", appearance));
            app.open_add_form(NewKind::Note);
            app.add_name = "Market list".into();
            app.add_notes = "comprar pão".into();
            let mut harness = harness_sized(app, width);
            harness.run_steps(2);
            shot(&mut harness, &format!("kind-form-note-{name}-{label}"));

            // a lista com um item de cada tipo (resumos por tipo)
            let mut harness = harness_sized(unlocked_kinds("shots-kind", Prefs::new("en", appearance)), width);
            harness.run_steps(2);
            shot(&mut harness, &format!("kind-list-{name}-{label}"));
        }
    }
}

/// Colar um `otpauth://` NO CAMPO grava só a chave base32 e preenche nome e usuário quando estão
/// vazios — nunca sobrescreve o que a pessoa já digitou.
#[test]
fn pasting_an_otpauth_link_fills_name_and_user() {
    let mut app = unlocked("totp-paste", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("totp-paste");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    app.open_add_form(NewKind::Login);
    let mut harness = harness(app);
    harness.run_steps(2);
    // O campo TOTP do form (o rótulo "TOTP" também existe na lista de fundo — busca por papel+rótulo;
    // o campo nasce MASCARADO, então é PasswordInput).
    let campo =
        harness.get_all_by_role(Role::PasswordInput).find(|node| node.accesskit_node().label().is_some_and(|l| l == "TOTP")).expect("campo TOTP");
    campo.click();
    harness.run_steps(1);
    harness.input_mut().events.push(egui::Event::Paste("otpauth://totp/GitHub:joao?secret=jbswy3dpehpk3pxp".into()));
    harness.run_steps(2);
    let app = harness.state();
    assert_eq!(app.add_totp, "JBSWY3DPEHPK3PXP", "o campo guarda só a chave base32 limpa");
    assert_eq!(app.add_name, "GitHub", "nome vazio é preenchido pelo emissor do link");
    assert_eq!(app.add_user, "joao", "usuário vazio é preenchido pela conta do link");

    // Nome e usuário já preenchidos: o link não sobrescreve.
    harness.state_mut().add_name = "Meu GitHub".into();
    harness.state_mut().add_user = "joaozinho".into();
    let campo =
        harness.get_all_by_role(Role::PasswordInput).find(|node| node.accesskit_node().label().is_some_and(|l| l == "TOTP")).expect("campo TOTP");
    // O clique posiciona o cursor onde clica: na borda DIREITA, como quem cola no fim do campo (no
    // meio, o paste entraria no meio da chave — comportamento normal de editor de texto).
    let borda = egui::pos2(campo.rect().right() - 6.0, campo.rect().center().y);
    click_at(&mut harness, borda);
    harness.run_steps(1);
    harness.input_mut().events.push(egui::Event::Paste("otpauth://totp/Binance:joao%40exemplo.com?secret=JBSWY3DPEHPK3PXP&issuer=Binance".into()));
    harness.run_steps(3);
    let app = harness.state();
    assert_eq!(app.add_name, "Meu GitHub", "nome preenchido fica");
    assert_eq!(app.add_user, "joaozinho", "usuário preenchido fica");
    assert_eq!(app.add_totp, "JBSWY3DPEHPK3PXP");

    // E o que vai para o cofre é a chave, não o link.
    harness.state_mut().add_pass = "x".into();
    harness.get_by_label("Save").click();
    harness.run_steps(2);
    let raw = harness.state().raw.as_ref().expect("cofre");
    let it = raw["items"].as_array().expect("itens").iter().find(|i| i["name"] == "Meu GitHub").expect("item");
    assert_eq!(it["login"]["totp"], "JBSWY3DPEHPK3PXP");
}

/// Os erros aparecem claros embaixo do campo: HOTP (não é TOTP), link sem `secret` e chave que não é
/// base32 — o texto colado fica no campo, não vira chave.
#[test]
fn an_invalid_totp_link_shows_a_clear_error() {
    let mut app = unlocked("totp-erros", Prefs::new("en", ThemeMode::Dark));
    app.open_add_form(NewKind::Login);
    let mut harness = harness(app);
    harness.run_steps(2);
    for (link, erro) in [("otpauth://hotp/X?secret=JBSWY3DP&counter=1", "not a TOTP link"), ("otpauth://totp/X?issuer=X", "no secret key")] {
        let campo =
            harness.get_all_by_role(Role::PasswordInput).find(|node| node.accesskit_node().label().is_some_and(|l| l == "TOTP")).expect("campo TOTP");
        campo.click();
        harness.run_steps(1);
        harness.input_mut().events.push(egui::Event::Paste(link.into()));
        harness.run_steps(2);
        let label = node_text(&harness.get_by_label_contains(erro));
        assert!(label.contains(erro), "erro visível: {label}");
        assert_eq!(harness.state().add_totp, link, "o link inválido fica no campo, não vira chave");
        harness.state_mut().add_totp.clear();
        harness.run_steps(1);
    }
    // Chave digitada que não é base32.
    harness.state_mut().add_totp = "senha1!".into();
    harness.run_steps(2);
    let label = node_text(&harness.get_by_label_contains("must be base32"));
    assert!(label.contains("base32"), "erro visível: {label}");
}

/// QR de imagem: os bytes de um PNG com QR (o caminho do seletor de arquivo) aplicam a chave, preenchem
/// o nome vazio e avisam quando os parâmetros saem do padrão — a chave vai inteira mesmo assim.
#[test]
fn a_qr_image_fills_the_key_and_warns_on_non_default_params() {
    let mut app = unlocked("totp-qr", Prefs::new("en", ThemeMode::Dark));
    app.open_add_form(NewKind::Login);
    // QR padrão (6/30s/SHA-1): chave + nome, sem aviso.
    app.apply_qr_bytes(&crate::qr::qr_png("otpauth://totp/GitHub:joao?secret=JBSWY3DPEHPK3PXP", 8));
    assert_eq!(app.add_totp, "JBSWY3DPEHPK3PXP");
    assert_eq!(app.add_name, "GitHub");
    assert_eq!(app.add_user, "joao");
    assert!(app.totp_warn.is_none());

    // QR com 8 dígitos/60 s/SHA-256: a chave é gravada com o aviso de que os códigos podem não bater.
    app.apply_qr_bytes(&crate::qr::qr_png("otpauth://totp/X:y?secret=JBSWY3DPEHPK3PXP&digits=8&period=60&algorithm=SHA256", 8));
    assert_eq!(app.add_totp, "JBSWY3DPEHPK3PXP", "fora do padrão também grava a chave");
    let aviso = app.totp_warn.as_deref().expect("aviso de parâmetros");
    assert!(aviso.contains("8 digits") && aviso.contains("SHA256"), "o aviso diz o que o QR pede: {aviso}");

    // O aviso aparece no form e some quando o campo muda (edição de verdade no campo).
    let mut harness = harness(app);
    harness.run_steps(2);
    let texto = node_text(&harness.get_by_label_contains("codes may not match"));
    assert!(texto.contains("may not match"), "aviso visível: {texto}");
    let campo =
        harness.get_all_by_role(Role::PasswordInput).find(|node| node.accesskit_node().label().is_some_and(|l| l == "TOTP")).expect("campo TOTP");
    campo.click();
    harness.run_steps(1);
    harness.input_mut().events.push(egui::Event::Text("X".into()));
    harness.run_steps(2);
    assert!(harness.state().totp_warn.is_none(), "o aviso é do link aplicado; mexer no campo limpa");

    // Imagem sem QR e bytes que não são imagem avisam sem quebrar nada.
    let lisa = image::GrayImage::from_pixel(64, 64, image::Luma([128]));
    let mut png = Vec::new();
    image::DynamicImage::ImageLuma8(lisa).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).expect("png");
    harness.state_mut().apply_qr_bytes(&png);
    assert!(harness.state().toast.as_ref().is_some_and(|(m, _)| m.contains("no QR code found")), "sem QR: aviso");
    harness.state_mut().apply_qr_bytes(b"isto nao e uma imagem");
    assert!(harness.state().toast.as_ref().is_some_and(|(m, _)| m.contains("image file")), "bytes que não são imagem: aviso");
}

/// Com chave válida no form, a prévia mostra o código atual com a contagem regressiva.
#[test]
fn the_totp_field_shows_a_live_preview() {
    let mut app = unlocked("totp-preview", Prefs::new("en", ThemeMode::Dark));
    app.open_add_form(NewKind::Login);
    app.add_totp = "JBSWY3DPEHPK3PXP".into();
    let mut harness = harness(app);
    harness.run_steps(2);
    let preview = node_text(&harness.get_by_label_contains("current code:"));
    // "current code: 123 456 · 12s" — código em blocos de 3 e a contagem no fim.
    assert!(preview.contains("current code: "), "prévia visível: {preview}");
    let codigo = preview.split(": ").nth(1).unwrap_or_default().split(" ·").next().unwrap_or_default();
    assert_eq!(codigo.len(), 7, "6 dígitos em dois blocos: {codigo:?}");
    assert!(codigo.chars().next().is_some_and(|c| c.is_ascii_digit()));
    assert!(preview.ends_with('s') && preview.contains("·"), "contagem regressiva: {preview}");
}

/// A lista gera o código de um link `otpauth://` GRAVADO (pelo `secret` do link), como o formulário e o
/// Android; base32 puro continua valendo; HOTP e chave inválida saem com o motivo traduzido.
#[test]
fn the_list_generates_the_code_from_a_stored_otpauth_link() {
    let link = "otpauth://totp/GitHub:joao?secret=JBSWY3DPEHPK3PXP&issuer=GitHub";
    // O caminho antigo mandava o texto gravado direto ao núcleo: o link não é base32, então dava erro (com o
    // texto cru, em português, na lista).
    assert!(crate::totp::now(link).is_err(), "o link não é base32 puro");
    assert_eq!(
        match crate::otpauth::parse(link) {
            crate::otpauth::ParseResult::Ok(p) => p.secret,
            crate::otpauth::ParseResult::Invalid(r) => panic!("o link é válido: {r:?}"),
        },
        "JBSWY3DPEHPK3PXP",
        "o código sai do `secret` do link"
    );

    let from_link = crate::totp_list_code(link).expect("link válido gera código");
    assert_eq!(from_link.code.len(), 6);
    assert!(from_link.code.chars().all(|c| c.is_ascii_digit()));
    assert!(from_link.seconds_remaining >= 1 && from_link.seconds_remaining <= 30);

    let from_b32 = crate::totp_list_code("JBSWY3DP EHPK 3PXP").expect("base32 puro gera código");
    assert_eq!(from_b32.code.len(), 6, "base32 puro continua valendo");

    assert_eq!(
        crate::totp_list_code("otpauth://hotp/X?secret=JBSWY3DP&counter=1").err(),
        Some(Some("TOTP: this is not a TOTP link (HOTP is not supported)".to_string())),
        "HOTP: o motivo traduzido do formulário"
    );
    assert_eq!(
        crate::totp_list_code("!!! nao e base32 !!!").err(),
        Some(Some("TOTP: invalid key: it must be base32 (letters A-Z and digits 2-7)".to_string())),
        "chave que não serve: o motivo traduzido do formulário"
    );
    // Segredo vazio: nada a mostrar na linha.
    assert_eq!(crate::totp_list_code("").err(), Some(None));
}

/// As capturas da fase B (TOTP): prévia do código com contagem, aviso de parâmetros fora do padrão e
/// os botões de QR — claro e escuro, 340 e 1100. Só renderiza com `LOCALKEYS_QA_RENDER=1`.
#[test]
fn totp_shots() {
    for (width, label) in [(340.0, "340"), (1100.0, "1100")] {
        for (appearance, name) in [(ThemeMode::Light, "light"), (ThemeMode::Dark, "dark")] {
            // prévia do código
            let mut app = unlocked("shots-totp", Prefs::new("en", appearance));
            app.open_add_form(NewKind::Login);
            app.add_name = "GitHub".into();
            app.add_user = "joao".into();
            app.add_totp = "JBSWY3DPEHPK3PXP".into();
            let mut harness = harness_sized(app, width);
            harness.run_steps(2);
            shot(&mut harness, &format!("totp-preview-{name}-{label}"));

            // aviso de parâmetros fora do padrão (QR que pede 8 dígitos/60 s/SHA-256)
            let mut app = unlocked("shots-totp", Prefs::new("en", appearance));
            app.open_add_form(NewKind::Login);
            app.add_name = "Binance".into();
            app.add_totp = "JBSWY3DPEHPK3PXP".into();
            app.totp_warn =
                Some(crate::unsupported_text(&crate::otpauth::Unsupported { digits: Some(8), period: Some(60), algorithm: Some("SHA256".into()) }));
            let mut harness = harness_sized(app, width);
            harness.run_steps(2);
            shot(&mut harness, &format!("totp-warn-{name}-{label}"));
        }
    }
}

/// A chave TOTP é segredo de longo prazo: o campo nasce mascarado (PasswordInput) e o 👁 revela — o
/// 👁 certo é o primeiro ABAIXO do campo (o da senha fica acima). Fechar o form volta a ocultar.
#[test]
fn the_totp_field_masks_the_key_until_revealed() {
    let mut app = unlocked("totp-mask", Prefs::new("en", ThemeMode::Dark));
    app.open_add_form(NewKind::Login);
    app.add_totp = "JBSWY3DPEHPK3PXP".into();
    let mut harness = harness(app);
    harness.run_steps(2);
    // mascarado: PasswordInput pelo rótulo "TOTP"
    let campo = harness
        .get_all_by_role(Role::PasswordInput)
        .find(|node| node.accesskit_node().label().is_some_and(|l| l == "TOTP"))
        .expect("campo TOTP mascarado");
    let campo_rect = campo.rect();
    // o 👁 do TOTP: o botão 👁 na mesma faixa vertical do campo (à direita dele — o da senha fica
    // numa linha acima).
    let olho = harness
        .get_all_by_role(Role::Button)
        .filter(|node| node_text(node) == "👁")
        .map(|node| node.rect())
        .filter(|rect| rect.min.y <= campo_rect.max.y && rect.max.y >= campo_rect.min.y)
        .min_by(|a, b| a.min.x.total_cmp(&b.min.x))
        .expect("o 👁 do TOTP ao lado do campo");
    click_at(&mut harness, olho.center());
    harness.run_steps(2);
    harness.get_all_by_role(Role::TextInput).find(|node| node.accesskit_node().label().is_some_and(|l| l == "TOTP")).expect("revelado (TextInput)");
    // fechar o form volta a ocultar (o 👁 reseta como o da senha).
    press(&mut harness, egui::Key::Escape, egui::Modifiers::NONE);
    harness.run_steps(2);
    assert!(!harness.state().form_open);
    assert!(!harness.state().reveal_totp, "fecha ocultando de novo");
}

/// Digitando o número do cartão: blocos de 4 na tela, bandeira detectada sozinha, CVV oculto — e o
/// cofre guarda só os dígitos.
#[test]
fn typing_a_card_number_shows_blocks_detects_brand_and_hides_the_code() {
    let mut app = unlocked("card-typing", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("card-typing");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    app.open_add_form(NewKind::Card);
    app.add_name = "Cartão".into();
    let mut harness = harness(app);
    harness.run_steps(2);
    let campo = harness.get_by_label("Number");
    campo.click();
    harness.run_steps(1);
    for chunk in ["4111", "1111", "1111", "1111"] {
        harness.input_mut().events.push(egui::Event::Text(chunk.into()));
        harness.run_steps(1);
    }
    harness.run_steps(1);
    assert_eq!(harness.state().add_number, "4111 1111 1111 1111", "o campo mostra blocos de 4");
    assert_eq!(harness.state().add_brand, "Visa", "bandeira detectada pelo número");
    // o CVV nasce oculto (PasswordInput), como a senha
    assert!(
        harness.get_all_by_role(Role::PasswordInput).any(|n| n.accesskit_node().label().is_some_and(|l| l == "Security code")),
        "o código de segurança é oculto"
    );
    // salvar grava só os dígitos (blocos são só exibição)
    harness.get_by_label("Save").click();
    harness.run_steps(2);
    let raw = harness.state().raw.as_ref().expect("cofre");
    let it = raw["items"].as_array().expect("itens").iter().find(|i| i["name"] == "Cartão").expect("item");
    assert_eq!(it["card"]["number"], "4111111111111111");
    assert_eq!(it["card"]["brand"], "Visa");
}

/// A bandeira digitada pela pessoa fica (a detecção não sobrescreve); apagar tudo devolve a detecção
/// automática pelo número — o `brandAuto` do Android.
#[test]
fn the_detected_brand_follows_the_number_but_a_typed_one_stays() {
    let mut app = unlocked("brand-auto", Prefs::new("en", ThemeMode::Dark));
    app.open_add_form(NewKind::Card);
    app.add_name = "Cartão".into();
    let mut harness = harness(app);
    harness.run_steps(2);
    // bandeira digitada à mão
    let brand = harness.get_by_label("Brand");
    brand.click();
    harness.run_steps(1);
    harness.input_mut().events.push(egui::Event::Text("Minha Loja".into()));
    harness.run_steps(2);
    assert_eq!(harness.state().add_brand, "Minha Loja");
    // o número detectaria Visa, mas a digitada fica
    let campo = harness.get_by_label("Number");
    campo.click();
    harness.run_steps(1);
    harness.input_mut().events.push(egui::Event::Text("4111".into()));
    harness.run_steps(2);
    assert_eq!(harness.state().add_number, "4111");
    assert_eq!(harness.state().add_brand, "Minha Loja", "bandeira digitada não é sobrescrita");
    // apagar a bandeira devolve a detecção automática
    let brand = harness.get_by_label("Brand");
    let borda = egui::pos2(brand.rect().right() - 6.0, brand.rect().center().y);
    click_at(&mut harness, borda);
    harness.run_steps(1);
    for _ in 0.."Minha Loja".len() {
        press(&mut harness, egui::Key::Backspace, egui::Modifiers::NONE);
    }
    harness.run_steps(1);
    assert_eq!(harness.state().add_brand, "", "apagada");
    // voltar ao campo do número (o foco estava na bandeira) e digitar mais: a detecção volta
    let campo = harness.get_by_label("Number");
    let borda_num = egui::pos2(campo.rect().right() - 6.0, campo.rect().center().y);
    click_at(&mut harness, borda_num);
    harness.run_steps(1);
    harness.input_mut().events.push(egui::Event::Text("11".into()));
    harness.run_steps(2);
    assert_eq!(harness.state().add_brand, "Visa", "campo vazio volta a acompanhar o número");
}

/// O aviso de Luhn aparece com 13+ dígitos errados — e NÃO bloqueia o salvar.
#[test]
fn luhn_warns_but_does_not_block_saving() {
    let mut app = unlocked("luhn", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("luhn");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    app.open_add_form(NewKind::Card);
    app.add_name = "Quebrado".into();
    let mut harness = harness(app);
    harness.run_steps(2);
    let campo = harness.get_by_label("Number");
    campo.click();
    harness.run_steps(1);
    for chunk in ["4111", "1111", "1111", "1112"] {
        harness.input_mut().events.push(egui::Event::Text(chunk.into()));
        harness.run_steps(1);
    }
    harness.run_steps(2);
    let aviso = node_text(&harness.get_by_label_contains("fails the card check"));
    assert!(aviso.contains("Luhn"), "aviso visível: {aviso}");
    // sem 13 dígitos ainda não avisa
    // (o aviso é derivado do número a cada quadro; salvar segue de livre)
    harness.get_by_label("Save").click();
    harness.run_steps(2);
    assert!(!harness.state().form_open, "o aviso não bloqueia o salvar: {:?}", harness.state().err);
    let raw = harness.state().raw.as_ref().expect("cofre");
    let it = raw["items"].as_array().expect("itens").iter().find(|i| i["name"] == "Quebrado").expect("item");
    assert_eq!(it["card"]["number"], "4111111111111112", "salvo com o número que falha no Luhn");
}

/// Os atalhos de documento da identidade criam campos personalizados com o nome preenchido e o valor
/// livre; "Documento (outro)" deixa o nome vazio.
#[test]
fn document_shortcuts_create_named_custom_fields() {
    let mut app = unlocked("docs", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("docs");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    app.open_add_form(NewKind::Identity);
    app.add_name = "Documentos".into();
    let mut harness = harness(app);
    harness.run_steps(2);
    harness.get_by_label("Add a document");
    // click_accesskit: o clique comum só pega o que está no viewport do ScrollArea; o chip pode
    // estar na dobra.
    harness.get_by_label("CPF").click_accesskit();
    harness.run_steps(1);
    harness.get_by_label("RG").click_accesskit();
    harness.run_steps(1);
    harness.get_by_label("Document (other)").click_accesskit();
    harness.run_steps(1);
    let nomes: Vec<String> = harness.state().form_custom.iter().map(|f| f.name.clone()).collect();
    assert_eq!(nomes, vec!["CPF", "RG", ""], "atalhos criam campos com o nome pronto; 'outro' fica vazio");
    // o valor é livre
    harness.state_mut().form_custom[0].value = "529.982.247-25".into();
    harness.state_mut().form_custom[2].value = "carteira de motorista antiga".into();
    harness.get_by_label("Save").click();
    harness.run_steps(2);
    let raw = harness.state().raw.as_ref().expect("cofre");
    let it = raw["items"].as_array().expect("itens").iter().find(|i| i["name"] == "Documentos").expect("item");
    let campos = it["customFields"].as_array().expect("campos");
    assert_eq!(campos[0]["name"], "CPF");
    assert_eq!(campos[0]["value"], "529.982.247-25");
    assert_eq!(campos[2]["name"], "");
}

/// O campo CPF formata 000.000.000-00 enquanto digita, avisa quando o verificador não fecha (sem
/// bloquear) e deixa formato colado diferente como veio.
#[test]
fn a_cpf_field_formats_digits_and_warns_on_check_digits() {
    let mut app = unlocked("cpf", Prefs::new("en", ThemeMode::Dark));
    app.open_add_form(NewKind::Identity);
    app.add_name = "Documentos".into();
    let mut harness = harness(app);
    harness.run_steps(2);
    harness.get_by_label("CPF").click_accesskit();
    harness.run_steps(2);
    // o campo novo fica abaixo da dobra do ScrollArea do form: o ponteiro precisa estar sobre ele
    // para a roda rolar (egui rola o que está sob o cursor), e então o clique foca.
    harness.input_mut().events.push(egui::Event::PointerMoved(egui::pos2(170.0, 300.0)));
    harness.run_steps(1);
    for _ in 0..10 {
        harness.input_mut().events.push(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: egui::vec2(0.0, -3.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers: egui::Modifiers::default(),
        });
        harness.run_steps(1);
    }
    let valor = harness.get_by_label("Value");
    valor.click();
    harness.run_steps(1);
    harness.input_mut().events.push(egui::Event::Text("52998224726".into()));
    harness.run_steps(2);
    assert_eq!(harness.state().form_custom[0].value, "529.982.247-26", "formata enquanto digita");
    let aviso = node_text(&harness.get_by_label_contains("CPF check digits"));
    assert!(aviso.contains("don't match"), "aviso de verificador: {aviso}");
    // corrigir o último dígito: o aviso some
    press(&mut harness, egui::Key::Backspace, egui::Modifiers::NONE);
    harness.input_mut().events.push(egui::Event::Text("5".into()));
    harness.run_steps(2);
    assert_eq!(harness.state().form_custom[0].value, "529.982.247-25");
    assert_eq!(harness.query_all_by_label_contains("CPF check digits").count(), 0, "correto: sem aviso");
    // formato colado diferente fica como colado (mesmos dígitos, sem aviso)
    for _ in 0.."529.982.247-25".len() {
        press(&mut harness, egui::Key::Backspace, egui::Modifiers::NONE);
    }
    harness.input_mut().events.push(egui::Event::Paste("529982247/25".into()));
    harness.run_steps(2);
    assert_eq!(harness.state().form_custom[0].value, "529982247/25", "colado em outro formato fica como veio");
    assert_eq!(harness.query_all_by_label_contains("CPF check digits").count(), 0, "os dígitos conferem: sem aviso");
}

/// As capturas da fase C: formulário de cartão com blocos/bandeira/aviso de Luhn e o de identidade com
/// os atalhos de documento e o aviso de CPF — claro e escuro, 340 e 1100.
#[test]
fn smart_shots() {
    for (width, label) in [(340.0, "340"), (1100.0, "1100")] {
        for (appearance, name) in [(ThemeMode::Light, "light"), (ThemeMode::Dark, "dark")] {
            let mut app = unlocked("shots-c", Prefs::new("en", appearance));
            app.open_add_form(NewKind::Card);
            app.add_name = "Visa".into();
            app.add_cardholder = "João da Silva".into();
            app.add_exp = "01/2027".into();
            app.add_code = "123".into();
            let mut harness = harness_sized(app, width);
            harness.run_steps(2);
            // O número é DIGITADO (não setado no estado): a bandeira só é detectada no `changed`, como
            // a pessoa vê ao preencher o formulário de verdade.
            let campo = harness
                .get_all_by_role(Role::TextInput)
                .find(|node| node.accesskit_node().label().is_some_and(|l| l == "Number"))
                .expect("campo Number do cartão");
            campo.click();
            harness.run_steps(1);
            harness.input_mut().events.push(egui::Event::Text("4111111111111111".into()));
            harness.run_steps(2);
            assert_eq!(harness.state().add_number, "4111 1111 1111 1111", "o número aparece em blocos");
            assert_eq!(harness.state().add_brand, "Visa", "a bandeira é detectada ao digitar");
            shot(&mut harness, &format!("smart-card-form-{name}-{label}"));

            let mut app = unlocked("shots-c", Prefs::new("en", appearance));
            app.open_add_form(NewKind::Identity);
            app.add_name = "Documentos".into();
            app.add_first = "João".into();
            app.add_last = "Silva".into();
            app.form_custom.push(FormCustomField {
                id: String::new(),
                name: "CPF".into(),
                value: "529.982.247-26".into(),
                hidden: false,
                revealed: false,
            });
            let mut harness = harness_sized(app, width);
            harness.run_steps(2);
            shot(&mut harness, &format!("smart-identity-form-{name}-{label}"));
        }
    }
}

/// Grava um cofre cifrado com a sessão de teste (o arquivo da "outra cópia").
fn tkeys_com(session: &crate::crypto::SessionKey, raw: &serde_json::Value, path: &std::path::Path) {
    let bytes = serde_json::to_vec(raw).expect("serializa");
    let sealed = session.seal(&bytes).expect("sela");
    std::fs::write(path, sealed).expect("grava o .tkeys");
}

/// Lê e decifra um `.tkeys` da sessão de teste (para conferir os dois arquivos depois da sincronização).
fn abrir_tkeys(session: &crate::crypto::SessionKey, path: &std::path::Path) -> serde_json::Value {
    let file = std::fs::read(path).expect("lê o .tkeys");
    let (plain, _) = crate::crypto::open_with_key(&session.key_bytes(), &file).expect("abre");
    serde_json::from_slice(&plain).expect("cofre válido")
}

/// O resumo da sincronização aparece ANTES de gravar, e "Gravar nas duas cópias" deixa os dois
/// arquivos com o mesmo conteúdo (lidos de novo do disco, decifrados e comparados por conteúdo).
#[test]
fn the_sync_summary_shows_before_writing_and_updates_both_files() {
    let mut app = unlocked("sync", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("sync");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("a.tkeys").display().to_string();
    let raw_atual = app.raw.clone().expect("cofre");
    app.persist(raw_atual.clone());
    wait_writes(&mut app);

    // A outra cópia: sem um item daqui (que vai para ela) e com um item novo (que vem para cá).
    let mut other = raw_atual.clone();
    other["items"].as_array_mut().expect("itens").pop();
    let mut com_novo = other.clone();
    com_novo["items"].as_array_mut().expect("itens").push(serde_json::json!({
        "id": "novo-da-outra", "kind": "login", "name": "Novo da outra", "favorite": false,
        "folderId": null, "notes": "", "createdAt": 1, "updatedAt": 1, "deletedAt": null,
        "login": {"username": "u", "password": "p", "uris": [], "totp": ""}
    }));
    let other_path = dir.join("other.tkeys");
    // A outra cópia é cifrada com a MESMA sessão do cofre aberto (cópias do mesmo cofre, mesma senha).
    tkeys_com(app.session.as_ref().expect("sessão"), &com_novo, &other_path);

    // O resumo aparece ANTES de gravar: nada mudou nos arquivos ainda.
    app.sync_with_other(&other_path.display().to_string());
    assert!(app.sync_open, "modal do resumo");
    let antes = std::fs::read(&other_path).expect("outra cópia ainda no disco");
    let mut harness = harness(app);
    harness.run_steps(2);
    let linha = node_text(&harness.get_by_label_contains("added from the other copy"));
    assert!(linha.contains("1 item added"), "resumo antes de gravar, no singular: {linha}");
    harness.get_by_label_contains("1 item goes to the other copy");

    // Gravar: os DOIS arquivos ficam iguais e o cofre adota o item novo.
    harness.get_by_label("Save to both copies").click();
    harness.run_steps(2);
    // A gravação (e a conferência) das duas cópias roda na thread do save; o modal fica aberto até o resultado.
    harness.state_mut().flush_saves();
    harness.run_steps(1);
    assert!(!harness.state().sync_open);
    assert!(harness.state().toast.as_ref().is_some_and(|(m, _)| m.contains("identical")), "toast de sincronizado");
    let a = abrir_tkeys(harness.state().session.as_ref().expect("sessão"), &dir.join("a.tkeys"));
    let b = abrir_tkeys(harness.state().session.as_ref().expect("sessão"), &other_path);
    assert!(crate::merge::json_same(&a, &b), "as duas cópias ficaram iguais");
    assert!(a["items"].as_array().is_some_and(|arr| arr.iter().any(|i| i["name"] == "Novo da outra")));
    assert_ne!(std::fs::read(&other_path).expect("regravada"), antes, "a outra cópia mudou no disco");
    assert!(crate::copia_abre(harness.state().session.as_ref().expect("sessão"), &other_path));
}

/// O resumo da sincronização usa a forma certa do plural: "2 items added" ao lado de "1 item updated",
/// nunca "1 items".
#[test]
fn the_sync_summary_pluralizes_counts() {
    let mut app = unlocked("sync-plural", Prefs::new("en", ThemeMode::Dark));
    app.sync_plan = Some(crate::SyncPlan {
        other_path: r"C:\Users\joao\OneDrive\cofre.tkeys".into(),
        merged: app.raw.clone().expect("cofre"),
        summary: crate::merge::MergeSummary {
            added: 2,
            updated: 1,
            trashed: 0,
            restored: 0,
            conflicts: 0,
            folders_added: 0,
            to_other: 0,
            folders_to_other: 0,
        },
        version: app.state_version,
    });
    app.sync_open = true;
    let mut harness = harness(app);
    harness.run_steps(2);
    harness.get_by_label_contains("2 items added from the other copy");
    harness.get_by_label_contains("1 item updated (the other copy was newer)");
    assert_eq!(harness.query_all_by_label_contains("1 items").count(), 0, "nada de \"1 items\"");
}

/// O relatório da importação usa o plural: "1 item imported" e "2 cards/identities skipped".
#[test]
fn the_import_report_pluralizes_counts() {
    let mut app = unlocked("import-report", Prefs::new("en", ThemeMode::Dark));
    app.import_report = Some((1, 2));
    let mut harness = harness(app);
    harness.run_steps(2);
    harness.get_by_label_contains("1 item imported");
    harness.get_by_label_contains("2 cards/identities skipped — Local Keys keeps logins and notes");
    assert_eq!(harness.query_all_by_label_contains("1 items").count(), 0, "nada de \"1 items\"");
}

/// "Salvar cópia em pasta sincronizada": a cópia é conferida (abre), passa a ser o cofre em uso e a
/// antiga fica no disco como backup.
#[test]
fn carrying_the_vault_checks_the_copy_and_switches_to_it() {
    let mut app = unlocked("carry", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("carry");
    let synced = dir.join("OneDrive");
    std::fs::create_dir_all(&synced).expect("pasta sincronizada");
    let original = dir.join("orig.tkeys");
    app.path = original.display().to_string();
    let raw = app.raw.clone().expect("cofre");
    app.persist(raw);
    wait_writes(&mut app);

    let destino = synced.join("cofre.tkeys");
    app.carry_vault_to(&destino);
    // A cópia é gravada e conferida na thread do save; o cofre passa a usá-la quando o resultado chega.
    wait_writes(&mut app);
    assert_eq!(app.path, destino.display().to_string(), "passa a usar a cópia");
    assert!(destino.exists(), "a cópia existe");
    assert!(crate::copia_abre(app.session.as_ref().expect("sessão"), &destino), "a cópia abre com a mesma senha");
    assert!(original.exists(), "a antiga fica como backup");
    assert!(app.toast.as_ref().is_some_and(|(m, _)| m.contains("vault now")));
}

/// Bordas da sincronização: arquivo que não abre (senha errada/corrompido), o próprio cofre em uso e
/// uma cópia já idêntica (nada a fazer).
#[test]
fn sync_edges_wrong_password_same_file_and_identical_copy() {
    let mut app = unlocked("sync-edge", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("sync-edge");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("a.tkeys").display().to_string();
    let raw = app.raw.clone().expect("cofre");
    app.persist(raw.clone());
    wait_writes(&mut app);

    // Bytes que não são um .tkeys: o erro diz O QUÊ (não é um cofre .tkeys), sem pinar mensagem de
    // senha para arquivo que nem é cofre.
    let lixo = dir.join("lixo.tkeys");
    std::fs::write(&lixo, b"isto nao e um cofre").expect("grava lixo");
    app.sync_with_other(&lixo.display().to_string());
    assert!(!app.sync_open);
    assert!(app.err.as_deref().is_some_and(|e| e.contains(".tkeys vault")), "{:?}", app.err);

    // JSON decifrado com a senha certa, mas sem cara de cofre (array): erro de cofre válido e NADA
    // gravado — hoje seria "cofre vazio" e a outra cópia seria regravada.
    let lista = dir.join("lista.tkeys");
    let selado = app.session.as_ref().expect("sessão").seal(b"[1,2,3]").expect("sela");
    std::fs::write(&lista, &selado).expect("grava o array cifrado");
    let antes_atual = std::fs::read(dir.join("a.tkeys")).expect("cofre atual no disco");
    app.err = None;
    app.sync_with_other(&lista.display().to_string());
    assert!(app.err.as_deref().is_some_and(|e| e.contains("valid vault")), "{:?}", app.err);
    assert!(!app.sync_open, "nada de modal");
    assert_eq!(std::fs::read(&lista).expect("outro"), selado, "a outra cópia intocada");
    assert_eq!(std::fs::read(dir.join("a.tkeys")).expect("atual"), antes_atual, "o cofre atual intocado");

    // O próprio arquivo em uso é barrado.
    app.err = None;
    let em_uso = app.path.trim().to_string();
    app.sync_with_other(&em_uso);
    assert!(app.err.as_deref().is_some_and(|e| e.contains("the vault already open. Choose a different copy.")), "{:?}", app.err);

    // Cópia idêntica: o resumo diz que não há nada a fazer (e só oferece fechar).
    let copia = dir.join("copia.tkeys");
    tkeys_com(app.session.as_ref().expect("sessão"), &raw, &copia);
    app.err = None;
    app.sync_with_other(&copia.display().to_string());
    assert!(app.sync_open);
    let mut harness = harness(app);
    harness.run_steps(2);
    harness.get_by_label_contains("already identical");
    assert!(harness.query_by_label("Save to both copies").is_none(), "sem gravar quando nada muda");
}

/// As capturas da fase D: o resumo da sincronização antes de gravar, claro e escuro, 340 e 1100.
#[test]
fn sync_shots() {
    for (width, label) in [(340.0, "340"), (1100.0, "1100")] {
        for (appearance, name) in [(ThemeMode::Light, "light"), (ThemeMode::Dark, "dark")] {
            let mut app = unlocked("shots-sync", Prefs::new("en", appearance));
            app.sync_plan = Some(crate::SyncPlan {
                other_path: r"C:\Users\joao\OneDrive\cofre.tkeys".into(),
                merged: app.raw.clone().expect("cofre"),
                summary: crate::merge::MergeSummary {
                    added: 2,
                    updated: 1,
                    trashed: 1,
                    restored: 1,
                    conflicts: 1,
                    folders_added: 1,
                    to_other: 3,
                    folders_to_other: 1,
                },
                version: app.state_version,
            });
            app.sync_open = true;
            let mut harness = harness_sized(app, width);
            harness.run_steps(2);
            shot(&mut harness, &format!("sync-summary-{name}-{label}"));
        }
    }
}

/// As larguras das capturas de revisão (mínima e média), com a barra de cima à mostra nos dois temas.
#[test]
fn review_shots() {
    for (width, label) in [(340.0, "340"), (1100.0, "1100")] {
        for (appearance, name) in [(ThemeMode::Light, "light"), (ThemeMode::Dark, "dark")] {
            let mut harness = harness_sized(app("shots", Prefs::new("en", appearance)), width);
            harness.run_steps(2);
            shot(&mut harness, &format!("bar-{name}-{label}"));
            click_bar(&mut harness, GEAR);
            shot(&mut harness, &format!("settings-{name}-{label}"));
            press(&mut harness, egui::Key::Escape, egui::Modifiers::NONE);
            click_bar(&mut harness, SEARCH);
            shot(&mut harness, &format!("palette-{name}-{label}"));

            let mut harness = harness_sized(unlocked("shots-vault", Prefs::new("en", appearance)), width);
            harness.run_steps(2);
            shot(&mut harness, &format!("vault-{name}-{label}"));
            click_bar(&mut harness, SEARCH);
            shot(&mut harness, &format!("vault-palette-{name}-{label}"));
            press(&mut harness, egui::Key::Escape, egui::Modifiers::NONE);
            click_more(&mut harness);
            shot(&mut harness, &format!("vault-more-{name}-{label}"));
            press(&mut harness, egui::Key::Escape, egui::Modifiers::NONE);
            harness.get_by_label("Folders").click();
            harness.run_steps(2);
            shot(&mut harness, &format!("vault-folders-{name}-{label}"));
        }
    }
}

/// As capturas de QA do contraste (LOCALKEYS_QA_RENDER), nos dois temas: lista com seleção, hover no
/// pill de perigo, formulário com a linha de erro, hover no pill primário, diálogo do "Export to
/// vault" com erro e a paleta aberta.
#[test]
fn contrast_shots() {
    for (appearance, name) in [(ThemeMode::Light, "light"), (ThemeMode::Dark, "dark")] {
        // Lista destrancada com a seleção múltipla na linha (barra + contorno do accent).
        let mut app = unlocked("contrast-list", Prefs::new("en", appearance));
        app.selection.select_only(&item_id(&app, "1lib.sk"));
        let mut qa = harness(app);
        qa.run_steps(2);
        shot(&mut qa, &format!("contrast-list-{name}"));
        hover_label(&mut qa, "Delete selected");
        shot(&mut qa, &format!("contrast-list-danger-hover-{name}"));

        // Formulário de item novo com a linha de erro no rodapé fixo.
        let mut app = unlocked("contrast-form", Prefs::new("en", appearance));
        app.open_add_form(NewKind::Login);
        app.add_name = "exemplo".into();
        app.form_err = Some("the vault could not be saved".into());
        let mut qa = harness(app);
        qa.run_steps(3);
        shot(&mut qa, &format!("contrast-form-error-{name}"));
        hover_label(&mut qa, "Save");
        shot(&mut qa, &format!("contrast-form-primary-hover-{name}"));

        // Diálogo do "Export to vault" com o erro de senhas diferentes.
        let (mut app, item, _folder) = unlocked_for_vault_export("contrast-export", Prefs::new("en", appearance));
        app.selection.select_only(&item);
        let mut qa = harness(app);
        qa.run_steps(2);
        qa.state_mut().export_vault_chosen("C:\\tmp\\novo.tkeys".into());
        qa.run_steps(12);
        qa.state_mut().export_vault_pass = "uma".into();
        qa.state_mut().export_vault_confirm = "outra".into();
        click_labelled_button(&mut qa, "Create vault");
        shot(&mut qa, &format!("contrast-export-error-{name}"));

        // Paleta aberta (o rótulo de grupo é o texto secundário da linha selecionada).
        let mut qa = harness(unlocked("contrast-palette", Prefs::new("en", appearance)));
        qa.run_steps(2);
        click_bar(&mut qa, SEARCH);
        shot(&mut qa, &format!("contrast-palette-{name}"));
    }
}

/// Ctrl+clique marca uma linha e desmarca na segunda; a barra conta os marcados e a linha marcada
/// expõe o estado de seleção para o leitor de tela. Clique simples não mexe na seleção.
#[test]
fn ctrl_click_selects_two_rows_and_the_bar_counts_them() {
    let mut harness = harness(unlocked("select-ctrl", Prefs::new("en", ThemeMode::Dark)));
    harness.run_steps(2);
    click_row(&mut harness, "192.168.1.34", egui::Modifiers::COMMAND);
    click_row(&mut harness, "1lib.sk", egui::Modifiers::COMMAND);
    assert_eq!(harness.state().selection.len(), 2);
    let id = item_id(harness.state(), "1lib.sk");
    assert!(harness.state().selection.contains(&id));
    harness.get_by_label("2 selected");
    let node = harness.get_by_label_contains("1lib.sk");
    assert_eq!(node.accesskit_node().data().toggled(), Some(Toggled::True), "a linha marcada expõe o estado de seleção");
    // O clique simples na linha continua como hoje: não mexe na seleção.
    click_row(&mut harness, "account.matrix.org", egui::Modifiers::NONE);
    assert_eq!(harness.state().selection.len(), 2);
}

/// Shift+clique seleciona o intervalo pela ordem visível (a mesma da lista filtrada).
#[test]
fn shift_click_selects_the_visible_range() {
    let mut harness = harness(unlocked("select-shift", Prefs::new("en", ThemeMode::Dark)));
    harness.run_steps(2);
    click_row(&mut harness, "192.168.1.34", egui::Modifiers::COMMAND);
    click_row(&mut harness, "account.matrix.org", egui::Modifiers::SHIFT);
    // Ordem visível: 192.168.1.34 (favorito), 1lib.sk, account.matrix.org.
    assert_eq!(harness.state().selection.len(), 3, "as {:?}", harness.state().selection.ids().collect::<Vec<_>>());
    harness.get_by_label("3 selected");
}

/// Ctrl+A pega tudo que está visível e `Esc` limpa; a barra some com a seleção vazia.
#[test]
fn ctrl_a_selects_visible_items_and_escape_clears() {
    let mut harness = harness(unlocked("select-all", Prefs::new("en", ThemeMode::Dark)));
    harness.run_steps(2);
    press(&mut harness, egui::Key::A, egui::Modifiers::COMMAND);
    assert_eq!(harness.state().selection.len(), 3);
    harness.get_by_label("3 selected");
    press(&mut harness, egui::Key::Escape, egui::Modifiers::NONE);
    assert!(harness.state().selection.is_empty());
    assert!(harness.query_by_label("3 selected").is_none(), "a barra some com a seleção vazia");
}

/// Trocar a busca zera a seleção: os ids marcados podem nem estar na lista nova.
#[test]
fn changing_the_search_clears_the_selection() {
    let mut harness = harness(unlocked("select-search", Prefs::new("en", ThemeMode::Dark)));
    harness.run_steps(2);
    click_row(&mut harness, "192.168.1.34", egui::Modifiers::COMMAND);
    click_row(&mut harness, "1lib.sk", egui::Modifiers::COMMAND);
    assert_eq!(harness.state().selection.len(), 2);
    harness.get_by_role(Role::TextInput).click();
    harness.run_steps(2);
    harness.input_mut().events.push(egui::Event::Text("1lib".into()));
    harness.run_steps(2);
    assert_eq!(harness.state().search, "1lib", "o texto entrou no campo de busca");
    assert!(harness.state().selection.is_empty(), "a busca nova não herda a seleção da lista antiga");
}

/// Trocar o filtro de tipo também zera a seleção (a lista visível muda).
#[test]
fn changing_the_filter_clears_the_selection() {
    let mut harness = harness(unlocked("select-filter", Prefs::new("en", ThemeMode::Dark)));
    harness.run_steps(2);
    click_row(&mut harness, "192.168.1.34", egui::Modifiers::COMMAND);
    click_row(&mut harness, "1lib.sk", egui::Modifiers::COMMAND);
    assert_eq!(harness.state().selection.len(), 2);
    harness.get_by_label("Filter").click();
    harness.run_steps(2);
    harness.get_by_label("Cards").click();
    harness.run_steps(2);
    assert!(!harness.state().filters.is_clear(), "o filtro mudou");
    assert!(harness.state().selection.is_empty(), "a lista filtrada não herda a seleção da anterior");
}

/// "Move to folder…" põe os dois itens na pasta com UMA gravação; com o filtro por pasta a lista
/// passa a mostrar só eles.
#[test]
fn moving_the_selection_to_a_folder_updates_both_items_in_one_write() {
    let mut app = unlocked_folder("select-move", "Work", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("select-move");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    let baseline = persist_now(&mut app);
    let folder_id = app.raw.as_ref().and_then(|r| crate::vault::folders(r).into_iter().next()).map(|f| f.id).expect("pasta criada");
    let mut harness = harness(app);
    harness.run_steps(2);
    click_row(&mut harness, "192.168.1.34", egui::Modifiers::COMMAND);
    click_row(&mut harness, "1lib.sk", egui::Modifiers::COMMAND);
    harness.get_by_label("Move to folder…").click();
    harness.run_steps(2);
    click_menu_item(&mut harness, "Work");
    assert_eq!(harness.state().persist_count - baseline, 1, "o lote grava uma vez só");
    for name in ["192.168.1.34", "1lib.sk"] {
        let id = item_id(harness.state(), name);
        assert_eq!(item_by_id(harness.state(), &id)["folderId"], serde_json::Value::String(folder_id.clone()), "{name} foi para a pasta");
    }
    assert!(harness.state().selection.is_empty());
    // Com o filtro por pasta, só os dois aparecem.
    harness.get_by_label("Work").click();
    harness.run_steps(2);
    assert_eq!(harness.state().folder_filter.as_deref(), Some(folder_id.as_str()));
    assert!(harness.query_by_label_contains("192.168.1.34").is_some());
    assert!(harness.query_by_label_contains("1lib.sk").is_some());
    assert!(harness.query_by_label_contains("account.matrix.org").is_none(), "o que ficou fora da pasta sai da lista");
}

/// "Delete selected" pede confirmação com a contagem, manda os dois para a lixeira com UMA gravação e
/// limpa a seleção; o `Delete` do teclado abre a mesma confirmação.
#[test]
fn deleting_the_selection_asks_with_the_count_and_moves_items_to_the_trash() {
    let mut app = unlocked("select-delete", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("select-delete");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    let baseline = persist_now(&mut app);
    let ids = [item_id(&app, "192.168.1.34"), item_id(&app, "1lib.sk")];
    let mut harness = harness(app);
    harness.run_steps(2);
    click_row(&mut harness, "192.168.1.34", egui::Modifiers::COMMAND);
    click_row(&mut harness, "1lib.sk", egui::Modifiers::COMMAND);
    // O teclado aciona a mesma confirmação; cancelar não muda nada.
    press(&mut harness, egui::Key::Delete, egui::Modifiers::NONE);
    harness.get_by_label("Move 2 items to the trash?");
    harness.get_by_label("Cancel").click();
    harness.run_steps(2);
    assert_eq!(harness.state().selection.len(), 2, "cancelar preserva a seleção");
    harness.get_by_label("Delete selected").click();
    harness.run_steps(2);
    harness.get_by_label("Move 2 items to the trash?");
    harness.get_by_label("Confirm").click();
    harness.run_steps(2);
    assert_eq!(harness.state().persist_count - baseline, 1, "o lote grava uma vez só");
    assert!(harness.state().selection.is_empty());
    assert!(harness.query_by_label("2 selected").is_none(), "a barra some com a seleção vazia");
    for (name, id) in [("192.168.1.34", &ids[0]), ("1lib.sk", &ids[1])] {
        assert!(harness.state().items.iter().all(|item| &item.id != id), "{name} saiu da lista principal");
        let item = item_by_id(harness.state(), id);
        assert!(item.get("deletedAt").is_some_and(|v| !v.is_null()), "{name} foi para a lixeira");
        assert_eq!(item["deletedAt"], item["updatedAt"], "o lote carimba os dois campos com o mesmo now");
    }
    assert!(harness.query_by_label_contains("192.168.1.34").is_none(), "a linha apagada sai da tela");
}

/// Um item da seleção que sumiu do cofre: mensagem de erro traduzida e NADA gravado.
#[test]
fn a_missing_selected_item_reports_the_error_and_writes_nothing() {
    let mut app = unlocked("select-missing", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("select-missing");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    let baseline = persist_now(&mut app);
    let antes = std::fs::read(&app.path).expect("cofre em disco");
    app.selection.select_only("fantasma");
    let mut harness = harness(app);
    harness.run_steps(2);
    harness.get_by_label("Delete selected").click();
    harness.run_steps(2);
    harness.get_by_label("Move 1 item to the trash?");
    harness.get_by_label("Confirm").click();
    harness.run_steps(2);
    let erro = harness.state().err.clone().expect("a mensagem do lote");
    assert!(erro.contains("no longer exists"), "mensagem traduzida da variante: {erro}");
    assert_eq!(harness.state().persist_count, baseline, "nada foi gravado");
    assert_eq!(std::fs::read(&harness.state().path).expect("cofre em disco"), antes, "o arquivo ficou byte a byte igual");
}

/// Uma release falsa só para o prompt do atualizador abrir (nada é baixado, nada instala).
fn fake_release() -> craft_update::Release {
    craft_update::Release {
        tag: "v99.0.0".into(),
        version: craft_update::parse_version("99.0.0"),
        name: "Local Keys v99.0.0".into(),
        published_at: None,
        html_url: "https://github.com/Styx-Studios/Local-Keys/releases/tag/v99.0.0".into(),
        notes: String::new(),
        prerelease: false,
        assets: Vec::new(),
    }
}

/// O prompt do atualizador aberto é um modal como os outros: o teclado da seleção (`Delete` inclusive) não age
/// por baixo dele.
#[test]
fn the_open_update_prompt_keeps_the_selection_keys_off_the_list() {
    let mut app = unlocked("select-update-prompt", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("select-update-prompt");
    // Sem o arquivo do launcher: o prompt pode abrir.
    app.pin_updater_for_test(dir.join("pins.json"));
    let mut harness = harness(app);
    harness.run_steps(2);
    click_row(&mut harness, "192.168.1.34", egui::Modifiers::COMMAND);
    click_row(&mut harness, "1lib.sk", egui::Modifiers::COMMAND);
    assert_eq!(harness.state().selection.len(), 2);

    harness.state_mut().updater.offer(fake_release());
    harness.run_steps(2);
    assert!(harness.state().updater.prompt_open(), "o prompt do atualizador está aberto");
    assert!(harness.state().any_modal_open(), "e conta como modal para o teclado da seleção");

    press(&mut harness, egui::Key::Delete, egui::Modifiers::NONE);
    assert!(harness.state().batch_delete_ask.is_none(), "o Delete não abre a confirmação por baixo do prompt");
    assert_eq!(harness.state().selection.len(), 2, "a seleção fica intacta");
}

/// Mover a seleção para a pasta em que os itens JÁ estão não muda nada: nada é gravado e a seleção continua para
/// a pessoa escolher outro destino.
#[test]
fn moving_the_selection_into_the_folder_it_is_already_in_writes_nothing() {
    let (mut app, folder_id) = unlocked_in_folder("select-same-move", "Work", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("select-same-move");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    let baseline = persist_now(&mut app);
    let mut harness = harness(app);
    harness.run_steps(2);
    click_row(&mut harness, "192.168.1.34", egui::Modifiers::COMMAND);
    click_row(&mut harness, "1lib.sk", egui::Modifiers::COMMAND);
    harness.get_by_label("Move to folder…").click();
    harness.run_steps(2);
    click_menu_item(&mut harness, "Work");
    assert_eq!(harness.state().persist_count, baseline, "os itens já estavam na pasta: nada é gravado");
    assert_eq!(harness.state().selection.len(), 2, "sem mudança nenhuma, a seleção fica");
    assert!(harness.state().err.is_none(), "e nenhum erro aparece: {:?}", harness.state().err);
    for name in ["192.168.1.34", "1lib.sk"] {
        let id = item_id(harness.state(), name);
        assert_eq!(item_by_id(harness.state(), &id)["folderId"], serde_json::Value::String(folder_id.clone()), "{name} continua na pasta");
    }
}

/// "No folder" no menu de mover é uma operação como as outras: tira os itens da pasta com UMA gravação e limpa a
/// seleção.
#[test]
fn moving_the_selection_to_no_folder_takes_them_out_of_the_folder() {
    let (mut app, _folder_id) = unlocked_in_folder("select-no-folder", "Work", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("select-no-folder");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    let baseline = persist_now(&mut app);
    let mut harness = harness(app);
    harness.run_steps(2);
    click_row(&mut harness, "192.168.1.34", egui::Modifiers::COMMAND);
    click_row(&mut harness, "1lib.sk", egui::Modifiers::COMMAND);
    harness.get_by_label("Move to folder…").click();
    harness.run_steps(2);
    click_menu_item(&mut harness, "No folder");
    assert_eq!(harness.state().persist_count - baseline, 1, "o lote grava uma vez só");
    assert!(harness.state().selection.is_empty(), "a barra some com a seleção vazia");
    for name in ["192.168.1.34", "1lib.sk"] {
        let id = item_id(harness.state(), name);
        assert!(item_by_id(harness.state(), &id)["folderId"].is_null(), "{name} saiu da pasta");
    }
}

/// Um item marcado que sai da LISTA por outra via (o ★ desmarcado com o filtro "Favoritos" ligado) sai também da
/// seleção: o rodapé não pode contar nem apagar às cegas um item que não está na tela.
#[test]
fn a_marked_row_that_leaves_the_list_drops_out_of_the_selection() {
    let mut app = unlocked("select-prune", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("select-prune");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    let mut harness = harness(app);
    harness.run_steps(2);

    // Só o favorito na lista: desfavoritá-lo tira a própria linha que está marcada. (O filtro entra direto no
    // estado: o que este teste exercita é a poda da seleção, não o popup de filtros.)
    harness.state_mut().filters.only.favorites = true;
    harness.run_steps(2);
    click_row(&mut harness, "192.168.1.34", egui::Modifiers::COMMAND);
    assert_eq!(harness.state().selection.len(), 1);
    harness.get_by_label("1 selected");

    let id = item_id(harness.state(), "192.168.1.34");
    harness.state_mut().toggle_favorite(&id);
    harness.run_steps(2);

    assert!(harness.state().selection.is_empty(), "o item marcado saiu da lista: sai da seleção");
    assert!(harness.query_by_label_contains("selected").is_none(), "o rodapé some junto");
    assert!(harness.state().err.is_none(), "a poda não inventa erro: {:?}", harness.state().err);
}

/// O menu "Move to folder…" é um popup do egui: com ele aberto o teclado é dele — `Esc` fecha o menu em vez de
/// limpar a seleção, e `Delete` não abre a confirmação por baixo.
#[test]
fn an_open_popup_keeps_the_selection_keys_off_the_list() {
    let mut harness = harness(unlocked("select-popup", Prefs::new("en", ThemeMode::Dark)));
    harness.run_steps(2);
    click_row(&mut harness, "192.168.1.34", egui::Modifiers::COMMAND);
    click_row(&mut harness, "1lib.sk", egui::Modifiers::COMMAND);
    assert_eq!(harness.state().selection.len(), 2);

    harness.get_by_label("Move to folder…").click();
    harness.run_steps(2);
    assert!(harness.ctx.any_popup_open(), "o menu de mover está aberto como popup do egui");

    press(&mut harness, egui::Key::Delete, egui::Modifiers::NONE);
    assert!(harness.state().batch_delete_ask.is_none(), "o Delete não abre a confirmação por baixo do menu");
    assert_eq!(harness.state().selection.len(), 2, "a seleção fica intacta");

    press(&mut harness, egui::Key::Escape, egui::Modifiers::NONE);
    assert_eq!(harness.state().selection.len(), 2, "o Esc fecha o menu, não limpa a seleção");
}

/// Um cofre com uma pasta, um item COM anexo nela e os outros fora — para o export levar só o escolhido.
fn unlocked_for_vault_export(name: &str, prefs: Prefs) -> (KeysApp, String, String) {
    let mut app = unlocked(name, prefs);
    let mut raw = app.raw.clone().expect("cofre aberto");
    crate::vault::add_folder(&mut raw, "Work");
    let folder_id = crate::vault::folders(&raw).into_iter().next().map(|f| f.id).expect("pasta criada");
    let item_id = raw["items"]
        .as_array()
        .and_then(|items| items.iter().find(|item| item["name"] == "192.168.1.34"))
        .and_then(|item| item["id"].as_str())
        .map(str::to_string)
        .expect("item do fixture");
    crate::vault::set_item_folder(&mut raw, &item_id, Some(&folder_id));
    assert!(crate::vault::add_attachment(&mut raw, &item_id, "nota.txt", "text/plain", "aGk="), "anexo do fixture");
    app.adopt(crate::crypto::test_session(), raw);
    (app, item_id, folder_id)
}

/// KDF mínimo: o export não pode custar 1 s de Argon2id em cada rodada do gate.
fn light_kdf() -> crate::crypto::KdfParams {
    crate::crypto::KdfParams { m_cost: 512, t_cost: 1, p_cost: 1 }
}

/// O diálogo "Export to vault" desenha os dois campos de senha com largura usável em 480 px (eles colapsavam num
/// quadradinho dentro do `Grid`).
#[test]
fn the_export_vault_password_fields_have_a_usable_width_at_480() {
    let (mut app, item_id, _folder) = unlocked_for_vault_export("vexport-width", Prefs::new("en", ThemeMode::Dark));
    app.selection.select_only(&item_id);
    let mut harness = harness(app);
    harness.run_steps(2);
    harness.state_mut().export_vault_chosen("C:\\tmp\\cofre-exportado.tkeys".into());
    harness.run_steps(2);
    assert!(harness.state().export_vault_open, "o diálogo das senhas abriu");

    let fields: Vec<_> = harness.get_all_by_role(Role::PasswordInput).collect();
    assert!(fields.len() >= 2, "os dois campos de senha estão na árvore: {}", fields.len());
    for (i, field) in fields.iter().take(2).enumerate() {
        let rect = field.rect();
        assert!(rect.width() >= 150.0, "campo {i} com {} px (diálogo de 400 px)", rect.width());
        assert!(harness.ctx.content_rect().contains_rect(rect), "campo {i} fora da janela: {rect:?}");
    }
}

/// A barra da seleção mostra "Clear selection" DENTRO da janela em 480 px (antes a ação ficava cortada na borda).
#[test]
fn the_selection_bar_shows_clear_selection_inside_the_window_at_480() {
    let mut app = unlocked("selbar-480", Prefs::new("en", ThemeMode::Dark));
    app.selection.select_only(&item_id(&app, "1lib.sk"));
    let mut harness = harness(app);
    harness.run_steps(2);

    let clear = harness.get_by_label("Clear selection");
    let rect = clear.rect();
    let window = harness.ctx.content_rect();
    assert!(window.contains_rect(rect), "Clear selection em {rect:?}, janela {window:?}");

    clear.click();
    harness.run_steps(2);
    assert!(harness.state().selection.is_empty(), "o botão limpa a seleção");
}

/// Com a lista mais alta que a janela (10 itens, 480×660 e 480×780), o rodapé reserva o próprio espaço antes da
/// lista: o "Clear selection" fica dentro da janela e funciona. Antes, o `ScrollArea` tomava toda a altura e a
/// barra desenhada depois caía fora.
#[test]
fn the_selection_bar_fits_in_the_window_with_a_long_list() {
    for (width, height) in [(480.0, 660.0), (480.0, 780.0)] {
        let mut app = unlocked_with(10, "selbar-long", Prefs::new("en", ThemeMode::Dark));
        app.selection.select_only(&item_id(&app, "conta-00.exemplo.com"));
        let mut harness = harness_wh(app, width, height);
        harness.run_steps(2);

        let clear = harness.get_by_label("Clear selection");
        let rect = clear.rect();
        let window = harness.ctx.content_rect();
        assert!(window.contains_rect(rect), "Clear selection em {rect:?}, janela {window:?} ({width}×{height})");

        clear.click();
        harness.run_steps(2);
        assert!(harness.state().selection.is_empty(), "o botão limpa a seleção ({width}×{height})");
    }
}

/// Item 2 do 030 em duas partes. O defeito do 027 era a LASCA de linha cortada pelo rolamento no TOPO da
/// área da lista — logo sob a busca — lida como vazamento: a régua agora delimita o topo da área e o
/// contêiner "Item list" (nó List) fica entre a busca e as linhas, com a régua SEMPRE desenhada mesmo
/// com a lista vazia (a lista não pula ao digitar — revisão 2, item E). A reserva do rodapé (painel de
/// baixo, 1203753) segue travada: nenhuma linha invade a faixa do rodapé com a lista rolada até o fim.
/// E com o resumo da junção aberto o rodapé inteiro sai da frente (item 3): nada pingando atrás do diálogo.
#[test]
fn the_scrolled_list_stays_out_of_the_footer_strip_even_with_a_modal_open() {
    let app = unlocked_with(30, "lista-rodape", Prefs::new("en", ThemeMode::Dark));
    let mut harness = harness_wh(app, 480.0, 660.0);
    harness.run_steps(2);

    // A LISTA é o nó nomeado entre a busca e as linhas ("Item list", revisão 2, item E — a régua
    // virou pintura pura: `Role::Separator` não existe no accesskit 0.25.1 e um Splitter habilitado
    // anunciaria um divisor redimensionável que não redimensiona nada; o rótulo mora no contêiner).
    let busca = harness.get_all_by_role(Role::TextInput).map(|n| n.rect()).next().expect("o campo de busca da lista");
    let primeira = harness.get_by_label_contains("conta-00.exemplo.com").rect();
    let lista = harness.get_by_label("Item list").rect();
    assert!(
        lista.top() >= busca.bottom() && lista.contains_rect(primeira),
        "o contêiner 'Item list' saiu de entre a busca e as linhas: lista {lista:?}, busca {busca:?}, primeira {primeira:?}"
    );

    // A régua é SEMPRE desenhada (revisão 2, item E): com a busca escondendo todas as linhas, o
    // aviso "No items match the search" começa na MESMA altura do contêiner da lista — a lista não
    // pula ao digitar. (O topo do TEXTO da primeira linha fica 3 px abaixo: é o inner_margin do
    // Frame da linha, não pulo de layout.)
    let mut vazio = harness_wh(unlocked_with(30, "lista-rodape-vazio", Prefs::new("en", ThemeMode::Dark)), 480.0, 660.0);
    vazio.run_steps(2);
    vazio.state_mut().search = "zzzz-nada".into();
    vazio.run_steps(2);
    let sem = vazio.get_by_label_contains("No items match the search").rect();
    let com = lista;
    assert!(
        (sem.top() - com.top()).abs() < 0.5,
        "a lista pulou ao esvaziar: 'no match' em {}, contêiner da lista com resultado em {}",
        sem.top(),
        com.top()
    );

    // Rola a lista até o fim: o ponteiro precisa estar sobre ela para a roda rolar (delta em pontos:
    // 80 × 30 pt = 2400 pt, mais que a altura do conteúdo de 30 linhas, para garantir o fim do rolamento).
    harness.input_mut().events.push(egui::Event::PointerMoved(egui::pos2(240.0, 400.0)));
    harness.run_steps(1);
    for _ in 0..80 {
        harness.input_mut().events.push(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -30.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::default(),
        });
    }
    harness.run_steps(80);
    // O scroll chegou ao FIM: a primeira linha ficou acima do viewport (o nó continua na árvore, mas
    // com rect fora da janela).
    let primeira = harness.query_by_label_contains("conta-00.exemplo.com").expect("a primeira linha existe na árvore");
    assert!(primeira.rect().bottom() <= 0.0, "a lista não rolou até o fim: primeira linha em {:?}", primeira.rect());

    // Nenhuma linha invade a faixa do rodapé: os botões das linhas visíveis terminam acima da faixa
    // (o painel tem folga de 8 no topo, então a faixa começa 8 acima do rótulo).
    let rodape = harness.get_by_label_contains("Items:").rect();
    let faixa_topo = rodape.top() - 8.0;
    let janela = harness.ctx.content_rect();
    for node in harness.root().children_recursive() {
        if node.accesskit_node().role() != Role::Button {
            continue;
        }
        let texto = node_text(&node);
        if !matches!(texto.as_str(), "Delete" | "Edit" | "Attachments") {
            continue;
        }
        let rect = node.rect();
        if !janela.intersects(rect) {
            continue; // linha fora do viewport
        }
        assert!(rect.bottom() <= faixa_topo, "linha '{texto}' invade a faixa do rodapé: botão em {rect:?}, faixa começa em {faixa_topo}");
    }

    // Com a lista rolada, o resumo da junção abre por cima (o cenário dos prints do 027) e o rodapé
    // inteiro sai da frente: nem a contagem fica atrás do diálogo.
    harness.state_mut().merge_plan = Some(crate::MergePlan {
        other_path: r"C:\Users\Hades\AppData\Local\Temp\opencode\keys-prints-030\cofre-outro.tkeys".into(),
        merged: harness.state().raw.clone().expect("cofre"),
        summary: localkeys_core::merge_other::MergeSummary { added: 1, ..Default::default() },
        version: harness.state().state_version,
    });
    harness.run_steps(2);
    harness.get_by_label_contains("Merge another vault");
    assert!(harness.query_by_label_contains("Items:").is_none(), "o rodapé (a contagem) aparece atrás do diálogo aberto");
}

/// O menu de mover com 20 pastas (pedido 030, item 6): a lista rola dentro da popup e a pasta do
/// FIM é alcançável pelo teclado (setas + Enter) — e o mover grava a pasta certa com UMA gravação.
#[test]
fn the_move_menu_reaches_the_last_folder_by_keyboard_and_moves_there() {
    let mut app = unlocked("move-20", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("move-20");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    let mut raw = app.raw.clone().expect("cofre aberto");
    let pastas = [
        "Trabalho",
        "Banco",
        "Pessoal",
        "Trabalho Remoto Projeto Alfa 2026",
        "Configurações do Sistema",
        "🚀 Lançamentos",
        "Documentação Técnica Interna",
        "Finanças Pessoais e Impostos Anuais",
        "Clientes Importantes",
        "Servidores e Infraestrutura",
        "Redes Sociais",
        "Compras Online",
        "Saúde e Bem-Estar",
        "Educação e Cursos",
        "Viagens",
        "Casas e Aluguéis",
        "Veículos",
        "Assinaturas e Serviços",
        "Backup e Recuperação",
        "Arquivo Morto 2020-2024",
    ];
    for nome in pastas {
        crate::vault::add_folder(&mut raw, nome);
    }
    let ids: Vec<String> = crate::vault::folders(&raw).into_iter().map(|f| f.id).collect();
    assert_eq!(ids.len(), 20, "20 pastas");
    for i in 0..30 {
        let nome = format!("conta-{i:02}.exemplo.com");
        let form = crate::vault::LoginForm { name: &nome, username: "joao", password: "x", totp: "", url: "", notes: "" };
        crate::vault::add_login(&mut raw, form);
    }
    let item_ids: Vec<String> = raw["items"].as_array().unwrap().iter().map(|it| it["id"].as_str().unwrap().to_string()).collect();
    for (i, id) in item_ids.iter().enumerate() {
        let pasta = &ids[i % ids.len()];
        assert!(crate::vault::set_item_folder(&mut raw, id, Some(pasta)));
    }
    app.adopt(crate::crypto::test_session(), raw);
    let baseline = persist_now(&mut app);

    // Janela BAIXA (480×500): a popup do mover não cabe inteira e o segue-foco da rolagem é exercido
    // (a pasta do fim, com o foco nela, tem de continuar dentro da popup).
    let mut harness = harness_wh(app, 480.0, 560.0);
    harness.run_steps(2);
    // A seleção direta pelo estado (as linhas podem estar fora do viewport com 30 itens e 20 pastas).
    for i in 0..3 {
        let nome = format!("conta-{i:02}.exemplo.com");
        let id = item_id(harness.state(), &nome);
        harness.state_mut().selection.toggle(&id);
    }
    harness.run_steps(2);
    harness.get_by_label("Move to folder…").click();
    harness.run_steps(10);
    for node in harness.root().children_recursive() {
        let t = node_text(&node);
        if t.contains("folder") || t.contains("selected") {
            eprintln!("TREE: {t} rect={:?}", node.rect());
        }
    }
    harness.get_by_label("No folder"); // a popup abriu

    // O teclado até a ÚLTIMA pasta: "No folder" + 20 pastas = 21 opções; o primeiro ArrowDown cai no
    // "No folder" (índice 0), então 21 setas alcançam o índice 20 = a pasta do fim.
    for _ in 0..21 {
        press(&mut harness, egui::Key::ArrowDown, egui::Modifiers::NONE);
    }
    // O destaque do teclado tem de estar VISÍVEL: a popup termina no topo do botão ("Move to folder…"),
    // então a pasta do fim, com o foco nela, tem de caber acima dele. O rótulo também existe nos chips
    // da janela — o nó da POPUP é o de maior topo (a popup cobre a metade de baixo da janela).
    let ultima = harness
        .get_all_by_label_contains("Arquivo Morto 2020-2024")
        .map(|n| n.rect())
        .max_by_key(|r| r.top() as i64)
        .expect("a pasta do fim existe na árvore");
    let botao = harness.get_by_label("Move to folder…").rect();
    assert!(
        ultima.bottom() <= botao.top() + 8.0,
        "a pasta do fim ficou fora da popup com o foco nela: rect {ultima:?}, popup termina em {}",
        botao.top()
    );
    press(&mut harness, egui::Key::Enter, egui::Modifiers::NONE);
    harness.run_steps(3);

    let pasta_fim = ids.last().expect("a última pasta").clone();
    assert!(harness.state().selection.is_empty(), "o mover de sucesso limpa a seleção");
    assert_eq!(harness.state().persist_count - baseline, 1, "o lote grava UMA vez");
    for i in 0..3 {
        let nome = format!("conta-{i:02}.exemplo.com");
        let it = item_by_id(harness.state(), &item_id(harness.state(), &nome));
        assert_eq!(it["folderId"].as_str(), Some(pasta_fim.as_str()), "o {nome} foi para a pasta do fim");
    }
}

/// A barra da seleção sai da frente enquanto um diálogo modal está aberto: "Move to folder…" não pode
/// aparecer atrás do rodapé do Edit (os prints do 027 mostravam a barra colada no cartão do diálogo).
/// Parametrizado nos DOIS casos que existem (revisão 2, item 3): o aviso de cofre grande (`attach_warn`)
/// é um Modal de verdade e esconde barra + rodapé; a paleta (Ctrl+K) é um popup do topo SEM véu — o
/// rodapé CONTINUA à vista, porque escondê-lo deixava uma faixa vazia que nada cobria (revisão 3, item C).
#[test]
fn the_selection_bar_steps_aside_while_a_modal_is_open() {
    for (caso, esconde) in [("edit aberto", true), ("aviso de cofre grande", true), ("paleta aberta (Ctrl+K)", false)] {
        // COM seleção: a barra está no rodapé e sai da árvore com um modal de verdade.
        let mut barra = harness(unlocked_with(6, "selbar-modal", Prefs::new("en", ThemeMode::Dark)));
        barra.run_steps(2);
        click_row(&mut barra, "conta-00.exemplo.com", egui::Modifiers::COMMAND);
        barra.get_by_label("Move to folder…"); // com a seleção, a barra está lá

        match caso {
            "edit aberto" => {
                // O editor (o botão "Edit" da própria linha) — o cenário do print desktop-mudar-tipo.
                click_labelled_button(&mut barra, "Edit");
                barra.get_by_label("Save"); // o diálogo está aberto
            }
            "aviso de cofre grande" => {
                barra.state_mut().attach_warn = Some(crate::AttachWarning {
                    read: crate::jobs::AttachmentRead {
                        item_id: "conta-00.exemplo.com".into(),
                        name: "grande.txt".into(),
                        mime: "text/plain",
                        size: 1,
                        data_b64: "QQ==".into(),
                    },
                    predicted: 999_999,
                });
                barra.run_steps(2);
            }
            _ => {
                press(&mut barra, egui::Key::K, egui::Modifiers::COMMAND);
                barra.run_steps(2);
            }
        }

        if esconde {
            for acao in ["Move to folder…", "Export to vault…", "Delete selected", "Clear selection"] {
                assert!(
                    barra.query_by_label(acao).is_none(),
                    "{caso}: '{acao}' apareceu atrás do diálogo aberto: a barra da seleção tem de sair da frente"
                );
            }
        } else {
            // A paleta não esconde nada: sem véu, o rodapé escondido ficava solto no ar.
            for acao in ["Move to folder…", "Export to vault…", "Delete selected", "Clear selection"] {
                barra.get_by_label(acao);
            }
        }

        // SEM seleção: o rodapé é a contagem "Items:" — some com um modal de verdade, fica com a
        // paleta (escondê-la deixava uma faixa vazia que nada cobria).
        let mut contagem = harness(unlocked_with(6, "selbar-modal-contagem", Prefs::new("en", ThemeMode::Dark)));
        contagem.run_steps(2);
        contagem.get_by_label_contains("Items:");
        match caso {
            "edit aberto" => {
                let primeira = contagem.get_by_label_contains("conta-00.exemplo.com").rect();
                click_at(&mut contagem, primeira.center());
                contagem.run_steps(2);
                // O clique na linha só EXPANDE a ela: o editor abre pelo botão "Edit" da linha.
                click_labelled_button(&mut contagem, "Edit");
                contagem.get_by_label("Save");
            }
            "aviso de cofre grande" => {
                contagem.state_mut().attach_warn = Some(crate::AttachWarning {
                    read: crate::jobs::AttachmentRead {
                        item_id: "conta-00.exemplo.com".into(),
                        name: "grande.txt".into(),
                        mime: "text/plain",
                        size: 1,
                        data_b64: "QQ==".into(),
                    },
                    predicted: 999_999,
                });
                contagem.run_steps(2);
            }
            _ => {
                press(&mut contagem, egui::Key::K, egui::Modifiers::COMMAND);
                contagem.run_steps(2);
            }
        }
        if esconde {
            assert!(contagem.query_by_label_contains("Items:").is_none(), "{caso}: o rodapé pingou atrás do diálogo");
        } else {
            contagem.get_by_label_contains("Items:");
        }
    }
}

/// O Edit de outro item abre NO TOPO do formulário: a rolagem do miolo não persiste entre aberturas
/// (D04 do teste independente — formulário alto rolado até o fim reabria no fim, Title fora da vista).
#[test]
fn the_edit_form_opens_at_the_top_after_a_scrolled_form_was_closed() {
    let mut app = unlocked_kinds("form-topo", Prefs::new("en", ThemeMode::Dark));
    let id_doc = item_id(&app, "Documentos");
    // Campos personalizados deixam a identidade ALTA (a rolagem passa a existir de verdade).
    let it = item_by_id_mut(&mut app, &id_doc);
    it["customFields"] = serde_json::json!([
        { "id": "c1", "name": "Campo um", "value": "1", "hidden": false },
        { "id": "c2", "name": "Campo dois", "value": "2", "hidden": false }
    ]);
    let mut harness = harness(app);
    harness.run_steps(2);

    // Abre a identidade e rola o miolo até o fim (roda sobre o formulário).
    harness.state_mut().open_edit_form(&id_doc);
    harness.run_steps(2);
    harness.input_mut().events.push(egui::Event::PointerMoved(egui::pos2(170.0, 300.0)));
    harness.run_steps(1);
    for _ in 0..14 {
        harness.input_mut().events.push(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -30.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::default(),
        });
    }
    harness.run_steps(14);
    let title = harness.get_by_label("Title").rect();
    assert!(title.bottom() <= 0.0, "o formulário não rolou até o fim: Title em {title:?}");

    // Fecha (Cancel) e reabre o MESMO formulário alto: o Title tem de estar no topo, à vista — a
    // rolagem do miolo não pode persistir entre aberturas (sem salt ela persistia por id).
    harness.get_by_label("Cancel").click();
    harness.run_steps(2);
    harness.state_mut().open_edit_form(&id_doc);
    harness.run_steps(2);
    let title2 = harness.get_by_label("Title").rect();
    let janela = harness.ctx.content_rect();
    assert!(janela.contains_rect(title2), "o Edit reabriu na rolagem anterior: Title em {title2:?}, janela {janela:?}");
}

/// Pasta com nome mais largo que a janela (D02): o chip trunca com reticências dentro da linha e NÃO
/// infla a UI — a barra da seleção ("Clear selection") e o "×" da busca continuam dentro da janela
/// em 480 px, com a seleção ativa.
#[test]
fn a_very_long_folder_name_does_not_break_the_narrow_layout() {
    let mut app = unlocked("pasta-longa", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("pasta-longa");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    let mut raw = app.raw.clone().expect("cofre aberto");
    let nome_longo = "Arquivamento de Projetos Arquitetônicos e Obras de Infraestrutura do Departamento de Engenharia e Transportes Municipais Consórcio Regional 2026";
    crate::vault::add_folder(&mut raw, nome_longo);
    let form = crate::vault::LoginForm { name: "conta-00.exemplo.com", username: "joao", password: "x", totp: "", url: "", notes: "" };
    crate::vault::add_login(&mut raw, form);
    app.adopt(crate::crypto::test_session(), raw);
    let mut harness = harness_wh(app, 480.0, 640.0);
    harness.run_steps(2);

    // Seleção ativa: a barra do rodapé aparece.
    let id_conta = item_id(harness.state(), "conta-00.exemplo.com");
    harness.state_mut().selection.toggle(&id_conta);
    // Texto na busca: o "×" de limpar aparece.
    harness.state_mut().search = "27".into();
    harness.run_steps(2);

    let janela = harness.ctx.content_rect();
    let chip = harness.get_by_label(nome_longo).rect();
    assert!(janela.contains_rect(chip), "o chip da pasta longa sai da janela: {chip:?}");
    let clear_sel = harness.get_by_label("Clear selection").rect();
    assert!(janela.contains_rect(clear_sel), "'Clear selection' sai da janela: {clear_sel:?}");
    for clear in harness.get_all_by_label("Clear") {
        let rect = clear.rect();
        assert!(janela.contains_rect(rect), "o '×' da busca sai da janela: {rect:?}");
    }
}

/// O menu do ⋯ fecha quando um item é acionado PELO TECLADO (Enter): por mouse o egui fecha no
/// clique, mas Enter não gera clique — sem o `ui.close()` no item, o modal abria com o menu ainda
/// atrás dele, escurecido (D06 do teste independente).
#[test]
fn the_more_menu_closes_when_an_item_is_fired_by_keyboard() {
    let mut harness = harness(unlocked("mais-fechatecla", Prefs::new("en", ThemeMode::Dark)));
    harness.run_steps(2);
    harness.get_by_label("More actions").click();
    harness.run_steps(2);
    harness.get_by_label("Export…"); // o menu abriu

    press(&mut harness, egui::Key::ArrowDown, egui::Modifiers::NONE);
    press(&mut harness, egui::Key::ArrowDown, egui::Modifiers::NONE);
    press(&mut harness, egui::Key::Enter, egui::Modifiers::NONE);
    harness.run_steps(2);

    // O modal de exportação abriu...
    harness.get_by_label("File");
    // ...e o menu FECHOU: nenhum item dele sobrou na árvore.
    for item in ["Import…", "Export…", "Change master password…", "Merge another vault…"] {
        assert!(harness.query_by_label(item).is_none(), "'{item}' ficou na árvore: o menu do ⋯ não fechou ao ser acionado pelo teclado");
    }
}

/// O "último cofre aberto" gravado por um teste vai para a pasta de rascunho, nunca para o `state.json` do usuário:
/// cada `cargo test` trocava o cofre que o app abria de verdade.
#[test]
fn the_last_vault_path_of_a_test_never_touches_the_user_state() {
    let app = unlocked("state-file", Prefs::new("en", ThemeMode::Dark));
    let scratch_state = app.state_file.clone();
    let mut harness = harness(app);
    harness.run_steps(2);

    // O que importa: nenhum caminho da suíte aponta para o state.json do usuário, e o app de verdade aponta.
    assert_ne!(scratch_state, crate::state_path(), "o state.json do teste é o do usuário");
    assert!(harness.state().state_file != crate::state_path());
    let real = KeysApp::bare(Prefs::new("en", ThemeMode::Dark));
    assert_eq!(real.state_file, crate::state_path(), "o app de verdade grava no state.json do usuário");
}

/// A ação de exportar o cofre novo só existe com itens marcados (como as outras da barra de seleção).
#[test]
fn the_export_to_vault_action_only_appears_with_a_selection() {
    let mut harness = harness(unlocked("vexport-action", Prefs::new("en", ThemeMode::Dark)));
    harness.run_steps(2);
    assert!(harness.query_by_label("Export to vault…").is_none(), "sem seleção não há ação de exportar");

    click_row(&mut harness, "1lib.sk", egui::Modifiers::COMMAND);

    harness.get_by_label("Export to vault…");
}

/// Senhas vazias ou diferentes ficam no diálogo com a mensagem: nenhum job começa e nada é escrito.
#[test]
fn exporting_checks_the_password_twice_before_starting() {
    let (mut app, item_id, _folder) = unlocked_for_vault_export("vexport-check", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("vexport-check");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    let target = dir.join("nao-criado.tkeys");
    app.export_vault_kdf = light_kdf();
    app.selection.select_only(&item_id);
    let mut harness = harness(app);
    harness.run_steps(2);

    // O seletor nativo não roda no kittest: o caminho entra pelo mesmo ponto da resposta dele.
    harness.state_mut().export_vault_chosen(target.display().to_string());
    harness.run_steps(2);
    assert!(harness.state().export_vault_open, "o diálogo das senhas abriu");
    // O campo da confirmação só existe neste diálogo (a lista de trás também tem um botão "Password").
    harness.get_by_label("Confirm password");

    harness.state_mut().export_vault_pass = "uma-senha".into();
    harness.state_mut().export_vault_confirm = "outra-senha".into();
    harness.get_by_label("Create vault").click();
    harness.run_steps(2);
    assert_eq!(harness.state().export_vault_err.as_deref(), Some("the passwords do not match"));
    harness.get_by_label("the passwords do not match");
    assert!(harness.state().job_label.is_none(), "senhas diferentes não disparam o job");
    assert!(!target.exists(), "nada é escrito");

    harness.state_mut().export_vault_pass.clear();
    harness.state_mut().export_vault_confirm.clear();
    harness.get_by_label("Create vault").click();
    harness.run_steps(2);
    assert_eq!(harness.state().export_vault_err.as_deref(), Some("the password cannot be empty"));
    assert!(harness.state().job_label.is_none(), "senha vazia não dispara o job");
    assert!(!target.exists());
}

/// Fluxo completo: o arquivo novo reabre com a senha, tem SÓ os itens selecionados (com o anexo junto) e só as
/// pastas usadas — e o cofre aberto não é gravado nem muda.
#[test]
fn exporting_the_selection_writes_a_new_vault_that_reopens() {
    let (mut app, item_id, folder_id) = unlocked_for_vault_export("vexport-flow", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("vexport-flow");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    let target = dir.join("novo-cofre.tkeys");
    app.export_vault_kdf = light_kdf();
    app.selection.select_only(&item_id);
    let baseline = app.persist_count;
    let before_items = app.items.len();
    let mut harness = harness(app);
    harness.run_steps(2);

    harness.get_by_label("Export to vault…");
    harness.state_mut().export_vault_chosen(target.display().to_string());
    harness.run_steps(2);
    harness.state_mut().export_vault_pass = "senha-do-cofre-novo".into();
    harness.state_mut().export_vault_confirm = "senha-do-cofre-novo".into();
    harness.get_by_label("Create vault").click();
    wait_for_job(&mut harness);

    assert!(harness.state().err.is_none(), "o export não deu erro: {:?}", harness.state().err);
    assert!(!harness.state().export_vault_open, "o diálogo fecha ao disparar");
    assert!(target.is_file(), "o cofre novo foi escrito");

    let bytes = std::fs::read(&target).expect("o arquivo do cofre novo");
    let (plaintext, _session) = crate::crypto::open_vault("senha-do-cofre-novo", &bytes).expect("o cofre novo reabre com a senha");
    let exported: serde_json::Value = serde_json::from_slice(&plaintext).expect("o cofre novo é JSON");
    let ids: Vec<&str> = exported["items"].as_array().expect("itens").iter().filter_map(|item| item["id"].as_str()).collect();
    assert_eq!(ids, [item_id.as_str()], "só o item selecionado, com o mesmo id");
    let folders: Vec<&str> = exported["folders"].as_array().expect("pastas").iter().filter_map(|folder| folder["id"].as_str()).collect();
    assert_eq!(folders, [folder_id.as_str()], "só a pasta que o item usa");
    let attachments = exported["items"][0]["attachments"].as_array().expect("anexos do item exportado");
    assert_eq!(attachments.len(), 1, "o anexo vai junto");
    assert_eq!(attachments[0]["name"], "nota.txt");

    assert_eq!(harness.state().persist_count, baseline, "exportar não grava o cofre aberto");
    assert_eq!(harness.state().items.len(), before_items, "a lista aberta não muda");
    assert_eq!(harness.state().selection.len(), 1, "a seleção continua para o próximo passo");
    assert!(harness.state().selection.contains(&item_id));
}

/// Um id marcado que não existe mais (o cofre mudou por fora) vira a mensagem traduzida e nenhum arquivo é criado.
#[test]
fn a_selection_that_no_longer_exists_reports_and_writes_nothing() {
    let (mut app, _item_id, _folder) = unlocked_for_vault_export("vexport-missing", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("vexport-missing");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    let target = dir.join("nao-criado.tkeys");
    app.export_vault_kdf = light_kdf();
    app.selection.select_only("fantasma");
    let mut harness = harness(app);
    harness.run_steps(2);

    harness.state_mut().export_vault_chosen(target.display().to_string());
    harness.run_steps(2);
    harness.state_mut().export_vault_pass = "senha-do-cofre-novo".into();
    harness.state_mut().export_vault_confirm = "senha-do-cofre-novo".into();
    harness.get_by_label("Create vault").click();
    wait_for_job(&mut harness);

    let error = harness.state().err.clone().expect("a mensagem do núcleo");
    assert!(error.contains("no longer exists"), "mensagem traduzida da variante: {error}");
    assert!(!target.exists(), "nada é gerado quando a seleção é inválida");
    assert!(harness.state().job_label.is_none(), "o spinner sai depois da recusa");
}

/// Exportar por cima do cofre ABERTO é recusado nos dois exports (cofre novo e claro): nada roda e nada é escrito.
#[test]
fn exporting_over_the_open_vault_is_refused() {
    let (mut app, item_id, _folder) = unlocked_for_vault_export("export-over", Prefs::new("en", ThemeMode::Dark));
    app.export_vault_kdf = light_kdf();
    let open_path = app.path.clone();
    let mut harness = harness(app);
    harness.run_steps(2);

    // Cofre novo a partir da seleção: o caminho do cofre aberto no "Salvar como" não vira job.
    harness.state_mut().selection.select_only(&item_id);
    harness.state_mut().export_vault_chosen(open_path.clone());
    harness.run_steps(2);
    harness.state_mut().export_vault_pass = "senha".into();
    harness.state_mut().export_vault_confirm = "senha".into();
    click_labelled_button(&mut harness, "Create vault");
    assert_eq!(harness.state().export_vault_err.as_deref(), Some("Do not save over the open vault; choose another file."));
    assert!(harness.state().job_label.is_none(), "nada roda quando o destino é o cofre aberto");
    assert!(harness.state().export_vault_open, "o diálogo fica aberto para escolher outro arquivo");
    harness.state_mut().export_vault_open = false;

    // Export em claro: o mesmo caminho também é recusado.
    harness.state_mut().export_open = true;
    harness.state_mut().export_path = open_path;
    harness.run_steps(2);
    click_labelled_button(&mut harness, "Export");
    let err = harness.state().err.clone().expect("mensagem do export em claro");
    assert!(err.contains("Do not save over the open vault"), "{err}");
    assert!(harness.state().job_label.is_none(), "nada roda quando o destino é o cofre aberto");
}

// ── unidade 7: juntar outro cofre ──────────────────────────────────────

/// Um cofre com a pasta "Work" (itens dentro) + um `outro.tkeys` sintético: um item igual, um em colisão (mesmo id,
/// conteúdo diferente), dois novos e uma pasta com o mesmo nome ("Work", id diferente) e outra nova ("Nova").
/// Devolve também o JSON do outro cofre (sem o selo) para um teste montar outra variante dele.
fn unlocked_for_merge(name: &str, prefs: Prefs) -> (KeysApp, std::path::PathBuf, serde_json::Value) {
    let (app, _folder_id) = unlocked_in_folder(name, "Work", prefs);
    let dir = scratch(name);
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    let target = dir.join("outro.tkeys");
    let base = app.raw.clone().expect("cofre aberto");
    let items = base["items"].as_array().expect("itens");
    let equal = items.iter().find(|item| item["name"] == "1lib.sk").expect("item igual").clone();
    let mut collision = items.iter().find(|item| item["name"] == "192.168.1.34").expect("item da colisão").clone();
    collision["name"] = serde_json::json!("192.168.1.34 (outro)");
    let note = |id: &str, name: &str, folder: &str| {
        serde_json::json!({
            "id": id, "kind": "note", "name": name, "favorite": false, "folderId": folder,
            "notes": "", "createdAt": 1, "updatedAt": 2, "deletedAt": null
        })
    };
    let other = serde_json::json!({
        "version": 1,
        "folders": [
            {"id": "g1", "name": "Work"},
            {"id": "g2", "name": "Nova"}
        ],
        "items": [equal, collision, note("novo-work", "Novo no Work", "g1"), note("novo-nova", "Novo na Nova", "g2")]
    });
    let bytes = serde_json::to_vec(&other).expect("json do outro");
    let file = app.session.as_ref().expect("sessão viva").seal(&bytes).expect("sela o outro");
    std::fs::write(&target, &file).expect("grava o outro");
    (app, target, other)
}

/// Escreve um `outro.tkeys` com a senha PRÓPRIA (salt diferente): o cofre aberto não o abre pela chave da sessão.
fn write_other_with_password(target: &std::path::Path, password: &str) {
    write_other_with_password_and(target, password, &serde_json::json!({"version": 1, "folders": [], "items": []}));
}

/// O mesmo, com o conteúdo do outro cofre escolhido pelo teste.
fn write_other_with_password_and(target: &std::path::Path, password: &str, other: &serde_json::Value) {
    let bytes = serde_json::to_vec(other).expect("json do outro");
    let light = crate::crypto::KdfParams { m_cost: 8, t_cost: 1, p_cost: 1 };
    let (file, _session) = crate::crypto::create_vault_with(password, &bytes, light).expect("sela o outro");
    std::fs::write(target, &file).expect("grava o outro");
}

fn merge_chosen(harness: &mut Harness<'_, KeysApp>, path: &std::path::Path) {
    let ctx = harness.ctx.clone();
    harness.state_mut().merge_other_chosen(&ctx, &path.display().to_string());
}

/// Fluxo completo: o resumo mostra as contagens certas, confirmar grava UMA vez o cofre aberto e o outro arquivo
/// fica byte a byte igual.
#[test]
fn merging_another_vault_shows_the_summary_and_writes_once() {
    let (mut app, other_path, _other) = unlocked_for_merge("merge-other", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("merge-other-apply");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    let baseline = persist_now(&mut app);
    let other_before = std::fs::read(&other_path).expect("outro em disco");
    let mut harness = harness(app);
    harness.run_steps(2);

    merge_chosen(&mut harness, &other_path);
    wait_for_job(&mut harness);

    let plan = harness.state().merge_plan.clone().expect("o resumo da junção");
    assert_eq!(
        (plan.summary.added, plan.summary.collisions, plan.summary.already_present, plan.summary.folders_added, plan.summary.folders_merged),
        (2, 1, 1, 1, 1)
    );
    harness.get_by_label("2 items added from the other vault");
    harness.get_by_label("1 item kept as a duplicate (same id)");
    harness.get_by_label("1 item was already here");
    harness.get_by_label("1 folder added from the other vault");
    harness.get_by_label("1 folder united with a folder of this vault");

    click_labelled_button(&mut harness, "Merge");
    wait_writes_in(&mut harness);

    assert!(harness.state().err.is_none(), "a junção não deu erro: {:?}", harness.state().err);
    assert_eq!(harness.state().persist_count - baseline, 1, "uma gravação só");
    assert!(harness.state().selection.is_empty(), "a seleção é limpa ao aplicar");
    let raw = harness.state().raw.clone().expect("cofre aberto");
    let items = raw["items"].as_array().expect("itens");
    assert_eq!(items.len(), 6, "3 do cofre + 2 novos + a duplicata da colisão");
    let work = raw["folders"].as_array().expect("pastas").iter().find(|folder| folder["name"] == "Work").expect("pasta Work").clone();
    assert_eq!(raw["folders"].as_array().expect("pastas").len(), 2, "Work (unida) + Nova");
    let novo = items.iter().find(|item| item["id"] == "novo-work").expect("o item novo entrou");
    assert_eq!(novo["folderId"], work["id"], "o item da pasta unida repontou para a pasta do cofre aberto");
    assert!(items.iter().any(|item| item["id"] == "novo-nova"));
    assert!(items.iter().any(|item| item["name"] == "192.168.1.34 (outro)" && item["id"] != "novo-work"));
    assert!(items.iter().any(|item| item["name"] == "1lib.sk"));

    // O arquivo que FICOU no disco é o juntado (a gravação saiu da thread e terminou antes do `wait_writes_in`).
    let disco = abrir_tkeys(harness.state().session.as_ref().expect("sessão"), Path::new(&harness.state().path));
    assert_eq!(disco["items"].as_array().expect("itens no disco").len(), 6, "o cofre reaberto tem a junção");
    assert!(disco["items"].as_array().is_some_and(|items| items.iter().any(|item| item["id"] == "novo-nova")));

    assert_eq!(std::fs::read(&other_path).expect("outro em disco"), other_before, "o outro arquivo fica intocado");
}

/// Cancelar no resumo não grava nem muda o cofre; o outro arquivo continua igual.
#[test]
fn cancelling_the_merge_summary_writes_nothing() {
    let (mut app, other_path, _other) = unlocked_for_merge("merge-cancel", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("merge-cancel-write");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    let baseline = persist_now(&mut app);
    let before = app.raw.clone().expect("cofre aberto");
    let other_before = std::fs::read(&other_path).expect("outro em disco");
    let mut harness = harness(app);
    harness.run_steps(2);

    merge_chosen(&mut harness, &other_path);
    wait_for_job(&mut harness);
    assert!(harness.state().merge_plan.is_some());
    harness.get_by_label("Cancel").click();
    harness.run_steps(2);

    assert!(harness.state().merge_plan.is_none(), "o resumo fecha");
    assert_eq!(harness.state().persist_count, baseline, "cancelar não grava");
    assert_eq!(harness.state().raw.as_ref(), Some(&before), "o cofre aberto não muda");
    assert_eq!(std::fs::read(&other_path).expect("outro em disco"), other_before);
}

/// O outro cofre com outra senha: sem a senha certa o resumo não abre; a mensagem aparece e nada é gravado.
#[test]
fn merging_the_other_vault_with_a_wrong_password_reports_and_writes_nothing() {
    let (mut app, other_path, _other) = unlocked_for_merge("merge-password", Prefs::new("en", ThemeMode::Dark));
    write_other_with_password(&other_path, "senha-do-outro");
    let dir = scratch("merge-password-write");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    let baseline = persist_now(&mut app);
    let mut harness = harness(app);
    harness.run_steps(2);

    merge_chosen(&mut harness, &other_path);
    harness.run_steps(2);
    assert!(harness.state().merge_open, "a chave da sessão não abriu: pede a senha do outro cofre");
    harness.get_by_label("Open the other vault");

    harness.state_mut().merge_password = "senha-errada".into();
    harness.run_steps(2);
    click_labelled_button(&mut harness, "Open");
    wait_for_job(&mut harness);
    assert_eq!(harness.state().merge_error.as_deref(), Some("wrong password or corrupted/tampered file"));
    assert!(harness.state().merge_open, "o diálogo fica aberto para tentar de novo");
    assert!(harness.state().merge_plan.is_none(), "sem resumo");
    assert_eq!(harness.state().persist_count, baseline);

    // Com a senha certa o resumo abre (e nada é gravado até confirmar).
    harness.state_mut().merge_password = "senha-do-outro".into();
    harness.run_steps(2);
    click_labelled_button(&mut harness, "Open");
    wait_for_job(&mut harness);
    assert!(harness.state().merge_plan.is_some(), "a senha certa calcula a junção");
    assert_eq!(harness.state().persist_count, baseline, "nada gravado antes de confirmar");
}

/// Nada a juntar (o outro cofre já está inteiro aqui): o resumo diz isso e o único botão é Fechar.
/// Juntar só as chaves de uma pasta de mesmo nome (sem item nenhum do outro): a pasta conta em `folders_merged`, o
/// resumo mostra a linha (nunca um resumo vazio com "Juntar") e a confirmação grava as chaves.
#[test]
fn a_merge_that_only_copies_folder_keys_shows_the_united_line() {
    let (mut app, other_path, _other) = unlocked_for_merge("merge-keys", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("merge-keys-write");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    let baseline = persist_now(&mut app);
    // O outro: só a pasta de MESMO nome ("Work") com uma chave que o aberto não tem; nenhum item.
    let other = serde_json::json!({
        "version": 1,
        "folders": [{"id": "g1", "name": "Work", "extraFolderKey": true}],
        "items": []
    });
    let bytes = serde_json::to_vec(&other).expect("json do outro");
    let file = app.session.as_ref().expect("sessão viva").seal(&bytes).expect("sela o outro");
    std::fs::write(&other_path, &file).expect("grava o outro");
    let mut harness = harness(app);
    harness.run_steps(2);

    merge_chosen(&mut harness, &other_path);
    wait_for_job(&mut harness);

    let plan = harness.state().merge_plan.clone().expect("o resumo");
    assert_eq!(plan.summary.folders_merged, 1, "a pasta com as chaves copiadas conta como unida");
    harness.get_by_label("1 folder united with a folder of this vault");
    assert!(harness.query_by_label("Nothing to merge: this vault already has everything from the other vault.").is_none());

    click_labelled_button(&mut harness, "Merge");
    assert!(harness.state().err.is_none(), "a junção não deu erro: {:?}", harness.state().err);
    assert_eq!(harness.state().persist_count - baseline, 1, "uma gravação só");
    let raw = harness.state().raw.clone().expect("cofre aberto");
    let work = raw["folders"].as_array().expect("pastas").iter().find(|folder| folder["name"] == "Work").expect("pasta Work").clone();
    assert_eq!(work["extraFolderKey"], true, "as chaves da pasta do outro entraram");
}

#[test]
fn merging_a_vault_with_nothing_new_says_nothing_to_merge() {
    let (mut app, other_path, _other) = unlocked_for_merge("merge-nothing", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("merge-nothing-write");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    let baseline = persist_now(&mut app);
    // O outro cofre é o próprio cofre aberto: tudo já está aqui.
    let bytes = serde_json::to_vec(app.raw.as_ref().expect("cofre aberto")).expect("json");
    let file = app.session.as_ref().expect("sessão viva").seal(&bytes).expect("sela");
    std::fs::write(&other_path, &file).expect("grava o outro");
    let mut harness = harness(app);
    harness.run_steps(2);

    merge_chosen(&mut harness, &other_path);
    wait_for_job(&mut harness);

    assert!(harness.state().merge_plan.is_some());
    harness.get_by_label("Nothing to merge: this vault already has everything from the other vault.");
    assert!(harness.query_by_label("Merge").is_none(), "nada a juntar: sem botão de confirmar");
    harness.get_by_label("Close").click();
    harness.run_steps(2);
    assert!(harness.state().merge_plan.is_none());
    assert_eq!(harness.state().persist_count, baseline, "fechar não grava");
}

/// Juntar de novo o mesmo outro cofre (com um item novo): a duplicata que entrou na primeira passada agora conta em
/// "já estava com outro id" (linha própria do resumo) e o resto continua dizendo "já estava aqui".
#[test]
fn merging_again_reports_content_already_present() {
    let (mut app, other_path, mut other) = unlocked_for_merge("merge-again", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("merge-again-write");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    let mut harness = harness(app);
    harness.run_steps(2);

    merge_chosen(&mut harness, &other_path);
    wait_for_job(&mut harness);
    click_labelled_button(&mut harness, "Merge");
    assert!(harness.state().err.is_none(), "a primeira junção não deu erro: {:?}", harness.state().err);
    harness.run_steps(2);

    // Outra variante do outro cofre: a colisão continua lá e um item novo chega.
    other["items"].as_array_mut().expect("itens do outro").push(serde_json::json!({
        "id": "novo-extra", "kind": "note", "name": "Extra", "favorite": false,
        "notes": "", "createdAt": 1, "updatedAt": 2, "deletedAt": null
    }));
    let bytes = serde_json::to_vec(&other).expect("json do outro");
    let file = harness.state().session.as_ref().expect("sessão viva").seal(&bytes).expect("sela o outro");
    std::fs::write(&other_path, &file).expect("grava o outro");

    merge_chosen(&mut harness, &other_path);
    wait_for_job(&mut harness);

    let plan = harness.state().merge_plan.clone().expect("o resumo da segunda junção");
    assert_eq!(
        (plan.summary.added, plan.summary.collisions, plan.summary.already_present, plan.summary.content_already_present),
        (1, 0, 3, 1),
        "o que veio novo entra; o que já está sob outro id não entra de novo"
    );
    harness.get_by_label("1 item added from the other vault");
    harness.get_by_label("3 items were already here");
    harness.get_by_label("1 item was already here under another id");
    click_labelled_button(&mut harness, "Cancel");
    harness.run_steps(2);
    assert!(harness.state().merge_plan.is_none(), "cancelar fecha o resumo");
}

/// O caminho alternativo do cofre em uso (`sub/../cofre.tkeys`, `./cofre.tkeys`, caminho relativo) é o mesmo arquivo:
/// o `same_path` resolve `.`/`..` mesmo sem o arquivo existir e o texto idêntico deixa de ser o único caso barrado.
#[test]
fn same_path_resolves_dot_components_without_touching_the_disk() {
    let base = std::env::temp_dir().join("localkeys-same-path");
    let file = base.join("cofre.tkeys");
    let via_parent = base.join("sub").join("..").join("cofre.tkeys");

    assert!(crate::same_path(&file.display().to_string(), &via_parent.display().to_string()), "sub/.. volta ao mesmo arquivo");
    let dot_relative = format!(".{sep}cofre.tkeys", sep = std::path::MAIN_SEPARATOR);
    assert!(crate::same_path("cofre.tkeys", &dot_relative), "relativo e ./relativo");
    #[cfg(windows)]
    assert!(
        crate::same_path(&file.display().to_string(), &file.display().to_string().to_uppercase()),
        "no Windows a caixa não separa dois caminhos do mesmo arquivo"
    );
    assert!(!crate::same_path(&file.display().to_string(), &base.join("outro.tkeys").display().to_string()));
    assert!(!crate::same_path("", &file.display().to_string()), "caminho vazio não é o mesmo arquivo que nada");
}

/// A sincronização barra o cofre em uso mesmo escrito de outro jeito (`dir/./a.tkeys`), não só com o texto idêntico.
#[test]
fn sync_refuses_the_vault_in_use_written_another_way() {
    let mut app = unlocked("sync-same-path", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("sync-same-path");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("a.tkeys").display().to_string();
    let raw = app.raw.clone().expect("cofre");
    app.persist(raw);
    wait_writes(&mut app);

    app.sync_with_other(&format!("{}/./a.tkeys", dir.display()));

    assert!(app.err.as_deref().is_some_and(|e| e.contains("the vault already open. Choose a different copy.")), "{:?}", app.err);
    assert!(!app.sync_open, "nada de resumo para o próprio arquivo");
}

/// O resultado de um job que já começa o PRÓXIMO (fila de anexos) não pode apagar o rótulo do job novo nem dizer que
/// a operação terminou sem resultado.
#[test]
fn a_job_that_starts_the_next_attachment_keeps_its_label() {
    let mut app = unlocked("queue-label", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("queue-label");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    let raw = app.raw.clone().expect("cofre");
    app.persist(raw);
    wait_writes(&mut app);
    let second = dir.join("segundo.txt");
    std::fs::write(&second, b"b").expect("grava o segundo anexo");
    let id = item_id(&app, "1lib.sk");

    // O canal entrega o primeiro resultado e FECHA (a thread do primeiro job acabou).
    let (tx, rx) = std::sync::mpsc::channel();
    tx.send(crate::jobs::Sent {
        generation: 5,
        result: crate::jobs::JobResult::AttachmentRead(Ok(crate::jobs::AttachmentRead {
            item_id: id.clone(),
            name: "primeiro.txt".into(),
            mime: "text/plain",
            size: 1,
            data_b64: "YQ==".into(),
        })),
    })
    .expect("manda o primeiro resultado");
    drop(tx);
    app.job_generation = 5;
    app.job_rx = Some(rx);
    app.attach_queue = vec![(id, second.display().to_string())];

    let ctx = egui::Context::default();
    app.poll_jobs(&ctx);

    assert_eq!(app.job_label, Some(crate::i18n::tr("reading file…")), "o rótulo do segundo job sobrevive");
    assert!(app.err.is_none(), "sem 'the operation ended without a result': {:?}", app.err);

    // Deixa o segundo job terminar (thread real) para não deixar trabalho pendurado.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while app.job_label.is_some() {
        assert!(std::time::Instant::now() < deadline, "o segundo job não terminou no prazo");
        std::thread::sleep(std::time::Duration::from_millis(20));
        app.poll_jobs(&ctx);
    }
}

/// Falha de gravação ao confirmar a junção (item 5): o erro volta para a tela, o cofre em memória fica com o
/// juntado e SUJO (a junção não se perde), o arquivo antigo continua intacto, o plano não fica pendurado para um
/// segundo clique e o caminho do outro cofre (o do diálogo da senha) sai junto. Liberar o arquivo e clicar no
/// "Save" que a linha do erro oferece grava de novo — o arquivo reaberto tem o item que veio do outro cofre.
#[test]
fn a_failed_merge_persist_keeps_the_merge_dirty_and_retries() {
    let (mut app, other_path, _other) = unlocked_for_merge("merge-persist-fail", Prefs::new("en", ThemeMode::Dark));
    write_other_with_password_and(
        &other_path,
        "senha-do-outro",
        &serde_json::json!({
            "version": 1, "folders": [], "items": [{
                "id": "outro-item", "kind": "note", "name": "Do outro", "favorite": false, "notes": "",
                "createdAt": 1, "updatedAt": 2, "deletedAt": null
            }]
        }),
    );
    let dir = scratch("merge-persist-fail-write");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    persist_now(&mut app);
    let antes = std::fs::read(&app.path).expect("cofre em disco");
    let before = app.raw.clone().expect("cofre aberto");
    // O arquivo vira só leitura: a gravação atômica falha na substituição (o `.bak` é cópia; o rename não).
    let original = vault_read_only(Path::new(&app.path));
    let mut harness = harness(app);
    harness.run_steps(2);

    merge_chosen(&mut harness, &other_path);
    harness.run_steps(2);
    assert!(harness.state().merge_open, "a chave da sessão não abre o outro: pede a senha");
    harness.state_mut().merge_password = "senha-do-outro".into();
    harness.run_steps(2);
    click_labelled_button(&mut harness, "Open");
    wait_for_job(&mut harness);
    click_labelled_button(&mut harness, "Merge");
    wait_writes_in(&mut harness);

    assert!(harness.state().save_err.is_some(), "a falha da gravação aparece");
    assert!(harness.state().is_dirty(), "a junção aplicada na memória continua por gravar");
    assert_ne!(harness.state().raw.as_ref(), Some(&before), "a memória fica com o cofre juntado");
    let items = harness.state().raw.as_ref().and_then(|raw| raw["items"].as_array()).expect("itens do juntado");
    assert!(items.iter().any(|item| item["name"] == "Do outro"), "o item do outro cofre entrou na memória");
    assert!(harness.state().merge_plan.is_none(), "o plano não fica pendurado");
    assert!(harness.state().merge_path.is_empty(), "o caminho do outro cofre sai junto");
    assert_eq!(std::fs::read(&harness.state().path).expect("cofre em disco"), antes, "o arquivo antigo fica intacto");
    // A linha do erro oferece o "Save" de tentar de novo (o arquivo liberado deixa a gravação passar).
    harness.get_by_label("Save");
    vault_writable(Path::new(&harness.state().path), original);
    click_labelled_button(&mut harness, "Save");
    wait_writes_in(&mut harness);
    assert!(!harness.state().is_dirty(), "a segunda tentativa grava");
    assert!(harness.state().err.is_none(), "o erro some com a gravação: {:?}", harness.state().err);
    let file = abrir_tkeys(harness.state().session.as_ref().expect("sessão"), Path::new(&harness.state().path));
    assert!(file["items"].as_array().is_some_and(|items| items.iter().any(|item| item["id"] == "outro-item")), "o arquivo reaberto tem a junção");
}

/// Trancar com o diálogo da senha aberto: o estado da junção sai todo (senha, caminho, plano).
#[test]
fn locking_with_the_merge_password_open_clears_it() {
    let (app, other_path, _other) = unlocked_for_merge("merge-lock-password", Prefs::new("en", ThemeMode::Dark));
    write_other_with_password(&other_path, "senha-do-outro");
    let mut harness = harness(app);
    harness.run_steps(2);

    merge_chosen(&mut harness, &other_path);
    harness.run_steps(2);
    assert!(harness.state().merge_open);
    harness.state_mut().merge_password = "digitada".into();

    harness.state_mut().lock();
    harness.run_steps(2);

    assert!(!harness.state().merge_open, "o diálogo fecha");
    assert!(harness.state().merge_password.is_empty(), "a senha não sobrevive ao trancar");
    assert!(harness.state().merge_path.is_empty(), "o caminho do outro cofre sai");
    assert!(harness.state().merge_plan.is_none());
    assert!(harness.state().raw.is_none());
}

/// Trancar com o resumo aberto: o plano (o cofre juntado) não sobrevive.
#[test]
fn locking_with_the_merge_summary_open_clears_it() {
    let (mut app, other_path, _other) = unlocked_for_merge("merge-lock-summary", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("merge-lock-summary-write");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    persist_now(&mut app);
    let mut harness = harness(app);
    harness.run_steps(2);

    merge_chosen(&mut harness, &other_path);
    wait_for_job(&mut harness);
    assert!(harness.state().merge_plan.is_some());

    harness.state_mut().lock();
    harness.run_steps(2);

    assert!(harness.state().merge_plan.is_none(), "o resumo não sobrevive ao trancar");
    assert!(harness.state().merge_path.is_empty());
    assert!(harness.state().raw.is_none());
}

/// Juntar o cofre ABERTO por outro jeito de escrever o caminho (`dir/./cofre.tkeys`) é recusado antes de ler.
#[test]
fn merging_the_vault_in_use_by_another_path_is_refused() {
    let (mut app, _other_path, _other) = unlocked_for_merge("merge-same-path", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("merge-same-path-write");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    persist_now(&mut app);
    let mut harness = harness(app);
    harness.run_steps(2);

    let ctx = harness.ctx.clone();
    harness.state_mut().merge_other_chosen(&ctx, &format!("{}/./cofre.tkeys", dir.display()));
    harness.run_steps(2);

    let err = harness.state().err.clone().expect("a recusa em claro");
    assert!(err.contains("the vault already open. Choose a different vault."), "{err}");
    assert!(harness.state().job_label.is_none(), "nada roda quando o outro é o próprio cofre");
    assert!(harness.state().merge_plan.is_none());
}

/// Cancelar o diálogo da senha fecha na hora; o resultado do job que já estava lendo o outro cofre (rede fora do ar
/// pode levar minutos) chega com a geração antiga e é descartado — não reabre o diálogo nem abre o resumo.
#[test]
fn a_late_result_after_cancelling_the_password_is_ignored() {
    let (mut app, other_path, _other) = unlocked_for_merge("merge-cancel-late", Prefs::new("en", ThemeMode::Dark));
    app.merge_open = true;
    app.merge_path = other_path.display().to_string();
    app.job_label = Some(crate::i18n::tr("opening the other vault…"));
    app.job_generation = 7;
    let (tx, rx) = std::sync::mpsc::channel();
    app.job_rx = Some(rx);
    let mut harness = harness(app);
    harness.run_steps(2);

    // Cancelar com o job rodando: o diálogo fecha (o botão e o Esc continuam valendo) e a geração muda.
    click_labelled_button(&mut harness, "Cancel");
    assert!(!harness.state().merge_open, "o diálogo fecha com o job rodando");
    assert_eq!(harness.state().job_generation, 8);
    assert!(harness.state().job_label.is_none());

    // O job velho responde depois: geração 7 ≠ atual → ignorado.
    tx.send(crate::jobs::Sent {
        generation: 7,
        result: crate::jobs::JobResult::MergeOtherOpened(Ok(crate::jobs::OpenedOther {
            path: other_path.display().to_string(),
            raw: serde_json::json!({"version": 1, "folders": [], "items": []}),
        })),
    })
    .expect("manda o resultado tardio");
    drop(tx);
    harness.run_steps(2);

    assert!(!harness.state().merge_open, "o resultado velho não reabre o diálogo");
    assert!(harness.state().merge_plan.is_none(), "o resultado velho não abre o resumo");
    assert!(harness.state().job_label.is_none(), "o resultado velho não dispara outro job");
    assert!(harness.state().err.is_none(), "o resultado velho não vira erro");
}

// ── unidade 8: anexos grandes ─────────────────────────────────────────

/// O número de anexos VIVOS do item.
fn live_attachments(app: &KeysApp, id: &str) -> usize {
    item_by_id(app, id)["attachments"].as_array().map_or(0, |list| list.iter().filter(|a| a["deletedAt"].is_null()).count())
}

/// O aviso de tamanho vem DEPOIS da leitura (o cap de 10 MiB já atuou): o anexo fica retido no modal, Cancelar
/// descarta o lido e a fila, Continuar aplica; e o tamanho guardado passa a ser o do arquivo salvo, então o anexo
/// que já está no cofre não conta duas vezes.
#[test]
fn the_size_warning_comes_after_the_read_and_holds_the_attachment() {
    let mut app = unlocked("attach-warn", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("attach-warn");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    persist_now(&mut app);
    // O cofre "vale" o teto (o número guardado é o que o aviso usa; o arquivo real não é relido).
    app.vault_bytes = crate::size_limit::VAULT_WARN_BYTES;
    let id = item_id(&app, "1lib.sk");
    let first = dir.join("primeiro.txt");
    std::fs::write(&first, b"x").expect("grava o anexo");
    let second = dir.join("segundo.txt");
    std::fs::write(&second, b"y").expect("grava o segundo anexo");
    let mut harness = harness(app);
    harness.run_steps(2);
    let ctx = harness.ctx.clone();

    // Cancelar: o arquivo foi lido, mas nada é guardado e a fila é descartada junto.
    harness.state_mut().attachments_chosen(&id, vec![first.display().to_string(), second.display().to_string()], &ctx);
    wait_for_job(&mut harness);
    assert!(harness.state().attach_warn.is_some(), "acima do teto, o aviso segura o anexo lido");
    harness.get_by_label_contains("Large vault");
    assert_eq!(live_attachments(harness.state(), &id), 0, "nada guardado antes do Continuar");
    click_labelled_button(&mut harness, "Cancel");
    assert!(harness.state().attach_warn.is_none(), "o aviso fecha");
    assert!(harness.state().attach_queue.is_empty(), "cancelar descarta a fila da seleção");
    assert_eq!(live_attachments(harness.state(), &id), 0, "cancelar não anexa");

    // Continuar: aplica o anexo retido e grava; o tamanho guardado volta a ser o do arquivo de verdade.
    harness.state_mut().attachments_chosen(&id, vec![first.display().to_string()], &ctx);
    wait_for_job(&mut harness);
    assert!(harness.state().attach_warn.is_some());
    click_labelled_button(&mut harness, "Continue");
    assert!(harness.state().attach_warn.is_none());
    assert_eq!(live_attachments(harness.state(), &id), 1, "continuar anexa");
    // A gravação do anexo roda na thread do save: o tamanho guardado só acompanha com o resultado.
    wait_writes_in(&mut harness);
    let saved = std::fs::metadata(harness.state().path.trim()).expect("arquivo gravado").len();
    assert_eq!(harness.state().vault_bytes, saved, "o tamanho guardado acompanha a gravação");

    // Com o tamanho real (pequeno), outro anexo entra direto: o que já está no cofre não é contado em dobro.
    harness.state_mut().attachments_chosen(&id, vec![second.display().to_string()], &ctx);
    wait_for_job(&mut harness);
    assert!(harness.state().attach_warn.is_none(), "o anexo salvo está no tamanho do arquivo");
    assert_eq!(live_attachments(harness.state(), &id), 2);
}

/// No formulário, os anexos ainda não gravados entram na conta: o segundo só estoura o teto por causa do primeiro.
/// Depois de salvar, eles passam a estar no arquivo (e não são contados de novo).
#[test]
fn the_size_warning_counts_the_form_pending_attachments_once() {
    let mut app = unlocked("attach-warn-form", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("attach-warn-form");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    persist_now(&mut app);
    // Um anexo de 3 bytes ocupa 4 em base64: WARN-7 + 4 ainda cabe; o segundo estoura por causa do pendente.
    app.vault_bytes = crate::size_limit::VAULT_WARN_BYTES - 7;
    let small = dir.join("nota.txt");
    std::fs::write(&small, b"abc").expect("grava o anexo");
    let mut harness = harness(app);
    harness.run_steps(2);
    let ctx = harness.ctx.clone();
    harness.state_mut().open_add_form(NewKind::Login);

    harness.state_mut().attachments_chosen(crate::FORM_ATTACH, vec![small.display().to_string()], &ctx);
    wait_for_job(&mut harness);
    assert!(harness.state().attach_warn.is_none(), "o primeiro ainda cabe");
    assert_eq!(harness.state().form_attachments.len(), 1);

    harness.state_mut().attachments_chosen(crate::FORM_ATTACH, vec![small.display().to_string()], &ctx);
    wait_for_job(&mut harness);
    assert!(harness.state().attach_warn.is_some(), "o pendente do formulário conta: o segundo passa do teto");
    assert_eq!(harness.state().form_attachments.len(), 1, "nada guardado antes do Continuar");
    click_labelled_button(&mut harness, "Continue");
    assert_eq!(harness.state().form_attachments.len(), 2);

    // Salvar: os pendentes viram anexos do item e o tamanho guardado passa a ser o do arquivo.
    harness.state_mut().add_name = "Item com anexos".into();
    harness.state_mut().save_form();
    harness.run_steps(2);
    assert!(harness.state().form_attachments.is_empty(), "os pendentes foram para o item");
    wait_writes_in(&mut harness);
    let saved = std::fs::metadata(harness.state().path.trim()).expect("arquivo gravado").len();
    assert_eq!(harness.state().vault_bytes, saved);

    // Anexo novo no item salvo: o que já está no arquivo não conta de novo (sem aviso).
    let saved_id = item_id(harness.state(), "Item com anexos");
    harness.state_mut().attachments_chosen(&saved_id, vec![small.display().to_string()], &ctx);
    wait_for_job(&mut harness);
    assert!(harness.state().attach_warn.is_none(), "os anexos salvos estão no tamanho do arquivo");
    assert_eq!(live_attachments(harness.state(), &saved_id), 3);
}

/// Trancar com uma leitura de anexo em andamento: o resultado que chega depois é da geração antiga e não cai no
/// formulário (que já foi limpo).
#[test]
fn locking_discards_a_running_attachment_and_the_late_result_is_ignored() {
    let mut app = unlocked("lock-job", Prefs::new("en", ThemeMode::Dark));
    app.job_generation = 4;
    app.job_label = Some(crate::i18n::tr("reading file…"));
    let (tx, rx) = std::sync::mpsc::channel();
    app.job_rx = Some(rx);

    app.lock();

    assert!(app.job_label.is_none(), "o spinner do job não sobrevive ao trancar");
    assert_eq!(app.job_generation, 5, "a geração muda ao trancar");
    tx.send(crate::jobs::Sent {
        generation: 4,
        result: crate::jobs::JobResult::AttachmentRead(Ok(crate::jobs::AttachmentRead {
            item_id: crate::FORM_ATTACH.into(),
            name: "nota.txt".into(),
            mime: "text/plain",
            size: 1,
            data_b64: "YQ==".into(),
        })),
    })
    .expect("manda o resultado tardio");
    drop(tx);
    app.poll_jobs(&egui::Context::default());

    assert!(app.form_attachments.is_empty(), "a leitura velha não cai no formulário depois de trancar");
    assert!(app.err.is_none(), "o resultado velho não vira erro");
}

/// O cap por anexo (10 MiB) atua na leitura, antes do aviso: um arquivo de 200 MB nunca chega ao "Large vault".
#[test]
fn an_attachment_over_the_cap_is_refused_before_the_size_warning() {
    let mut app = unlocked("attach-cap", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("attach-cap");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    persist_now(&mut app);
    app.vault_bytes = crate::size_limit::VAULT_WARN_BYTES;
    let big = dir.join("grande.bin");
    std::fs::write(&big, vec![7u8; crate::jobs::MAX_ATTACHMENT_BYTES as usize + 1]).expect("grava o anexo grande");
    let id = item_id(&app, "1lib.sk");
    let mut harness = harness(app);
    harness.run_steps(2);
    let ctx = harness.ctx.clone();

    harness.state_mut().attachments_chosen(&id, vec![big.display().to_string()], &ctx);
    wait_for_job(&mut harness);

    assert!(harness.state().attach_warn.is_none(), "o cap de 10 MiB recusa antes do aviso de tamanho");
    let err = harness.state().err.clone().expect("o arquivo grande é recusado");
    assert!(err.contains("too large"), "{err}");
    assert_eq!(live_attachments(harness.state(), &id), 0);
}

/// O seletor nativo parte da pasta do cofre aberto; depois de uma escolha, da pasta do arquivo
/// escolhido (o anexo anterior); sem cofre nem escolha, de nenhuma (o padrão do sistema). O valor
/// decidido fica registrado no `pickers` — o diálogo nativo não abre no teste (a pasta APLICADA ao
/// diálogo é provada em `the_single_constructor_applies_the_start_folder_and_the_parent_hook`).
#[test]
fn the_picker_starts_in_the_vault_folder_then_in_the_last_picked_folder() {
    let dir = scratch("picker-dir");
    let anexos = dir.join("anexos");
    std::fs::create_dir_all(&anexos).expect("pastas do teste");
    let mut vault = unlocked("picker-dir", Prefs::new("en", ThemeMode::Dark));
    vault.path = dir.join("meu-cofre.tkeys").display().to_string();
    vault.pickers.set_dry();
    let mut h = harness(vault);
    h.run_steps(2);
    let ctx = h.ctx.clone();

    // O cofre aberto manda: o seletor parte da pasta dele.
    h.state_mut().add_totp_from_file(&ctx);
    assert_eq!(h.state().pickers.dialogs_asked(), vec![Some(dir.clone())], "a pasta do cofre aberto");

    // Uma escolha anterior manda mais que o cofre: o próximo seletor parte da pasta do anexo.
    let chosen = anexos.join("documento-anterior.pdf");
    let then: crate::pickers::Then = Box::new(|_, _| {});
    h.state().pickers.push_for_test(crate::pickers::Picked { paths: vec![chosen], then });
    h.run_steps(2);
    h.state_mut().add_totp_from_file(&ctx);
    assert_eq!(h.state().pickers.dialogs_asked().last(), Some(&Some(anexos)), "a pasta do anexo anterior");

    // Sem cofre e sem escolha não há de onde tirar: nenhuma pasta inicial.
    let empty = app("picker-dir-empty", Prefs::new("en", ThemeMode::Dark));
    empty.pickers.set_dry();
    let mut h = harness(empty);
    h.run_steps(2);
    let ctx = h.ctx.clone();
    h.state_mut().add_totp_from_file(&ctx);
    assert_eq!(h.state().pickers.dialogs_asked(), vec![None], "sem cofre nem escolha, nenhuma pasta");

    // Caminho de cofre relativo (sem pasta) e pasta que não existe: também não há pasta inicial — o
    // app só decide pasta viva (o rfd ignora uma pasta inicial que não resolve, mas o app não a entrega).
    let mut gone = app("picker-dir-relative", Prefs::new("en", ThemeMode::Dark));
    gone.path = "cofre.tkeys".into();
    gone.pickers.set_dry();
    let mut h = harness(gone);
    h.run_steps(2);
    let ctx = h.ctx.clone();
    h.state_mut().add_totp_from_file(&ctx);
    assert_eq!(h.state().pickers.dialogs_asked(), vec![None], "caminho sem pasta");

    let mut deleted = unlocked("picker-dir-deleted", Prefs::new("en", ThemeMode::Dark));
    deleted.path = dir.join("cofre-que-nao-existe").join("cofre.tkeys").display().to_string();
    deleted.pickers.set_dry();
    let mut h = harness(deleted);
    h.run_steps(2);
    let ctx = h.ctx.clone();
    h.state_mut().add_totp_from_file(&ctx);
    assert_eq!(h.state().pickers.dialogs_asked(), vec![None], "pasta do cofre apagada");
}

/// O construtor único aplica de fato a pasta inicial decidida e passa o diálogo pelo gancho da
/// janela-mãe. O `rfd` não tem getter: a prova é o `Debug` dele, que ecoa `starting_directory` e
/// `title` (se o `rfd` mudar o formato, o teste falha alto). O gancho aqui é de teste (põe um
/// título); o `set_parent` de verdade e a janela-mãe só o app real exercitam.
#[test]
fn the_single_constructor_applies_the_start_folder_and_the_parent_hook() {
    let dir = scratch("picker-apply");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    let mut app = unlocked("picker-apply", Prefs::new("en", ThemeMode::Dark));
    app.path = dir.join("cofre.tkeys").display().to_string();
    app.dialog_parent = Some(Box::new(|dialog| dialog.set_title("parent hook")));

    let shown = format!("{:?}", app.file_dialog());
    assert!(shown.contains(&format!("starting_directory: Some({dir:?})")), "a pasta aplicada ao diálogo: {shown}");
    assert!(shown.contains("title: Some(\"parent hook\")"), "o diálogo passou pelo gancho da janela-mãe: {shown}");

    // Sem pasta decidida, nada é aplicado (o diálogo fica no padrão do sistema).
    app.path = "cofre.tkeys".into();
    let shown = format!("{:?}", app.file_dialog());
    assert!(shown.contains("starting_directory: None"), "sem pasta decidida, nenhuma é aplicada: {shown}");
}

/// Varre `src/` e acusa qualquer seletor do rfd criado fora de `KeysApp::file_dialog` — o único que
/// aplica janela-mãe e pasta inicial. A varredura é por TEXTO (sem parser): pega
/// `AsyncFileDialog::new`/`::default`, `FileDialog::new`/`::default` e uma linha `use` que importe
/// `AsyncFileDialog`/`FileDialog` do rfd em UMA linha de `use`. NÃO pega `pub use`, `use rfd::{…}`
/// espalhado em várias linhas, apelido por esses caminhos (`D::new()`) nem construção via macro/string.
#[test]
fn every_native_dialog_comes_from_the_single_constructor() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rs_files(&src, &mut files);
    assert!(!files.is_empty(), "nenhum .rs em {src:?}");

    let main_path = src.join("main.rs");
    let main_src = std::fs::read_to_string(&main_path).expect("ler o main.rs");
    let start = main_src.find("fn file_dialog(&self) -> rfd::AsyncFileDialog").expect("o construtor único existe");
    let end = start + main_src[start..].find("\n    }\n").expect("o fim do construtor");
    let constructor = &main_src[start..end];
    const CREATIONS: [&str; 4] = ["AsyncFileDialog::new", "AsyncFileDialog::default", "FileDialog::new", "FileDialog::default"];
    // Dentro do construtor só entra a criação literal; qualquer outra forma de criar diálogo lá é
    // um segundo seletor passando por baixo do gancho e da pasta. A literal sai da busca antes:
    // `rfd::AsyncFileDialog::new()` contém `FileDialog::new` como pedaço de texto.
    const LITERAL: &str = "rfd::AsyncFileDialog::new()";
    assert_eq!(constructor.matches(LITERAL).count(), 1, "o construtor monta UM diálogo");
    let rest = constructor.replace(LITERAL, "");
    for creation in CREATIONS {
        assert!(!rest.contains(creation), "outra forma de criar diálogo dentro do construtor: `{creation}`");
    }
    for path in &files {
        if path.file_name().is_some_and(|name| name == "ui_tests.rs") {
            continue; // o próprio teste carrega os padrões como texto
        }
        let text = std::fs::read_to_string(path).expect("ler o .rs");
        // O corpo do construtor é a única exceção: é ele que cria o seletor.
        let clean = if *path == main_path { format!("{}{}", &text[..start], &text[end..]) } else { text };
        for creation in CREATIONS {
            assert!(!clean.contains(creation), "{}: `{creation}` fora de `KeysApp::file_dialog`", path.display());
        }
        for line in clean.lines() {
            let line = line.trim_start();
            let imports_picker =
                line.starts_with("use ") && line.contains("rfd") && (line.contains("AsyncFileDialog") || line.contains("FileDialog"));
            assert!(!imports_picker, "{}: import de seletor do rfd fora do construtor: {line}", path.display());
        }
    }
}

/// Todos os `.rs` de um diretório, recursivo (`src/` não tem subpastas hoje; o walk é barato).
fn rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            rs_files(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

/// O "Add attachment" do formulário de criar entrada responde com e sem a barra de força da senha na
/// tela. No caso "com barra" o teste confere que a barra está mesmo desenhada (o indicador de
/// progresso do zxcvbn), não só que a senha foi digitada. Não há assert de altura da janela: um botão
/// fora da área rolável não recebe clique, então o próprio clique é a prova de que ele está
/// alcançável. A animação de abertura do modal precisa assentar antes do clique (durante ela o botão
/// ainda anda).
#[test]
fn the_form_add_attachment_button_answers_with_and_without_the_strength_bar() {
    for with_bar in [false, true] {
        let mut app = unlocked("form-attach-click", Prefs::new("en", ThemeMode::Dark));
        app.open_add_form(NewKind::Login);
        if with_bar {
            app.add_pass = "abc123".into();
        }
        app.pickers.set_dry();
        let mut h = harness(app);
        h.run_steps(12);
        let barras = h.query_all_by_role(Role::ProgressIndicator).count();
        assert_eq!(barras, usize::from(with_bar), "com barra={with_bar}: a barra de força na tela");
        let rect = h.get_by_label("Add attachment").rect();
        click_at(&mut h, rect.center());
        assert_eq!(h.state().pickers.asks(), vec!["files"], "com barra={with_bar}: o clique chegou ao seletor");
    }
}

/// No diálogo de anexos de um item salvo, "Add attachment" pede o seletor; um clique antes da resposta
/// é ignorado (o seletor conta como ocupado, como na produção) e, com a resposta entregue, o próximo
/// clique pede de novo — o seletor não fica preso no "já tem um aberto".
#[test]
fn the_attachments_dialog_add_button_asks_again_after_a_closed_picker() {
    let mut app = unlocked("attach-again", Prefs::new("en", ThemeMode::Dark));
    let id = item_id(&app, "account.matrix.org");
    app.attach_item = Some(id);
    app.pickers.set_dry();
    let mut h = harness(app);
    h.run_steps(12);

    click_labelled_button(&mut h, "Add attachment");
    assert_eq!(h.state().pickers.asks(), vec!["files"], "o primeiro clique pede o seletor");
    assert!(h.state().pickers.busy(), "com o seletor pedido, ele conta como ocupado");

    // Sem resposta ainda, o clique a mais não abre outro seletor.
    click_labelled_button(&mut h, "Add attachment");
    assert_eq!(h.state().pickers.asks(), vec!["files"], "clique com o seletor ocupado é ignorado");

    // O seletor fechou vazio (cancelado): a resposta chega como a thread entregaria.
    let then: crate::pickers::Then = Box::new(|_, _| {});
    h.state().pickers.push_for_test(crate::pickers::Picked { paths: Vec::new(), then });
    h.run_steps(2);
    assert!(!h.state().pickers.busy(), "a resposta entregue libera o seletor");

    click_labelled_button(&mut h, "Add attachment");
    assert_eq!(h.state().pickers.asks(), vec!["files", "files"], "o próximo clique pede o seletor de novo");
}

/// A pasta do último arquivo escolhido é memória da sessão destrancada: ao trancar, o seletor da tela
/// de trancado parte da pasta do cofre, não da pasta de anexos da sessão anterior.
#[test]
fn locking_forgets_the_folder_of_the_last_picked_file() {
    let dir = scratch("picker-lock");
    let anexos = dir.join("anexos");
    std::fs::create_dir_all(&anexos).expect("pastas do teste");
    let mut vault = unlocked("picker-lock", Prefs::new("en", ThemeMode::Dark));
    vault.path = dir.join("cofre.tkeys").display().to_string();
    vault.pickers.set_dry();
    let mut h = harness(vault);
    h.run_steps(2);

    // Destrancado, uma escolha deixa a pasta dos anexos como ponto de partida.
    let then: crate::pickers::Then = Box::new(|_, _| {});
    h.state().pickers.push_for_test(crate::pickers::Picked { paths: vec![anexos.join("a.pdf")], then });
    h.run_steps(2);
    assert_eq!(h.state().picker_start_dir(), Some(anexos.clone()), "dentro da sessão vale a escolha");

    // Trancou: a tela de trancado é de outra sessão. O seletor do campo do cofre parte da pasta dele.
    h.state_mut().lock();
    h.run_steps(2);
    let mut botoes: Vec<egui::Rect> = h.get_all_by_label("…").map(|node| node.rect()).collect();
    botoes.sort_by(|a, b| a.top().total_cmp(&b.top()));
    assert_eq!(botoes.len(), 2, "os dois campos .tkeys da tela de trancado têm seletor: {botoes:?}");
    click_at(&mut h, botoes[0].center());
    assert_eq!(h.state().pickers.dialogs_asked(), vec![Some(dir.clone())], "depois de trancar, a pasta inicial é a do cofre");

    // Uma resposta que chega com o app trancado (o seletor ficou aberto pelo trancar) não traz a
    // memória de volta.
    let then: crate::pickers::Then = Box::new(|_, _| {});
    h.state().pickers.push_for_test(crate::pickers::Picked { paths: vec![anexos.join("b.pdf")], then });
    h.run_steps(2);
    assert_eq!(h.state().picker_start_dir(), Some(dir), "resposta com o app trancado não repovoa a pasta lembrada");
}

/// Focar (pelas setas) um item do popup do combo Folder que está fora da lista visível não pode
/// rolar o formulário atrás: o widget focado é de outra camada (a do popup), não a do miolo.
#[test]
fn focusing_an_item_of_the_folder_popup_does_not_scroll_the_form() {
    let mut app = tall_login_form("form-popup-foco");
    let mut raw = app.raw.clone().expect("cofre aberto");
    for i in 0..30 {
        crate::vault::add_folder(&mut raw, &format!("Pasta {i:02}"));
    }
    app.adopt(crate::crypto::test_session(), raw);
    let mut harness = harness(app);
    harness.run_steps(3);
    let topo = harness.get_by_label("Title").rect().top();
    harness.get_by_label("Folder").click();
    harness.run_steps(2);
    assert!(egui::Popup::is_any_open(&harness.ctx), "o combo Folder não abriu");

    // Desce pelas setas até o foco sair da parte visível da janela (o popup não rola a lista).
    let janela = harness.ctx.content_rect();
    let mut fora_da_vista = false;
    for _ in 0..30 {
        press(&mut harness, egui::Key::ArrowDown, egui::Modifiers::NONE);
        if let Some(node) = focused_node(&harness)
            && !janela.contains_rect(node.rect())
        {
            fora_da_vista = true;
            break;
        }
    }
    assert!(fora_da_vista, "o foco não chegou a um item fora da parte visível da lista");
    let depois = harness.get_by_label("Title").rect().top();
    assert!((depois - topo).abs() <= 1.0, "focar um item do popup rolou o miolo atrás: Title de {topo} para {depois}");
}

// ── defeitos menores de interface: trancado, exportar, toast e barra da suíte ──

/// A senha digitada para destrancar tem buffer próprio: não vaza para os campos do "New vault".
#[test]
fn the_unlock_password_does_not_fill_the_new_vault_fields() {
    let mut app = app("unlock-separate", Prefs::new("en", ThemeMode::Dark));
    app.path = "C:\\tmp\\cofre.tkeys".into();
    let mut harness = harness(app);
    harness.run_steps(2);
    assert_eq!(harness.get_all_by_role(Role::PasswordInput).count(), 3, "destrancar (1) e cofre novo (2) têm campos próprios");

    {
        let unlock = harness.get_all_by_role(Role::PasswordInput).next().expect("o campo de destrancar");
        unlock.click();
    }
    harness.run_steps(1);
    harness.input_mut().events.push(egui::Event::Text("segredo".into()));
    harness.run_steps(2);

    let valores: Vec<String> =
        harness.get_all_by_role(Role::PasswordInput).map(|node| node.accesskit_node().data().value().unwrap_or_default().to_string()).collect();
    assert_eq!(valores.len(), 3);
    assert!(!valores[0].is_empty(), "o campo de destrancar recebeu a senha digitada");
    assert!(valores[1].is_empty(), "a senha do destrancar vazou para o 'New vault': {:?}", valores[1]);
    assert!(valores[2].is_empty(), "a confirmação do 'New vault' veio preenchida: {:?}", valores[2]);
}

/// Digita uma senha nova num campo de senha do diálogo (foco + Ctrl+A + texto), como a mão faz.
fn replace_password_field(harness: &mut Harness<'_, KeysApp>, index: usize, text: &str) {
    {
        let field = harness.get_all_by_role(Role::PasswordInput).nth(index).expect("campo de senha");
        field.click();
    }
    harness.run_steps(1);
    press_with(harness, egui::Key::A, egui::Modifiers::COMMAND);
    harness.input_mut().events.push(egui::Event::Text(text.into()));
    harness.run_steps(2);
}

/// Abre o diálogo das senhas do "Export to vault" com o destino já escolhido.
fn open_export_vault_modal(name: &str) -> Harness<'static, KeysApp> {
    let (mut app, item_id, _folder) = unlocked_for_vault_export(name, Prefs::new("en", ThemeMode::Dark));
    app.selection.select_only(&item_id);
    let mut harness = harness(app);
    harness.run_steps(2);
    harness.state_mut().export_vault_chosen("C:\\tmp\\novo.tkeys".into());
    // A animação de abertura do modal precisa assentar antes de medir posições.
    harness.run_steps(12);
    assert!(harness.state().export_vault_open, "o diálogo das senhas abriu");
    harness
}

/// O erro do "Export to vault" é do envio anterior: corrigir as senhas limpa a linha sem outro Create.
#[test]
fn the_export_vault_error_goes_away_when_the_passwords_are_fixed() {
    let mut harness = open_export_vault_modal("vexport-error-clear");
    harness.state_mut().export_vault_pass = "uma".into();
    harness.state_mut().export_vault_confirm = "outra".into();
    click_labelled_button(&mut harness, "Create vault");
    assert_eq!(harness.state().export_vault_err.as_deref(), Some("the passwords do not match"));
    harness.get_by_label("the passwords do not match");

    replace_password_field(&mut harness, 1, "uma");
    assert_eq!(harness.state().export_vault_confirm, "uma", "o campo de confirmação recebeu a correção");
    assert_eq!(harness.state().export_vault_err, None, "corrigir as senhas limpa o erro do envio anterior");
    assert!(harness.query_by_label("the passwords do not match").is_none(), "a linha de erro continua na tela");
}

/// A linha de erro do "Export to vault" tem espaço reservado: campos e botões ficam no mesmo y com e sem o erro.
#[test]
fn the_export_vault_fields_do_not_move_when_the_error_appears() {
    let mut harness = open_export_vault_modal("vexport-error-layout");
    let positions = |harness: &Harness<'_, KeysApp>| {
        let fields: Vec<egui::Rect> = harness.get_all_by_role(Role::PasswordInput).map(|node| node.rect()).collect();
        let button =
            harness.get_all_by_label("Create vault").find(|node| node.accesskit_node().role() == Role::Button).expect("o botão Create vault").rect();
        (fields, button)
    };
    let (sem_erro, botao_sem_erro) = positions(&harness);

    harness.state_mut().export_vault_pass = "uma".into();
    harness.state_mut().export_vault_confirm = "outra".into();
    click_labelled_button(&mut harness, "Create vault");
    assert!(harness.state().export_vault_err.is_some(), "o erro do envio anterior aparece");
    let (com_erro, botao_com_erro) = positions(&harness);

    assert_eq!(sem_erro.len(), com_erro.len());
    for (i, (antes, depois)) in sem_erro.iter().zip(&com_erro).enumerate() {
        assert!((antes.min.y - depois.min.y).abs() < 0.5, "o campo {i} pulou quando o erro apareceu: y {} -> {}", antes.min.y, depois.min.y);
    }
    assert!(
        (botao_sem_erro.min.y - botao_com_erro.min.y).abs() < 0.5,
        "o botão 'Create vault' pulou quando o erro apareceu: y {} -> {}",
        botao_sem_erro.min.y,
        botao_com_erro.min.y
    );
}

/// O erro longo do "Export to vault" nunca é cortado: quando a mensagem quebra em duas linhas, o
/// slot reservado cresce para a altura real do texto.
#[test]
fn the_export_vault_error_is_not_cut_at_the_narrow_window() {
    for language in ["pt-br", "es"] {
        let (mut app, item_id, _folder) = unlocked_for_vault_export("vexport-error-narrow", Prefs::new(language, ThemeMode::Dark));
        app.selection.select_only(&item_id);
        let mut harness = harness_wh(app, 340.0, 640.0);
        // Na janela mínima real o conteúdo é 260 pt e as mensagens atuais cabem em uma linha. As
        // bordas seguras de 21 pt de cada lado simulam uma largura menor que qualquer janela do app
        // (≈218 pt de conteúdo) para exercitar o ramo de duas linhas: em pt-br e es, a mais longa quebra.
        harness.input_mut().safe_area_insets = Some(egui::SafeAreaInsets(egui::epaint::MarginF32 { left: 21.0, right: 21.0, top: 0.0, bottom: 0.0 }));
        harness.run_steps(2);
        harness.state_mut().export_vault_chosen("C:\\tmp\\novo.tkeys".into());
        // A animação de abertura do modal precisa assentar antes de medir.
        harness.run_steps(12);
        // Destino = o cofre aberto: é o erro longo de "não grave por cima" que quebra em duas linhas.
        let cofre_aberto = harness.state().path.clone();
        harness.state_mut().export_vault_path = cofre_aberto;
        harness.state_mut().export_vault_pass = "senha".into();
        harness.state_mut().export_vault_confirm = "senha".into();
        // O caminho novo muda as linhas do rótulo "File" e a altura do diálogo; assenta antes de
        // localizar o botão (senão o clique cai no lugar antigo).
        harness.run_steps(4);
        let criar = crate::i18n::tr("Create vault");
        let botao_criar = harness.get_all_by_label(criar).find(|n| n.accesskit_node().role() == Role::Button).expect("botão Criar cofre").rect();
        click_at(&mut harness, botao_criar.center());

        let esperado = crate::i18n::tr("Do not save over the open vault; choose another file.");
        assert_eq!(harness.state().export_vault_err.as_deref(), Some(esperado), "{language}: o erro longo apareceu");
        let rotulo = harness.get_by_label(esperado).rect();
        let slot = crate::pintura::slot_do_erro_do_export(&harness.ctx).expect("o slot do erro desenhado");
        let fonte = egui::TextStyle::Small.resolve(harness.ctx.style_of(harness.ctx.theme()).as_ref());
        let linha = harness.ctx.fonts_mut(|fonts| fonts.row_height(&fonte));
        // O row_height do estilo leva o leading; a galeria de duas linhas mede ~2*linha - 1.
        assert!(rotulo.height() >= 2.0 * linha - 1.0, "{language}: o erro devia ocupar duas linhas inteiras: rótulo {rotulo:?}, linha {linha}");
        assert!(
            slot.expand(0.5).contains_rect(rotulo),
            "{language}: o texto do erro sai do slot reservado (cortado): rótulo {rotulo:?}, slot {slot:?}"
        );
        assert!(harness.ctx.content_rect().expand(0.5).contains_rect(rotulo), "{language}: o erro sai da janela: {rotulo:?}");
    }
}

/// O toast é desenhado acima do rodapé: não cobre a barra da seleção (em 340 px ela quebra em
/// duas linhas e o aviso ficava em cima do "Clear selection").
#[test]
fn the_toast_does_not_cover_the_selection_bar() {
    for (width, height) in [(480.0, 640.0), (340.0, 640.0)] {
        let mut app = unlocked("toast-over-bar", Prefs::new("en", ThemeMode::Dark));
        let id = item_id(&app, "1lib.sk");
        app.selection.select_only(&id);
        let mut harness = harness_wh(app, width, height);
        harness.run_steps(2);

        harness.state_mut().notice("cofre exportado".into());
        harness.run_steps(2);

        let texto = harness.get_all_by_label("cofre exportado").next().expect("toast na tela").rect();
        let cartao = crate::pintura::toast_do_rodape(&harness.ctx).expect("o cartão do toast desenhado");
        let rodape = harness.state().footer_rect.expect("o rodapé medido");
        assert!(!cartao.intersects(rodape), "{width}x{height}: o toast {cartao:?} cobre a barra da seleção {rodape:?}");
        for acao in ["Move to folder…", "Export to vault…", "Delete selected", "Clear selection"] {
            let rect = harness.get_by_label(acao).rect();
            assert!(!texto.intersects(rect), "{width}x{height}: o toast cobre '{acao}' em {rect:?} (texto em {texto:?})");
        }
    }
}

/// Com um modal aberto o véu cobre a barra da suíte (o clique na lupa/tema/engrenagem cai no
/// Foreground do modal) e não fecha o diálogo nem aciona o botão. Um clique fora da barra continua
/// fechando, como antes. A engrenagem é provada com OUTRO diálogo aberto: com as Configurações já
/// abertas, disparar ou não o botão dá no mesmo estado.
#[test]
fn a_modal_keeps_the_shell_bar_dimmed_and_inert() {
    let mut harness = harness(unlocked("modal-shell-bar", Prefs::new("en", ThemeMode::Dark)));
    harness.run_steps(2);
    click_bar(&mut harness, GEAR);
    assert!(harness.state().settings_open, "as Configurações abriram");

    // O véu está ACIMA da barra: a camada no ponto dos três botões é a do modal.
    let botoes = bar_buttons(&harness);
    assert_eq!(botoes.len(), 3, "a barra tem lupa, tema e engrenagem: {botoes:?}");
    let camada_modal = harness.ctx.memory(|mem| mem.top_modal_layer());
    assert!(camada_modal.is_some(), "a camada do modal");
    for botao in &botoes {
        assert_eq!(harness.ctx.layer_id_at(botao.center()), camada_modal, "o véu cobre a barra em {:?}", botao.center());
    }

    // Clicar em cada botão da barra: nada dispara e o diálogo fica aberto.
    let modo = harness.state().prefs.mode();
    for _ in 0..2 {
        let centers: Vec<egui::Pos2> = bar_buttons(&harness).iter().map(|rect| rect.center()).collect();
        assert_eq!(centers.len(), 3, "a barra tem os três botões: {centers:?}");
        for center in centers {
            click_at(&mut harness, center);
            assert!(harness.state().settings_open, "um clique na barra fechou o diálogo");
        }
    }
    assert_eq!(harness.state().prefs.mode(), modo, "o clique no botão de tema acionou o botão por baixo do véu");
    assert!(!harness.state().palette.is_open(), "o clique na lupa abriu a paleta por baixo do modal");

    // Fora da barra o clique no véu continua fechando o diálogo, como antes.
    click_at(&mut harness, egui::pos2(10.0, 600.0));
    assert!(!harness.state().settings_open, "o clique fora do diálogo continua fechando");

    // Engrenagem com outro diálogo aberto (Configurações fechadas): o clique na barra não pode
    // fechar o diálogo nem abrir as Configurações.
    harness.state_mut().export_open = true;
    harness.state_mut().export_path = "C:\\tmp\\export.json".into();
    harness.run_steps(2);
    assert!(harness.state().export_open, "o diálogo Export abriu");
    let botoes = bar_buttons(&harness);
    assert_eq!(botoes.len(), 3, "a barra tem lupa, tema e engrenagem: {botoes:?}");
    let gear = botoes[GEAR].center();
    click_at(&mut harness, gear);
    assert!(harness.state().export_open, "o clique na engrenagem fechou o outro diálogo");
    assert!(!harness.state().settings_open, "o clique na engrenagem abriu as Configurações por baixo do véu");
    click_at(&mut harness, egui::pos2(10.0, 600.0));
    assert!(!harness.state().export_open, "o clique fora do diálogo Export continua fechando");
}

// ── gravação fora da thread da interface (item 5) ──────────────────────

/// Roda quadros até a gravação parar no ponto de espera do `Hold` (o teste a segurou).
fn run_until_held(harness: &mut Harness<'_, KeysApp>) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !harness.state().writer.held_for_test() {
        assert!(std::time::Instant::now() < deadline, "a gravação não chegou no ponto de espera no prazo");
        harness.run_steps(1);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

/// O cofre gravado no caminho, aberto com a chave da sessão capturada antes (a sessão do app pode ter saído).
fn abrir_com_chave(key: &[u8; 32], path: &Path) -> serde_json::Value {
    let file = std::fs::read(path).expect("lê o .tkeys");
    let (plain, _) = crate::crypto::open_with_key(key, &file).expect("a chave abre o arquivo");
    serde_json::from_slice(&plain).expect("o arquivo é o JSON do cofre")
}

/// O item do cofre JSON pelo id (do arquivo lido, não do app).
fn item_no_disco<'a>(raw: &'a serde_json::Value, id: &str) -> &'a serde_json::Value {
    raw["items"].as_array().and_then(|items| items.iter().find(|item| item["id"] == id)).expect("o item no arquivo")
}

/// O retrato do cofre é o do instante do PEDIDO e a interface continua andando enquanto a gravação está na
/// thread: rolagem/teclado respondem, a edição feita durante o save deixa o cofre sujo e o save seguinte a
/// grava, na ordem. O `.bak` (cópia do arquivo anterior a cada gravação) prova qual conteúdo cada gravação
/// escreveu: depois das duas, ele guarda o do PRIMEIRO pedido, com o item apagado ainda vivo.
#[test]
fn the_interface_keeps_running_while_the_vault_is_written_and_keeps_the_retrato_of_the_request() {
    let mut app = unlocked("save-thread", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("save-thread");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    persist_now(&mut app);
    let a = item_id(&app, "account.matrix.org");
    let b = item_id(&app, "1lib.sk");
    let mut harness = harness(app);
    harness.run_steps(2);

    // As duas próximas gravações param antes do `atomic_write` até o teste liberar.
    let hold = harness.state().writer.hold_next(2);
    // Pedido de save: o ★ do item A. O retrato é ESTE instante.
    harness.state_mut().toggle_favorite(&a);
    run_until_held(&mut harness);
    assert!(harness.state().save_busy(), "a gravação está na thread, não na interface");

    // A janela continua respondendo: o campo de busca recebe texto com o save em curso.
    harness.get_by_role(Role::TextInput).click();
    harness.run_steps(1);
    harness.input_mut().events.push(egui::Event::Text("1lib".into()));
    harness.run_steps(2);
    assert_eq!(harness.state().search, "1lib", "o teclado anda durante a gravação");

    // Edição DURANTE a gravação: o item B vai para a lixeira. É outra versão, que espera a vez.
    harness.state_mut().delete_item(&b);
    assert!(harness.state().is_dirty(), "a edição durante o save deixa o cofre sujo");

    hold.release();
    run_until_held(&mut harness);
    assert!(harness.state().is_dirty(), "a primeira gravação não marca a versão nova como salva");
    hold.release();
    wait_writes_in(&mut harness);
    assert!(!harness.state().is_dirty(), "o save seguinte gravou a edição");
    assert!(harness.state().err.is_none(), "sem erro: {:?}", harness.state().err);

    let session = harness.state().session.as_ref().expect("sessão");
    let path = harness.state().path.clone();
    let disco = abrir_tkeys(session, Path::new(&path));
    assert_eq!(item_no_disco(&disco, &a)["favorite"], serde_json::Value::Bool(true), "o ★ do pedido foi gravado");
    assert!(!item_no_disco(&disco, &b)["deletedAt"].is_null(), "o item apagado durante o save foi gravado depois");
    // O `.bak` é o arquivo ANTERIOR à última gravação: o retrato do primeiro pedido, com B ainda vivo.
    let bak = abrir_tkeys(session, Path::new(&format!("{path}.bak")));
    assert_eq!(item_no_disco(&bak, &a)["favorite"], serde_json::Value::Bool(true), "o retrato do pedido tem o ★");
    assert!(item_no_disco(&bak, &b)["deletedAt"].is_null(), "o retrato do pedido é o de ANTES da edição feita durante");
}

/// Dois (ou mais) pedidos de save em sequência: um de cada vez, na ordem, e os que ainda esperavam a vez são
/// substituídos pelo mais novo — o `.bak` da última gravação guarda o retrato do PRIMEIRO pedido, não o de um
/// intermediário. Nada abre o mesmo arquivo ao mesmo tempo.
#[test]
fn save_requests_in_a_row_are_ordered_and_the_queued_ones_coalesce() {
    let mut app = unlocked("save-coalesce", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("save-coalesce");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    persist_now(&mut app);
    let a = item_id(&app, "account.matrix.org");
    let b = item_id(&app, "1lib.sk");
    let c = item_id(&app, "192.168.1.34");
    let mut harness = harness(app);
    harness.run_steps(2);

    let hold = harness.state().writer.hold_next(1);
    harness.state_mut().toggle_favorite(&a); // pedido 1: sai já, segura no portão
    run_until_held(&mut harness);
    let baseline = harness.state().persist_count;
    harness.state_mut().toggle_favorite(&b); // pedidos 2..4: esperam a vez
    harness.state_mut().toggle_favorite(&c);
    harness.state_mut().toggle_favorite(&c); // o último vence: C volta ao normal
    assert_eq!(harness.state().persist_count - baseline, 3, "três pedidos esperando a vez");
    hold.release();
    wait_writes_in(&mut harness);
    assert!(!harness.state().is_dirty(), "a fila gravou a versão mais nova");

    let session = harness.state().session.as_ref().expect("sessão");
    let path = harness.state().path.clone();
    let disco = abrir_tkeys(session, Path::new(&path));
    assert_eq!(item_no_disco(&disco, &a)["favorite"], serde_json::Value::Bool(true));
    assert_eq!(item_no_disco(&disco, &b)["favorite"], serde_json::Value::Bool(true));
    assert_eq!(item_no_disco(&disco, &c)["favorite"], serde_json::Value::Bool(true), "o último pedido venceu");
    // Se cada pedido tivesse gravado o seu arquivo, o `.bak` seria o estado do TERCEIRO (B favoritado, C sem ★).
    // Ele é o retrato do PRIMEIRO pedido: os três de trás couberam em UMA gravação.
    let bak = abrir_tkeys(session, Path::new(&format!("{path}.bak")));
    assert_eq!(item_no_disco(&bak, &a)["favorite"], serde_json::Value::Bool(true), "o `.bak` é o retrato do primeiro pedido");
    assert_eq!(item_no_disco(&bak, &b)["favorite"], serde_json::Value::Bool(false), "B só entrou no retrato seguinte");
    assert_eq!(item_no_disco(&bak, &c)["favorite"], serde_json::Value::Bool(true), "C não foi gravado no meio da fila");
}

/// Trancar com a gravação em curso: a sessão sai da interface NA HORA (tela de trancado), e os retratos que
/// já estavam com a thread (e o que esperava a vez) chegam ao disco — a última edição não se perde. O
/// resultado tardio não revive o cofre na tela.
#[test]
fn locking_during_a_save_locks_at_once_and_the_pending_retrato_still_lands() {
    let mut app = unlocked("save-lock", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("save-lock");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    persist_now(&mut app);
    let key = app.session.as_ref().expect("sessão").key_bytes();
    let a = item_id(&app, "account.matrix.org");
    let b = item_id(&app, "1lib.sk");
    let mut harness = harness(app);
    harness.run_steps(2);

    let hold = harness.state().writer.hold_next(1);
    harness.state_mut().toggle_favorite(&a);
    run_until_held(&mut harness);
    // A edição seguinte espera a vez; trancar.
    harness.state_mut().delete_item(&b);
    harness.state_mut().lock();
    assert!(harness.state().locked(), "tranca na hora");
    assert!(harness.state().session.is_none(), "a sessão sai da interface");
    assert!(harness.state().raw.is_none(), "o cofre em claro sai da memória");
    harness.run_steps(2); // a tela de trancado desenha com a gravação ainda na thread
    hold.release();
    wait_writes_in(&mut harness);

    // O estado da interface continua trancado: o resultado tardio não traz o cofre de volta.
    assert!(harness.state().raw.is_none(), "o resultado tardio não revive o cofre");
    harness.run_steps(2);
    assert!(harness.state().session.is_none());
    // As duas versões chegaram ao disco, na ordem: a última tem o item B na lixeira.
    let path = harness.state().path.clone();
    let disco = abrir_com_chave(&key, Path::new(&path));
    assert_eq!(item_no_disco(&disco, &a)["favorite"], serde_json::Value::Bool(true), "o retrato já pedido foi gravado");
    assert!(!item_no_disco(&disco, &b)["deletedAt"].is_null(), "a edição que esperava a vez também foi gravada");
}

/// Fechar o app com gravação em curso/adiada: o `Drop` (o mesmo caminho do X e do "Sair") espera e grava o
/// que falta. O arquivo fica completo (abre com a chave) e nenhum `.tmp` fica para trás.
#[test]
fn closing_with_a_save_pending_flushes_it_and_leaves_a_complete_file() {
    let mut app = unlocked("save-close", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("save-close");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    persist_now(&mut app);
    let key = app.session.as_ref().expect("sessão").key_bytes();
    let a = item_id(&app, "account.matrix.org");
    let b = item_id(&app, "1lib.sk");

    // Dois pedidos sem rodar quadro nenhum: o segundo ainda espera a vez quando o app fecha.
    app.toggle_favorite(&a);
    app.delete_item(&b);
    assert!(app.save_busy(), "a gravação está pendente no fechamento");
    let path = app.path.clone();
    drop(app);

    let disco = abrir_com_chave(&key, Path::new(&path));
    assert_eq!(item_no_disco(&disco, &a)["favorite"], serde_json::Value::Bool(true), "o retrato que faltava foi gravado no fechamento");
    assert!(!item_no_disco(&disco, &b)["deletedAt"].is_null(), "a última edição foi gravada no fechamento");
    assert!(!Path::new(&format!("{path}.tmp")).exists(), "nada de arquivo pela metade");
}

/// Apagar item: o fluxo do save assíncrono chega ao arquivo — o cofre reaberto tem o item na lixeira.
#[test]
fn deleting_an_item_reaches_the_file_and_the_reopened_vault_has_it_in_the_trash() {
    let mut app = unlocked("delete-save", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("delete-save");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    persist_now(&mut app);
    let id = item_id(&app, "1lib.sk");
    let mut harness = harness(app);
    harness.run_steps(2);

    harness.state_mut().delete_item(&id);
    wait_writes_in(&mut harness);

    let session = harness.state().session.as_ref().expect("sessão");
    let disco = abrir_tkeys(session, Path::new(&harness.state().path));
    let item = item_no_disco(&disco, &id);
    assert!(!item["deletedAt"].is_null(), "o item foi para a lixeira no arquivo");
    assert!(disco["items"].as_array().is_some_and(|items| items.len() == 3), "os três itens continuam no arquivo (um na lixeira)");
}

/// Trocar a senha mestra: o arquivo recifrado é gravado na thread do save, o cofre tranca com o resultado e a
/// senha antiga não abre mais o arquivo — o conteúdo atravessa inteiro.
#[test]
fn changing_the_master_password_writes_the_new_key_and_locks() {
    let mut app = unlocked("change-master-save", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("change-master-save");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    // A sessão de teste nasce de `create_vault_with("qa", …)`: a senha atual do arquivo é "qa".
    persist_now(&mut app);
    let mut harness = harness(app);
    harness.run_steps(2);

    harness.state_mut().change_open = true;
    harness.state_mut().chg_old = "qa".into();
    harness.state_mut().chg_new = "senha-nova".into();
    harness.state_mut().chg_confirm = "senha-nova".into();
    harness.run_steps(2);
    click_labelled_button(&mut harness, "Confirm");
    wait_for_job(&mut harness);
    wait_writes_in(&mut harness);

    assert!(harness.state().locked(), "tranca quando o arquivo com a senha nova está no disco");
    assert!(harness.state().err.is_none(), "sem erro: {:?}", harness.state().err);
    let file = std::fs::read(harness.state().path.trim()).expect("arquivo do cofre");
    assert_eq!(crate::crypto::decrypt_vault("qa", &file).unwrap_err(), crate::crypto::CryptoError::Decrypt, "a senha antiga não abre mais");
    let plain = crate::crypto::decrypt_vault("senha-nova", &file).expect("a senha nova abre");
    let disco: serde_json::Value = serde_json::from_slice(&plain).expect("o arquivo é o JSON do cofre");
    assert_eq!(disco["items"].as_array().map(Vec::len), Some(3), "o conteúdo do cofre atravessou a troca");
}

/// Destrancar logo depois de trancar com a gravação ainda na thread: o job lê o arquivo, então espera a fila
/// — senão o cofre aberto não tem a última edição e o próximo save a sobrescreve.
#[test]
fn unlocking_after_locking_waits_for_the_pending_write_and_opens_the_last_edit() {
    let mut app = unlocked("unlock-waits", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("unlock-waits");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    persist_now(&mut app);
    let a = item_id(&app, "account.matrix.org");
    let mut harness = harness(app);
    harness.run_steps(2);

    let hold = harness.state().writer.hold_next(1);
    harness.state_mut().toggle_favorite(&a);
    run_until_held(&mut harness);
    harness.state_mut().lock();
    // A gravação é solta de outra thread: o destrancar bloqueia esperando por ela.
    let releaser = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(300));
        hold.release();
    });
    let ctx = harness.ctx.clone();
    harness.state_mut().master = "qa".into();
    harness.state_mut().unlock(&ctx);
    wait_for_job(&mut harness);
    releaser.join().expect("thread de soltar");
    assert!(harness.state().err.is_none(), "sem erro: {:?}", harness.state().err);
    assert!(!harness.state().locked(), "destrancou");
    assert_eq!(item_by_id(harness.state(), &a)["favorite"], serde_json::Value::Bool(true), "o cofre aberto tem a última edição");
}

/// Trocar a senha com o save pendente falhando: a troca NÃO começa (o job recifraria o arquivo velho e o
/// trancar apagaria a edição); o cofre continua aberto, sujo, com o erro do save na tela.
#[test]
fn changing_the_master_password_aborts_when_the_pending_save_fails() {
    let mut app = unlocked("rekey-flush-fail", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("rekey-flush-fail");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    persist_now(&mut app);
    let original = vault_read_only(Path::new(&app.path));
    let a = item_id(&app, "account.matrix.org");
    let mut harness = harness(app);
    harness.run_steps(2);
    harness.state_mut().toggle_favorite(&a);
    harness.state_mut().chg_old = "qa".into();
    harness.state_mut().chg_new = "senha-nova".into();
    harness.state_mut().chg_confirm = "senha-nova".into();
    let ctx = harness.ctx.clone();
    harness.state_mut().change_master(&ctx);
    assert!(harness.state().job_label.is_none(), "a troca não começa");
    assert!(harness.state().write_wait.is_none(), "a fila continua livre");
    assert!(!harness.state().locked(), "o cofre continua aberto");
    assert!(harness.state().is_dirty(), "a edição continua por gravar");
    assert!(harness.state().err.is_some(), "o erro aparece");
    assert_eq!(item_by_id(harness.state(), &a)["favorite"], serde_json::Value::Bool(true));
    vault_writable(Path::new(&harness.state().path), original);
}

/// Edição durante a troca de senha é recusada com aviso (em vez de sumir no trancar que vem depois).
#[test]
fn edits_are_refused_while_the_master_password_change_runs() {
    let mut app = unlocked("rekey-refuse", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("rekey-refuse");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    persist_now(&mut app);
    let a = item_id(&app, "account.matrix.org");
    app.write_wait = Some(crate::WriteWait::Rekey);
    app.toggle_favorite(&a);
    assert!(!app.is_dirty(), "nada foi aplicado");
    assert_eq!(item_by_id(&app, &a)["favorite"], serde_json::Value::Bool(false), "a memória não mudou");
    assert!(app.err.is_some(), "a recusa tem aviso");
}

/// O erro do save falhado some da tela quando outra ação limpa o `err`, mas a mudança continua só na memória:
/// o aviso "Unsaved changes" com o "Save" de tentar de novo fica enquanto o cofre estiver sujo.
#[test]
fn the_unsaved_banner_stays_while_dirty_even_after_the_error_line_is_cleared() {
    let mut app = unlocked("unsaved-banner", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("unsaved-banner");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    persist_now(&mut app);
    let original = vault_read_only(Path::new(&app.path));
    let a = item_id(&app, "account.matrix.org");
    let mut harness = harness(app);
    harness.run_steps(2);
    harness.state_mut().toggle_favorite(&a);
    wait_writes_in(&mut harness);
    assert!(harness.state().is_dirty());
    harness.state_mut().err = None;
    harness.run_steps(2);
    assert!(harness.query_by_label("Unsaved changes").is_some(), "o aviso continua sem o `err`");
    vault_writable(Path::new(&harness.state().path), original);
    click_labelled_button(&mut harness, "Save");
    wait_writes_in(&mut harness);
    assert!(!harness.state().is_dirty(), "o Save do aviso grava");
    harness.run_steps(2);
    assert!(harness.query_by_label("Unsaved changes").is_none(), "gravou: o aviso some");
}

/// Another program (or another copy syncing in) rewrote the vault file while it was open here: the next save
/// does not write over it. The file stays as the other program left it, the change stays in memory (dirty)
/// and the window says why, under "Unsaved changes".
#[test]
fn a_vault_changed_on_disk_is_not_overwritten_by_the_next_save() {
    let mut app = unlocked("changed-on-disk", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("changed-on-disk");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    persist_now(&mut app);
    let outside = b"written by another program".to_vec();
    std::fs::write(&app.path, &outside).expect("outside write");
    let a = item_id(&app, "account.matrix.org");
    let mut harness = harness(app);
    harness.run_steps(2);
    harness.state_mut().toggle_favorite(&a);
    wait_writes_in(&mut harness);
    harness.run_steps(2);
    assert_eq!(std::fs::read(&harness.state().path).expect("read"), outside, "the outside change was overwritten");
    assert!(harness.state().is_dirty(), "the change is still only in memory");
    assert_eq!(item_by_id(harness.state(), &a)["favorite"], serde_json::Value::Bool(true), "the change was kept");
    let message = harness.state().save_err.clone().expect("the window says why");
    assert!(message.contains("the file on disk is not a .tkeys vault"), "{message}");
    assert!(message.contains("Merge another vault"), "the way out is offered: {message}");
    assert!(harness.query_by_label("Unsaved changes").is_some());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Another copy of the vault saved over the file (another window of the app, or the phone's copy delivered by
/// a sync client): the file is opened with the vault's key, changed by `edit`, sealed again and written. Returns
/// the bytes written.
fn save_from_another_copy(app: &KeysApp, edit: impl FnOnce(&mut serde_json::Value)) -> Vec<u8> {
    let session = app.session.as_ref().expect("cofre aberto");
    let file = std::fs::read(&app.path).expect("read the vault");
    let (plain, _) = crate::crypto::open_with_key(&session.key_bytes(), &file).expect("the other copy opens");
    let mut raw: serde_json::Value = serde_json::from_slice(&plain).expect("json");
    edit(&mut raw);
    let sealed = session.seal(&serde_json::to_vec(&raw).expect("json")).expect("seal");
    std::fs::write(&app.path, &sealed).expect("write the other copy");
    sealed
}

/// The vault as it is on disk now, opened with the open vault's key.
fn vault_on_disk(app: &KeysApp) -> serde_json::Value {
    let session = app.session.as_ref().expect("cofre aberto");
    let file = std::fs::read(&app.path).expect("read the vault");
    let (plain, _) = crate::crypto::open_with_key(&session.key_bytes(), &file).expect("the vault opens");
    serde_json::from_slice(&plain).expect("json")
}

fn item_named<'a>(vault: &'a serde_json::Value, name: &str) -> Option<&'a serde_json::Value> {
    vault["items"].as_array().and_then(|items| items.iter().find(|it| it["name"] == name))
}

/// The other copy renames "1lib.sk" (a later edit) and adds an item.
fn phone_edits(raw: &mut serde_json::Value) {
    let renamed = raw["items"].as_array_mut().and_then(|items| items.iter_mut().find(|it| it["name"] == "1lib.sk")).expect("1lib.sk");
    renamed["name"] = serde_json::json!("1lib.sk (edited on the phone)");
    renamed["updatedAt"] = serde_json::json!(4_102_444_800_000_i64);
    let form = crate::vault::LoginForm { name: "added on the phone", username: "joao", password: "y", totp: "", url: "", notes: "" };
    crate::vault::add_login(raw, form);
}

/// The vault changed on disk because another copy saved it: the next save joins that version with the change in
/// memory (the "Sync with another copy" rule), writes the result, keeps the other copy's version as `.bak`, and
/// says so. Neither side is lost.
#[test]
fn a_vault_changed_on_disk_by_another_copy_is_merged_on_save() {
    let mut app = unlocked("merged-on-disk", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("merged-on-disk");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    persist_now(&mut app);
    let other = save_from_another_copy(&app, phone_edits);
    let a = item_id(&app, "account.matrix.org");
    let mut harness = harness(app);
    harness.run_steps(2);
    harness.state_mut().toggle_favorite(&a);
    wait_writes_in(&mut harness);
    harness.run_steps(2);

    let state = harness.state();
    assert!(!state.is_dirty(), "the joined vault was saved: {:?}", state.save_err);
    assert_eq!(state.save_err, None);
    let disk = vault_on_disk(state);
    let matrix = item_named(&disk, "account.matrix.org").expect("the item");
    assert_eq!(matrix["favorite"], serde_json::Value::Bool(true), "the change made here was lost");
    assert!(item_named(&disk, "1lib.sk (edited on the phone)").is_some(), "the other copy's edit was lost");
    assert!(item_named(&disk, "added on the phone").is_some(), "the other copy's new item was lost");
    assert!(item_named(&disk, "1lib.sk").is_none(), "the older version of the edited item came back");
    assert!(state.items.iter().any(|item| item.name == "added on the phone"), "the list shows the joined vault");
    let backup = localkeys_core::vault_file::backup_path(Path::new(&state.path));
    assert_eq!(std::fs::read(backup).expect("bak"), other, "the version found on disk is the backup");
    let toast = state.toast.as_ref().map(|(message, _)| message.clone()).unwrap_or_default();
    assert!(toast.starts_with(crate::save::DISK_MERGED), "the window says what happened: {toast}");
    assert!(toast.contains("1 item added from the file on disk"), "{toast}");
    assert!(toast.contains("1 item updated from the file on disk"), "{toast}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The same when the change on disk is found by the save of the close or the lock (`flush_saves` writes on the
/// interface thread).
#[test]
fn the_final_save_merges_a_vault_changed_on_disk_too() {
    let mut app = unlocked("merged-on-close", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("merged-on-close");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    persist_now(&mut app);
    save_from_another_copy(&app, phone_edits);
    let a = item_id(&app, "account.matrix.org");
    // A change in memory that no background save has taken yet: the final save writes it.
    if let Some(item) =
        app.raw.as_mut().and_then(|raw| raw["items"].as_array_mut()).and_then(|items| items.iter_mut().find(|it| it["id"] == a.as_str()))
    {
        item["favorite"] = serde_json::Value::Bool(true);
    }
    app.state_version += 1;
    assert!(app.flush_saves(), "the final save went through: {:?}", app.save_err);
    let disk = vault_on_disk(&app);
    assert_eq!(item_named(&disk, "account.matrix.org").expect("the item")["favorite"], serde_json::Value::Bool(true));
    assert!(item_named(&disk, "added on the phone").is_some());
    assert!(item_named(&disk, "1lib.sk (edited on the phone)").is_some());
    let _ = std::fs::remove_dir_all(&dir);
}

/// The version on disk does not open with this vault's password (it was changed on the other copy): nothing is
/// joined or written, the change stays in memory and the window says exactly why and what to do.
#[test]
fn a_vault_changed_on_disk_with_another_password_is_refused_with_the_reason() {
    let mut app = unlocked("other-password-on-disk", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("other-password-on-disk");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    persist_now(&mut app);
    let params = crate::crypto::KdfParams { m_cost: 8, t_cost: 1, p_cost: 1 };
    let (outside, _) = crate::crypto::create_vault_with("another password", br#"{"version": 1, "folders": [], "items": []}"#, params).expect("vault");
    std::fs::write(&app.path, &outside).expect("outside write");
    let a = item_id(&app, "account.matrix.org");
    let mut harness = harness(app);
    harness.run_steps(2);
    harness.state_mut().toggle_favorite(&a);
    wait_writes_in(&mut harness);
    harness.run_steps(2);
    let state = harness.state();
    assert_eq!(std::fs::read(&state.path).expect("read"), outside, "the other version was overwritten");
    assert!(state.is_dirty());
    assert_eq!(item_by_id(state, &a)["favorite"], serde_json::Value::Bool(true), "the change was kept");
    let message = state.save_err.clone().expect("the window says why");
    assert!(message.contains("does not open with this vault's key: a different password, or the file is damaged or incomplete"), "{message}");
    assert!(message.contains("Save a copy to a synced folder"), "{message}");
    assert!(harness.query_by_label("Unsaved changes").is_some());
    let _ = std::fs::remove_dir_all(&dir);
}

/// "Saving…" só aparece quando a gravação demora (mais de ~300 ms) e some sozinho quando ela termina.
#[test]
fn the_saving_status_shows_only_for_a_slow_write_and_goes_away() {
    let mut app = unlocked("saving-status", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("saving-status");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    persist_now(&mut app);
    let a = item_id(&app, "account.matrix.org");
    let mut harness = harness(app);
    harness.run_steps(2);
    let hold = harness.state().writer.hold_next(1);
    harness.state_mut().toggle_favorite(&a);
    run_until_held(&mut harness);
    harness.run_steps(2);
    assert!(harness.query_by_label("Saving…").is_none(), "gravação rápida não pisca o status");
    std::thread::sleep(std::time::Duration::from_millis(400));
    harness.run_steps(2);
    assert!(harness.query_by_label("Saving…").is_some(), "gravação lenta mostra o status");
    hold.release();
    wait_writes_in(&mut harness);
    harness.run_steps(2);
    assert!(harness.query_by_label("Saving…").is_none(), "terminou: o status some");
}

/// O último quadro mandou `ViewportCommand::Close`?
fn close_sent(harness: &Harness<'_, KeysApp>) -> bool {
    harness
        .output()
        .viewport_output
        .get(&egui::ViewportId::ROOT)
        .is_some_and(|viewport| viewport.commands.iter().any(|command| matches!(command, egui::ViewportCommand::Close)))
}

/// Sair com o save final falhando não é silencioso: a janela NÃO fecha, o aviso de não salvo aparece com o
/// "Quit without saving" — fechar sem salvar é escolha explícita.
#[test]
fn quitting_with_a_failed_final_save_stays_open_and_offers_quit_without_saving() {
    let mut app = unlocked("quit-fail", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("quit-fail");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    persist_now(&mut app);
    let antes = std::fs::read(&app.path).expect("cofre em disco");
    let original = vault_read_only(Path::new(&app.path));
    let a = item_id(&app, "account.matrix.org");
    let mut harness = harness(app);
    harness.run_steps(2);
    harness.state_mut().toggle_favorite(&a);
    wait_writes_in(&mut harness);
    harness.state().quit.store(true, std::sync::atomic::Ordering::Relaxed);
    harness.step();
    assert!(!close_sent(&harness), "o fechamento foi cancelado");
    assert!(harness.state().is_dirty());
    harness.run_steps(2);
    assert!(harness.query_by_label("Unsaved changes").is_some(), "o aviso aparece");
    click_labelled_button(&mut harness, "Quit without saving");
    harness.step();
    assert!(close_sent(&harness), "a escolha explícita fecha");
    // Com o arquivo gravável de novo um write do `Drop` teria sucesso: "sair sem salvar" não pode gravar.
    let path = harness.state().path.clone();
    vault_writable(Path::new(&path), original);
    drop(harness);
    assert_eq!(std::fs::read(&path).expect("cofre em disco"), antes, "o Drop não gravou depois de sair sem salvar");
}

/// Sem pendência, "Sair" fecha na hora.
#[test]
fn quitting_with_a_clean_vault_closes() {
    let mut app = unlocked("quit-clean", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("quit-clean");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    persist_now(&mut app);
    let mut harness = harness(app);
    harness.run_steps(2);
    harness.state().quit.store(true, std::sync::atomic::Ordering::Relaxed);
    harness.step();
    assert!(close_sent(&harness));
}

/// Uma ordem especial (cópia/sincronização) que esperava na fila quando o cofre trancou não pode gravar depois
/// nem ter o resultado tomado pela operação seguinte: o trancar a descarta.
#[test]
fn locking_drops_the_queued_special_writes() {
    let mut app = unlocked("lock-special", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("lock-special");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    persist_now(&mut app);
    let a = item_id(&app, "account.matrix.org");
    let mut harness = harness(app);
    harness.run_steps(2);
    let hold = harness.state().writer.hold_next(1);
    harness.state_mut().toggle_favorite(&a);
    run_until_held(&mut harness);
    let copia = dir.join("copia.tkeys");
    let raw: serde_json::Value = serde_json::from_str(crate::vault::EMPTY_VAULT).expect("cofre vazio");
    let body = crate::save::Body::Vault { raw, key: crate::crypto::test_session().save_key() };
    let write = crate::save::Write { body, targets: vec![copia.clone()], verify: false, guard: None };
    harness.state_mut().enqueue_special(write, crate::WriteWait::Carry { destino: copia.clone(), version: 1 });
    harness.state_mut().lock();
    assert!(harness.state().write_queue.is_empty(), "nenhuma ordem especial sobra na fila");
    hold.release();
    wait_writes_in(&mut harness);
    assert!(!copia.exists(), "a cópia pedida antes de trancar não foi gravada");
}

/// O retrato que esperava a vez antes de trancar sobrevive a um destrancar + edição: o pedido novo só
/// substitui retratos da MESMA sessão.
#[test]
fn a_new_request_does_not_drop_a_queued_snapshot_of_the_previous_session() {
    let mut app = unlocked("epoch-retain", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("epoch-retain");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    persist_now(&mut app);
    let a = item_id(&app, "account.matrix.org");
    let b = item_id(&app, "1lib.sk");
    let mut harness = harness(app);
    harness.run_steps(2);
    let hold = harness.state().writer.hold_next(1);
    harness.state_mut().toggle_favorite(&a); // em andamento
    run_until_held(&mut harness);
    harness.state_mut().delete_item(&b); // espera a vez, na sessão antiga
    let raw = harness.state().raw.clone().expect("cofre");
    harness.state_mut().lock();
    harness.state_mut().adopt(crate::crypto::test_session(), raw);
    harness.state_mut().toggle_favorite(&a); // sessão nova
    assert_eq!(harness.state().write_queue.len(), 2, "o retrato antigo e o novo esperam a vez");
    hold.release();
    wait_writes_in(&mut harness);
}

/// Trancar com a troca de senha no meio: o resultado tardio do arquivo recifrado ainda invalida a chave do
/// desbloqueio rápido (ela foi derivada do salt antigo).
#[test]
fn a_late_rekey_result_still_invalidates_the_quick_unlock_key() {
    let mut app = unlocked("late-rekey", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("late-rekey");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    persist_now(&mut app);
    let path = app.path.clone();
    let mut harness = harness(app);
    harness.run_steps(2);
    let hold = harness.state().writer.hold_next(1);
    // A real re-encrypted vault: the change's save reads the new salt from its header.
    let body = crate::save::Body::Rekeyed(rekeyed_vault(Path::new(&path)));
    let write = crate::save::Write { body, targets: vec![PathBuf::from(&path)], verify: false, guard: None };
    harness.state_mut().enqueue_special(write, crate::WriteWait::Rekey);
    run_until_held(&mut harness);
    harness.state_mut().lock();
    hold.release();
    wait_writes_in(&mut harness);
    assert_eq!(harness.state().quick_invalidated, vec![path], "a chave do keyring foi invalidada");
}

/// The files in `dir` that still open with `password`.
fn files_opening_with(dir: &Path, password: &str) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .expect("list the vault's folder")
        .filter_map(Result::ok)
        .filter(|entry| std::fs::read(entry.path()).is_ok_and(|bytes| crate::crypto::decrypt_vault(password, &bytes).is_ok()))
        .map(|entry| entry.file_name().to_string_lossy().to_string())
        .collect();
    names.sort();
    names
}

/// The vault was saved twice (so a `.bak` encrypted with the old password sits beside it), then the master
/// password is changed: once the change is done, no file beside the vault opens with the old password, and the
/// vault and its backup open with the new one.
#[test]
fn a_master_password_change_leaves_no_file_that_opens_with_the_old_password() {
    let mut app = unlocked("rekey-old-backup", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("rekey-old-backup");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    persist_now(&mut app);
    let a = item_id(&app, "account.matrix.org");
    app.toggle_favorite(&a);
    wait_writes(&mut app);
    let path = PathBuf::from(&app.path);
    assert_eq!(files_opening_with(&dir, "qa"), ["cofre.tkeys", "cofre.tkeys.bak"], "the setup has an old-password backup");
    let mut harness = harness(app);
    harness.run_steps(2);
    // What `change_master` does before its job, and the job's result (re-encrypted with cheap KDF params:
    // the real job's Argon2id is minutes in a debug build).
    assert!(harness.state_mut().flush_saves());
    harness.state_mut().write_wait = Some(crate::WriteWait::Rekey);
    let plaintext = crate::crypto::decrypt_vault("qa", &std::fs::read(&path).expect("vault")).expect("opens with the old password");
    let params = crate::crypto::KdfParams { m_cost: 8, t_cost: 1, p_cost: 1 };
    let file = crate::crypto::create_vault_with("senha-nova", &plaintext, params).expect("re-encrypt").0;
    let ctx = harness.ctx.clone();
    let renewed = crate::jobs::Renewed { path: path.display().to_string(), file };
    harness.state_mut().apply_job(crate::jobs::JobResult::MasterChanged(Ok(renewed)), &ctx);
    wait_writes_in(&mut harness);
    assert!(harness.state().locked(), "the change locks the vault: {:?}", harness.state().err);
    assert!(harness.state().err.is_none(), "no error: {:?}", harness.state().err);
    assert_eq!(files_opening_with(&dir, "qa"), Vec::<String>::new(), "a file beside the vault still opens with the old password");
    assert_eq!(files_opening_with(&dir, "senha-nova"), ["cofre.tkeys", "cofre.tkeys.bak"]);
}

/// Cheap Argon2 costs for the vaults these tests write (the real ones take minutes in a debug build).
const CHEAP_KDF: crate::crypto::KdfParams = crate::crypto::KdfParams { m_cost: 8, t_cost: 1, p_cost: 1 };

/// The vault at `path` (under "qa") re-encrypted under "senha-nova": what the `ChangeMaster` job returns.
fn rekeyed_vault(path: &Path) -> Vec<u8> {
    let plaintext = crate::crypto::decrypt_vault("qa", &std::fs::read(path).expect("vault")).expect("opens with the old password");
    crate::crypto::create_vault_with("senha-nova", &plaintext, CHEAP_KDF).expect("re-encrypt").0
}

/// What `change_master` does once its job is back: the re-encrypted vault goes to the save thread.
fn finish_rekey(harness: &mut Harness<'_, KeysApp>, path: &Path) {
    harness.state_mut().write_wait = Some(crate::WriteWait::Rekey);
    let renewed = crate::jobs::Renewed { path: path.display().to_string(), file: rekeyed_vault(path) };
    let ctx = harness.ctx.clone();
    harness.state_mut().apply_job(crate::jobs::JobResult::MasterChanged(Ok(renewed)), &ctx);
}

/// Types `password` on the lock screen and unlocks (the real job: the test vaults have cheap KDF costs).
fn unlock_with(harness: &mut Harness<'_, KeysApp>, password: &str) {
    harness.state_mut().master = password.into();
    let ctx = harness.ctx.clone();
    harness.state_mut().unlock(&ctx);
    wait_for_job(harness);
    // A pending clean-up the unlock found runs on the write thread, after it.
    wait_writes_in(harness);
}

/// The window shows a line that says a file still opens with the old password.
/// Waits first for the check of the disk running off the interface thread, if any, to come back.
fn shows_old_password_warning(harness: &mut Harness<'_, KeysApp>) -> bool {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    harness.run_steps(1);
    while harness.state().rekey_check.is_some() {
        assert!(std::time::Instant::now() < deadline, "the check of the disk did not come back");
        std::thread::sleep(std::time::Duration::from_millis(10));
        harness.run_steps(1);
    }
    harness.run_steps(1);
    harness.query_by_label_contains("with the old password").is_some()
}

/// A folder holding a file, put where the `.bak` goes: on Windows the practical stand-in for a backup that can be
/// neither rewritten (the rename onto a folder fails) nor deleted (`remove_file` refuses a folder).
fn block_backup(path: &Path) -> PathBuf {
    let backup = localkeys_core::vault_file::backup_path(path);
    std::fs::create_dir(&backup).expect("folder in the way");
    std::fs::write(backup.join("inside"), b"keeps the folder").expect("fill folder");
    backup
}

/// The old backup can be neither replaced nor deleted: the change still completes and locks, and the warning that
/// a file beside the vault opens with the old password stays through a wrong password and through the unlock, until
/// an unlock finds the backup gone and finishes the clean-up.
#[test]
fn the_old_backup_warning_stays_until_an_unlock_removes_the_backup() {
    let mut app = unlocked("rekey-stuck-backup", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("rekey-stuck-backup");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    persist_now(&mut app);
    let path = PathBuf::from(&app.path);
    let backup = block_backup(&path);
    let mut harness = harness(app);
    harness.run_steps(2);
    finish_rekey(&mut harness, &path);
    wait_writes_in(&mut harness);
    assert!(harness.state().locked(), "the change completed");
    assert!(crate::crypto::decrypt_vault("senha-nova", &std::fs::read(&path).expect("vault")).is_ok());
    assert!(shows_old_password_warning(&mut harness), "the lock screen warns");
    unlock_with(&mut harness, "errada");
    assert!(harness.state().err.is_some(), "the wrong password is reported");
    assert!(shows_old_password_warning(&mut harness), "the warning survives a wrong password");
    unlock_with(&mut harness, "senha-nova");
    assert!(!harness.state().locked(), "unlocked: {:?}", harness.state().err);
    assert!(shows_old_password_warning(&mut harness), "the warning survives the unlock while the old backup is there");
    harness.state_mut().lock();
    harness.run_steps(2);
    std::fs::remove_dir_all(&backup).expect("the person removes the folder");
    unlock_with(&mut harness, "senha-nova");
    assert!(!harness.state().locked());
    assert!(!shows_old_password_warning(&mut harness), "the clean-up finished at the unlock");
    assert_eq!(files_opening_with(&dir, "qa"), Vec::<String>::new());
    assert_eq!(files_opening_with(&dir, "senha-nova"), ["cofre.tkeys", "cofre.tkeys.bak"]);
}

/// The app died after the change rewrote the vault and before it replaced the backup: the vault opens with the
/// new password, the old-password `.bak` and the mark of the unfinished change are beside it. The next unlock
/// finishes the clean-up.
#[test]
fn an_unlock_finishes_a_password_change_cut_after_the_vault_was_rewritten() {
    let dir = scratch("rekey-crash");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    let path = dir.join("cofre.tkeys");
    let old = crate::crypto::create_vault_with("qa", crate::vault::EMPTY_VAULT.as_bytes(), CHEAP_KDF).expect("old vault").0;
    let new = crate::crypto::create_vault_with("senha-nova", crate::vault::EMPTY_VAULT.as_bytes(), CHEAP_KDF).expect("new vault").0;
    std::fs::write(&path, &new).expect("vault rewritten");
    std::fs::write(localkeys_core::vault_file::backup_path(&path), &old).expect("old backup");
    // The mark lists the salt of the vault the change wrote.
    std::fs::write(dir.join("cofre.tkeys.rekey"), crate::crypto::read_salt(&new).expect("salt")).expect("mark");
    let mut app = app("rekey-crash", Prefs::new("en", ThemeMode::Dark));
    app.path = path.display().to_string();
    let mut harness = harness(app);
    harness.run_steps(2);
    unlock_with(&mut harness, "senha-nova");
    assert!(!harness.state().locked(), "unlocked: {:?}", harness.state().err);
    assert_eq!(files_opening_with(&dir, "qa"), Vec::<String>::new(), "the old-password backup is gone");
    assert!(!dir.join("cofre.tkeys.rekey").exists(), "the mark is removed once the clean-up is done");
    assert!(!shows_old_password_warning(&mut harness));
}

/// Another program changed the vault while the new password was being derived: the change writes nothing (the
/// vault keeps what the other program wrote, the backup keeps the old password, no mark is made) and the vault
/// stays open with the old key, not locked.
#[test]
fn a_password_change_over_a_vault_changed_on_disk_writes_nothing_and_keeps_the_session() {
    let mut app = unlocked("rekey-changed-on-disk", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("rekey-changed-on-disk");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    persist_now(&mut app);
    let a = item_id(&app, "account.matrix.org");
    app.toggle_favorite(&a);
    wait_writes(&mut app);
    let path = PathBuf::from(&app.path);
    let renewed = crate::jobs::Renewed { path: path.display().to_string(), file: rekeyed_vault(&path) };
    std::fs::write(&path, b"written by another program").expect("outside write");
    let mut harness = harness(app);
    harness.run_steps(2);
    harness.state_mut().write_wait = Some(crate::WriteWait::Rekey);
    let ctx = harness.ctx.clone();
    harness.state_mut().apply_job(crate::jobs::JobResult::MasterChanged(Ok(renewed)), &ctx);
    wait_writes_in(&mut harness);
    assert!(!harness.state().locked(), "nothing was changed, so nothing is locked");
    assert!(harness.state().session.is_some(), "the session with the old key stays");
    assert!(harness.state().err.is_some(), "the refusal is said");
    assert!(harness.state().quick_invalidated.is_empty(), "the quick-unlock key still fits the vault");
    assert_eq!(std::fs::read(&path).expect("vault"), b"written by another program");
    assert_eq!(files_opening_with(&dir, "qa"), ["cofre.tkeys.bak"]);
    assert!(!dir.join("cofre.tkeys.rekey").exists(), "no mark for a change that wrote nothing");
}

/// The change finishes after the vault was locked, and its backup could be neither replaced nor deleted: the lock
/// screen still warns, and the quick-unlock key is still invalidated.
#[test]
fn a_late_password_change_with_a_stuck_backup_still_warns() {
    let mut app = unlocked("rekey-late-stuck", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("rekey-late-stuck");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    persist_now(&mut app);
    let path = PathBuf::from(&app.path);
    block_backup(&path);
    let mut harness = harness(app);
    harness.run_steps(2);
    let hold = harness.state().writer.hold_next(1);
    finish_rekey(&mut harness, &path);
    run_until_held(&mut harness);
    harness.state_mut().lock();
    hold.release();
    wait_writes_in(&mut harness);
    assert!(harness.state().locked());
    assert_eq!(harness.state().quick_invalidated, vec![path.display().to_string()]);
    assert!(crate::crypto::decrypt_vault("senha-nova", &std::fs::read(&path).expect("vault")).is_ok());
    assert!(shows_old_password_warning(&mut harness), "the lock screen warns");
}

/// The app starts again (a fresh state) with a password change's clean-up still pending beside the vault: the
/// lock screen warns before any unlock. The person deletes the mark by hand: the warning goes at the next check.
#[test]
fn a_pending_clean_up_found_on_disk_warns_before_any_unlock() {
    let dir = scratch("rekey-restart");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    let path = dir.join("cofre.tkeys");
    let old = crate::crypto::create_vault_with("qa", crate::vault::EMPTY_VAULT.as_bytes(), CHEAP_KDF).expect("old vault").0;
    let new = crate::crypto::create_vault_with("senha-nova", crate::vault::EMPTY_VAULT.as_bytes(), CHEAP_KDF).expect("new vault").0;
    std::fs::write(&path, &new).expect("vault rewritten");
    std::fs::write(localkeys_core::vault_file::backup_path(&path), &old).expect("old backup");
    let mark = localkeys_core::rekey::marker_path(&path);
    std::fs::write(&mark, crate::crypto::read_salt(&new).expect("salt")).expect("mark");
    let mut app = app("rekey-restart", Prefs::new("en", ThemeMode::Dark));
    app.path = path.display().to_string();
    let mut harness = harness(app);
    harness.run_steps(2);
    assert!(shows_old_password_warning(&mut harness), "the lock screen warns from what is on disk");
    std::fs::remove_file(&mark).expect("the person deletes the mark");
    harness.state_mut().lock();
    harness.run_steps(2);
    assert!(!shows_old_password_warning(&mut harness), "the next check finds nothing pending");
}

/// The warning was on, and the mark went in the meantime (deleted by hand, or by a clean-up whose answer was
/// dropped): the unlock finds nothing pending and the warning goes, instead of staying on until the next lock.
#[test]
fn an_unlock_with_nothing_pending_clears_a_stale_warning() {
    let dir = scratch("rekey-stale-warning");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    let path = dir.join("cofre.tkeys");
    let old = crate::crypto::create_vault_with("qa", crate::vault::EMPTY_VAULT.as_bytes(), CHEAP_KDF).expect("old vault").0;
    let new = crate::crypto::create_vault_with("senha-nova", crate::vault::EMPTY_VAULT.as_bytes(), CHEAP_KDF).expect("new vault").0;
    std::fs::write(&path, &new).expect("vault rewritten");
    std::fs::write(localkeys_core::vault_file::backup_path(&path), &old).expect("old backup");
    let mark = localkeys_core::rekey::marker_path(&path);
    std::fs::write(&mark, crate::crypto::read_salt(&new).expect("salt")).expect("mark");
    let mut app = app("rekey-stale-warning", Prefs::new("en", ThemeMode::Dark));
    app.path = path.display().to_string();
    let mut harness = harness(app);
    assert!(shows_old_password_warning(&mut harness));
    std::fs::remove_file(&mark).expect("the mark goes");
    unlock_with(&mut harness, "senha-nova");
    assert!(!harness.state().locked(), "unlocked: {:?}", harness.state().err);
    assert!(!shows_old_password_warning(&mut harness), "nothing is pending any more");
}

/// The warning is on for vault P and the person moves to path Q: the line about P is not shown for Q, not even
/// before the check of Q comes back (or while Q is still being typed and no check runs).
#[test]
fn the_old_backup_warning_is_not_shown_for_another_path() {
    let dir = scratch("rekey-other-path");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    let path = dir.join("cofre.tkeys");
    let old = crate::crypto::create_vault_with("qa", crate::vault::EMPTY_VAULT.as_bytes(), CHEAP_KDF).expect("old vault").0;
    let new = crate::crypto::create_vault_with("senha-nova", crate::vault::EMPTY_VAULT.as_bytes(), CHEAP_KDF).expect("new vault").0;
    std::fs::write(&path, &new).expect("vault rewritten");
    std::fs::write(localkeys_core::vault_file::backup_path(&path), &old).expect("old backup");
    std::fs::write(localkeys_core::rekey::marker_path(&path), crate::crypto::read_salt(&new).expect("salt")).expect("mark");
    let mut app = app("rekey-other-path", Prefs::new("en", ThemeMode::Dark));
    app.path = path.display().to_string();
    let mut harness = harness(app);
    assert!(shows_old_password_warning(&mut harness), "on for P");
    let other = dir.join("outro.tkeys").display().to_string();
    harness.state_mut().path = other.clone();
    // As while Q is typed: no check of Q has run yet.
    harness.state_mut().rekey_checked = Some(other);
    harness.run_steps(1);
    assert!(harness.query_by_label_contains("with the old password").is_none(), "not shown for Q");
}

/// The quick unlock found a pending clean-up: it goes to the write thread, not done on the thread that opens the
/// window, and its result reaches the window.
#[test]
fn the_quick_unlock_hands_a_pending_clean_up_to_the_write_thread() {
    let dir = scratch("rekey-quick");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    let path = dir.join("cofre.tkeys");
    let old = crate::crypto::create_vault_with("qa", crate::vault::EMPTY_VAULT.as_bytes(), CHEAP_KDF).expect("old vault").0;
    let new = crate::crypto::create_vault_with("senha-nova", crate::vault::EMPTY_VAULT.as_bytes(), CHEAP_KDF).expect("new vault").0;
    std::fs::write(&path, &new).expect("vault rewritten");
    std::fs::write(localkeys_core::vault_file::backup_path(&path), &old).expect("old backup");
    std::fs::write(localkeys_core::rekey::marker_path(&path), crate::crypto::read_salt(&new).expect("salt")).expect("mark");
    let mut app = app("rekey-quick", Prefs::new("en", ThemeMode::Dark));
    app.path = path.display().to_string();
    // What `try_quick_unlock` leaves when the vault it opened has a pending clean-up.
    app.queue_rekey_cleanup(app.path.clone(), new);
    assert!(localkeys_core::rekey::marker_path(&path).exists(), "nothing ran on this thread");
    let mut harness = harness(app);
    wait_writes_in(&mut harness);
    assert_eq!(files_opening_with(&dir, "qa"), Vec::<String>::new(), "the old-password backup is gone");
    assert!(!localkeys_core::rekey::marker_path(&path).exists());
    assert!(!shows_old_password_warning(&mut harness));
}

/// The clean-up the quick unlock queued and a master-password change made right after it: they run one after
/// the other on the write thread, so the clean-up never writes the `.bak` while the change does (which could
/// leave the new `.bak` replaced by the vault under the password before). The change waits its turn.
#[test]
fn a_queued_clean_up_and_the_next_password_change_never_overlap() {
    let mut app = unlocked("rekey-queue-order", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("rekey-queue-order");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    persist_now(&mut app);
    let path = PathBuf::from(&app.path);
    let opened = std::fs::read(&path).expect("vault");
    std::fs::write(
        localkeys_core::vault_file::backup_path(&path),
        crate::crypto::create_vault_with("antiga", crate::vault::EMPTY_VAULT.as_bytes(), CHEAP_KDF).expect("older vault").0,
    )
    .expect("older backup");
    std::fs::write(localkeys_core::rekey::marker_path(&path), crate::crypto::read_salt(&opened).expect("salt")).expect("mark");
    let mut harness = harness(app);
    harness.run_steps(2);
    let hold = harness.state().writer.hold_next(1);
    harness.state_mut().queue_rekey_cleanup(path.display().to_string(), opened);
    run_until_held(&mut harness);
    // The clean-up holds the write thread: the change is queued behind it, not run beside it.
    finish_rekey(&mut harness, &path);
    assert!(harness.state().inflight_write == Some(crate::save::Tag::CleanUp), "the clean-up is the write in flight");
    hold.release();
    wait_writes_in(&mut harness);
    assert_eq!(files_opening_with(&dir, "qa"), Vec::<String>::new());
    assert_eq!(files_opening_with(&dir, "antiga"), Vec::<String>::new());
    assert_eq!(files_opening_with(&dir, "senha-nova"), vec!["cofre.tkeys".to_string(), "cofre.tkeys.bak".to_string()]);
    assert!(!localkeys_core::rekey::marker_path(&path).exists());
}
/// "Lock without saving" while the change is still being written, then unlock: the result arrives during the
/// unlock and its warning is not wiped by the unlock.
#[test]
fn the_old_backup_warning_survives_locking_while_the_change_is_written() {
    let mut app = unlocked("rekey-lock-midway", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("rekey-lock-midway");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    persist_now(&mut app);
    let path = PathBuf::from(&app.path);
    block_backup(&path);
    let mut harness = harness(app);
    harness.run_steps(2);
    let hold = harness.state().writer.hold_next(1);
    finish_rekey(&mut harness, &path);
    run_until_held(&mut harness);
    harness.state_mut().lock();
    hold.release();
    unlock_with(&mut harness, "senha-nova");
    assert!(!harness.state().locked(), "unlocked: {:?}", harness.state().err);
    assert!(shows_old_password_warning(&mut harness), "the warning is still on screen after the unlock");
}

/// Sem caminho do cofre não há onde gravar: a edição é recusada com erro claro em vez de marcar o cofre como
/// sujo para sempre.
#[test]
fn an_edit_without_a_vault_path_is_an_error_not_a_silent_dirty_state() {
    let mut app = unlocked("persist-no-path", Prefs::new("en", ThemeMode::Dark));
    app.path = String::new();
    let a = item_id(&app, "account.matrix.org");
    app.toggle_favorite(&a);
    assert!(app.err.is_some(), "o erro aparece");
    assert!(!app.is_dirty(), "nada ficou pendente");
    assert_eq!(item_by_id(&app, &a)["favorite"], serde_json::Value::Bool(false), "a memória não mudou");
}

/// Excluir um anexo "de vez" da lixeira dele pede Confirmar/Cancelar antes (como o "Delete forever" de um item).
#[test]
fn deleting_an_attachment_forever_asks_for_confirmation_first() {
    let mut app = app("att-purge", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("att-purge");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    let mut raw: serde_json::Value = serde_json::from_str(crate::vault::EMPTY_VAULT).expect("cofre vazio");
    crate::vault::add_login(&mut raw, crate::vault::LoginForm { name: "Intranet", username: "joao", password: "x", totp: "", url: "", notes: "" });
    raw["items"][0]["attachments"] = serde_json::json!([{ "id": "a3", "name": "velho.pdf", "size": 4096, "deletedAt": 10 }]);
    app.path = dir.join("cofre.tkeys").display().to_string();
    app.adopt(crate::crypto::test_session(), raw);
    let id = item_id(&app, "Intranet");
    app.attach_item = Some(id.clone());
    let mut harness = harness(app);
    harness.run_steps(3);
    let has_attachment = |app: &KeysApp| item_by_id(app, &id)["attachments"].as_array().is_some_and(|list| list.iter().any(|a| a["id"] == "a3"));

    click_labelled_button(&mut harness, "Delete forever");
    assert!(has_attachment(harness.state()), "o primeiro clique só pergunta");
    assert!(harness.query_by_label("Confirm").is_some(), "a confirmação aparece");
    click_labelled_button(&mut harness, "Cancel");
    assert!(has_attachment(harness.state()), "cancelar não exclui");
    assert!(harness.query_by_label("Confirm").is_none(), "a pergunta some");
    click_labelled_button(&mut harness, "Delete forever");
    click_labelled_button(&mut harness, "Confirm");
    wait_writes_in(&mut harness);
    assert!(!has_attachment(harness.state()), "confirmar exclui de vez");
}

/// "Novo cofre" num caminho que já existe não sobrescreve sozinho: pergunta "Replace it?" e só troca o arquivo
/// depois do Replace explícito; Cancelar deixa tudo como estava.
#[test]
fn creating_a_vault_over_an_existing_file_asks_before_replacing() {
    let mut app = app("create-exists", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("create-exists");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    let file = dir.join("cofre.tkeys");
    std::fs::write(&file, b"VELHO").expect("arquivo existente");
    app.path = file.display().to_string();
    let mut harness = harness(app);
    harness.run_steps(2);
    let ctx = harness.ctx.clone();
    let fill = |harness: &mut Harness<'_, KeysApp>| {
        harness.state_mut().new_master = "segredo".into();
        harness.state_mut().new_confirm = "segredo".into();
    };

    fill(&mut harness);
    harness.state_mut().create(&ctx);
    harness.run_steps(2);
    assert!(harness.state().job_label.is_none(), "nada começou");
    assert!(harness.query_by_label_contains("already exists").is_some(), "a pergunta aparece");
    assert_eq!(std::fs::read(&file).expect("arquivo"), b"VELHO", "o arquivo não foi tocado");
    click_labelled_button(&mut harness, "Cancel");
    assert!(harness.query_by_label_contains("already exists").is_none(), "cancelar fecha a pergunta");
    assert_eq!(std::fs::read(&file).expect("arquivo"), b"VELHO", "cancelar não troca o arquivo");
    assert!(harness.state().locked());

    fill(&mut harness);
    harness.state_mut().create(&ctx);
    harness.run_steps(2);
    click_labelled_button(&mut harness, "Replace");
    wait_for_job(&mut harness);
    assert!(!harness.state().locked(), "o cofre novo foi adotado");
    assert_ne!(std::fs::read(&file).expect("arquivo"), b"VELHO", "o Replace trocou o arquivo");
}

/// Caminho que não existe: cria direto, sem pergunta.
#[test]
fn creating_a_vault_at_a_new_path_does_not_ask() {
    let mut app = app("create-new", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("create-new");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("novo.tkeys").display().to_string();
    app.new_master = "segredo".into();
    app.new_confirm = "segredo".into();
    let mut harness = harness(app);
    harness.run_steps(2);
    let ctx = harness.ctx.clone();
    harness.state_mut().create(&ctx);
    wait_for_job(&mut harness);
    assert!(!harness.state().locked());
}

/// Na tela de trancado o Enter só destranca com o foco no campo da senha mestra: nos outros campos ele não
/// dispara nada.
#[test]
fn enter_unlocks_only_from_the_master_password_field() {
    let mut app = app("enter-unlock", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("enter-unlock");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("nao-existe.tkeys").display().to_string();
    app.master = "pw".into();
    let mut harness = harness(app);
    harness.run_steps(3);

    harness.get_all_by_role(Role::TextInput).next().expect("campo do caminho").click();
    harness.run_steps(2);
    press(&mut harness, egui::Key::Enter, egui::Modifiers::NONE);
    assert_eq!(harness.state().master, "pw", "Enter no campo do caminho não destranca");

    harness.get_all_by_role(Role::PasswordInput).next().expect("campo da senha mestra").click();
    harness.run_steps(2);
    press(&mut harness, egui::Key::Enter, egui::Modifiers::NONE);
    assert!(harness.state().master.is_empty(), "Enter na senha mestra destranca");
}

/// Trancar com a gravação falhando NÃO tranca: o cofre fica aberto e sujo, o aviso aparece com "Lock without
/// saving"; essa escolha explícita é que tranca.
#[test]
fn locking_with_a_failing_save_keeps_the_vault_open_until_lock_without_saving() {
    let mut app = unlocked("lock-fail", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("lock-fail");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    persist_now(&mut app);
    let original = vault_read_only(Path::new(&app.path));
    let a = item_id(&app, "account.matrix.org");
    let mut harness = harness(app);
    harness.run_steps(2);
    harness.state_mut().toggle_favorite(&a);
    wait_writes_in(&mut harness);
    click_labelled_button(&mut harness, "Lock");
    assert!(!harness.state().locked(), "o cofre sujo não tranca");
    assert!(harness.state().is_dirty(), "a edição continua na memória");
    harness.run_steps(2);
    assert!(harness.query_by_label("Unsaved changes").is_some(), "o aviso aparece");
    click_labelled_button(&mut harness, "Lock without saving");
    assert!(harness.state().locked(), "a escolha explícita tranca");
    vault_writable(Path::new(&harness.state().path), original);
}

/// Trancar com a gravação em curso e boa: espera, grava e tranca (nada se perde).
#[test]
fn locking_with_a_good_pending_save_flushes_and_locks() {
    let mut app = unlocked("lock-ok", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("lock-ok");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    persist_now(&mut app);
    let key = app.session.as_ref().expect("sessão").key_bytes();
    let a = item_id(&app, "account.matrix.org");
    let mut harness = harness(app);
    harness.run_steps(2);
    harness.state_mut().toggle_favorite(&a);
    click_labelled_button(&mut harness, "Lock");
    assert!(harness.state().locked());
    let disco = abrir_com_chave(&key, Path::new(&harness.state().path));
    assert_eq!(item_no_disco(&disco, &a)["favorite"], serde_json::Value::Bool(true), "a edição chegou ao disco antes de trancar");
}

/// Sempre que o `flush_saves` devolve `false` há um `save_err` (o aviso e o botão de escape aparecem), mesmo
/// quando a falha não vem de uma gravação (caminho vazio).
#[test]
fn a_blocked_flush_always_leaves_a_save_error_for_the_banner() {
    let mut app = unlocked("flush-no-path", Prefs::new("en", ThemeMode::Dark));
    let a = item_id(&app, "account.matrix.org");
    app.toggle_favorite(&a);
    app.flush_saves();
    // Suja o cofre sem passar por gravação nenhuma: só o caminho vazio impede o `flush_saves`.
    app.state_version = app.state_version.wrapping_add(1);
    app.save_err = None;
    app.path = String::new();
    assert!(!app.flush_saves(), "o cofre continua sujo");
    assert!(app.save_err.is_some(), "o aviso tem o que mostrar");
}

/// O erro do save aparece uma vez só: no aviso, não repetido na linha de erro.
#[test]
fn a_save_error_is_shown_once_not_in_the_banner_and_the_error_line() {
    let mut app = unlocked("save-err-once", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("save-err-once");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    persist_now(&mut app);
    let original = vault_read_only(Path::new(&app.path));
    let a = item_id(&app, "account.matrix.org");
    let mut harness = harness(app);
    harness.run_steps(2);
    harness.state_mut().toggle_favorite(&a);
    wait_writes_in(&mut harness);
    assert!(harness.state().save_err.is_some());
    assert!(harness.state().err.is_none(), "o texto do save não vai também para `err`: {:?}", harness.state().err);
    vault_writable(Path::new(&harness.state().path), original);
}

/// Uma tela ou diálogo para o teste do Tab: o nome e como chegar nele a partir de um cofre destrancado.
type Reach = (&'static str, fn(&mut KeysApp));

/// As telas do cofre e os diálogos que abrem por uma bandeira ou por um pedido de confirmação.
fn reach_setups() -> Vec<Reach> {
    vec![
        ("vault", |_| {}),
        ("new-kind", |app| app.new_kind_open = true),
        ("generator", |app| app.gen_open = true),
        ("change-password", |app| app.change_open = true),
        ("import", |app| app.import_open = true),
        ("export", |app| app.export_open = true),
        ("export-vault", |app| app.export_vault_open = true),
        ("folders", |app| app.folders_open = true),
        ("new-folder", |app| app.folder_new_open = true),
        ("trash", |app| app.trash_open = true),
        ("settings", |app| app.settings_open = true),
        ("palette", |app| app.palette.open()),
        ("sync", |app| {
            app.sync_plan = Some(crate::SyncPlan {
                other_path: r"C:\Users\joao\OneDrive\cofre.tkeys".into(),
                merged: app.raw.clone().expect("cofre"),
                summary: crate::merge::MergeSummary { added: 1, to_other: 1, ..Default::default() },
                version: app.state_version,
            });
            app.sync_open = true;
        }),
        ("merge", |app| {
            app.merge_open = true;
            app.merge_path = r"C:\Users\joao\OneDrive\outro.tkeys".into();
        }),
        ("delete-confirm", |app| app.delete_ask = Some(("x".into(), "192.168.1.34".into()))),
        ("batch-delete-confirm", |app| app.batch_delete_ask = Some(2)),
        ("attachments", |app| {
            let id = item_id(app, "1lib.sk");
            app.attach_item = Some(id);
        }),
        ("form-login", |app| app.open_add_form(NewKind::Login)),
        ("form-login-attachments", |app| {
            app.open_add_form(NewKind::Login);
            app.form_attachments.push(pending("contrato.pdf"));
        }),
        ("form-card", |app| app.open_add_form(NewKind::Card)),
        ("form-identity", |app| app.open_add_form(NewKind::Identity)),
        ("form-note", |app| app.open_add_form(NewKind::Note)),
        ("form-free-item", |app| app.open_add_form(NewKind::FreeItem)),
        ("form-edit", |app| {
            let id = item_id(app, "account.matrix.org");
            app.open_edit_form(&id);
        }),
    ]
}

/// O Tab chega em todo controle habilitado de cada tela e diálogo (cofre trancado e destrancado).
#[test]
fn tab_reaches_every_control() {
    let mut problems = Vec::new();
    let mut check = |name: &str, app: KeysApp| {
        let mut harness = harness(app);
        harness.run_steps(4);
        for finding in craft_a11y::not_reached_by_tab(&mut harness, &craft_a11y::Options::default()) {
            problems.push(format!("{name}: {finding}"));
        }
    };
    check("locked", app("tab-reach", Prefs::new("en", ThemeMode::Light)));
    for (name, setup) in reach_setups() {
        let mut app = unlocked("tab-reach", Prefs::new("en", ThemeMode::Light));
        setup(&mut app);
        check(name, app);
    }
    assert!(problems.is_empty(), "o Tab não chega em: {problems:#?}");
}

/// A file that keeps changing while it is saved is not joined forever: the background save finds it changed,
/// joins, saves again and finds it changed again; after a few joins in a row the save is refused with the
/// reason and the way out, and the change stays in memory.
#[test]
fn a_vault_that_keeps_changing_on_disk_is_refused_after_a_few_joins() {
    let mut app = unlocked("keeps-changing", Prefs::new("en", ThemeMode::Dark));
    let dir = scratch("keeps-changing");
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    persist_now(&mut app);
    let a = item_id(&app, "account.matrix.org");
    let mut harness = harness(app);
    harness.run_steps(2);
    let limit = usize::from(crate::DISK_MERGE_LIMIT);
    let hold = harness.state().writer.hold_next(limit + 1);
    harness.state_mut().toggle_favorite(&a);
    let mut last = Vec::new();
    for round in 0..=limit {
        run_until_held(&mut harness);
        // Another copy writes while this save is about to write.
        last = save_from_another_copy(harness.state(), |raw| {
            let name = format!("written by the other copy, round {round}");
            crate::vault::add_login(raw, crate::vault::LoginForm { name: &name, username: "", password: "z", totp: "", url: "", notes: "" });
        });
        hold.release();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        // The released save leaves the wait first; then the next one (after a join) reaches it, or none does.
        while harness.state().writer.held_for_test() {
            assert!(std::time::Instant::now() < deadline, "the save was not released");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        while harness.state().save_busy() && !harness.state().writer.held_for_test() {
            assert!(std::time::Instant::now() < deadline, "the save did not come back");
            harness.run_steps(1);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }
    harness.run_steps(2);
    let state = harness.state();
    assert_eq!(std::fs::read(&state.path).expect("read"), last, "the last version on disk was overwritten");
    assert!(state.is_dirty());
    assert_eq!(item_by_id(state, &a)["favorite"], serde_json::Value::Bool(true), "the change was kept");
    let message = state.save_err.clone().expect("the window says why");
    assert!(message.contains("it kept changing while it was being saved"), "{message}");
    assert!(message.contains("Sync with another copy"), "{message}");
    drop(hold);
    let _ = std::fs::remove_dir_all(&dir);
}

/// An app with `app.path` in a fresh scratch folder, saved once (so the session knows the file and its base).
fn saved(name: &str) -> (KeysApp, PathBuf) {
    let mut app = unlocked(name, Prefs::new("en", ThemeMode::Dark));
    let dir = scratch(name);
    std::fs::create_dir_all(&dir).expect("pasta do teste");
    app.path = dir.join("cofre.tkeys").display().to_string();
    persist_now(&mut app);
    (app, dir)
}

/// An item deleted for good here stays deleted when the file changed on disk in another item (the join has a
/// base: the item is in the file only because the other copy never saw it go).
#[test]
fn an_item_purged_here_stays_purged_when_the_disk_changed() {
    let (mut app, dir) = saved("purge-vs-disk");
    save_from_another_copy(&app, phone_edits);
    let a = item_id(&app, "account.matrix.org");
    app.purge_item(&a);
    assert!(app.flush_saves(), "{:?}", app.save_err);
    let disk = vault_on_disk(&app);
    assert!(item_named(&disk, "account.matrix.org").is_none(), "the purged item came back");
    assert!(item_named(&disk, "1lib.sk (edited on the phone)").is_some());
    assert!(item_named(&disk, "added on the phone").is_some());
    let _ = std::fs::remove_dir_all(&dir);
}

/// A restore from the trash (which only clears `deletedAt`) is not undone by the copy on disk.
#[test]
fn a_restore_here_is_not_undone_by_the_disk() {
    let (mut app, dir) = saved("restore-vs-disk");
    let a = item_id(&app, "account.matrix.org");
    app.delete_item(&a);
    assert!(app.flush_saves(), "{:?}", app.save_err);
    save_from_another_copy(&app, phone_edits);
    app.restore_item(&a);
    assert!(app.flush_saves(), "{:?}", app.save_err);
    let disk = vault_on_disk(&app);
    let restored = item_named(&disk, "account.matrix.org").expect("the item");
    assert!(restored.get("deletedAt").is_none_or(serde_json::Value::is_null), "the restore was undone: {restored}");
    assert!(item_named(&disk, "added on the phone").is_some());
    let _ = std::fs::remove_dir_all(&dir);
}

/// The other copy saved the same content again: the join brings nothing, so no message.
#[test]
fn a_join_that_brings_nothing_says_nothing() {
    let (app, dir) = saved("join-nothing");
    save_from_another_copy(&app, |_| {});
    let a = item_id(&app, "account.matrix.org");
    let mut harness = harness(app);
    harness.run_steps(2);
    harness.state_mut().toggle_favorite(&a);
    wait_writes_in(&mut harness);
    assert!(!harness.state().is_dirty(), "{:?}", harness.state().save_err);
    assert_eq!(harness.state().toast, None);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The file written after a join carries the session's salt and Argon2 parameters (the header bytes 8..36).
#[test]
fn the_joined_vault_is_sealed_with_the_session_settings() {
    let (mut app, dir) = saved("join-header");
    let header = std::fs::read(&app.path).expect("read")[8..36].to_vec();
    save_from_another_copy(&app, phone_edits);
    let a = item_id(&app, "account.matrix.org");
    app.toggle_favorite(&a);
    assert!(app.flush_saves(), "{:?}", app.save_err);
    assert_eq!(std::fs::read(&app.path).expect("read")[8..36], header[..]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Without a base (nothing known about what this session read) there is no join: the old refusal.
#[test]
fn without_a_base_the_change_on_disk_is_refused() {
    let (mut app, dir) = saved("no-base");
    app.disk_base = None;
    let other = save_from_another_copy(&app, phone_edits);
    let a = item_id(&app, "account.matrix.org");
    app.toggle_favorite(&a);
    assert!(!app.flush_saves());
    assert_eq!(std::fs::read(&app.path).expect("read"), other);
    assert_eq!(app.save_err.as_deref(), Some(crate::save::CHANGED_ON_DISK));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A sync summary waiting for confirmation was computed from the memory before the join: it is dropped and the
/// dialog closed, so confirming cannot write over what came from the disk.
#[test]
fn a_join_drops_the_sync_summary_waiting_for_confirmation() {
    let (mut app, dir) = saved("join-drops-sync");
    app.sync_plan = Some(crate::SyncPlan {
        other_path: dir.join("other.tkeys").display().to_string(),
        merged: app.raw.clone().expect("cofre"),
        summary: crate::merge::MergeSummary::default(),
        version: app.state_version,
    });
    app.sync_open = true;
    save_from_another_copy(&app, phone_edits);
    let a = item_id(&app, "account.matrix.org");
    app.toggle_favorite(&a);
    assert!(app.flush_saves(), "{:?}", app.save_err);
    assert!(app.sync_plan.is_none(), "the stale plan is still there");
    assert!(!app.sync_open);
    assert!(app.err.as_deref().is_some_and(|err| err.contains("start again")), "{:?}", app.err);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A sync or merge summary computed before the vault changed (an edit) is not applied: it would undo the edit.
#[test]
fn a_stale_summary_is_not_applied() {
    let (mut app, dir) = saved("stale-summary");
    let before = app.raw.clone().expect("cofre");
    let other = dir.join("other.tkeys");
    app.sync_plan = Some(crate::SyncPlan {
        other_path: other.display().to_string(),
        merged: before.clone(),
        summary: crate::merge::MergeSummary::default(),
        version: app.state_version,
    });
    app.merge_plan = Some(crate::MergePlan {
        other_path: other.display().to_string(),
        merged: before,
        summary: localkeys_core::merge_other::MergeSummary::default(),
        version: app.state_version,
    });
    let a = item_id(&app, "account.matrix.org");
    app.toggle_favorite(&a);
    app.sync_apply();
    assert!(!other.exists(), "the stale sync was written");
    assert!(app.sync_plan.is_none());
    app.merge_apply();
    assert_eq!(item_by_id(&app, &a)["favorite"], serde_json::Value::Bool(true), "the stale merge undid the edit");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The count of joins in a row starts again with a new edit: an old streak does not block the next save.
#[test]
fn a_new_edit_starts_the_join_count_again() {
    let (mut app, dir) = saved("streak-reset");
    app.disk_merge_streak = crate::DISK_MERGE_LIMIT;
    save_from_another_copy(&app, phone_edits);
    let a = item_id(&app, "account.matrix.org");
    app.toggle_favorite(&a);
    assert!(app.flush_saves(), "{:?}", app.save_err);
    assert!(item_named(&vault_on_disk(&app), "added on the phone").is_some());
    let _ = std::fs::remove_dir_all(&dir);
}

/// A sync already confirmed and waiting in the queue behind a save that finds the file changed on disk: the join
/// drops it before it writes, so neither the other copy nor the vault gets the memory from before the join.
#[test]
fn a_join_drops_a_confirmed_sync_still_in_the_queue() {
    let (app, dir) = saved("join-drops-queued-sync");
    let other = dir.join("other.tkeys");
    std::fs::copy(&app.path, &other).expect("the other copy");
    let other_before = std::fs::read(&other).expect("read");
    let a = item_id(&app, "account.matrix.org");
    let mut harness = harness(app);
    harness.run_steps(2);
    let hold = harness.state().writer.hold_next(1);
    harness.state_mut().toggle_favorite(&a);
    run_until_held(&mut harness);
    {
        let state = harness.state_mut();
        state.sync_plan = Some(crate::SyncPlan {
            other_path: other.display().to_string(),
            merged: state.raw.clone().expect("cofre"),
            summary: crate::merge::MergeSummary::default(),
            version: state.state_version,
        });
        state.sync_open = true;
        state.sync_apply();
        assert!(matches!(state.write_wait, Some(crate::WriteWait::Sync)), "the sync waits in the queue");
    }
    save_from_another_copy(harness.state(), phone_edits);
    hold.release();
    wait_writes_in(&mut harness);
    let state = harness.state();
    assert_eq!(std::fs::read(&other).expect("read"), other_before, "the stale sync wrote the other copy");
    assert!(state.write_wait.is_none());
    assert!(state.sync_plan.is_none() && !state.sync_open);
    let disk = vault_on_disk(state);
    assert!(item_named(&disk, "added on the phone").is_some(), "the disk's change was lost");
    assert_eq!(item_named(&disk, "account.matrix.org").expect("item")["favorite"], serde_json::Value::Bool(true));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Every save of the vault carries the next generation: a higher `rev`, a new `revId` and the `revId` it started
/// from as `parent`.
#[test]
fn every_save_raises_the_generation() {
    let (mut app, dir) = saved("generation");
    let first = vault_on_disk(&app);
    let rev = first["rev"].as_u64().expect("rev");
    let a = item_id(&app, "account.matrix.org");
    app.toggle_favorite(&a);
    assert!(app.flush_saves());
    let second = vault_on_disk(&app);
    assert_eq!(second["rev"].as_u64(), Some(rev + 1));
    assert_ne!(second["revId"], first["revId"], "each write has its own id");
    assert_eq!(second["parent"], first["revId"], "each write names the version it started from");
    assert_eq!(second["parentDigest"], first["digest"], "and the content it started from");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A sync client puts back the file as it was before an item was added here: the next save does not delete
/// that item, and the window says the file on disk was an older copy.
#[test]
fn an_older_copy_put_back_does_not_delete_what_was_added_here() {
    let (mut app, dir) = saved("older-copy-put-back");
    let older = std::fs::read(&app.path).expect("read");
    let mut next = app.raw.clone().expect("cofre");
    crate::vault::add_login(&mut next, crate::vault::LoginForm { name: "added here", username: "", password: "p", totp: "", url: "", notes: "" });
    assert!(app.persist(next));
    assert!(app.flush_saves());
    std::fs::write(&app.path, &older).expect("put the older copy back");
    let a = item_id(&app, "account.matrix.org");
    app.toggle_favorite(&a);
    assert!(app.flush_saves(), "{:?}", app.save_err);
    assert!(item_named(&vault_on_disk(&app), "added here").is_some(), "the older copy deleted the item added here");
    let toast = app.toast.as_ref().map(|(message, _)| message.clone()).unwrap_or_default();
    assert!(toast.contains("older copy"), "{toast}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Locking with a save in flight and another waiting: the one left over goes out after the session is gone, and it
/// still carries the next generation (it does not move `rev` back to what the memory had when the vault opened).
#[test]
fn locking_with_a_save_waiting_does_not_move_the_generation_back() {
    let (app, dir) = saved("lock-generation");
    let key = app.session.as_ref().expect("sessão").key_bytes();
    let path = PathBuf::from(&app.path);
    let rev = vault_on_disk(&app)["rev"].as_u64().expect("rev");
    let a = item_id(&app, "account.matrix.org");
    let b = item_id(&app, "1lib.sk");
    let mut harness = harness(app);
    harness.run_steps(2);
    let hold = harness.state().writer.hold_next(1);
    harness.state_mut().toggle_favorite(&a);
    run_until_held(&mut harness);
    harness.state_mut().toggle_favorite(&b);
    assert!(harness.state().save_busy());
    harness.state_mut().lock();
    hold.release();
    harness.state_mut().flush_saves();
    let disk = abrir_com_chave(&key, &path);
    assert_eq!(disk["rev"].as_u64(), Some(rev + 2), "the leftover write moved the generation back");
    let by_id = |id: &str| disk["items"].as_array().and_then(|items| items.iter().find(|it| it["id"] == id)).cloned().expect("item");
    assert_eq!(by_id(&b)["favorite"], serde_json::Value::Bool(true), "the last edit reached the disk");
    assert_eq!(by_id(&a)["favorite"], serde_json::Value::Bool(true));
    let _ = std::fs::remove_dir_all(&dir);
}
