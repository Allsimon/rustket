package io.github.sokolcloud.rustket.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * A hidden secret field gives accessibility bullets, not its value (`ui/SecretText.kt`): the
 * masking, and a guard that every secure field of the app goes through the shared modifier, with
 * its toggle where it has one, and that the modifier sets only what accessibility reads.
 */
class SecretTextTest {
    private fun root(): java.io.File =
        listOf(java.io.File("src/main/kotlin"), java.io.File("app/src/main/kotlin")).first { it.isDirectory }

    private fun source(path: String): String {
        val p = "src/main/kotlin/io/github/sokolcloud/rustket/$path"
        val file = listOf(java.io.File(p), java.io.File("app/$p")).firstOrNull { it.isFile } ?: error("$p not found")
        return SourceGuard.stripComments(file.readText())
    }

    /** The argument list of the call that starts at [at] (its parentheses balanced). */
    private fun call(code: String, at: Int): String {
        val open = code.indexOf('(', at)
        var depth = 0
        for (i in open until code.length) {
            when (code[i]) {
                '(' -> depth++
                ')' -> if (--depth == 0) return code.substring(open, i + 1)
            }
        }
        error("unbalanced call")
    }

    @Test
    fun aHiddenValueIsOneBulletPerCharacter() {
        assertEquals("", SecretRules.masked(0))
        assertEquals("\u2022", SecretRules.masked(1))
        assertEquals("\u2022".repeat(12), SecretRules.masked(12))
        assertEquals("", SecretRules.masked(-1))
        // One per UTF-16 unit, as the field's own length and selection count.
        val typed = "pa\uD83D\uDE00ss"
        assertEquals(typed.length, SecretRules.masked(typed.length).length)
    }

    @Test
    fun everySecureFieldGoesThroughTheSharedModifier() {
        val sites = mutableListOf<String>()
        for (f in root().walkTopDown().filter { it.isFile && it.name.endsWith(".kt") }) {
            val code = SourceGuard.stripComments(f.readText())
            for (m in Regex("""\bOutlinedSecureTextField\s*\(""").findAll(code)) {
                val args = call(code, m.range.first)
                val toggled = args.contains("textObfuscationMode")
                val expected = if (toggled) ".secretText(state, hidden = !shown)" else ".secretText(state, hidden = true)"
                assertTrue("${f.name}: $args", Regex("""modifier = [^\n]*\Q$expected\E,""").containsMatchIn(args))
                if (toggled) assertTrue(f.name, args.contains("textObfuscationMode = if (shown) TextObfuscationMode.Visible else"))
                // No other secure field type that would bypass it.
                sites += f.name
            }
            assertFalse(f.name, Regex("""\b(BasicSecureTextField|SecureTextField)\s*\(""").containsMatchIn(code))
        }
        assertEquals(listOf("CredentialSheet.kt", "DeleteAccountSheet.kt", "Encryption.kt", "LoginScreen.kt"), sites.sorted())
    }

    @Test
    fun theModifierSetsOnlyWhatAccessibilityReads() {
        val code = source("ui/SecretText.kt")
        val apply = code.substring(code.indexOf("applySemantics()"), code.indexOf("onObservedReadsChanged"))
        assertTrue(apply.contains("if (!hidden) return"))
        assertTrue(apply.contains("editableText = AnnotatedString(SecretRules.masked(length))"))
        // Autofill's properties and the field's behaviour are the field's own.
        for (other in listOf("contentDataType", "contentType", "fillableData", "inputText", "password", "setText", "copyText", "cutText", "textSelectionRange")) {
            assertFalse(other, apply.contains(other))
        }
    }
}
