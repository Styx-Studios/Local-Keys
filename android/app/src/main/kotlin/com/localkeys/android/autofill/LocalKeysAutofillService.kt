package com.localkeys.android.autofill

import android.app.assist.AssistStructure
import android.os.CancellationSignal
import android.service.autofill.AutofillService
import android.service.autofill.FillCallback
import android.service.autofill.FillRequest
import android.service.autofill.FillResponse
import android.service.autofill.SaveCallback
import android.service.autofill.SaveRequest
import android.view.autofill.AutofillId
import android.text.InputType
import android.view.View
import android.widget.RemoteViews
import com.localkeys.android.R
import com.localkeys.android.data.autofill.FieldClassifier
import com.localkeys.android.data.autofill.FieldKind
import com.localkeys.android.data.autofill.FieldSignals
import com.localkeys.android.data.vault.AutofillSaveBridge
import com.localkeys.android.data.vault.VaultAutofillCache
import com.localkeys.android.data.vault.VaultLocker

/**
 * Autofill nativo do Android (API do SO, zero Play Services) para login, senha e o código TOTP (campo de
 * código de uso único: o código atual do login casado; ver [FieldClassifier] e [FillPlan]). Escolher qualquer
 * entrada passa pela [AutofillTotpActivity], que registra o último uso, monta o código TOTP na hora (quando o
 * login tem) e, se ligado, o copia.
 * Roda no processo do app: enquanto o cofre está destrancado (até o prazo do trancar sozinho, [VaultLocker]) o
 * [VaultAutofillCache] tem o vault em memória e a entrada escolhida é preenchida sem pedir nada; trancado, a lista
 * oferece "Desbloquear o Local Keys", que pede só a digital por cima do app ([AutofillUnlockActivity]).
 *
 * O "Salvar no Local Keys?" grava login novo, atualiza a senha do mesmo usuário no mesmo site e não aparece para o
 * login exato que já está no cofre ([AutofillResponses.saveInfo], [com.localkeys.android.data.autofill.AutofillSavePlan]).
 */
class LocalKeysAutofillService : AutofillService() {

    override fun onFillRequest(
        request: FillRequest,
        cancellationSignal: CancellationSignal,
        callback: FillCallback,
    ) {
        val structure = request.fillContexts.lastOrNull()?.structure
            ?: return callback.onSuccess(null)

        val auth = findAuthFields(structure)
        val fields = AutofillDatasets.Fields(auth.usernameId, auth.passwordId, auth.otpId)
        if (fields.isEmpty) {
            callback.onSuccess(null)
            return
        }
        val webDomain = webDomainOf(structure)
        val packageName = structure.activityComponent?.packageName

        // O prazo do trancar sozinho pode ter vencido com o aviso atrasado (aparelho dormindo).
        VaultLocker.lockIfExpired()
        val vault = VaultAutofillCache.unlocked
        // Trancado: a lista mostra "Desbloquear o Local Keys", que pede só a digital por cima deste app. A tela com
        // senha ainda oferece "Salvar no Local Keys?" depois do envio (o salvar destranca na hora).
        callback.onSuccess(
            if (vault == null) {
                unlockResponse(fields, packageName, webDomain)
            } else {
                AutofillResponses.forVault(this, vault, fields, packageName, webDomain)
            },
        )
    }

    override fun onSaveRequest(request: SaveRequest, callback: SaveCallback) {
        val structure = request.fillContexts.lastOrNull()?.structure
        val auth = structure?.let { findAuthFields(it) }
        val username = auth?.usernameValue
        val password = auth?.passwordValue

        if (structure == null || auth == null || password == null) {
            callback.onSuccess()
            return
        }
        // Só grava quando há senha preenchida; sem usuário ainda dá pra salvar
        // (campo de usuário vazio é legítimo em alguns cadastros).
        // Página no navegador: o site (não o pacote do navegador, que casaria com qualquer página). App: o pacote.
        val webDomain = webDomainOf(structure)
        val uris = webDomain?.let { listOf("https://$it") }
            ?: listOfNotNull(structure.activityComponent?.packageName)
        val request = AutofillSaveBridge.LoginSaveRequest(
            username = username ?: "",
            password = password,
            uris = uris,
            packageName = structure.activityComponent?.packageName,
            webDomain = webDomain,
        )
        if (AutofillSaveBridge.save(request)) {
            callback.onSuccess()
        } else {
            // Cofre trancado: o sistema abre a digital por cima do app e o login é gravado logo depois.
            callback.onSuccess(AutofillUnlockActivity.saveIntent(this, request).intentSender)
        }
    }

    /**
     * Cofre trancado: o picker mostra "Desbloquear o Local Keys" e, ao tocar, a [AutofillUnlockActivity] pede a
     * digital por cima deste app e devolve a lista já destrancada.
     */
    private fun unlockResponse(fields: AutofillDatasets.Fields, packageName: String?, webDomain: String?): FillResponse {
        val ids = listOfNotNull(fields.usernameId, fields.passwordId, fields.otpId).toTypedArray()
        val sender = AutofillUnlockActivity.fillIntent(this, fields, packageName, webDomain).intentSender
        val view = RemoteViews(this.packageName, R.layout.autofill_unlock)
        return FillResponse.Builder()
            .setAuthentication(ids, sender, view)
            .apply { AutofillResponses.saveInfo(fields, emptyList())?.let { setSaveInfo(it) } }
            .build()
    }

    /**
     * O site da página (navegador): o primeiro `webDomain` da árvore. No Chrome ele fica no nó da página, não na
     * raiz da janela. Null = app nativo (casa pelo pacote).
     */
    private fun webDomainOf(structure: AssistStructure): String? {
        fun find(node: AssistStructure.ViewNode): String? {
            node.webDomain?.takeIf { it.isNotBlank() }?.let { return it }
            for (i in 0 until node.childCount) find(node.getChildAt(i))?.let { return it }
            return null
        }
        for (w in 0 until structure.windowNodeCount) find(structure.getWindowNodeAt(w).rootViewNode)?.let { return it }
        return null
    }

    /** Campos encontrados (ids para o fill + valores p/ o save). */
    private class AuthFields(
        val usernameId: AutofillId?,
        val passwordId: AutofillId?,
        val otpId: AutofillId?,
        val usernameValue: String?,
        val passwordValue: String?,
    )

    /** Procura os campos de usuário, senha e código de uso único na árvore da tela assistida. */
    private fun findAuthFields(structure: AssistStructure): AuthFields {
        var usernameId: AutofillId? = null
        var passwordId: AutofillId? = null
        var otpId: AutofillId? = null
        var usernameValue: String? = null
        var passwordValue: String? = null

        fun textOf(node: AssistStructure.ViewNode): String? {
            val value = node.autofillValue
            return if (value?.isText == true) value.textValue.toString() else null
        }

        // Último campo de texto comum antes da senha: o usuário, quando o app não diz qual é (o caso comum).
        var lastText: AssistStructure.ViewNode? = null
        // Os campos de texto editáveis e visíveis da tela (até 2: só interessa saber se há um só).
        val inputs = mutableListOf<AssistStructure.ViewNode>()

        fun visit(node: AssistStructure.ViewNode) {
            if (usernameId != null && passwordId != null && otpId != null) return
            val id = node.autofillId
            if (id != null) {
                when (FieldClassifier.classify(signalsOf(node))) {
                    FieldKind.PASSWORD -> if (passwordId == null) {
                        passwordId = id
                        passwordValue = textOf(node)
                        val guess = lastText
                        if (usernameId == null && guess != null) {
                            usernameId = guess.autofillId
                            usernameValue = textOf(guess)
                        }
                    }
                    FieldKind.USERNAME -> if (usernameId == null) {
                        usernameId = id
                        usernameValue = textOf(node)
                    }
                    FieldKind.OTP -> if (otpId == null) otpId = id
                    FieldKind.NONE -> if (passwordId == null && isPlainTextInput(node)) lastText = node
                }
                if (inputs.size < 2 && isEditableText(node)) inputs += node
            }
            for (i in 0 until node.childCount) visit(node.getChildAt(i))
        }

        for (w in 0 until structure.windowNodeCount) {
            visit(structure.getWindowNodeAt(w).rootViewNode)
        }
        // Tela de código sem dica nenhuma (o "digite o código do autenticador" de muitos apps): um campo só, com cara
        // de código. Só vira sugestão se o app/site tiver login com TOTP (FillPlan.Skip para os outros).
        if (usernameId == null && passwordId == null && otpId == null && inputs.size == 1 && looksLikeCode(inputs[0])) {
            otpId = inputs[0].autofillId
        }
        return AuthFields(usernameId, passwordId, otpId, usernameValue, passwordValue)
    }

    /**
     * As pistas de um campo para o [FieldClassifier]. As palavras (id, dica, atributos HTML) só contam em campo
     * de texto editável: um rótulo "Digite o código" ao lado não é campo.
     */
    private fun signalsOf(node: AssistStructure.ViewNode): FieldSignals {
        val html = node.htmlInfo
        val attrs = html?.attributes.orEmpty().associate { (it.first ?: "").lowercase() to (it.second ?: "") }
        val editable = node.autofillType == View.AUTOFILL_TYPE_TEXT &&
            (html == null || html.tag.equals("input", ignoreCase = true)) &&
            attrs["type"]?.lowercase() !in setOf("hidden", "submit", "button", "checkbox", "radio")
        val texts = if (editable) {
            listOfNotNull(
                node.idEntry,
                node.hint,
                node.contentDescription?.toString(),
                attrs["name"],
                attrs["id"],
                attrs["placeholder"],
                attrs["aria-label"],
                attrs["label"],
            )
        } else {
            emptyList()
        }
        return FieldSignals(
            autofillHints = node.autofillHints.orEmpty().toList(),
            htmlAutocomplete = attrs["autocomplete"] ?: (if (attrs["type"].equals("email", ignoreCase = true)) "email" else null),
            texts = texts,
            isPasswordInput = editable && (isPasswordType(node.inputType) || attrs["type"].equals("password", ignoreCase = true)),
        )
    }

    /** Campo de texto editável e visível (qualquer tipo de teclado). */
    private fun isEditableText(node: AssistStructure.ViewNode): Boolean {
        if (node.autofillType != View.AUTOFILL_TYPE_TEXT || node.visibility != View.VISIBLE || node.autofillId == null) return false
        val html = node.htmlInfo ?: return node.inputType != 0 || node.className?.contains("EditText") == true
        if (!html.tag.equals("input", ignoreCase = true)) return false
        val type = html.attributes.orEmpty().firstOrNull { it.first.equals("type", ignoreCase = true) }?.second?.lowercase()
        return type == null || type in setOf("text", "number", "tel", "password")
    }

    /** O campo único da tela tem cara de código ([FieldClassifier.isCodeShaped])? */
    private fun looksLikeCode(node: AssistStructure.ViewNode): Boolean {
        val attrs = node.htmlInfo?.attributes.orEmpty().associate { (it.first ?: "").lowercase() to (it.second ?: "").lowercase() }
        val numeric = (node.inputType and InputType.TYPE_MASK_CLASS) == InputType.TYPE_CLASS_NUMBER ||
            attrs["inputmode"] == "numeric" || attrs["type"] == "number"
        val maxLength = node.maxTextLength.takeIf { it > 0 } ?: attrs["maxlength"]?.toIntOrNull()
        return FieldClassifier.isCodeShaped(numeric, maxLength)
    }

    /** Campo de texto editável e visível, de uma linha (candidato a usuário). */
    private fun isPlainTextInput(node: AssistStructure.ViewNode): Boolean {
        if (node.autofillType != View.AUTOFILL_TYPE_TEXT || node.visibility != View.VISIBLE) return false
        val html = node.htmlInfo
        if (html != null) {
            if (!html.tag.equals("input", ignoreCase = true)) return false
            val type = html.attributes.orEmpty().firstOrNull { it.first.equals("type", ignoreCase = true) }?.second?.lowercase()
            return type == null || type in setOf("text", "email", "tel")
        }
        val cls = node.inputType and InputType.TYPE_MASK_CLASS
        return cls == InputType.TYPE_CLASS_TEXT || cls == InputType.TYPE_CLASS_PHONE || (node.inputType == 0 && node.className?.contains("EditText") == true)
    }

    /** inputType de texto com variação de senha (o "numberPassword" de PIN não conta). */
    private fun isPasswordType(inputType: Int): Boolean {
        if (inputType and InputType.TYPE_MASK_CLASS != InputType.TYPE_CLASS_TEXT) return false
        val variation = inputType and InputType.TYPE_MASK_VARIATION
        return variation == InputType.TYPE_TEXT_VARIATION_PASSWORD ||
            variation == InputType.TYPE_TEXT_VARIATION_WEB_PASSWORD ||
            variation == InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD
    }
}
