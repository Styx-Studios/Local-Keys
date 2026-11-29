package com.localkeys.android.data.autofill

import com.localkeys.android.data.vault.Item
import com.localkeys.android.data.vault.ItemKind
import com.localkeys.android.data.vault.Login
import com.localkeys.android.data.vault.PasswordHistoryEntry
import com.localkeys.android.data.vault.Vault

/** O que um "Salvar no Local Keys?" do autofill faz com o cofre. */
sealed interface SavePlan {
    /** O login exato (site ou app + usuário + senha) já está no cofre: nada a gravar. */
    data object AlreadySaved : SavePlan

    /** O mesmo usuário no mesmo site, com senha nova: a senha do item muda (a anterior vai para o histórico). */
    data class UpdatePassword(val itemId: String) : SavePlan

    /** Login que o cofre não tem: item novo. */
    data object New : SavePlan
}

/**
 * Decide e aplica o salvar do autofill. Lógica pura (testada na JVM): o `VaultViewModel` grava o cofre que sai daqui.
 * Os itens do site/app vêm do [AutofillMatcher] (as mesmas regras de casamento do preencher).
 */
object AutofillSavePlan {

    /** Mesmo teto do histórico de senhas do desktop e do `VaultRepository.updateItem`. */
    private const val HISTORY_CAP = 20

    fun decide(vault: Vault, packageName: String?, webDomain: String?, username: String, password: String): SavePlan {
        val sameSite = AutofillMatcher.allFor(vault, packageName, webDomain)
        if (sameSite.any { it.login!!.username == username && it.login.password == password }) return SavePlan.AlreadySaved
        val sameUser = sameSite.firstOrNull { it.login!!.username == username }
        return if (sameUser != null) SavePlan.UpdatePassword(sameUser.id) else SavePlan.New
    }

    /**
     * O cofre depois do salvar, ou null quando não há nada a gravar. [newItem] monta o item novo (id, nome e datas
     * ficam com quem chama).
     */
    fun apply(vault: Vault, plan: SavePlan, password: String, now: Long, newItem: () -> Item): Vault? = when (plan) {
        SavePlan.AlreadySaved -> null
        SavePlan.New -> vault.copy(items = vault.items + newItem())
        is SavePlan.UpdatePassword -> vault.copy(
            items = vault.items.map { item ->
                val login = item.login
                if (item.id != plan.itemId || login == null) {
                    item
                } else {
                    val history = if (login.password.isNotEmpty()) {
                        (listOf(PasswordHistoryEntry(login.password, now)) + item.passwordHistory.orEmpty()).take(HISTORY_CAP)
                    } else {
                        item.passwordHistory
                    }
                    item.copy(login = login.copy(password = password), passwordHistory = history, updatedAt = now)
                }
            },
        )
    }

    /** Os pares usuário/senha do site que já estão salvos (o "Salvar?" não aparece para eles). */
    fun savedLogins(vault: Vault, packageName: String?, webDomain: String?): List<Login> =
        AutofillMatcher.allFor(vault, packageName, webDomain)
            .mapNotNull { it.login }
            .filter { it.password.isNotEmpty() }

    /** O item novo de um login vindo do autofill (o nome é o site, senão o usuário, senão [fallbackName]). */
    fun newLoginItem(id: String, username: String, password: String, uris: List<String>, now: Long, fallbackName: String): Item {
        val domain = uris.firstNotNullOfOrNull { AutofillMatcher.normalizeDomain(it).takeIf(String::isNotBlank) }
        return Item(
            id = id,
            kind = ItemKind.LOGIN,
            name = domain ?: username.takeIf { it.isNotBlank() } ?: fallbackName,
            favorite = false,
            folderId = null,
            notes = "",
            createdAt = now,
            updatedAt = now,
            deletedAt = null,
            login = Login(username = username, password = password, uris = uris, totp = ""),
            card = null,
            identity = null,
            passwordHistory = null,
            customFields = null,
            attachments = null,
        )
    }
}
