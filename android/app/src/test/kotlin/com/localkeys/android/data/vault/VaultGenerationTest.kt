package com.localkeys.android.data.vault

import com.localkeys.android.data.crypto.KdfParams
import com.localkeys.android.data.crypto.TkeysCrypto
import com.localkeys.android.data.crypto.readGeneration
import com.localkeys.android.data.crypto.stampGeneration
import com.localkeys.android.data.store.DocumentIo
import com.localkeys.android.ffi.VaultGeneration
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.InputStream
import java.io.OutputStream
import java.math.BigInteger

/**
 * A geração que o Android grava na raiz (`rev`, `revId`, `parent`, `parentDigest`, `digest`), igual à do desktop
 * (`docs/sync-merge.md`). O vetor comum de `testdata/generation/` é o mesmo que o núcleo confere
 * (`generation_json.rs`): o cofre como o desktop grava (`desktop.json`) e como o Android grava de volta, com os
 * padrões dele (`android.json`), têm o mesmo `digest`.
 */
class VaultGenerationTest {

    /** O `digest` do conteúdo do vetor comum; o mesmo valor está em `crates/core/src/generation_json.rs`. */
    private val golden = "b7c2cb50d1682548bcfc44239186e193091c5f4ee5fd09feb39a608b2d52a182"
    private val vectorRevId = "0123456789abcdef0123456789abcdef"

    private val dir: File = listOf("../../testdata/generation", "testdata/generation", "../testdata/generation")
        .map(::File).first { it.isDirectory }

    private fun vector(name: String): String = File(dir, name).readText(Charsets.UTF_8)

    private val password = "senha-do-teste"
    private val light = KdfParams(mCostKib = 8 * 1024, tCost = 1, pCost = 1)
    private val crypto = TkeysCrypto()

    /** Documento em memória — o mesmo [DocumentIo] que o SAF implementa no app. */
    private class MemoryDocument(var stored: ByteArray?) : DocumentIo {
        override fun openOutput(mode: String): OutputStream = object : ByteArrayOutputStream() {
            override fun close() {
                stored = toByteArray()
                super.close()
            }
        }

        override fun openInput(): InputStream? = stored?.inputStream()
    }

    private fun root(document: MemoryDocument): JSONObject =
        JSONObject(String(crypto.openVault(password, document.stored!!).plaintext))

    @Test
    fun `the shared vector has the desktop's digest in both forms`() {
        assertEquals("android.json como foi lido", golden, readGeneration(vector("android.json").toByteArray()).contentDigest)
        assertEquals("desktop.json como foi lido", golden, readGeneration(vector("desktop.json").toByteArray()).contentDigest)
        for (name in listOf("desktop.json", "android.json")) {
            // O que o Android grava: o modelo dele, com os padrões que o desktop omite.
            val written = Vault.parse(vector(name)).toJson()
            assertEquals("$name regravado pelo Android", golden, readGeneration(written.toByteArray()).contentDigest)
            assertEquals("$name carimbado", golden, stampGeneration(written.toByteArray(), null).digest)
        }
        // O teste exercita mesmo os padrões do Android (o que a normalização tem de ignorar).
        val note = JSONObject(Vault.parse(vector("desktop.json")).toJson()).getJSONArray("items").getJSONObject(0)
        assertEquals("i2", note.getString("id"))
        assertFalse(note.getBoolean("favorite"))
        assertTrue(note.isNull("folderId"))
        assertTrue(note.isNull("deletedAt"))
        val login = JSONObject(Vault.parse(vector("desktop.json")).toJson()).getJSONArray("items").getJSONObject(1).getJSONObject("login")
        assertEquals("", login.getString("totp"))
    }

    @Test
    fun `every save chains to the version read and then to the one written`() {
        val file = crypto.createVault(password, vector("android.json").toByteArray(), light).file
        val repository = VaultRepository(crypto)
        repository.unlock(file, password)
        val saver = VaultSaver(repository)
        saver.seed(file)
        val document = MemoryDocument(file)

        val read = repository.baseGeneration!!
        assertEquals(12uL, read.rev)
        assertEquals(vectorRevId, read.revId)
        assertEquals(golden, read.contentDigest)

        saver.saveAndCommit(repository.toggleFavorite("i2"), document)
        val first = root(document)
        assertEquals(13L, first.getLong("rev"))
        val firstId = first.getString("revId")
        assertTrue("128 bits em hex: $firstId", firstId.matches(Regex("[0-9a-f]{32}")))
        assertNotEquals(vectorRevId, firstId)
        assertEquals("parent = o revId lido", vectorRevId, first.getString("parent"))
        assertEquals("parentDigest = o conteúdo lido", golden, first.getString("parentDigest"))
        val firstDigest = first.getString("digest")
        assertNotEquals("o favorito mudou o conteúdo", golden, firstDigest)
        assertEquals(
            "digest = o conteúdo gravado, recalculado do arquivo",
            readGeneration(first.toString().toByteArray()).contentDigest,
            firstDigest,
        )
        assertEquals("a memória acompanha a raiz gravada", firstId, JSONObject(repository.vault.toJson()).getString("revId"))

        // A segunda gravação parte da primeira (a base passou a ser a versão gravada).
        saver.saveAndCommit(repository.toggleFavorite("i2"), document)
        val second = root(document)
        assertEquals(14L, second.getLong("rev"))
        assertEquals(firstId, second.getString("parent"))
        assertEquals(firstDigest, second.getString("parentDigest"))
        assertEquals("o favorito voltou: o conteúdo é o do vetor de novo", golden, second.getString("digest"))
        assertNotEquals(firstId, second.getString("revId"))
    }

    @Test
    fun `a new vault's first write has no parent but knows the content it started from`() {
        val repository = VaultRepository(crypto)
        val file = repository.create(Vault.empty(), password)
        val saver = VaultSaver(repository)
        saver.seed(file)
        val document = MemoryDocument(file)
        val empty = readGeneration(Vault.empty().toJson().toByteArray()).contentDigest

        saver.saveAndCommit(repository.addFolder(Folder("f1", "Work")), document)

        val written = root(document)
        assertEquals(1L, written.getLong("rev"))
        assertFalse("o cofre novo não tinha revId", written.has("parent"))
        assertEquals(empty, written.getString("parentDigest"))
        assertEquals(readGeneration(written.toString().toByteArray()).contentDigest, written.getString("digest"))
    }

    @Test
    fun `the vault's own rev counts (a sync that kept the higher one)`() {
        val file = crypto.createVault(password, vector("android.json").toByteArray(), light).file
        val repository = VaultRepository(crypto)
        repository.unlock(file, password)
        val saver = VaultSaver(repository)
        saver.seed(file)

        saver.saveAndCommit(repository.vault.keepingHighestRev(40uL), MemoryDocument(file))

        assertEquals(41uL, repository.vault.rev)
    }

    @Test
    fun `the generation is written into the root and absent fields leave it`() {
        val vault = Vault.empty().copy(extra = Extra("""{"parent":"p","parentDigest":"d","color":"blue"}"""))
        val stamped = vault.withGeneration(
            VaultGeneration(rev = 3uL, revId = "r3", parent = null, parentDigest = null, digest = "c3", contentDigest = "c3"),
        )
        val root = JSONObject(stamped.toJson())
        assertEquals(3, root.getInt("rev"))
        assertEquals("r3", root.getString("revId"))
        assertEquals("c3", root.getString("digest"))
        assertFalse(root.has("parent"))
        assertFalse(root.has("parentDigest"))
        assertEquals("as chaves desconhecidas ficam", "blue", root.getString("color"))
        assertEquals(stamped, Vault.parse(stamped.toJson()))
        assertEquals(vault.items, stamped.items)
    }

    @Test
    fun `rev is read as the desktop reads it`() {
        assertEquals(7uL, revOf(7))
        assertEquals(7uL, revOf(7L))
        assertEquals(ULong.MAX_VALUE, revOf(BigInteger("18446744073709551615")))
        assertNull(revOf(BigInteger("18446744073709551616")))
        assertNull(revOf(-1))
        assertNull(revOf(1.5))
        assertNull(revOf("3"))
        assertNull(revOf(null))
        assertNull(Vault.empty().rev)
    }

    @Test
    fun `keeping the highest rev never moves the counter back`() {
        val at = { rev: Long -> Vault.empty().copy(extra = Extra("""{"rev":$rev}""")) }
        assertEquals(9uL, at(9).keepingHighestRev(4uL).rev)
        assertEquals(9uL, at(4).keepingHighestRev(9uL).rev)
        assertEquals(5uL, Vault.empty().keepingHighestRev(5uL).rev)
        assertEquals(Vault.empty(), Vault.empty().keepingHighestRev(null))
    }
}
