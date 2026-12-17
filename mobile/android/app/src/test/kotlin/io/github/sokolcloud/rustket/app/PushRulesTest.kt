package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.PushNoteKind
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** Which pushes become notifications and how ([PushRules]), over a table of notes. */
class PushRulesTest {
    private val names = mapOf("acc" to "Work chat")

    private fun decide(n: io.github.sokolcloud.rustket.ffi.PushNote?, foreground: Boolean = false, on: Boolean = true) =
        PushRules.decide(n, foreground, on) { names[it] }

    private fun plain(t: PushText?): String? = (t as? PushText.Plain)?.text

    private fun key(t: PushText?): String? = (t as? PushText.Localized)?.text?.key

    @Test
    fun aMessageInTheBackgroundIsShownAsItsRoomsLine() {
        val s = decide(note(room = "r1", thread = "t1"))!!
        assertEquals(PushChannel.MESSAGES, s.channel)
        assertEquals("acc|r1", s.tag)
        assertEquals("Bob", plain(s.title))
        assertEquals(MARKER_TEXT, plain(s.line))
        assertEquals(PushTarget("acc", "r1", "t1"), s.target)
        assertEquals("Work chat", s.accountName)
    }

    @Test
    fun roomMessagesAreNotShownInTheForegroundAPlainNoteIs() {
        assertNull(decide(note(), foreground = true))
        assertNull(decide(note(kind = PushNoteKind.ID_ONLY, title = null, text = null), foreground = true))
        val p = decide(note(kind = PushNoteKind.PLAIN, account = null, room = null, title = "Test", text = "Hello"), foreground = true)!!
        assertEquals(PushChannel.OTHER, p.channel)
        assertEquals(PushRules.PLAIN_TAG, p.tag)
        assertEquals("Test", plain(p.title))
        assertEquals("Hello", plain(p.line))
        assertNull(p.target)
    }

    @Test
    fun nothingIsShownWhileNotificationsAreOff() {
        for (kind in PushNoteKind.entries) assertNull(kind.name, decide(note(kind = kind), on = false))
        assertNull(decide(null))
    }

    @Test
    fun anIdOnlyNoteShowsTheAccountAndNewMessage() {
        val s = decide(note(kind = PushNoteKind.ID_ONLY, room = null, title = null, text = null))!!
        assertEquals("Work chat", plain(s.title))
        assertEquals("desktop.hidden_body", key(s.line))
        assertEquals("acc|", s.tag)
        assertEquals(PushTarget("acc", null, null), s.target)
        // An account the app does not know: not shown.
        assertNull(decide(note(kind = PushNoteKind.ID_ONLY, account = "gone")))
    }

    @Test
    fun theTextsFallBackInOrder() {
        val table = listOf(
            // (title, room name, sender, text, encrypted) -> (title, line)
            Triple(note(title = null, roomName = "general", sender = "Ann"), "general", MARKER_TEXT),
            Triple(note(title = " ", roomName = null, sender = "Ann"), "Ann", MARKER_TEXT),
            Triple(note(title = null, roomName = null, sender = null), "Work chat", MARKER_TEXT),
            Triple(note(text = null), "Bob", "desktop.hidden_body"),
            Triple(note(text = "", encrypted = true), "Bob", "desktop.encrypted_body"),
            Triple(note(text = "Encrypted message from the server", encrypted = true), "Bob", "Encrypted message from the server"),
        )
        for ((n, title, line) in table) {
            val s = decide(n)!!
            assertEquals(title, plain(s.title))
            assertEquals(line, plain(s.line) ?: key(s.line))
        }
    }

    @Test
    fun aPlainNoteNeedsATitleOrAText() {
        assertNull(decide(note(kind = PushNoteKind.PLAIN, account = null, title = " ", text = null)))
        val onlyTitle = decide(note(kind = PushNoteKind.PLAIN, account = null, title = "T", text = null))!!
        assertNull(onlyTitle.title)
        assertEquals("T", plain(onlyTitle.line))
    }

    @Test
    fun aThreadIsOpenedOnlyWithItsRoom() {
        val s = decide(note(room = null, thread = "t1"))!!
        assertEquals(PushTarget("acc", null, null), s.target)
    }

    @Test
    fun aRoomKeepsItsLastEightLines() {
        assertEquals(listOf(1), PushRules.lines(emptyList(), 1))
        assertEquals((3..10).toList(), PushRules.lines((1..9).toList(), 10))
        assertEquals((1..8).toList(), PushRules.lines((1..7).toList(), 8))
    }

    @Test
    fun noShownNoteOrTextSaysWhatItCarries() {
        val s = decide(note())!!
        for (x in listOf(s.toString(), s.title.toString(), s.line.toString(), s.target.toString())) {
            assertFalse(x, x.contains(MARKER_TEXT) || x.contains("Bob") || x.contains("r1") || x.contains("acc"))
        }
        assertTrue(s.toString().contains("MESSAGE"))
    }
}
