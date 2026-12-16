package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.waitUntil
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Test

/**
 * The search of every room on the navigation ([NavState.searchAll]): over the room list, a room
 * opened from a hit over it and Back to it, its model kept while it stays and ended once when it
 * goes, what a process death keeps.
 */
class SearchAllNavTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)

    @After
    fun stop() = scope.cancel()

    private fun screen(nav: NavState): Screen = ScreenRules.decide(StartState.Started, nav, listOf("S", "T"), AccountPhase.SignedIn, debug = false)

    private fun back(nav: NavState): NavState = ScreenRules.normal(ScreenRules.back(nav, screen(nav))!!)

    private val open = NavState(selected = "S", searchAll = "S")

    @Test
    fun theSearchIsOverTheListAndBackClosesIt() {
        assertEquals(Screen.SearchAll("S"), screen(open))
        assertNull("the list is not in front", ScreenRules.listInFront(open))
        val closed = back(open)
        assertNull(closed.searchAll)
        assertEquals(Screen.Home("S"), screen(closed))
        assertEquals("S", ScreenRules.listInFront(closed))
        // Another workspace's search is not this one's screen.
        assertEquals(Screen.Home("S"), screen(NavState(selected = "S", searchAll = "T")))
    }

    @Test
    fun aRoomOpenedFromAHitGoesOverTheSearchAndBackReturnsToIt() {
        // What the chain does for a hit: the room opened from a target "over" the screen.
        val target = OpenTarget("S", AppTarget.Room("A"), "", 1)
        val opening = ScreenRules.normal(ScreenRules.opening(open, target, over = true))
        assertEquals(Screen.Opening("S", target), screen(opening))
        assertEquals("S", opening.searchAll)
        val inRoom = ScreenRules.normal(ScreenRules.opened(opening, target, "A"))
        assertEquals(Screen.Room("S", "A"), screen(inRoom))
        assertEquals("S", inRoom.searchAll)
        // A thread over it (a reply's hit), then Back to the room, Back to the search.
        val inThread = ScreenRules.normal(ScreenRules.openThread(inRoom, OpenThread("S", "A", "P"), fromList = false))
        assertEquals(Screen.Room("S", "A"), screen(back(inThread)))
        val again = back(back(inThread))
        assertEquals(Screen.SearchAll("S"), screen(again))
        // A room opened from inside that room goes over it; Back twice returns to the search.
        val inB = ScreenRules.normal(ScreenRules.opened(ScreenRules.opening(inRoom, OpenTarget("S", AppTarget.Room("B"), "", 2), over = true), OpenTarget("S", AppTarget.Room("B"), "", 2), "B"))
        assertEquals(Screen.Room("S", "B"), screen(inB))
        assertEquals(Screen.SearchAll("S"), screen(back(back(inB))))
        // "More in this room": the room's own search over the room, Back through both.
        val roomSearch = ScreenRules.normal(ScreenRules.openSearch(inRoom, OpenRoom("S", "A")))
        assertEquals(Screen.Search("S", "A"), screen(roomSearch))
        assertEquals(Screen.SearchAll("S"), screen(back(back(roomSearch))))
        // Every step kept the same destination: its model is never made again.
        for (n in listOf(opening, inRoom, inThread, again, inB, roomSearch)) assertEquals("S", n.searchAll)
    }

    @Test
    fun theSavedStateKeepsTheSearchAndItsTextOnly() {
        val saved = SavedNav.of(open, searchAllText = "needle")
        assertEquals("S", saved.searchAll)
        assertEquals("needle", saved.searchAllText)
        val restored = saved.applyTo(NavState())
        assertEquals(Screen.SearchAll("S"), screen(restored))
        // A room opened from it comes back over it.
        val withRoom = SavedNav.of(open.copy(room = OpenRoom("S", "A")), searchAllText = "needle").applyTo(NavState())
        assertEquals(Screen.Room("S", "A"), screen(withRoom))
        assertEquals(Screen.SearchAll("S"), screen(back(withRoom)))
        // Without the search, no text.
        assertNull(SavedNav.of(NavState(selected = "S"), searchAllText = "needle").searchAllText)
        // Another workspace's search is not restored.
        assertNull(SavedNav(selected = "T", room = null, accountScreen = null, searchAll = "S", searchAllText = "x").applyTo(NavState()).searchAll)
    }

    @Test
    fun theModelLivesWhileTheDestinationStaysAndEndsOnceWhenItGoes() {
        val opens = AtomicInteger()
        val fake = FakeAllRooms()
        val made = CopyOnWriteArrayList<SearchAll>()
        val holder = SearchAllHolder { id, start ->
            SearchAll(id, CoroutineScope(scope.coroutineContext + SupervisorJob(scope.coroutineContext[Job])), { obs ->
                opens.incrementAndGet()
                fake.observer = obs
                fake
            }, {}, start).also { made += it }
        }
        holder.startWith("S", "needle")
        holder.switch("S")
        val m = holder.model.value!!
        assertEquals("needle", m.state.value.text)
        m.shown()
        waitUntil("open") { opens.get() == 1 && !m.state.value.opening }
        // The same destination again (a room over it and Back, a rotation): the same model, nothing reopened.
        holder.switch("S")
        assertSame(m, holder.model.value)
        m.shown()
        assertEquals(1, made.size)
        assertEquals(1, opens.get())
        // It goes: detached once.
        holder.switch(null)
        assertNull(holder.model.value)
        assertEquals(1, fake.detached.get())
        holder.switch(null)
        assertEquals(1, fake.detached.get())
        // A new one starts empty (the handed text was used).
        holder.switch("S")
        assertEquals("", holder.model.value!!.state.value.text)
        assertEquals(2, made.size)
    }
}
