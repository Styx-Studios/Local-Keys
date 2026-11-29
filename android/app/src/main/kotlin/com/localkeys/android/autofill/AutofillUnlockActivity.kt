package com.localkeys.android.autofill

import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.os.Build
import android.os.Bundle
import android.view.autofill.AutofillId
import android.view.autofill.AutofillManager
import android.widget.Toast
import androidx.activity.compose.setContent
import androidx.activity.viewModels
import androidx.appcompat.app.AppCompatActivity
import androidx.biometric.BiometricPrompt
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.core.content.ContextCompat
import androidx.lifecycle.lifecycleScope
import com.localkeys.android.MainActivity
import com.localkeys.android.R
import com.localkeys.android.data.autofill.SavePlan
import com.localkeys.android.data.store.SettingsStore
import com.localkeys.android.data.vault.AutofillSaveBridge
import com.localkeys.android.data.vault.Vault
import com.localkeys.android.data.vault.VaultAutofillCache
import com.localkeys.android.data.vault.VaultLocker
import com.localkeys.android.ui.UnlockScreen
import com.localkeys.android.ui.VaultViewModel
import com.localkeys.android.ui.theme.LocalKeysAppTheme
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch

/**
 * Destrancar o cofre por cima do app que pediu o preenchimento, sem abrir o Local Keys: a tela é transparente e só a
 * digital (ou o rosto) aparece. Cancelar fecha sem preencher; "Usar a senha-mestra", a falta de biometria ou um erro
 * dela mostram a tela de senha aqui mesmo.
 *
 * Dois usos:
 *  - **preencher** ([fillIntent]): o sistema abre esta tela quando o cofre está trancado e o usuário toca em
 *    "Desbloquear o Local Keys" na lista; destrancado, devolve a lista de logins do site ou do app;
 *  - **salvar** ([saveIntent]): o "Salvar no Local Keys?" com o cofre trancado; destrancado, grava o login (que o
 *    serviço guardou em memória no [PendingAutofillSave], nunca no Intent).
 *
 * Depois de destrancar aqui, o cofre fica aberto para o autofill pelo prazo do trancar sozinho, como se tivesse sido
 * aberto no app.
 */
class AutofillUnlockActivity : AppCompatActivity() {

    private val viewModel: VaultViewModel by viewModels()

    /** A tela de senha (a digital foi recusada, não existe ou deu erro). */
    private var usePassword by mutableStateOf(false)
    private var prompted = false
    private var delivered = false

    private val saving: Boolean get() = intent.getBooleanExtra(EXTRA_SAVE, false)

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        VaultLocker.lockIfExpired()
        // Preencher com o cofre já aberto (destrancado no app ou aqui há pouco): nada a pedir.
        if (!saving) VaultAutofillCache.unlocked?.let { vault ->
            deliver(vault)
            return
        }
        lifecycleScope.launch {
            // Nenhum cofre escolhido ainda: só o app sabe abrir ou criar um.
            if (SettingsStore(this@AutofillUnlockActivity).vaultUri.first() == null) openApp()
        }
        setContent {
            val state by viewModel.state.collectAsState()
            LocalKeysAppTheme(this, state.themeMode) {
                val vault = state.vault
                LaunchedEffect(vault) { if (vault != null) deliver(vault) }
                val loaded = state.vaultUri != null && state.loadedUri == state.vaultUri
                LaunchedEffect(loaded, state.biometricAvailable) {
                    if (!loaded || prompted || usePassword) return@LaunchedEffect
                    if (state.biometricAvailable) {
                        prompted = true
                        promptBiometric()
                    } else {
                        usePassword = true
                    }
                }
                // A digital passou mas a chave não abriu o cofre (senha trocada no desktop, dedo novo cadastrado).
                LaunchedEffect(state.error) { if (state.error != null && prompted) usePassword = true }
                if (usePassword && vault == null) {
                    UnlockScreen(
                        state = state,
                        onPickVault = ::openApp,
                        onCreateVault = ::openApp,
                        onUnlock = viewModel::unlock,
                        onBiometricUnlock = ::promptBiometric,
                        onErrorShown = viewModel::clearError,
                        autoBiometric = false,
                    )
                }
            }
        }
    }

    private fun promptBiometric() {
        val cipher = viewModel.biometricDecryptCipher()
        if (cipher == null) {
            usePassword = true
            return
        }
        val info = BiometricPrompt.PromptInfo.Builder()
            .setTitle(getString(R.string.autofill_unlock_title))
            .setSubtitle(getString(R.string.biometric_prompt_subtitle))
            .setNegativeButtonText(getString(R.string.autofill_unlock_use_password))
            .build()
        BiometricPrompt(
            this,
            ContextCompat.getMainExecutor(this),
            object : BiometricPrompt.AuthenticationCallback() {
                override fun onAuthenticationSucceeded(result: BiometricPrompt.AuthenticationResult) {
                    viewModel.unlockWithBiometricCipher(cipher)
                }

                override fun onAuthenticationError(errorCode: Int, errString: CharSequence) {
                    when (errorCode) {
                        // Voltar ou tocar fora: o usuário desistiu, nada é preenchido.
                        BiometricPrompt.ERROR_USER_CANCELED, BiometricPrompt.ERROR_CANCELED -> cancel()
                        // "Usar a senha-mestra", sensor bloqueado por tentativas, sem digital cadastrada…
                        else -> usePassword = true
                    }
                }
            },
        ).authenticate(info, BiometricPrompt.CryptoObject(cipher))
    }

    private fun deliver(vault: Vault) {
        if (delivered) return
        delivered = true
        if (saving) save() else fill(vault)
    }

    private fun fill(vault: Vault) {
        val fields = AutofillDatasets.Fields(
            usernameId = autofillId(EXTRA_USERNAME_ID),
            passwordId = autofillId(EXTRA_PASSWORD_ID),
            otpId = autofillId(EXTRA_OTP_ID),
        )
        val response = AutofillResponses.forVault(
            this,
            vault,
            fields,
            intent.getStringExtra(EXTRA_PACKAGE),
            intent.getStringExtra(EXTRA_DOMAIN),
        )
        if (response == null) {
            Toast.makeText(applicationContext, R.string.autofill_unlock_nothing, Toast.LENGTH_SHORT).show()
            setResult(RESULT_CANCELED)
        } else {
            setResult(RESULT_OK, Intent().putExtra(AutofillManager.EXTRA_AUTHENTICATION_RESULT, response))
        }
        finish()
    }

    private fun save() {
        val request = PendingAutofillSave.take(intent.getLongExtra(EXTRA_TOKEN, -1))
        if (request == null) {
            finish()
            return
        }
        // Espera a gravação terminar antes de fechar: fechar cancela o ViewModel desta tela, e com ele a gravação.
        lifecycleScope.launch {
            val text = when (viewModel.saveAutofillLogin(request)) {
                SavePlan.New -> R.string.autofill_saved
                is SavePlan.UpdatePassword -> R.string.autofill_saved_updated
                SavePlan.AlreadySaved -> R.string.autofill_saved_already
                null -> R.string.autofill_save_failed
            }
            Toast.makeText(applicationContext, text, Toast.LENGTH_SHORT).show()
            finish()
        }
    }

    private fun cancel() {
        setResult(RESULT_CANCELED)
        finish()
    }

    private fun openApp() {
        startActivity(Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
        cancel()
    }

    private fun autofillId(key: String): AutofillId? =
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            intent.getParcelableExtra(key, AutofillId::class.java)
        } else {
            @Suppress("DEPRECATION")
            intent.getParcelableExtra(key)
        }

    companion object {
        private const val EXTRA_SAVE = "save"
        private const val EXTRA_TOKEN = "token"
        private const val EXTRA_USERNAME_ID = "username_id"
        private const val EXTRA_PASSWORD_ID = "password_id"
        private const val EXTRA_OTP_ID = "otp_id"
        private const val EXTRA_PACKAGE = "package"
        private const val EXTRA_DOMAIN = "domain"

        /** requestCodes fora da faixa das entradas da lista (100+) e da linha "+N mais" (1000). */
        private const val REQUEST_FILL = 2000
        private const val REQUEST_SAVE = 2001

        /** O "Desbloquear o Local Keys" da lista: só ids de campos e o site/app (nada de segredo no Intent). */
        internal fun fillIntent(context: Context, fields: AutofillDatasets.Fields, packageName: String?, webDomain: String?): PendingIntent {
            val intent = Intent(context, AutofillUnlockActivity::class.java)
                .putExtra(EXTRA_PACKAGE, packageName)
                .putExtra(EXTRA_DOMAIN, webDomain)
            fields.usernameId?.let { intent.putExtra(EXTRA_USERNAME_ID, it) }
            fields.passwordId?.let { intent.putExtra(EXTRA_PASSWORD_ID, it) }
            fields.otpId?.let { intent.putExtra(EXTRA_OTP_ID, it) }
            return PendingIntent.getActivity(
                context,
                REQUEST_FILL,
                intent,
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
            )
        }

        /** O salvar com o cofre trancado: o login fica em [PendingAutofillSave]; o Intent leva só o número dele. */
        internal fun saveIntent(context: Context, request: AutofillSaveBridge.LoginSaveRequest): PendingIntent {
            val intent = Intent(context, AutofillUnlockActivity::class.java)
                .putExtra(EXTRA_SAVE, true)
                .putExtra(EXTRA_TOKEN, PendingAutofillSave.put(request))
            return PendingIntent.getActivity(
                context,
                REQUEST_SAVE,
                intent,
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
            )
        }
    }
}

/**
 * O login de um "Salvar?" com o cofre trancado, guardado em memória do processo até a [AutofillUnlockActivity]
 * destrancar (só um por vez: um salvar novo substitui o anterior, que o usuário não chegou a confirmar).
 */
internal object PendingAutofillSave {
    private var token = 0L
    private var pending: AutofillSaveBridge.LoginSaveRequest? = null

    @Synchronized
    fun put(request: AutofillSaveBridge.LoginSaveRequest): Long {
        token++
        pending = request
        return token
    }

    /** O login guardado com este [id], uma vez só. */
    @Synchronized
    fun take(id: Long): AutofillSaveBridge.LoginSaveRequest? {
        if (id != token) return null
        return pending.also { pending = null }
    }
}
