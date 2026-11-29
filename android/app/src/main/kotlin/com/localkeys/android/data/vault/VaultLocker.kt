package com.localkeys.android.data.vault

import java.util.concurrent.CopyOnWriteArraySet

/**
 * O relógio do trancar sozinho: conta desde que o app saiu da frente (nenhuma tela do Local Keys visível, as do
 * autofill incluídas). Lógica pura; o tempo entra por parâmetro (milissegundos de um relógio monotônico).
 */
class AutoLockClock {
    @Volatile
    private var backgroundSince: Long? = null

    fun onForeground() {
        backgroundSince = null
    }

    /** Só a primeira saída conta: sair de novo sem ter voltado não reinicia o prazo. */
    fun onBackground(now: Long) {
        if (backgroundSince == null) backgroundSince = now
    }

    /** Passou de [minutes] fora da frente? Em primeiro plano, nunca. */
    fun expired(now: Long, minutes: Int): Boolean {
        val since = backgroundSince ?: return false
        return now - since >= minutes * MINUTE_MS
    }

    /** Quanto falta para trancar (0 = já); null em primeiro plano. */
    fun remaining(now: Long, minutes: Int): Long? {
        val since = backgroundSince ?: return null
        return (since + minutes * MINUTE_MS - now).coerceAtLeast(0)
    }

    companion object {
        const val MINUTE_MS = 60_000L
    }
}

/** As escolhas de "Trancar sozinho" nas configurações (minutos fora do app; 0 = assim que sai). */
object AutoLockChoices {
    val minutes = listOf(0, 1, 5, 15, 30, 60)
    const val DEFAULT = 5

    /** Valor gravado fora da lista (versão futura, preferência corrompida) cai no padrão. */
    fun sanitize(value: Int?): Int = value?.takeIf { it in minutes } ?: DEFAULT
}

/**
 * Tranca o cofre em todas as telas do processo: o cache do autofill e cada `VaultViewModel` vivo (o do app, o do
 * provedor de credenciais, o do destrancar do autofill). Quem decide a hora é o `KeysApplication` (tela apagada,
 * prazo vencido); quem usa o cofre fora da frente (o autofill) confere o prazo antes com [lockIfExpired].
 */
object VaultLocker {
    private val listeners = CopyOnWriteArraySet<() -> Unit>()

    val clock = AutoLockClock()

    @Volatile
    var minutes: Int = AutoLockChoices.DEFAULT

    fun register(listener: () -> Unit) {
        listeners += listener
    }

    fun unregister(listener: () -> Unit) {
        listeners -= listener
    }

    fun lockNow() {
        VaultAutofillCache.clear()
        listeners.forEach { it() }
    }

    /** Tranca se o prazo venceu (o aviso do `Handler` atrasa com o aparelho dormindo). True = trancou. */
    fun lockIfExpired(now: Long = monotonicNow()): Boolean {
        if (!clock.expired(now, minutes)) return false
        lockNow()
        return true
    }

    fun monotonicNow(): Long = System.nanoTime() / 1_000_000
}
