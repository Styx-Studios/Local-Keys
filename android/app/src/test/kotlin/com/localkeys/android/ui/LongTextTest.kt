package com.localkeys.android.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class LongTextTest {

    @Test
    fun `short text is untouched`() {
        assertEquals("nota", LongText.head("nota", 10))
        assertFalse(LongText.isCut("nota", 4))
    }

    @Test
    fun `long text keeps only the head`() {
        val huge = "a".repeat(3_000_000)
        assertEquals(LongText.NOTE_SHOWN_MAX, LongText.head(huge, LongText.NOTE_SHOWN_MAX).length)
        assertTrue(LongText.isCut(huge, LongText.NOTE_SHOWN_MAX))
    }

    @Test
    fun `never splits an emoji in half`() {
        val text = "ab😀cd" // a, b, 😀 (dois chars), c, d
        assertEquals("ab", LongText.head(text, 3))
        assertEquals("ab😀", LongText.head(text, 4))
    }
}
