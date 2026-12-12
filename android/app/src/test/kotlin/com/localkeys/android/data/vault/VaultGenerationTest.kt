package com.localkeys.android.data.vault

import com.localkeys.android.data.crypto.KdfParams
import com.localkeys.android.data.crypto.TkeysCrypto
import com.localkeys.android.data.crypto.TkeysError
import com.localkeys.android.data.crypto.readGeneration
import com.localkeys.android.data.crypto.stampGeneration
import com.localkeys.android.data.store.DocumentIo
import com.localkeys.android.data.sync.VaultMerge
import com.localkeys.android.ffi.VaultGeneration
import org.json.JSONObject
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream
import java.math.BigInteger
import java.util.Collections
import java.util.concurrent.CountDownLatch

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

    /**
     * Documento em memória — o mesmo [DocumentIo] que o SAF implementa no app. [slowMs] segura cada gravação (dá tempo
     * de outra thread chegar no meio); [refuse] faz o provedor recusar.
     */
    private class MemoryDocument(var stored: ByteArray?, val slowMs: Long = 0, val refuse: Boolean = false) : DocumentIo {
        override fun openOutput(mode: String): OutputStream {
            if (refuse) throw IOException("provider refused")
            return object : ByteArrayOutputStream() {
                override fun close() {
                    if (slowMs > 0) Thread.sleep(slowMs)
                    stored = toByteArray()
                    super.close()
                }
            }
        }

        override fun openInput(): InputStream? = stored?.inputStream()
    }

    private fun root(document: MemoryDocument): JSONObject =
        JSONObject(String(crypto.openVault(password, document.stored!!).plaintext))

    /** O cofre do vetor aberto num repositório, com o gravador já semeado; devolve o arquivo cifrado também. */
    private fun opened(repository: VaultRepository = VaultRepository(crypto)): Triple<VaultRepository, VaultSaver, ByteArray> {
        val file = crypto.createVault(password, vector("android.json").toByteArray(), light).file
        repository.unlock(file, password)
        val saver = VaultSaver(repository)
        saver.seed(file)
        return Triple(repository, saver, file)
    }

    private fun Vault.renamed(id: String, name: String): Vault = copy(items = items.map { if (it.id == id) it.copy(name = name) else it })

    private fun generationOf(vault: Vault): JSONObject = JSONObject(vault.toJson())

    @Test
    fun `two saves at the same time chain instead of becoming siblings`() {
        val (repository, saver, file) = opened()
        val document = MemoryDocument(file, slowMs = 150)
        val start = CountDownLatch(1)
        val committed = Collections.synchronizedList(mutableListOf<Vault>())
        val failures = Collections.synchronizedList(mutableListOf<Throwable>())
        val threads = listOf("i1", "i2").map { id ->
            Thread {
                try {
                    start.await()
                    // Os dois candidatos partem da MESMA memória (rev 12), como dois saves disparados juntos.
                    committed += saver.saveAndCommit(repository.vault.renamed(id, "edited $id"), document)
                } catch (e: Throwable) {
                    failures += e
                }
            }
        }
        threads.forEach { it.start() }
        start.countDown()
        threads.forEach { it.join(30_000) }

        assertEquals("nenhuma falha: $failures", emptyList<Throwable>(), failures.toList())
        val byRev = committed.map(::generationOf).sortedBy { it.getLong("rev") }
        assertEquals(listOf(13L, 14L), byRev.map { it.getLong("rev") })
        assertEquals("o segundo parte do primeiro", byRev[0].getString("revId"), byRev[1].getString("parent"))
        assertEquals("o segundo parte do conteúdo do primeiro", byRev[0].getString("digest"), byRev[1].getString("parentDigest"))
        assertEquals(14L, root(document).getLong("rev"))
    }

    @Test
    fun `a stamp that fails saves nothing and leaves the memory as it was`() {
        val (repository, saver, file) = opened(VaultRepository(crypto) { _, _ -> throw TkeysError.Corrupted })
        val document = MemoryDocument(file)
        val before = repository.vault
        val base = repository.baseGeneration

        assertThrows(TkeysError.Corrupted::class.java) { saver.saveAndCommit(before.renamed("i1", "edited"), document) }

        assertEquals("a memória não muda", before, repository.vault)
        assertEquals("a base não muda", base, repository.baseGeneration)
        assertArrayEquals("o arquivo não muda", file, document.stored)
        assertArrayEquals("o conhecido não muda", file, saver.known)
    }

    @Test
    fun `the sync writes both copies with one generation even when only the other changes`() {
        val (repository, saver, file) = opened()
        val document = MemoryDocument(file)
        // A outra cópia não tem o i3: só ela muda com a junção (o cofre atual já tem tudo).
        val otherVault = Vault.parse(vector("android.json")).let { it.copy(items = it.items.filterNot { item -> item.id == "i3" }) }
        val otherFile = repository.openOtherWithSessionKey(file)!!.session.seal(otherVault.toJson().toByteArray())
        val other = repository.openOtherWithSessionKey(otherFile)!!
        val otherDocument = MemoryDocument(otherFile)
        val merged = VaultMerge.merge(repository.vault, other.vault).vault

        val written = saver.saveSync(merged, document, other, otherDocument)

        assertNull(written.otherProblem)
        val here = root(document)
        val there = JSONObject(String(crypto.openVault(password, otherDocument.stored!!).plaintext))
        assertEquals("a atual também foi gravada", 13L, here.getLong("rev"))
        for (key in listOf("rev", "revId", "parent", "parentDigest", "digest")) {
            assertEquals("$key igual nas duas cópias", here.get(key).toString(), there.get(key).toString())
        }
        assertEquals("a outra ganhou o i3", 3, there.getJSONArray("items").length())
        assertEquals(here.getString("revId"), generationOf(repository.vault).getString("revId"))
        assertEquals(written.vault, repository.vault)
    }

    @Test
    fun `a sync whose other copy fails keeps the current written and says why`() {
        val (repository, saver, file) = opened()
        val document = MemoryDocument(file)
        val other = repository.openOtherWithSessionKey(file)!!
        val merged = VaultMerge.merge(repository.vault, other.vault).vault

        val written = saver.saveSync(merged, document, other, MemoryDocument(file, refuse = true))

        assertNotNull(written.otherProblem)
        assertEquals(13L, root(document).getLong("rev"))
        assertEquals(written.vault, repository.vault)
    }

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
