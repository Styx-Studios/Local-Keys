package com.localkeys.android.data.autofill

import com.localkeys.android.data.vault.Item
import com.localkeys.android.data.vault.ItemKind
import com.localkeys.android.data.vault.Login
import com.localkeys.android.data.vault.PasswordHistoryEntry
import com.localkeys.android.data.vault.Vault
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class AutofillSavePlanTest {

    private fun item(id: String, username: String, password: String, vararg uris: String, history: List<PasswordHistoryEntry>? = null) =
        Item(
            id = id, kind = ItemKind.LOGIN, name = id, favorite = false, folderId = null, notes = "",
            createdAt = 1, updatedAt = 1, deletedAt = null,
            login = Login(username = username, password = password, uris = uris.toList(), totp = ""),
            card = null, identity = null, passwordHistory = history, customFields = null, attachments = null,
        )

    private fun vault(vararg items: Item) = Vault(version = 1, folders = emptyList(), items = items.toList())

    private val site = vault(
        item("a", "joao@x.com", "velha", "https://example.com"),
        item("b", "outro", "s3", "https://example.com"),
        item("app", "joao", "app-pass", "com.example.app"),
    )

    @Test
    fun `exact login of the site is already saved`() {
        assertEquals(SavePlan.AlreadySaved, AutofillSavePlan.decide(site, null, "www.example.com", "joao@x.com", "velha"))
    }

    @Test
    fun `same user on the site with a new password updates that item`() {
        assertEquals(SavePlan.UpdatePassword("a"), AutofillSavePlan.decide(site, null, "example.com", "joao@x.com", "nova"))
    }

    @Test
    fun `same login on another site is new`() {
        assertEquals(SavePlan.New, AutofillSavePlan.decide(site, null, "other.com", "joao@x.com", "velha"))
    }

    @Test
    fun `apps match by package`() {
        assertEquals(SavePlan.AlreadySaved, AutofillSavePlan.decide(site, "com.example.app", null, "joao", "app-pass"))
        assertEquals(SavePlan.New, AutofillSavePlan.decide(site, "com.example.app", null, "maria", "x"))
    }

    @Test
    fun `update keeps the old password in history, newest first, capped`() {
        val old = (1..20).map { PasswordHistoryEntry("h$it", it.toLong()) }
        val v = vault(item("a", "u", "atual", "https://example.com", history = old))
        val out = AutofillSavePlan.apply(v, SavePlan.UpdatePassword("a"), "nova", now = 99) { error("sem item novo") }!!
        val updated = out.items.single()
        assertEquals("nova", updated.login!!.password)
        assertEquals(99L, updated.updatedAt)
        assertEquals(20, updated.passwordHistory!!.size)
        assertEquals(PasswordHistoryEntry("atual", 99), updated.passwordHistory!!.first())
    }

    @Test
    fun `already saved writes nothing and new appends the built item`() {
        assertNull(AutofillSavePlan.apply(site, SavePlan.AlreadySaved, "x", now = 5) { error("não monta") })
        val added = AutofillSavePlan.apply(site, SavePlan.New, "pw", now = 5) {
            AutofillSavePlan.newLoginItem("n", "maria", "pw", listOf("https://www.example.com"), 5, "Login")
        }!!
        assertEquals(4, added.items.size)
        assertEquals("example.com", added.items.last().name)
    }

    @Test
    fun `saved logins of the site skip empty passwords`() {
        val v = vault(item("a", "u", "", "https://example.com"), item("b", "v", "pw", "https://example.com"))
        assertEquals(listOf("v"), AutofillSavePlan.savedLogins(v, null, "example.com").map { it.username })
    }
}
