package com.localkeys.android.ui

/**
 * Teto do texto que a interface desenha. O Compose mede e quebra o texto inteiro mesmo quando ele é rolado: uma nota de
 * milhões de caracteres (o cofre aceita até 20 MB) derrubava o detalhe e o editor. O que passa do teto continua no
 * cofre, intacto; a tela mostra o começo e oferece copiar o texto inteiro.
 */
object LongText {
    /** Quanto do texto de uma nota o detalhe mostra. */
    const val NOTE_SHOWN_MAX = 20_000

    /** Acima disso o editor não abre o campo da nota (editar no computador); o resto do item continua editável. */
    const val NOTE_EDIT_MAX = 50_000

    /** Nome de item nas listas e no título (os outros campos já têm teto próprio). */
    const val NAME_SHOWN_MAX = 200

    /** O começo de [text] com até [max] caracteres, sem partir um par substituto (emoji) ao meio. */
    fun head(text: String, max: Int): String {
        if (text.length <= max) return text
        val end = if (max > 0 && Character.isHighSurrogate(text[max - 1])) max - 1 else max
        return text.substring(0, end)
    }

    fun isCut(text: String, max: Int): Boolean = text.length > max
}
