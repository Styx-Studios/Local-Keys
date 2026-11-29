package com.localkeys.android

import android.app.Activity
import android.app.Application
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import androidx.core.content.ContextCompat
import com.localkeys.android.data.store.SettingsStore
import com.localkeys.android.data.vault.VaultLocker
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.launch

/**
 * Trancar sozinho: o cofre destrancado fica aberto enquanto há uma tela do Local Keys na frente e, depois que a
 * última sai, pelos minutos escolhidos nas configurações (o autofill em outro app continua preenchendo nesse
 * intervalo sem pedir a digital de novo). Apagar a tela tranca na hora.
 */
class KeysApplication : Application() {

    private val handler = Handler(Looper.getMainLooper())
    private val lockWhenDue = Runnable { VaultLocker.lockIfExpired() }
    private var started = 0

    override fun onCreate() {
        super.onCreate()
        CoroutineScope(SupervisorJob() + Dispatchers.Main).launch {
            SettingsStore(this@KeysApplication).autoLockMinutes.collect { minutes ->
                VaultLocker.minutes = minutes
                schedule()
            }
        }
        ContextCompat.registerReceiver(
            this,
            object : BroadcastReceiver() {
                override fun onReceive(context: Context, intent: Intent) {
                    if (intent.action == Intent.ACTION_SCREEN_OFF) VaultLocker.lockNow()
                }
            },
            IntentFilter(Intent.ACTION_SCREEN_OFF),
            ContextCompat.RECEIVER_NOT_EXPORTED,
        )
        registerActivityLifecycleCallbacks(object : ActivityLifecycleCallbacks {
            override fun onActivityStarted(activity: Activity) {
                if (started++ == 0) {
                    // Voltou depois do prazo (o aviso atrasa com o aparelho dormindo): tranca antes de mostrar.
                    VaultLocker.lockIfExpired()
                    VaultLocker.clock.onForeground()
                    handler.removeCallbacks(lockWhenDue)
                }
            }

            override fun onActivityStopped(activity: Activity) {
                if (--started == 0) {
                    VaultLocker.clock.onBackground(VaultLocker.monotonicNow())
                    schedule()
                }
            }

            override fun onActivityCreated(activity: Activity, savedInstanceState: Bundle?) = Unit
            override fun onActivityResumed(activity: Activity) = Unit
            override fun onActivityPaused(activity: Activity) = Unit
            override fun onActivitySaveInstanceState(activity: Activity, outState: Bundle) = Unit
            override fun onActivityDestroyed(activity: Activity) = Unit
        })
    }

    /** Agenda o trancar para quando o prazo vencer (só fora da frente). */
    private fun schedule() {
        handler.removeCallbacks(lockWhenDue)
        val remaining = VaultLocker.clock.remaining(VaultLocker.monotonicNow(), VaultLocker.minutes) ?: return
        handler.postDelayed(lockWhenDue, remaining)
    }
}
