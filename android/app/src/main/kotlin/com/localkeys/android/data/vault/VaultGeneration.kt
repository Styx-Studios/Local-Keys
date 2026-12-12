package com.localkeys.android.data.vault

import com.localkeys.android.ffi.VaultGeneration
import java.math.BigInteger

/**
 * A geração do cofre na raiz do arquivo (`rev`, `revId`, `parent`, `parentDigest`, `digest`; `docs/sync-merge.md` na
 * raiz do repositório). O cálculo é do núcleo, pela ponte ([com.localkeys.android.data.crypto.stampGeneration]); aqui
 * só se lê a `rev` e se escrevem os campos na raiz guardada em [Vault.extra].
 */

/** As chaves da geração na raiz, na ordem em que o desktop as copia (`generation::copy_fields`). */
private val GENERATION_KEYS = listOf("rev", "revId", "parent", "parentDigest", "digest")

/**
 * A `rev` da raiz, lida como o desktop lê (`Value::as_u64`): um inteiro não negativo; qualquer outra coisa (ausente,
 * negativo, com casa decimal, texto) é "sem rev".
 */
val Vault.rev: ULong? get() = revOf(extra.base().opt("rev"))

internal fun revOf(value: Any?): ULong? = when (value) {
    is Int -> value.takeIf { it >= 0 }?.toULong()
    is Long -> value.takeIf { it >= 0 }?.toULong()
    is BigInteger -> value.takeIf { it.signum() >= 0 && it.bitLength() <= 64 }?.toString()?.toULong()
    else -> null
}

/**
 * O cofre com a geração [generation] na raiz: cada um dos cinco campos é gravado, ou tirado quando ausente (o
 * `generation::stamp` do desktop tira `parent` e `parentDigest` sem base). Itens e pastas não mudam, então o `digest`
 * calculado sobre o cofre antes de carimbar é o do que vai para o arquivo.
 */
fun Vault.withGeneration(generation: VaultGeneration): Vault {
    val root = extra.base()
    val values = listOf(generation.rev, generation.revId, generation.parent, generation.parentDigest, generation.digest)
    GENERATION_KEYS.zip(values).forEach { (key, value) ->
        when (value) {
            null -> root.remove(key)
            is ULong -> root.put(key, revJson(value))
            else -> root.put(key, value)
        }
    }
    return copy(extra = if (root.length() == 0) Extra.NONE else Extra(root.toString()))
}

/**
 * O cofre com `rev` = a maior entre a dele e [other] (a sincronização manual nunca volta o contador; o
 * `generation::keep_highest` do desktop). Sem nenhuma das duas, nada muda.
 */
fun Vault.keepingHighestRev(other: ULong?): Vault {
    val highest = listOfNotNull(rev, other).maxOrNull() ?: return this
    if (highest == rev) return this
    val root = extra.base().put("rev", revJson(highest))
    return copy(extra = Extra(root.toString()))
}

/**
 * A `rev` como número JSON: `Long` enquanto cabe; acima disso (até o teto de 64 bits sem sinal), inteiro grande.
 * Limite conhecido: o `org.json` do Android relê um inteiro acima de 2^63 - 1 como `Double`, então, na memória, uma
 * `rev` dessas vira "sem rev" ([revOf]): a sincronização manual não a conta. O carimbo não perde nada (a base é lida
 * pelo núcleo, do texto do arquivo, e a `rev` gravada é a do núcleo). Só acontece perto do teto, que nenhuma sequência
 * real de gravações alcança.
 */
private fun revJson(rev: ULong): Any = if (rev <= Long.MAX_VALUE.toULong()) rev.toLong() else BigInteger(rev.toString())

