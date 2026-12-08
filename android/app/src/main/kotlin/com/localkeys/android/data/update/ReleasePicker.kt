package com.localkeys.android.data.update

import org.json.JSONArray
import org.json.JSONException
import org.json.JSONObject
import java.net.MalformedURLException
import java.net.URL
import java.net.URLDecoder

/** Uma release do Keys Android publicada no GitHub, com o APK que a atualização baixa. */
data class AndroidRelease(
    val version: String,
    val tag: String,
    val apkName: String,
    val apkUrl: String,
    val apkSize: Long,
    /** SHA-256 em hex minúsculo do campo `digest` do asset; null quando o GitHub não o publicou. */
    val sha256: String?,
) {
    /** Forma guardada nas preferências (a última release achada sobrevive ao reinício). */
    fun toJson(): String = JSONObject()
        .put("version", version)
        .put("tag", tag)
        .put("apkName", apkName)
        .put("apkUrl", apkUrl)
        .put("apkSize", apkSize)
        .put("sha256", sha256 ?: JSONObject.NULL)
        .toString()

    companion object {
        fun fromJson(raw: String?): AndroidRelease? {
            if (raw.isNullOrEmpty()) return null
            return try {
                val o = JSONObject(raw)
                AndroidRelease(
                    version = o.getString("version"),
                    tag = o.getString("tag"),
                    apkName = o.getString("apkName"),
                    apkUrl = o.getString("apkUrl"),
                    apkSize = o.getLong("apkSize"),
                    sha256 = if (o.isNull("sha256")) null else Sha256.normalize(o.getString("sha256")),
                ).takeIf { ReleasePicker.isAllowedDownload(it.apkUrl) && AppVersion.parse(it.version) != null }
            } catch (_: JSONException) {
                null
            }
        }
    }
}

/**
 * Escolhe, da lista de releases do repositório (`GET /repos/{owner}/{repo}/releases`), a mais nova que traz o
 * APK. Desktop e Android saem juntos na mesma tag `vX.Y.Z`, com o `.apk` como mais um asset; a versão é a da tag
 * (igual ao `versionName`: `cargo xtask version set` escreve os dois). Só valem releases que não sejam rascunho
 * nem pré-release e que tragam um `.apk`; as tags antigas `android-vX.Y.Z` (até a 0.16.0) não contam. Pura
 * (org.json), testada na JVM.
 */
object ReleasePicker {
    const val TAG_PREFIX = "v"

    /** Todas as releases Android válidas, da mais nova para a mais velha. Lança [UpdateException] (PARSE). */
    fun candidates(json: String): List<AndroidRelease> {
        val array = try {
            JSONArray(json)
        } catch (_: JSONException) {
            throw UpdateException(UpdateFailure.PARSE)
        }
        val out = mutableListOf<AndroidRelease>()
        for (i in 0 until array.length()) {
            val release = array.optJSONObject(i) ?: continue
            parseRelease(release)?.let(out::add)
        }
        return out.sortedByDescending { AppVersion.parse(it.version) }
    }

    /** A release Android mais nova publicada, ou null se não há nenhuma. */
    fun newest(json: String): AndroidRelease? = candidates(json).firstOrNull()

    /** A release mais nova se ela for mais nova que [currentVersion]; null quando o app está em dia. */
    fun newerThan(json: String, currentVersion: String): AndroidRelease? =
        newest(json)?.takeIf { AppVersion.isNewer(it.version, currentVersion) }

    /** Os únicos lugares de onde um APK pode ser baixado (os mesmos repos de [UpdateNet.RELEASE_REPOS]). */
    private val DOWNLOAD_ROOTS: List<String> = UpdateNet.RELEASE_REPOS.map { "/$it/releases/download/" }

    /**
     * O APK só vem de `https://github.com/{repo}/releases/download/…`, onde `{repo}` é um dos dois do Keys
     * ([UpdateNet.RELEASE_REPOS]); o GitHub redireciona o download para o próprio CDN, também por https.
     * Outro esquema, host, porta ou repositório é recusado (o host é comparado inteiro, então
     * `github.com.evil` e `github.com@evil.com` não passam).
     */
    fun isAllowedDownload(url: String): Boolean {
        val parsed = try {
            URL(url)
        } catch (_: MalformedURLException) {
            return false
        }
        if (parsed.protocol != "https" || parsed.host != "github.com" || parsed.port != -1) return false
        // Sem `.`/`..` no caminho, nem codificados (%2e%2e): o GitHub decodifica antes de resolver e cairia em
        // outro repositório. O mesmo vale para barra ou barra invertida codificada dentro de um segmento.
        if (parsed.path.split('/').any { !safeSegment(it) }) return false
        return DOWNLOAD_ROOTS.any { parsed.path.startsWith(it) && parsed.path.length > it.length }
    }

    /** Um segmento do caminho, já decodificado em UTF-8, não pode ser `.`/`..` nem esconder uma barra. */
    private fun safeSegment(raw: String): Boolean {
        val decoded = try {
            URLDecoder.decode(raw, "UTF-8")
        } catch (_: IllegalArgumentException) {
            return false
        }
        return decoded != "." && decoded != ".." && !decoded.contains('/') && !decoded.contains('\\')
    }

    private fun parseRelease(o: JSONObject): AndroidRelease? {
        if (o.optBoolean("draft", false) || o.optBoolean("prerelease", false)) return null
        val tag = o.optString("tag_name", "")
        if (!tag.startsWith(TAG_PREFIX)) return null
        val version = tag.removePrefix(TAG_PREFIX)
        // `vv1.2.3` não é `v1.2.3`: depois do prefixo vem o número.
        if (version.firstOrNull()?.isDigit() != true) return null
        val parsed = AppVersion.parse(version) ?: return null
        if (parsed.pre.isNotEmpty()) return null
        val assets = o.optJSONArray("assets") ?: return null
        for (i in 0 until assets.length()) {
            val asset = assets.optJSONObject(i) ?: continue
            val name = asset.optString("name", "")
            val url = asset.optString("browser_download_url", "")
            if (!name.endsWith(".apk", ignoreCase = true) || !isAllowedDownload(url)) continue
            val digest = if (asset.isNull("digest")) null else asset.optString("digest", "")
            return AndroidRelease(
                version = version,
                tag = tag,
                apkName = name,
                apkUrl = url,
                apkSize = asset.optLong("size", -1L),
                sha256 = Sha256.fromGithubDigest(digest),
            )
        }
        return null
    }
}
