package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.AccountPhase
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * The screens over a room's details on the navigation ([NavState.panels]) and what a room of the
 * stack carries ([RoomLayer]): the details from the room's bar, a list over them, a message of a
 * list shown in the room with the lists behind, a thread over a list, the search over the
 * details, another room over them and Back to them as they were, the files under a picture, and
 * what the saved state keeps (kinds and ids, a search's text).
 */
class PanelNavTest {
    private val room = OpenRoom("S", "A")

    private fun screen(nav: NavState): Screen = ScreenRules.decide(StartState.Started, nav, listOf("S"), AccountPhase.SignedIn, debug = false)

    private fun back(nav: NavState): NavState = ScreenRules.normal(ScreenRules.back(nav, screen(nav))!!)

    private val inRoom = NavState(selected = "S", room = room)

    private fun details(): NavState = ScreenRules.normal(ScreenRules.openDetails(inRoom, room))

    @Test
    fun theDetailsOpenOverTheirRoomAndAListOverThem() {
        val d = details()
        assertEquals(Screen.Panel("S", "A", PanelKind.DETAILS), screen(d))
        // Not over another room.
        assertEquals(inRoom, ScreenRules.openDetails(inRoom, OpenRoom("S", "B")))
        val pinned = ScreenRules.normal(ScreenRules.openPanel(d, room, PanelKind.PINNED))
        assertEquals(Screen.Panel("S", "A", PanelKind.PINNED), screen(pinned))
        // The same list again opens nothing more; the details are not opened twice.
        assertEquals(pinned, ScreenRules.openPanel(pinned, room, PanelKind.PINNED))
        assertEquals(pinned, ScreenRules.openPanel(pinned, room, PanelKind.DETAILS))
        // No list without the details in front.
        assertEquals(inRoom, ScreenRules.openPanel(inRoom, room, PanelKind.FILES))
        // Back: the details, the room, the list.
        val d2 = back(pinned)
        assertEquals(Screen.Panel("S", "A", PanelKind.DETAILS), screen(d2))
        val r = back(d2)
        assertNull(r.panels)
        assertEquals(Screen.Room("S", "A"), screen(r))
        assertEquals(Screen.Home("S"), screen(back(r)))
    }

    @Test
    fun aMessageOfAListShowsTheRoomAndBackReturnsToTheList() {
        val pinned = ScreenRules.normal(ScreenRules.openPanel(details(), room, PanelKind.PINNED))
        // What the chain does for a message of the room's own timeline.
        val shown = ScreenRules.normal(ScreenRules.searchBehind(pinned))
        assertEquals(Screen.Room("S", "A"), screen(shown))
        assertFalse(shown.panels!!.front)
        val list = back(shown)
        assertEquals(Screen.Panel("S", "A", PanelKind.PINNED), screen(list))
        assertEquals(Screen.Panel("S", "A", PanelKind.DETAILS), screen(back(list)))
        // A thread's message opens over the list; Back returns to it.
        val inThread = ScreenRules.normal(ScreenRules.openThread(pinned, OpenThread("S", "A", "P", "P"), fromList = false))
        assertEquals(Screen.Thread("S", "A", "P", "P"), screen(inThread))
        assertEquals(Screen.Panel("S", "A", PanelKind.PINNED), screen(back(inThread)))
    }

    @Test
    fun theSearchAndTheThreadListOpenOverTheDetails() {
        val d = details()
        val search = ScreenRules.normal(ScreenRules.openSearch(d, room))
        assertEquals(Screen.Search("S", "A"), screen(search))
        // A hit of the room: the room, then the search, then the details.
        val shown = ScreenRules.normal(ScreenRules.searchBehind(search))
        assertEquals(Screen.Room("S", "A"), screen(shown))
        val again = back(shown)
        assertEquals(Screen.Search("S", "A"), screen(again))
        assertEquals(Screen.Panel("S", "A", PanelKind.DETAILS), screen(back(again)))
        val list = ScreenRules.normal(ScreenRules.openThreadList(d, OpenThreadList("S", "A")))
        assertEquals(Screen.ThreadList("S", "A"), screen(list))
        assertEquals(Screen.Panel("S", "A", PanelKind.DETAILS), screen(back(list)))
    }

    @Test
    fun aRoomOpenedOverTheListKeepsItAndBackReturnsToItAsItWas() {
        val pinned = ScreenRules.normal(ScreenRules.openPanel(details(), room, PanelKind.PINNED))
        val shown = ScreenRules.normal(ScreenRules.searchBehind(pinned))
        // A link in the shown message opens room B over A.
        val target = OpenTarget("S", AppTarget.Room("B"), "B", 1)
        val opening = ScreenRules.normal(ScreenRules.opening(shown, target, over = true))
        val layer = opening.below.single()
        assertEquals(OpenPanels("S", "A", listOf(PanelKind.DETAILS, PanelKind.PINNED), front = false), layer.panels)
        val b = ScreenRules.normal(ScreenRules.opened(opening, target, "B"))
        assertNull(b.panels)
        // Back: A as it was (the message shown), Back again: the list, then the details.
        val a = back(b)
        assertEquals(Screen.Room("S", "A"), screen(a))
        val list = back(a)
        assertEquals(Screen.Panel("S", "A", PanelKind.PINNED), screen(list))
        assertEquals(Screen.Panel("S", "A", PanelKind.DETAILS), screen(back(list)))
    }

    @Test
    fun aSearchUnderAnotherRoomComesBackWithIt() {
        // C1 of the search slice: search, a hit, a link to B, Back, Back: the search.
        val search = ScreenRules.normal(ScreenRules.openSearch(inRoom, room))
        val shown = ScreenRules.normal(ScreenRules.searchBehind(search))
        val target = OpenTarget("S", AppTarget.Room("B"), "B", 1)
        val b = ScreenRules.normal(ScreenRules.opened(ScreenRules.normal(ScreenRules.opening(shown, target, over = true)), target, "B"))
        assertNull(b.search)
        assertEquals(OpenSearch("S", "A", front = false), b.below.single().search)
        assertEquals(setOf(room), PanelRules.searchRooms(b))
        val a = back(b)
        assertEquals(Screen.Room("S", "A"), screen(a))
        assertEquals(Screen.Search("S", "A"), screen(back(a)))
        // A room of the stack brought to the front shows alone.
        val front = ScreenRules.normal(ScreenRules.front(b, room))
        assertNull(front.search)
        assertNull(front.panels)
    }

    @Test
    fun aPictureOpensOverTheFilesNotOverTheDetails() {
        val files = ScreenRules.normal(ScreenRules.openPanel(details(), room, PanelKind.FILES))
        val media = OpenMedia(room, null, MediaKind.PICTURE, "https://chat.example.com/file-upload/x", null)
        val viewer = ScreenRules.openMedia(files, media)
        assertEquals(Screen.Viewer(media), screen(viewer))
        assertEquals(Screen.Panel("S", "A", PanelKind.FILES), screen(back(viewer)))
        assertEquals(details(), ScreenRules.openMedia(details(), media))
    }

    @Test
    fun aListsHitAfterASearchsHitReturnsToTheList() {
        // A search's hit shown, then the title: the details replace the search left behind.
        val search = ScreenRules.normal(ScreenRules.openSearch(inRoom, room))
        val hit = ScreenRules.normal(ScreenRules.searchBehind(search))
        assertEquals(Screen.Room("S", "A"), screen(hit))
        val det = ScreenRules.normal(ScreenRules.openDetails(hit, room))
        assertEquals(Screen.Panel("S", "A", PanelKind.DETAILS), screen(det))
        val pinned = ScreenRules.normal(ScreenRules.openPanel(det, room, PanelKind.PINNED))
        val shown = ScreenRules.normal(ScreenRules.searchBehind(pinned))
        assertEquals(Screen.Room("S", "A"), screen(shown))
        // Back: the list the hit was opened from, the details, the room.
        val list = back(shown)
        assertEquals(Screen.Panel("S", "A", PanelKind.PINNED), screen(list))
        val d = back(list)
        assertEquals(Screen.Panel("S", "A", PanelKind.DETAILS), screen(d))
        assertEquals(Screen.Room("S", "A"), screen(back(d)))
        // The search opened over the details still comes back over them.
        val over = ScreenRules.normal(ScreenRules.searchBehind(ScreenRules.openSearch(det, room)))
        assertEquals(Screen.Search("S", "A"), screen(back(over)))
    }

    @Test
    fun aSoundOfTheFilesIsKeptOnlyWhileTheFilesAre() {
        val files = ScreenRules.normal(ScreenRules.openPanel(details(), room, PanelKind.FILES))
        val place = MediaPlace(room, null, files = true)
        assertTrue(place.kept(files))
        // A picture over the files keeps it.
        val media = OpenMedia(room, null, MediaKind.PICTURE, "https://chat.example.com/file-upload/x", null)
        assertTrue(place.kept(ScreenRules.openMedia(files, media)))
        // The files left (Back to the details, the room closed): it stops.
        assertFalse(place.kept(back(files)))
        assertFalse(place.kept(inRoom))
        assertFalse(place.kept(NavState(selected = "S")))
        // A sound of the room's timeline stays with the room.
        assertTrue(MediaPlace(room, null).kept(back(files)))
    }

    @Test
    fun theDetailsCloseWithTheirRoomAndTheListReplacesThem() {
        val d = details()
        assertNull(ScreenRules.normal(d.copy(room = OpenRoom("S", "B"))).panels)
        assertNull(ScreenRules.normal(d.copy(room = null)).panels)
        assertNull(ScreenRules.requested(d, room, null).panels)
        assertNull(ScreenRules.closePanels(d, room).panels)
        assertEquals(d, ScreenRules.closePanels(d, OpenRoom("S", "B")))
        // Hidden or left: the room leaves, the room under it shows.
        assertEquals(Screen.Home("S"), screen(ScreenRules.normal(ScreenRules.dropRoom(d, room))))
    }

    @Test
    fun theSavedStateKeepsKindsIdsAndTheSearchsText() {
        val pinned = ScreenRules.normal(ScreenRules.openPanel(details(), room, PanelKind.PINNED))
        val saved = SavedNav.of(pinned)
        assertEquals(OpenPanels("S", "A", listOf(PanelKind.DETAILS, PanelKind.PINNED)), saved.panels)
        val restored = saved.applyTo(NavState())
        assertEquals(Screen.Panel("S", "A", PanelKind.PINNED), screen(restored))

        // A room over the search and the list: each layer by kinds and the search's text.
        val search = ScreenRules.normal(ScreenRules.searchBehind(ScreenRules.openSearch(pinned, room)))
        val target = OpenTarget("S", AppTarget.Room("B"), "B", 1)
        val b = ScreenRules.normal(ScreenRules.opened(ScreenRules.normal(ScreenRules.opening(search, target, over = true)), target, "B"))
        val withB = SavedNav.of(b, layerTexts = mapOf(room to "words"))
        assertEquals(listOf(room), withB.below)
        val layer = withB.layers.single()
        assertEquals("words", layer.searchText)
        assertEquals(OpenSearch("S", "A", front = false), layer.search)
        assertTrue(layer.panels!!.kinds == listOf(PanelKind.DETAILS, PanelKind.PINNED))
        val back = withB.applyTo(NavState())
        assertEquals(RoomLayer(room, search = OpenSearch("S", "A", front = false), panels = layer.panels), back.below.single())

        // A preview on top gives way to the room under it, with what was over it.
        val preview = SavedNav.of(b, preview = true, layerTexts = mapOf(room to "words"))
        assertEquals(room, preview.room)
        assertEquals("words", preview.searchText)
        assertEquals(layer.panels, preview.panels)
        assertTrue(preview.layers.isEmpty())
    }
}
