package io.github.sokolcloud.rustket.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * The rooms opened from inside one another ([NavState.below]): Back returns to the room the user
 * came from as it was; a room opened from the list replaces what was over it; at most
 * [ScreenRules.MAX_ROOMS] rooms, each once; what a process death restores.
 */
class RoomStackTest {
    private fun r(rid: String, server: String = "S") = OpenRoom(server, rid)

    private fun target(name: String, id: Long = 1) = OpenTarget("S", AppTarget.Name(name), "", id)

    private fun screen(nav: NavState): Screen = ScreenRules.decide(StartState.Started, nav, listOf("S", "T"), io.github.sokolcloud.rustket.ffi.AccountPhase.SignedIn, debug = false)

    /** [nav] after a room opened from inside its room on screen (a mention, a link) answered [rid]. */
    private fun openOver(nav: NavState, rid: String, id: Long = 1): NavState {
        val o = target("x$rid", id)
        val opening = ScreenRules.normal(ScreenRules.opening(nav, o, over = true))
        return ScreenRules.normal(ScreenRules.opened(opening, o, rid))
    }

    private fun back(nav: NavState): NavState = ScreenRules.normal(ScreenRules.back(nav, screen(nav))!!)

    @Test
    fun aRoomOpenedFromInsideARoomIsOverItAndBackReturnsThereAsItWas() {
        val thread = OpenThread("S", "A", "m", "t")
        val start = NavState(selected = "S", room = r("A"), thread = thread)
        val opening = ScreenRules.normal(ScreenRules.opening(start, target("b"), over = true))
        assertEquals(listOf(RoomLayer(r("A"), thread)), opening.below)
        assertNull(opening.room)
        // Back from "Opening…" returns to the room (and its thread).
        val backFromOpening = back(opening)
        assertEquals(r("A"), backFromOpening.room)
        assertEquals(thread, backFromOpening.thread)
        assertTrue(backFromOpening.below.isEmpty())
        // Opened: B on screen, A under it; Back from B to A's thread, then A, then the list.
        val b = ScreenRules.normal(ScreenRules.opened(opening, target("b"), "B"))
        assertEquals(r("B"), b.room)
        assertEquals(Screen.Room("S", "B"), screen(b))
        val a = back(b)
        assertEquals(Screen.Thread("S", "A", "m", "t"), screen(a))
        val list = back(back(a))
        assertEquals(Screen.Home("S"), screen(list))
        assertTrue(list.below.isEmpty())
    }

    @Test
    fun aRoomOpenedFromTheListTheDirectoryOrNewReplacesWhatWasOverTheList() {
        val stacked = openOver(NavState(selected = "S", room = r("A")), "B")
        assertEquals(1, stacked.below.size)
        // The list's search, the directory, "new": an open not over the room.
        val replaced = ScreenRules.normal(ScreenRules.opening(stacked, target("c"), over = false))
        assertTrue(replaced.below.isEmpty())
        // Back to the list: nothing stays under it.
        assertTrue(ScreenRules.normal(stacked.copy(room = null)).below.isEmpty())
        // A room of another account never goes under.
        val other = ScreenRules.normal(ScreenRules.opening(stacked, OpenTarget("T", AppTarget.Name("x"), "", 9), over = true))
        assertTrue(other.below.isEmpty())
    }

    @Test
    fun theStackHoldsAtMostEightRoomsAndDropsTheOldest() {
        var nav = NavState(selected = "S", room = r("R0"))
        for (i in 1..9) nav = openOver(nav, "R$i", i.toLong())
        assertEquals(r("R9"), nav.room)
        assertEquals(ScreenRules.MAX_ROOMS - 1, nav.below.size)
        assertEquals((2..8).map { r("R$it") }, nav.below.map { it.room })
        assertEquals(ScreenRules.MAX_ROOMS, ScreenRules.stackRooms(nav).size)
    }

    @Test
    fun aRoomAlreadyOnTheStackComesToTheFrontInsteadOfOpeningTwice() {
        var nav = NavState(selected = "S", room = r("A"))
        nav = openOver(nav, "B")
        nav = openOver(nav, "C")
        assertTrue(ScreenRules.stacked(nav, r("A")))
        // By id (a link, a mention of a known room): to the front, C under it.
        val front = ScreenRules.normal(ScreenRules.front(nav, r("A")))
        assertEquals(r("A"), front.room)
        assertEquals(listOf(r("B"), r("C")), front.below.map { it.room })
        // By name: the open answers a room of the stack; it comes to the front from there.
        val byName = openOver(nav, "A", 7)
        assertEquals(r("A"), byName.room)
        assertEquals(listOf(r("B"), r("C")), byName.below.map { it.room })
        // The room on screen itself (a link to a message of this room): nothing changes.
        assertEquals(nav, ScreenRules.front(nav, r("C")))
        val same = openOver(nav, "C", 8)
        assertEquals(r("C"), same.room)
        assertEquals(listOf(r("A"), r("B")), same.below.map { it.room })
    }

    @Test
    fun aRoomTheFacadeClosedLeavesTheStack() {
        var nav = NavState(selected = "S", room = r("A"))
        nav = openOver(nav, "B")
        nav = openOver(nav, "C")
        // Under it: it leaves quietly.
        val under = ScreenRules.normal(ScreenRules.dropRoom(nav, r("A")))
        assertEquals(listOf(r("B")), under.below.map { it.room })
        // On screen: the room under it comes back.
        val top = ScreenRules.normal(ScreenRules.dropRoom(nav, r("C")))
        assertEquals(r("B"), top.room)
        assertEquals(listOf(r("A")), top.below.map { it.room })
    }

    @Test
    fun aProcessDeathRestoresTheStacksRoomsButNoPreview() {
        var nav = NavState(selected = "S", room = r("A"))
        nav = openOver(nav, "B")
        nav = openOver(nav, "C")
        val saved = SavedNav.of(nav)
        assertEquals(r("C"), saved.room)
        assertEquals(listOf(r("A"), r("B")), saved.below)
        val restored = saved.applyTo(NavState())
        assertEquals(r("C"), restored.room)
        assertEquals(listOf(RoomLayer(r("A")), RoomLayer(r("B"))), restored.below)
        // A preview under it is left out; a preview on screen gives way to the room under it.
        assertEquals(listOf(r("A")), SavedNav.of(nav, previews = setOf(r("B"))).below)
        val topPreview = SavedNav.of(nav, preview = true, previews = setOf(r("B")))
        assertEquals(r("A"), topPreview.room)
        assertTrue(topPreview.below.isEmpty())
        // An open under way is not restored: the room under it is.
        val opening = ScreenRules.normal(ScreenRules.opening(nav, target("d"), over = true))
        assertEquals(r("C"), SavedNav.of(opening).room)
        assertEquals(listOf(r("A"), r("B")), SavedNav.of(opening).below)
        // Another workspace's rooms are not restored under it.
        val mixed = SavedNav("S", r("C"), null, below = listOf(r("X", "T"), r("A"), r("A")))
        assertEquals(listOf(RoomLayer(r("A"))), mixed.applyTo(NavState()).below)
    }
}
