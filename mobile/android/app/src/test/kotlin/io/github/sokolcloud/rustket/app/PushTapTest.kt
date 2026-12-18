package io.github.sokolcloud.rustket.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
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

    @Test
    fun twoRoomsNeverShareATapIntent() {
        // Tags whose hashes are equal (a sender can pick such a room id) still differ in the data address.
        assertEquals("acc|Aa".hashCode(), "acc|BB".hashCode())
        assertNotEquals(PushTap.dataFor("acc|Aa"), PushTap.dataFor("acc|BB"))
        // One address per tag, whatever the tag holds: nothing cut, nothing that two tags could share.
        val tags = listOf("acc|r1", "acc|r1 ", "acc|r1%20", "acc|r1/x", "acc|r1#x", "acc|r1?x", "acc|", "plain", "acc|ж")
        assertEquals(tags.size, tags.map(PushTap::dataFor).toSet().size)
        for (tag in tags) {
            val data = PushTap.dataFor(tag)
            assertTrue(data, Regex("${PushTap.DATA_SCHEME}:[0-9a-f]{64}").matches(data))
        }
        // Android's activity-start log prints the address: it names neither the account nor the room.
        val account = "Zp8KqY3mT2wHc7VbN"
        val room = "GENERAL-room-4f2a"
        val data = PushTap.dataFor(PushRules.tag(account, room))
        assertFalse(data, data.contains(account) || data.contains(room))
        assertFalse(data, data.lowercase().contains(account.lowercase()) || data.lowercase().contains(room.lowercase()))
        // A tap's intent is never taken for a rocketchat:// link.
        assertNull(LinkGate.linkToHandle(PushTap.ACTION, PushTap.DATA_SCHEME, data, 0, handled = false, restored = false))
        assertNull(LinkGate.linkToHandle(LinkGate.ACTION_VIEW, PushTap.DATA_SCHEME, data, 0, handled = false, restored = false))
    }

    @Test
    fun aTapIsOpenedOnceNotFromRecentsNorRestored() {
        assertTrue(PushTap.toOpen(PushTap.ACTION, 0, restored = false))
        // Reopened from Recents: Android replays the task's first intent.
        assertFalse(PushTap.toOpen(PushTap.ACTION, LinkGate.FLAG_FROM_HISTORY, restored = false))
        assertFalse(PushTap.toOpen(PushTap.ACTION, LinkGate.FLAG_FROM_HISTORY or 0x10000000, restored = false))
        assertTrue(PushTap.toOpen(PushTap.ACTION, 0x10000000, restored = false))
        assertFalse(PushTap.toOpen(PushTap.ACTION, 0, restored = true))
        assertFalse(PushTap.toOpen("android.intent.action.VIEW", 0, restored = false))
        assertFalse(PushTap.toOpen(null, 0, restored = false))
    }
}
