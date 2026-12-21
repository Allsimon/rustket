package io.github.sokolcloud.rustket.app

/** A hidden secret field's text as accessibility reads it (`ui/SecretText.kt`). */
object SecretRules {
    /** The bullet a platform password `EditText` gives for each character. */
    const val BULLET = '\u2022'

    /** [length] bullets: one per UTF-16 unit of the value, so the node's selection stays within it. */
    fun masked(length: Int): String = BULLET.toString().repeat(length.coerceAtLeast(0))
}
