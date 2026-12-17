package io.github.sokolcloud.rustket.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

/** A notification's tap ([PushTap]): every extra is untrusted, whoever sent the intent. */
class PushTapTest {
    private val accounts = listOf("acc", "other")

    private fun target(action: String? = PushTap.ACTION, account: String? = "acc", room: String? = "r1", thread: String? = null) =
        PushTap.target(action, account, room, thread, accounts)

    @Test
    fun aValidTapOpensItsRoomAndThread() {
        assertEquals(PushTarget("acc", "r1", null), target())
        assertEquals(PushTarget("acc", "r1", "t1"), target(thread = "t1"))
        assertEquals(PushTarget("other", null, null), target(account = "other", room = null))
    }

    @Test
    fun anotherActionOrAnAccountNotOfTheAppIsNothing() {
        assertNull(target(action = null))
        assertNull(target(action = "android.intent.action.VIEW"))
        assertNull(target(action = PushTap.ACTION + "x"))
        assertNull(target(account = null))
        assertNull(target(account = ""))
        assertNull(target(account = "ACC"))
        assertNull(target(account = "acc|r1"))
        assertNull(target(account = "a".repeat(100_000)))
    }

    @Test
    fun hostileIdsAreDropped() {
        val long = "r".repeat(PushTap.MAX_ID_BYTES + 1)
        // Short in characters, long in bytes: 128 two-byte characters.
        val wide = "ж".repeat(128)
        for (bad in listOf("", long, wide, "r1\n", "r1\u0000", "\u007f")) {
            assertEquals(bad.take(20), PushTarget("acc", null, null), target(room = bad, thread = "t1"))
            assertEquals(bad.take(20), PushTarget("acc", "r1", null), target(thread = bad))
        }
        assertEquals(PushTarget("acc", "r".repeat(255), null), target(room = "r".repeat(255)))
        // A thread without its room opens nothing of it.
        assertEquals(PushTarget("acc", null, null), target(room = null, thread = "t1"))
    }

    @Test
    fun anIdIsBoundedInBytes() {
        assertEquals("ж".repeat(127), PushTap.id("ж".repeat(127)))
        assertNull(PushTap.id("ж".repeat(128)))
        assertNull(PushTap.id(null))
    }
}
