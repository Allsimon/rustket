package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.AccountPhase
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

/**
 * The search of a room's messages on the navigation ([NavState.search]): over its room, a hit of
 * the room shown in the room with the search behind it, a thread's hit over the search, Back to
 * the search as it was, what a process death keeps.
 */
class SearchNavTest {
    private val room = OpenRoom("S", "A")

    private fun screen(nav: NavState): Screen = ScreenRules.decide(StartState.Started, nav, listOf("S"), AccountPhase.SignedIn, debug = false)

    private fun back(nav: NavState): NavState = ScreenRules.normal(ScreenRules.back(nav, screen(nav))!!)

    private val inRoom = NavState(selected = "S", room = room)

    @Test
    fun theSearchOpensOverItsRoomAndBackClosesIt() {
        val open = ScreenRules.normal(ScreenRules.openSearch(inRoom, room))
        assertEquals(OpenSearch("S", "A"), open.search)
        assertEquals(Screen.Search("S", "A"), screen(open))
        // Not over another room.
        assertEquals(inRoom, ScreenRules.openSearch(inRoom, OpenRoom("S", "B")))
        val closed = back(open)
        assertNull(closed.search)
        assertEquals(Screen.Room("S", "A"), screen(closed))
    }

    @Test
    fun aHitOfTheRoomShowsTheRoomAndBackReturnsToTheSearch() {
        val open = ScreenRules.normal(ScreenRules.openSearch(inRoom, room))
        // What the chain does for a hit of the room's own timeline.
        val shown = ScreenRules.normal(ScreenRules.searchBehind(open.copy(thread = null, threadList = null)))
        assertEquals(Screen.Room("S", "A"), screen(shown))
        assertEquals(OpenSearch("S", "A", front = false), shown.search)
        val again = back(shown)
        assertEquals(Screen.Search("S", "A"), screen(again))
        // Then Back closes the search, and Back from the room goes to the list.
        val room = back(again)
        assertEquals(Screen.Room("S", "A"), screen(room))
        assertEquals(Screen.Home("S"), screen(back(room)))
        // The search button finds the search behind the room as it was (the same one).
        assertEquals(OpenSearch("S", "A"), ScreenRules.openSearch(shown, this.room).search)
    }

    @Test
    fun aThreadsHitOpensOverTheSearchAndBackReturnsToIt() {
        val open = ScreenRules.normal(ScreenRules.openSearch(inRoom, room))
        val thread = OpenThread("S", "A", "P", "P")
        val inThread = ScreenRules.normal(ScreenRules.openThread(open, thread, fromList = false))
        assertEquals(Screen.Thread("S", "A", "P", "P"), screen(inThread))
        assertEquals(Screen.Search("S", "A"), screen(back(inThread)))
    }

    @Test
    fun theSearchLeavesWithItsRoom() {
        val open = ScreenRules.normal(ScreenRules.openSearch(inRoom, room))
        // Another room over it (a link in a hit's room), the list, a room of the list.
        val target = OpenTarget("S", AppTarget.Room("B"), "", 1)
        assertNull(ScreenRules.normal(ScreenRules.opening(open, target, over = true)).search)
        assertNull(ScreenRules.normal(open.copy(room = null)).search)
        assertNull(ScreenRules.normal(open.copy(room = OpenRoom("S", "B"))).search)
    }

    @Test
    fun aNotificationOrALinkForTheRoomOfTheSearchShowsTheRoom() {
        val open = ScreenRules.normal(ScreenRules.openSearch(inRoom, room))
        // In front, and behind a hit shown in the room: the room shows, the search closes.
        for (nav in listOf(open, ScreenRules.searchBehind(open))) {
            val shown = ScreenRules.normal(ScreenRules.requested(nav, room, null))
            assertNull(shown.search)
            assertEquals(Screen.Room("S", "A"), screen(shown))
        }
        // A thread's notification: the thread over the room, no search under it.
        val thread = ScreenRules.normal(ScreenRules.requested(open, room, "P"))
        assertEquals(Screen.Thread("S", "A", "P", "P"), screen(thread))
        assertNull(thread.search)
    }

    @Test
    fun aPictureOfTheRoomIsNotOverTheSearch() {
        val open = ScreenRules.normal(ScreenRules.openSearch(inRoom, room))
        val media = OpenMedia(room, null, MediaKind.PICTURE, "https://chat.example.com/file.png", "file.png")
        assertNull(ScreenRules.openMedia(open, media).media)
        val behind = ScreenRules.searchBehind(open)
        assertEquals(media, ScreenRules.openMedia(behind, media).media)
    }

    @Test
    fun aProcessDeathKeepsTheTextNeverAHit() {
        val open = ScreenRules.normal(ScreenRules.openSearch(inRoom, room))
        val saved = SavedNav.of(open, searchText = "words")
        assertEquals(OpenSearch("S", "A"), saved.search)
        assertEquals("words", saved.searchText)
        val restored = saved.applyTo(NavState())
        assertEquals(Screen.Search("S", "A"), screen(restored))
        // Behind a hit shown in the room: restored behind it.
        val behind = SavedNav.of(ScreenRules.searchBehind(open), searchText = "words")
        assertEquals(Screen.Room("S", "A"), screen(behind.applyTo(NavState())))
        assertEquals(OpenSearch("S", "A", front = false), behind.applyTo(NavState()).search)
        // A preview on screen is not restored, nor its search.
        val preview = SavedNav.of(open, preview = true, searchText = "words")
        assertNull(preview.search)
        assertNull(preview.searchText)
        // A search saved without its room's is dropped.
        assertNull(SavedNav("S", OpenRoom("S", "B"), null, search = OpenSearch("S", "A"), searchText = "x").applyTo(NavState()).search)
    }
}
