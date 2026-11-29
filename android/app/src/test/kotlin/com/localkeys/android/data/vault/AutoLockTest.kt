package com.localkeys.android.data.vault

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class AutoLockTest {

    private val minute = AutoLockClock.MINUTE_MS

    @Test
    fun `in the foreground the vault never expires`() {
        val clock = AutoLockClock()
        assertFalse(clock.expired(now = 10 * 60 * minute, minutes = 0))
        assertNull(clock.remaining(now = 0, minutes = 5))
    }

    @Test
    fun `expires only after the chosen minutes in the background`() {
        val clock = AutoLockClock()
        clock.onBackground(now = 1_000)
        assertFalse(clock.expired(now = 1_000 + 5 * minute - 1, minutes = 5))
        assertTrue(clock.expired(now = 1_000 + 5 * minute, minutes = 5))
        assertEquals(minute, clock.remaining(now = 1_000 + 4 * minute, minutes = 5))
    }

    @Test
    fun `zero minutes locks as soon as the app leaves`() {
        val clock = AutoLockClock()
        clock.onBackground(now = 7)
        assertTrue(clock.expired(now = 7, minutes = 0))
    }

    @Test
    fun `coming back resets and leaving again does not extend a running deadline`() {
        val clock = AutoLockClock()
        clock.onBackground(now = 0)
        clock.onBackground(now = 3 * minute)
        assertTrue(clock.expired(now = 5 * minute, minutes = 5))
        clock.onForeground()
        assertFalse(clock.expired(now = 50 * minute, minutes = 5))
    }

    @Test
    fun `unknown stored value falls back to the default`() {
        assertEquals(AutoLockChoices.DEFAULT, AutoLockChoices.sanitize(7))
        assertEquals(AutoLockChoices.DEFAULT, AutoLockChoices.sanitize(null))
        assertEquals(15, AutoLockChoices.sanitize(15))
    }

    @Test
    fun `locker clears the autofill cache and tells every listener`() {
        VaultAutofillCache.set(Vault(version = 1, folders = emptyList(), items = emptyList()))
        var told = 0
        val listener: () -> Unit = { told++ }
        VaultLocker.register(listener)
        try {
            VaultLocker.clock.onForeground()
            assertFalse(VaultLocker.lockIfExpired())
            VaultLocker.minutes = 0
            VaultLocker.clock.onBackground(now = 0)
            assertTrue(VaultLocker.lockIfExpired(now = 0))
            assertNull(VaultAutofillCache.unlocked)
            assertEquals(1, told)
        } finally {
            VaultLocker.unregister(listener)
            VaultLocker.clock.onForeground()
            VaultLocker.minutes = AutoLockChoices.DEFAULT
        }
    }
}
