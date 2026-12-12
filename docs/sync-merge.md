# Junção de duas cópias do cofre ("Sincronizar com outra cópia")

Regras que o Android (`android/.../data/sync/VaultMerge.kt`) e o desktop seguem para juntar a cópia **atual**
(a aberta) com **outra** cópia do mesmo cofre. O formato do `.tkeys` não muda: nenhuma chave nova, nenhum
tipo novo. Os casos de teste comuns aos dois lados estão em `testdata/sync-merge/`.

## Regras

1. **Itens por `id`.** Itens de tipo desconhecido (`kind` que o app não conhece) entram na mesma regra, pelo JSON.
2. **De um lado só** → fica.
3. **Dos dois lados, iguais** (mesmo JSON, sem ligar para a ordem das chaves) → fica o atual.
4. **Dos dois lados, diferentes** → ganha o item inteiro de maior **tempo efetivo**:
   `max(updatedAt, deletedAt do item, deletedAt de cada anexo)` (ausente ou `null` = 0).
   Mandar item ou anexo para a lixeira grava só o `deletedAt`, sem mexer no `updatedAt` (como o oficial e o
   desktop fazem); por isso o `deletedAt` entra no tempo.
5. **Empate** no tempo efetivo com conteúdo diferente → fica o atual e conta como **conflito**.
6. O item vencedor vai **inteiro**: anexos (com o `dataB64`), passkeys, campos personalizados, histórico de
   senhas e chaves desconhecidas vêm dele. Nada é misturado campo a campo.
7. **Pastas**: união por `id`. Pasta dos dois lados → fica a do atual (nome e chaves). As pastas não têm
   `updatedAt`.
8. **Nível do cofre** (`version` e chaves desconhecidas fora de `folders`/`items`) → os do atual, salvo a geração
   `rev` (abaixo): o resultado fica com a maior das duas (caso `13-geracao-maior`), e ganha `revId`, `parent`,
   `parentDigest` e `digest` novos quando é gravado.
9. **Ordem**: itens do atual na ordem dele (com o vencedor no lugar), depois os que só existiam na outra cópia,
   na ordem dela; idem para pastas. A comparação dos testes é por `id` e não depende da ordem.
10. O resultado é gravado **nas duas cópias**; as duas passam a ser iguais.

**O save do desktop quando o arquivo mudou no disco (junção em três vias).** Quando o arquivo do cofre aberto mudou
desde que esta sessão o leu ou gravou (outra cópia chegou por um cliente de sincronização, ou outra janela gravou), o
save abre a versão do disco com a chave da sessão e a junta com a memória **em três vias** sobre a **base** da sessão
(`crates/core/src/disk_merge.rs`), grava o resultado e guarda a versão encontrada como `.bak`. Vale também para o save
do fechar, do trancar e o que precede a troca da senha mestra.

- **Base:** para cada item e pasta, o `updatedAt`, o tempo efetivo e o SHA-256 do JSON canônico, por `id`
  (`crates/core/src/fingerprint.rs`: chaves em ordem, e membro `null`, `""`, `[]`, `false` ou `0` conta como
  chave ausente, para que um item regravado pelo Android com os padrões dele não pareça mudado). Fica só na memória da
  sessão (não é segredo, não vai para disco) e é refeita ao abrir o cofre e a cada gravação que dá certo (a do save,
  a da sincronização e a da cópia); depois de uma junção, a base passa a ser a versão encontrada no disco.
- **Regras:** apagado de um lado e intocado do outro continua apagado; ausente da base e presente de um lado entra;
  igual à base de um lado e diferente do outro: ganha o lado que mudou (favoritar, restaurar, renomear ou apagar
  pasta, apagar anexo não se perdem), salvo a versão do disco com `updatedAt` menor que a da memória, que vai para
  a regra de tempo como conflito; mudou dos dois lados: a regra de tempo acima (pastas, sem
  tempo: a da memória) e conta como conflito; mudou de um lado e foi apagado do outro: fica o que mudou (conflito).
- **Geração (`rev`, `revId`, `parent`, `parentDigest`, `digest`).** Campos opcionais na raiz do cofre
  (`{"version": 1, "rev": 12, "revId": "9f…", "parent": "41…", "parentDigest": "7a…", "digest": "c0…", "folders": [...], "items": [...]}`;
  `crates/core/src/generation.rs`). Toda gravação do desktop (o save, a sincronização, a cópia; também a que sobra na
  fila ao trancar) grava:
  - `rev` = a maior geração conhecida (a da base, a da última gravação entregue à fila e a do próprio cofre gravado)
    mais um, sem estourar no teto;
  - `revId` = 128 bits aleatórios em hex, novo a cada gravação;
  - `parent` = o `revId` da base da sessão (ausente se a base não tinha);
  - `parentDigest` = o `digest` do conteúdo da base como foi lida (calculado pelo desktop, não o gravado nela; ausente
    se não se sabe, como no retrato que sobra na fila ao trancar depois de uma gravação ainda em curso);
  - `digest` = o SHA-256, em hex minúsculo, das impressões do conteúdo gravado: a de cada item e depois a de cada
    pasta (as impressões normalizadas de `fingerprint.rs`), cada lista em ordem de `id`, precedida de uma etiqueta
    (`i`, `f`) e do tamanho, e cada entrada como o tamanho do `id` (u64 LE), o `id` e os 32 bytes da impressão
    (`disk_merge::Base::content_digest`).

  A sincronização manual fica com a maior `rev` das duas cópias antes disso; a junção com o disco, com a maior vista.
  A troca de senha regrava o arquivo como estava (os campos não mudam).

  **O Android grava os cinco como o desktop**, pelo mesmo código: a ponte (`read_generation` e `stamp_generation` em
  `crates/ffi`, sobre `crates/core/src/generation_json.rs`) roda o `Base::of`, o `stamp` e o `seal_digest` do núcleo
  sobre o JSON que o Android lê e grava. A base dele é a última versão lida ou gravada (`VaultRepository`); toda
  gravação do cofre aberto carimba a raiz, uma por vez (carimbar, gravar e adotar andam sob o lock do `VaultSaver`):
  o save conferido, a sincronização (sempre nas duas cópias, com a mesma geração carimbada uma vez, como o
  `sync_apply` do desktop) e o mover para outro lugar. O cofre novo sai sem os campos, como no desktop. Uma gravação
  que chegou ao disco mas falhou na releitura não é adotada: a base continua a anterior, e a gravação seguinte (o
  "gravar por cima" do conflito) sai com a mesma `rev` e outro `revId`, uma cópia irmã da que ficou no disco. O vetor comum
  `testdata/generation/` (o mesmo cofre como o desktop grava e como o Android grava, com os padrões dele) tem o mesmo
  `digest` nos dois lados (`generation_json.rs` e `VaultGenerationTest.kt`). O Android até a 0.17.7 e versões
  antigas do desktop não escrevem os campos: preservam as chaves da raiz que não conhecem e gravam os cinco como
  leram.
- **Escrita fiel ou regravada.** Ao ler qualquer versão, o desktop compara o `digest` gravado com o do conteúdo: bate,
  é uma escrita fiel (do desktop ou do Android atual); não bate, foi regravada por quem preserva a raiz sem recalcular
  (um Android até a 0.17.7).
- **A cadeia.** Depois de uma junção, a base passa a ser a versão encontrada no disco; a gravação seguinte leva
  `parent` = o `revId` dela e `parentDigest` = o conteúdo dela. Assim, quem leu a versão do disco vê a gravação como
  descendente exata. O `parentDigest` existe porque a regravação do Android guarda o `revId` do original: sem ele, uma
  gravação feita a partir do original X se provaria descendente da regravação A'.
- **Disco que não descende da base.** A decisão só é exata pelos ids e pelo `digest`:

  | o disco, contra a base | resultado |
  |---|---|
  | `parent` = o `revId` da base e `parentDigest` = o conteúdo da base | descende (um desktop partiu dela) |
  | `parent` = o `revId` da base, `parentDigest` outro ou ausente | heurística (partiu de outro conteúdo com o mesmo id: o original de uma regravação) |
  | mesmo `revId`, base fiel, disco regravado | descende (o Android gravou por cima da base) |
  | mesmo `revId`, base regravada, disco fiel | cópia mais velha (o disco é o original de que a base foi regravada) |
  | mesmo `revId`, os dois fiéis | a mesma gravação (mesmo conteúdo; descende, nada a juntar) |
  | mesmo `revId`, os dois regravados, ou sem `digest` | heurística (duas regravações do mesmo original) |
  | `rev` menor | cópia mais velha |
  | mesma `rev`, outro `revId` | cópia mais velha (cópia irmã, gravada à parte do mesmo ancestral) |
  | qualquer outro caso (`rev` maior sem `parent` batendo; campos ausentes) | heurística |

  Quando descende, o que mudou só no disco entra, sem olhar relógio. A heurística: algum item do disco com
  `updatedAt` menor que o mesmo item na base marca cópia mais velha; senão o disco é tratado como descendente, mas uma
  versão do disco editada antes da memória vai para a regra de tempo. Na cópia mais velha a junção usa a regra de
  duas vias inteira acima, menos o que foi apagado aqui depois da base e não foi editado lá desde então (esse continua
  apagado), e o aviso diz que o disco era uma cópia mais velha.
- **Sem base** (nenhuma leitura conhecida nesta sessão): não há junção, a gravação é recusada como antes.
- **Recusa:** a versão do disco que não abre com a chave, que traz outro salt ou outros parâmetros do Argon2 no
  cabeçalho, ou que não é cofre não é juntada; nada é gravado e a janela diz o motivo e a saída. Depois de três
  junções seguidas sem uma gravação dar certo (o arquivo não para de mudar) também; edição nova ou Salvar zera a
  contagem.
- Um resumo de "Sincronizar com outra cópia" ou "Juntar outro cofre" aberto durante a junção é descartado, uma
  sincronização já confirmada que ainda espera na fila de gravação também, e um resumo calculado antes de o cofre
  mudar não é aplicado.

A "Sincronizar com outra cópia" manual continua em duas vias: entre dois arquivos escolhidos pela pessoa não há base.

## Resumo (o que a tela mostra antes de gravar)

Do ponto de vista do cofre atual: `added` (só na outra), `updated` (a outra era mais nova), `trashed` (a outra
mandou para a lixeira), `restored` (a outra tirou da lixeira), `conflicts` (empates), `foldersAdded`; e para a
outra cópia: `toOther` (itens que só existiam aqui ou aqui eram mais novos, inclusive os empates) e
`foldersToOther`. Cada caso de teste traz o seu `summary.json`.

## Limites do formato (não resolvidos sem mudar o formato)

- **Exclusão definitiva não deixa rastro.** Item ou pasta apagado de vez some do arquivo, sem tombstone. Se a
  outra cópia ainda o tem, ele **volta**. Para não voltar: apagar de vez nas duas cópias, ou sincronizar antes.
- **Restaurar da lixeira não grava hora.** Restaurar só zera o `deletedAt`. Contra uma cópia em que o item
  está na lixeira, o restaurado só ganha se foi editado depois (`updatedAt` maior que o `deletedAt` do outro);
  senão o item continua na lixeira.
- **Mudanças sem hora** (favoritar, apagar uma pasta e desvincular os itens, restaurar um anexo, apagar um
  anexo de vez) não mexem em `updatedAt`. Se só uma cópia mudou assim, os tempos empatam e fica o atual
  (conflito). Renomear pasta: fica o nome do atual.
- **Cópia mais velha ou irmã no disco, na junção automática do save.** Fora dos casos provados pelos ids, vale a
  heurística, com os limites dela:
  - Como o Android até a 0.17.7 não escreve os campos, uma edição dele feita sobre uma cópia que o desktop já tinha passado à
    frente (`rev` menor) é lida como cópia mais velha: a junção não aplica exclusões vindas dele (o que ele apagou
    volta), mas as edições com hora entram pela regra de tempo.
  - Dois Androids até a 0.17.7 que gravaram por cima da mesma versão deixam o mesmo `revId` e dois `digest` que não batem: o
    desktop que leu a versão de um deles e encontra a do outro cai na heurística.
  - Uma cópia irmã com `rev` maior cujo `parent` não é a base (gravada à parte e depois regravada) que só não tem
    os itens adicionados aqui, ou só difere por lixeira, favorito e outras mudanças sem hora, não se distingue de uma
    cópia que apagou ou mudou isso de verdade; o mesmo vale para arquivo sem os campos (de antes deles, ou regravado
    por um programa que não preserva a raiz).
  - Em todos os casos vale a cópia de segurança `.bak`, que guarda a versão anterior do arquivo.
- **Item sem `id` (JSON corrompido).** Cópias reais nunca têm um, mas se tiver: o desktop **mantém** o do cofre
  atual (conservador) e o Android o **descarta** do resultado.

## Casos de teste (`testdata/sync-merge/<caso>/`)

`a.json` é o cofre atual e `b.json` a outra cópia, em JSON puro (o conteúdo decifrado do `.tkeys`);
`expected.json` é o resultado e `summary.json` o resumo. A comparação de `expected.json` é pelo conteúdo:
`items` e `folders` por `id`, o resto igual.

## Juntar um cofre DIFERENTE (pedido 027, unidade 7)

Juntar outro `.tkeys` no aberto não é sincronizar: são cofres distintos, não existe "o mais novo", o outro cofre é
**somente leitura** (a sincronização grava nos dois; esta não grava no outro) e o resultado é um cofre novo que só é
gravado depois do resumo confirmado. A regra vive em `crates/core/src/merge_other.rs` (desktop) e na ponte
`merge_other_vault` (Android).

- Item com id só no outro cofre → entra **inteiro**, com o mesmo id (anexos, passkeys, histórico e chaves
  desconhecidas vêm juntos).
- Mesmo id e **conteúdo igual** → nada a fazer ("já estava"). Para toda chave, em qualquer nível, **chave ausente e
  `null` valem o mesmo** — o modelo do Android grava `folderId`/`deletedAt` como `null` onde o desktop omite a chave,
  e a normalização é global (não só nesses dois campos).
- Mesmo id e **conteúdo diferente** → ficam os dois: o que entra ganha um **id novo** (o do aberto não muda). Se o
  conteúdo do outro já existe no aberto sob OUTRO id — a duplicata de uma junção anterior **ou uma edição que ficou
  idêntica a outro item** —, não entra de novo e conta em `content_already_present` ("já estava com outro id"). O
  resumo não distingue os dois casos, e a edição idêntica é descartada.
- Item na lixeira do outro entra como está (na lixeira). `updatedAt` de nada que entra muda (carimbar é do chamador).
- Pastas: mesmo id → a do aberto; id diferente com o **mesmo nome** → une (os itens da pasta do outro repontam para a
  do aberto, e as chaves desconhecidas da pasta do outro que a do aberto não tem entram nela — as do aberto vencem).
  A pasta conta em `folders_merged` quando algum item foi reapontado **ou** alguma chave da pasta do outro entrou.
  Senão a pasta entra inteira (com as chaves que o app não conhece). Pasta órfã de um item é preservada.
- Só `folders` e `items` do outro entram; a raiz (versão, chaves desconhecidas) é a do aberto.
- **Cofre malformado** (sem `items`/`folders` em lista), **item ou pasta que não é objeto** e **item ou pasta sem `id`
  (ou com `id` vazio)**, em qualquer dos dois cofres, recusam a junção inteira — nada é montado com uma entrada
  inválida.
- Resumo antes de confirmar: itens adicionados, colisões (duplicados com id novo), já presentes, já presentes com
  outro id, pastas adicionadas e pastas unidas.

As fixtures dessa regra ficam ao lado das de sincronização, com o prefixo `other-`:
`other-<caso>-{base,other,expected,summary}.json`. O id que a regra gera aparece no esperado como `"<new>"` (o runner
liga ao id real); os dois lados rodam as mesmas fixtures.
