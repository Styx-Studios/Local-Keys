package com.localkeys.android.autofill

import android.content.Context
import android.os.Build
import android.service.autofill.FillResponse
import android.service.autofill.RegexValidator
import android.service.autofill.SaveInfo
import android.service.autofill.Validator
import android.service.autofill.Validators
import com.localkeys.android.data.autofill.AutofillMatcher
import com.localkeys.android.data.autofill.AutofillSavePlan
import com.localkeys.android.data.autofill.FillPlan
import com.localkeys.android.data.vault.AutofillPrefs
import com.localkeys.android.data.vault.AutofillUsage
import com.localkeys.android.data.vault.Login
import com.localkeys.android.data.vault.Vault
import java.util.regex.Pattern

/**
 * A resposta do autofill com o cofre aberto: a lista de logins do site ou do app e o "Salvar no Local Keys?". Serve
 * ao serviço (cofre já aberto) e à [AutofillUnlockActivity] (logo depois da digital).
 */
internal object AutofillResponses {

    /** Teto de logins conferidos no "Salvar?" (cada um vira uma regra entregue ao sistema). */
    private const val MAX_VALIDATED = 8

    /** Base dos requestCodes dos PendingIntents das entradas da lista (um por entrada). */
    private const val REQUEST_BASE = 100

    /** requestCode da linha "+N mais" (fora da faixa das entradas da lista). */
    private const val REQUEST_MORE = 1000

    fun forVault(
        context: Context,
        vault: Vault,
        fields: AutofillDatasets.Fields,
        packageName: String?,
        webDomain: String?,
    ): FillResponse? {
        // Mesmas regras de casamento para senha e TOTP: só o site ou o app que pediu, nunca outros.
        // Favorito e último usado primeiro; o que passa de MAX_DATASETS vira a linha "+N mais".
        AutofillUsage.prune(context, vault.items.map { it.id })
        val suggestions = AutofillMatcher.suggestionsFor(vault, packageName, webDomain, AutofillUsage.lastUsed(context))
        val response = FillResponse.Builder()
        var count = 0
        suggestions.shown.forEachIndexed { index, item ->
            val plan = FillPlan.of(
                hasLoginField = fields.hasLogin,
                hasOtpField = fields.otpId != null,
                itemHasTotp = AutofillDatasets.hasTotp(item),
                copySetting = AutofillPrefs.copyTotp,
            )
            // Toda entrada passa pela AutofillTotpActivity, que registra o último uso: sem TOTP ([FillPlan.Direct]),
            // só usuário e senha; com TOTP, o código sai fresco e é copiado se o plano manda.
            if (plan == FillPlan.Skip) return@forEachIndexed
            val copyTotp = (plan as? FillPlan.Deferred)?.copyTotp == true
            response.addDataset(AutofillDatasets.deferred(context, item, fields, copyTotp, REQUEST_BASE + index))
            count++
        }
        if (suggestions.hasMore) {
            response.addDataset(AutofillDatasets.more(context, fields, suggestions.hidden, REQUEST_MORE))
            count++
        }
        val save = saveInfo(fields, AutofillSavePlan.savedLogins(vault, packageName, webDomain))
        save?.let { response.setSaveInfo(it) }
        return if (count > 0 || save != null) response.build() else null
    }

    /**
     * "Salvar no Local Keys?": obrigatório o campo de senha, opcional o de usuário. Sem senha na tela, nada. Com o
     * cofre aberto, [saved] são os logins do site que já estão no cofre: o sistema só oferece salvar quando o que foi
     * digitado não é exatamente um deles (Android 10+; antes disso, oferece sempre e o salvar ignora o repetido).
     */
    fun saveInfo(fields: AutofillDatasets.Fields, saved: List<Login>): SaveInfo? {
        val password = fields.passwordId ?: return null
        val builder = SaveInfo.Builder(SaveInfo.SAVE_DATA_TYPE_USERNAME or SaveInfo.SAVE_DATA_TYPE_PASSWORD, arrayOf(password))
        fields.usernameId?.let { builder.setOptionalIds(arrayOf(it)) }
        notAlreadySaved(fields, saved)?.let { builder.setValidator(it) }
        return builder.build()
    }

    private fun notAlreadySaved(fields: AutofillDatasets.Fields, saved: List<Login>): Validator? {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) return null
        val password = fields.passwordId ?: return null
        val logins = saved.distinctBy { it.username to it.password }.take(MAX_VALIDATED)
        if (logins.isEmpty()) return null
        val each: List<Validator> = logins.map { login ->
            val pass = RegexValidator(password, exactly(login.password))
            val user = fields.usernameId?.let { RegexValidator(it, exactly(login.username)) }
            if (user == null) pass else Validators.and(user, pass)
        }
        val anySaved = if (each.size == 1) each.single() else Validators.or(*each.toTypedArray())
        return Validators.not(anySaved)
    }

    private fun exactly(text: String): Pattern = Pattern.compile("^" + Pattern.quote(text) + "$")
}
