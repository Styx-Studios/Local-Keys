package com.localkeys.android.data.update

/**
 * Why the system installer refused an update, read from the `EXTRA_STATUS` of a [android.content.pm.PackageInstaller]
 * session. Pure on purpose (no framework call), so the JVM tests cover it.
 */
enum class InstallRefusal { BLOCKED, CONFLICT, INCOMPATIBLE, INVALID, STORAGE, TIMEOUT, OTHER }

/**
 * The failure statuses of `PackageInstaller`, copied as plain numbers: they are part of the public API and never
 * change, and `STATUS_FAILURE_TIMEOUT` only exists from API 34 on. A JVM test checks them against the framework.
 */
object InstallStatus {
    const val FAILURE = 1 // PackageInstaller.STATUS_FAILURE
    const val FAILURE_BLOCKED = 2 // PackageInstaller.STATUS_FAILURE_BLOCKED
    const val FAILURE_ABORTED = 3 // PackageInstaller.STATUS_FAILURE_ABORTED
    const val FAILURE_INVALID = 4 // PackageInstaller.STATUS_FAILURE_INVALID
    const val FAILURE_CONFLICT = 5 // PackageInstaller.STATUS_FAILURE_CONFLICT
    const val FAILURE_STORAGE = 6 // PackageInstaller.STATUS_FAILURE_STORAGE
    const val FAILURE_INCOMPATIBLE = 7 // PackageInstaller.STATUS_FAILURE_INCOMPATIBLE
    const val FAILURE_TIMEOUT = 8 // PackageInstaller.STATUS_FAILURE_TIMEOUT (API 34)

    /** The reason behind a failure [status]; anything not listed (including the generic `STATUS_FAILURE`) is OTHER. */
    fun refusal(status: Int): InstallRefusal = when (status) {
        FAILURE_BLOCKED -> InstallRefusal.BLOCKED
        FAILURE_CONFLICT -> InstallRefusal.CONFLICT
        FAILURE_INCOMPATIBLE -> InstallRefusal.INCOMPATIBLE
        FAILURE_INVALID -> InstallRefusal.INVALID
        FAILURE_STORAGE -> InstallRefusal.STORAGE
        FAILURE_TIMEOUT -> InstallRefusal.TIMEOUT
        else -> InstallRefusal.OTHER
    }
}
