package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.FindResults
import io.github.sokolcloud.rustket.ffi.FoundPerson
import io.github.sokolcloud.rustket.ffi.FoundRoom
import io.github.sokolcloud.rustket.ffi.PresenceStatus
import io.github.sokolcloud.rustket.ffi.RoomKind
import io.github.sokolcloud.rustket.ffi.UserRow
import io.github.sokolcloud.rustket.waitUntil
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withContext
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

fun foundRoom(rid: String, joined: Boolean = true, hidden: Boolean = false, archived: Boolean = false, title: String = "room $rid") =
    FoundRoom(rid, RoomKind.Channel, title, rid, "https://chat.example.com/avatar/room/$rid", joined, hidden, archived)

fun foundPerson(username: String, directRid: String? = null, name: String? = "Name $username") =
    FoundPerson(UserRow("id-$username", username, name, "https://chat.example.com/avatar/$username", PresenceStatus.ONLINE), directRid)

fun results(
    rooms: List<FoundRoom> = emptyList(),
    people: List<FoundPerson> = emptyList(),
    complete: Boolean = true,
    retryAfterMs: ULong? = null,
) = FindResults(rooms, people, complete, retryAfterMs)

/** The room list search's people and rooms (`Account.find`): which answer is shown, and its rows. */
class FindTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)

    /** Every text asked, in order; a call waits for its text's gate when one is set (not cancellable, as a call that answers late). */
    private val asked = CopyOnWriteArrayList<String>()
    private val answered = CopyOnWriteArrayList<String>()
    private val gates = ConcurrentHashMap<String, CompletableDeferred<Unit>>()
    @Volatile private var answer: (String) -> FindResults = { t -> results(people = listOf(foundPerson(t))) }

    @After
    fun stop() = scope.cancel()

    private fun search(pauseMs: Long = 20) = FindSearch(scope, pauseMs, { text ->
        asked += text
        gates[text]?.let { g -> withContext(NonCancellable) { g.await() } }
        try {
            answer(text)
        } finally {
            answered += text
        }
    }, {})

    // The sections

    @Test
    fun theSectionsLeaveOutWhatTheListShows() {
        val r = results(
            rooms = listOf(foundRoom("listed"), foundRoom("hidden", hidden = true), foundRoom("open", joined = false), foundRoom("old", archived = true)),
            people = listOf(foundPerson("ann"), foundPerson("bob", directRid = "dm-bob"), foundPerson("cat", directRid = "dm-cat")),
        )
        // The list shows "listed" and bob's direct room; cat's is hidden (not in the list).
        val s = FindRules.sections(r) { it == "listed" || it == "dm-bob" }
        assertEquals(listOf("ann", "cat"), s.people.map { it.username })
        assertEquals(listOf("hidden", "open", "old"), s.rooms.map { it.rid })
        assertEquals(FindSections.EMPTY, FindRules.sections(null) { false })
    }

    @Test
    fun otherRoomsAreOnlyHiddenArchivedOrNotJoinedTheUsersOwnGoWithTheList() {
        val r = results(
            rooms = listOf(foundRoom("own"), foundRoom("hidden", hidden = true), foundRoom("open", joined = false), foundRoom("listed")),
        )
        val s = FindRules.sections(r) { it == "listed" }
        // A visible room of the user's own the list's filter did not show: with the list's rows.
        assertEquals(listOf("own"), s.mine.map { it.rid })
        assertEquals(listOf("hidden", "open"), s.rooms.map { it.rid })
        val lines = SearchLines.of(ListContent.NothingFound, FindState("a", r), "a") { it == "listed" }
        // "Search messages" before the server's rows, its own rooms too: nothing lands above it later.
        assertEquals(listOf("find:messages", "f:r:own", "find:rooms", "f:r:hidden", "f:r:open"), lines.map { it.key })
    }

    @Test
    fun aRepeatedPersonOrRoomIsShownOnce() {
        // The server's search may send one row twice: the list's keys must stay one per row.
        val r = results(
            rooms = listOf(foundRoom("X", joined = false), foundRoom("own"), foundRoom("X", joined = false), foundRoom("own")),
            people = listOf(foundPerson("ann"), foundPerson("bob"), foundPerson("ann")),
        )
        val s = FindRules.sections(r) { false }
        assertEquals(listOf("ann", "bob"), s.people.map { it.username })
        assertEquals(listOf("X"), s.rooms.map { it.rid })
        assertEquals(listOf("own"), s.mine.map { it.rid })
        val keys = SearchLines.of(ListContent.NothingFound, FindState("a", r), "a") { false }.map { it.key }
        assertEquals(keys.distinct(), keys)
    }

    @Test
    fun aPersonWithADirectRoomTheListShowsIsNotOffered() {
        // The direct room made a moment ago: the old answer still lists the person, without its rid.
        val r = results(people = listOf(foundPerson("zara"), foundPerson("ann")))
        val s = FindRules.sections(r, partner = { it == "zara" }) { false }
        assertEquals(listOf("ann"), s.people.map { it.username })
        val view = RoomListView.of(
            snapshot(3u, "", section("dms", row("D1", kind = io.github.sokolcloud.rustket.ffi.RoomKind.Direct, roomName = "zara"))),
            emptySet(),
        )
        assertTrue(view.directWith("zara"))
        assertFalse(view.directWith("ann"))
        val lines = SearchLines.of(ListContent.NothingFound, FindState("a", r), "a", partner = view::directWith) { false }
        assertEquals(listOf("find:messages", "find:people", "f:p:ann"), lines.map { it.key })
    }

    @Test
    fun theSearchIsAskedAgainWhenTheListComesBackToTheFront() = runBlocking<Unit> {
        val s = search()
        s.typed("zara")
        val first = s.state.await("answered") { it.results != null && !it.asking }
        // Back from the room opened from it: asked again once, its rows kept until the answer.
        gates["zara"] = CompletableDeferred()
        answer = { results(rooms = listOf(foundRoom("dm"))) }
        s.again()
        waitUntil("asked again") { asked.size == 2 }
        assertEquals(first.results, s.state.value.results)
        assertTrue(s.state.value.asking)
        gates["zara"]!!.complete(Unit)
        val st = s.state.await("new answer") { !it.asking }
        assertEquals(listOf("dm"), st.results!!.rooms.map { it.rid })
        assertEquals(listOf("zara", "zara"), asked.toList())
        // Nothing to ask for an empty search.
        s.close()
        s.again()
        assertEquals(FindState.NONE, s.state.value)
    }

    @Test
    fun theListIsInFrontWhenNothingIsOverIt() {
        val nav = NavState(selected = "S")
        assertEquals("S", ScreenRules.listInFront(nav))
        assertNull(ScreenRules.listInFront(nav.copy(room = OpenRoom("S", "R"))))
        assertNull(ScreenRules.listInFront(nav.copy(opening = OpenTarget("S", AppTarget.Room("R"), "", 1))))
        assertNull(ScreenRules.listInFront(nav.copy(directory = "S")))
        assertNull(ScreenRules.listInFront(nav.copy(create = OpenNew("S", NewKind.DIRECT))))
        assertNull(ScreenRules.listInFront(nav.copy(accountScreen = "S")))
        // Another workspace's room is not over this list.
        assertEquals("S", ScreenRules.listInFront(nav.copy(room = OpenRoom("T", "R"))))
        assertNull(ScreenRules.listInFront(NavState()))
    }

    @Test
    fun aRowsTargetTitleAndMark() {
        val ann = FindRules.person(foundPerson("ann"))
        assertEquals(AppTarget.User("ann"), ann.target)
        assertEquals("Name ann", ann.title)
        assertEquals("ann", FindRules.person(foundPerson("ann", name = " ")).title)
        val room = FindRules.room(foundRoom("R1", joined = false))
        assertEquals(AppTarget.Room("R1"), room.target)
        assertEquals("quick_switcher.not_joined", FindRules.mark(room)?.key)
        assertEquals("quick_switcher.hidden", FindRules.mark(FindRules.room(foundRoom("R", hidden = true)))?.key)
        assertEquals("quick_switcher.archived", FindRules.mark(FindRules.room(foundRoom("R", hidden = true, archived = true)))?.key)
        assertNull(FindRules.mark(FindRules.room(foundRoom("R"))))
    }

    @Test
    fun theLinesAreTheOwnRowsThenPeopleThenRoomsOfThisTextOnly() {
        val find = FindState("an", results(rooms = listOf(foundRoom("X", joined = false)), people = listOf(foundPerson("ann"))))
        val lines = SearchLines.of(ListContent.NothingFound, find, " an ") { false }
        assertEquals(
            // "Search messages" first with no own row: the search of every room with this text.
            listOf("find:messages", "find:people", "f:p:ann", "find:rooms", "f:r:X"),
            lines.map { it.key },
        )
        // A previous text's rows never show under a newer one: the newer one is being asked.
        val newer = SearchLines.of(ListContent.NothingFound, find, "ann") { false }
        assertEquals(listOf(SearchItem.Messages("ann"), SearchItem.Asking), newer)
        // The own list's rows keep their place: "Search messages" comes after them, above the server's rows.
        val own = RoomListView.of(snapshot(4u, "an", section("channels", row("an1"), row("an2"))), emptySet())
        val withOwn = SearchLines.of(ListContent.Rooms(own), find, "an") { false }
        assertEquals(own.items.map { it.key } + listOf("find:messages", "find:people"), withOwn.take(own.items.size + 2).map { it.key })
        val withMine = SearchLines.of(ListContent.Rooms(own), FindState("an", results(rooms = listOf(foundRoom("mine")))), "an") { false }
        assertEquals(own.items.map { it.key } + listOf("find:messages", "f:r:mine"), withMine.map { it.key })
        // The own list still computing for this text: its line, and no "Search messages" until its rows settle.
        val waiting = SearchLines.of(ListContent.Searching, find, "an") { false }
        assertEquals(SearchItem.Waiting, waiting.first())
        assertTrue(waiting.none { it is SearchItem.Messages })
        assertTrue(SearchLines.of(ListContent.Loading, find, "an") { false }.none { it is SearchItem.Messages })
    }

    @Test
    fun theLinesSayWhatIsMissingOrThatNothingWasFound() {
        assertEquals(listOf(SearchItem.Messages("a"), SearchItem.Asking), SearchLines.of(ListContent.NothingFound, FindState("a", asking = true), "a") { false })
        assertEquals(
            listOf(SearchItem.Messages("a"), SearchItem.Partial(canRetry = false)),
            SearchLines.of(ListContent.NothingFound, FindState("a", results(complete = false), partial = true), "a") { false },
        )
        assertEquals(listOf(SearchItem.Messages("a"), SearchItem.Nothing), SearchLines.of(ListContent.NothingFound, FindState("a", results()), "a") { false })
        // A text the facade does not take is not asked: nothing found (and no "Search messages").
        val long = "x".repeat(FindRules.MAX_TEXT + 1)
        assertEquals(listOf(SearchItem.Nothing), SearchLines.of(ListContent.NothingFound, FindState(long), long) { false })
    }

    // Which answer is shown

    @Test
    fun anAnswerForAnOlderTextIsNeverShown() = runBlocking<Unit> {
        val s = search()
        gates["a"] = CompletableDeferred()
        gates["ab"] = CompletableDeferred()
        s.typed("a")
        waitUntil("a asked") { asked.contains("a") }
        s.typed("ab")
        // The old rows go at once; the new text is being asked (its answer held).
        assertEquals(FindState("ab", asking = true), s.state.value)
        gates["ab"]!!.complete(Unit)
        s.state.await("ab answered") { it.text == "ab" && it.results != null }
        // The call for "a" answers late: still "ab"'s rows.
        gates["a"]!!.complete(Unit)
        waitUntil("a answered") { answered.contains("a") }
        val st = s.state.await("after the late answer") { !it.asking }
        assertEquals("ab", st.text)
        assertEquals(listOf("ab"), st.results!!.people.map { it.user.username })
    }

    @Test
    fun typingGoesOutOnceItPausesAndTheSameTextIsNotAskedAgain() = runBlocking<Unit> {
        val s = search(pauseMs = 200)
        s.typed("a")
        s.typed("an")
        s.typed("ann")
        val shown = s.state.await("answered") { it.text == "ann" && it.results != null && !it.asking }
        // The last text was asked, and only once (a slow machine may let an earlier one out too).
        assertEquals("ann", asked.last())
        assertEquals(1, asked.count { it == "ann" })
        assertEquals(listOf("ann"), shown.results!!.people.map { it.user.username })
        val count = asked.size
        // The same text again (spaces aside): the rows stay, nothing is asked.
        s.typed(" ann ")
        assertEquals(shown, s.state.value)
        s.close()
        assertEquals(count, asked.size)
        assertEquals(FindState.NONE, s.state.value)
    }

    @Test
    fun aCancelledAnswerForTheTextOnScreenOffersRetryNeverNothingFound() = runBlocking<Unit> {
        answer = { throw FfiException.Cancelled() }
        val s = search()
        s.typed("a")
        waitUntil("answered") { answered.size == 1 }
        val st = s.state.await("not asking") { !it.asking }
        assertEquals(FindState("a", partial = true, canRetry = true), st)
        assertEquals(listOf(SearchItem.Messages("a"), SearchItem.Partial(canRetry = true)), SearchLines.of(ListContent.NothingFound, st, "a") { false })
        answer = { t -> results(people = listOf(foundPerson(t))) }
        s.retry()
        val again = s.state.await("answered") { it.results != null && !it.asking }
        assertEquals(listOf("a"), again.results!!.people.map { it.user.username })
        assertFalse(again.partial)
    }

    @Test
    fun aPartialAnswerShowsItsRowsAndRetryOnlyAfterTheWaitNeverByItself() = runBlocking<Unit> {
        answer = { results(rooms = listOf(foundRoom("own")), complete = false, retryAfterMs = 300u) }
        val s = search()
        s.typed("a")
        val st = s.state.await("partial") { it.partial }
        assertEquals(listOf("own"), st.results!!.rooms.map { it.rid })
        assertFalse(st.canRetry)
        // Before the wait is over a retry does nothing.
        s.retry()
        s.state.await("retry allowed") { it.canRetry }
        assertEquals(1, asked.size)
        answer = { results(rooms = listOf(foundRoom("own")), people = listOf(foundPerson("ann"))) }
        s.retry()
        val done = s.state.await("complete") { !it.asking && !it.partial }
        assertEquals(2, asked.size)
        assertEquals(listOf("ann"), done.results!!.people.map { it.user.username })
    }

    @Test
    fun aFailureIsAPartialAnswerWithRetry() = runBlocking<Unit> {
        answer = { throw FfiException.Network("down") }
        val s = search()
        s.typed("a")
        val st = s.state.await("partial") { it.partial }
        assertTrue(st.canRetry)
        assertNull(st.results)
    }

    @Test
    fun aTextTheFacadeRefusesIsNotAsked() = runBlocking<Unit> {
        val s = search(pauseMs = 1)
        val long = "é".repeat(FindRules.MAX_TEXT + 1)
        s.typed(long)
        assertEquals(FindState(long), s.state.value)
        // Within the limit in characters (not in bytes): asked.
        val most = "é".repeat(FindRules.MAX_TEXT)
        s.typed(most)
        s.state.await("answered") { it.results != null }
        assertEquals(listOf(most), asked.toList())
    }
}
