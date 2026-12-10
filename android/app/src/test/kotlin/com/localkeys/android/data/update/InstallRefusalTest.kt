package com.localkeys.android.data.update

import android.content.pm.PackageInstaller
import org.junit.Assert.assertEquals
import org.junit.Test

class InstallRefusalTest {

    @Test
    fun cada_status_de_falha_vira_o_seu_motivo() {
        assertEquals(InstallRefusal.BLOCKED, InstallStatus.refusal(2))
        assertEquals(InstallRefusal.INVALID, InstallStatus.refusal(4))
        assertEquals(InstallRefusal.CONFLICT, InstallStatus.refusal(5))
        assertEquals(InstallRefusal.STORAGE, InstallStatus.refusal(6))
        assertEquals(InstallRefusal.INCOMPATIBLE, InstallStatus.refusal(7))
        assertEquals(InstallRefusal.TIMEOUT, InstallStatus.refusal(8))
    }

    @Test
    fun falha_generica_e_status_desconhecido_sao_outro() {
        assertEquals(InstallRefusal.OTHER, InstallStatus.refusal(1))
        assertEquals(InstallRefusal.OTHER, InstallStatus.refusal(99))
        assertEquals(InstallRefusal.OTHER, InstallStatus.refusal(-42))
    }

    @Test
    fun as_constantes_batem_com_as_do_framework() {
        // Compile-time constants of android.jar: Kotlin inlines them, so no framework code runs here.
        assertEquals(PackageInstaller.STATUS_FAILURE, InstallStatus.FAILURE)
        assertEquals(PackageInstaller.STATUS_FAILURE_BLOCKED, InstallStatus.FAILURE_BLOCKED)
        assertEquals(PackageInstaller.STATUS_FAILURE_ABORTED, InstallStatus.FAILURE_ABORTED)
        assertEquals(PackageInstaller.STATUS_FAILURE_INVALID, InstallStatus.FAILURE_INVALID)
        assertEquals(PackageInstaller.STATUS_FAILURE_CONFLICT, InstallStatus.FAILURE_CONFLICT)
        assertEquals(PackageInstaller.STATUS_FAILURE_STORAGE, InstallStatus.FAILURE_STORAGE)
        assertEquals(PackageInstaller.STATUS_FAILURE_INCOMPATIBLE, InstallStatus.FAILURE_INCOMPATIBLE)
        assertEquals(PackageInstaller.STATUS_FAILURE_TIMEOUT, InstallStatus.FAILURE_TIMEOUT)
    }
}
