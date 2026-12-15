package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.Abilities
import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.DirectoryKind
import io.github.sokolcloud.rustket.ffi.DirectoryPage
import io.github.sokolcloud.rustket.ffi.DirectoryQuery
import io.github.sokolcloud.rustket.ffi.DirectoryRow
import io.github.sokolcloud.rustket.ffi.DirectoryRowKind
import io.github.sokolcloud.rustket.ffi.DirectorySort
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.RoomKind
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

fun dirRow(id: String, kind: DirectoryRowKind = DirectoryRowKind.Channel(false), username: String? = null, joined: Boolean = false) =
    DirectoryRow(id, kind, "title $id", id, username, "topic $id", 3u, null, 1_000L, "https://chat.example.com/avatar/room/$id", joined)

private val ALL = Abilities(createChannel = false, createPrivate = false, createDirect = false, directoryRooms = true, directoryPeople = true)

/** The directory: tabs by abilities, sorts, pages at the end once per reach, a new query dropping the old pages. */
class DirectoryTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val asked = CopyOnWriteArrayList<DirectoryQuery>()
    private val answered = CopyOnWriteArrayList<DirectoryQuery>()
    private val gates = ConcurrentHashMap<String, CompletableDeferred<Unit>>()

    /** A page of 2 rows named after the query, 6 rows in all; held by the gate of its key ([key]) when set. */
    @Volatile private var answer: (DirectoryQuery) -> DirectoryPage = { q ->
        val at = q.offset.toInt()
        val rows = (at until at + 2).map { dirRow("${q.kind}-${q.text}-$it") }
        DirectoryPage(rows, q.offset, 6u, (at + 2).toULong().takeIf { at + 2 < 6 })
    }

    private fun key(q: DirectoryQuery) = "${q.kind}|${q.text}|${q.sort}|${q.offset}"

    @After
    fun stop() = scope.cancel()

    private fun model(pauseMs: Long = 20) = DirectoryModel(CoroutineScope(scope.coroutineContext + SupervisorJob()), pauseMs, { q ->
        asked += q
        gates[key(q)]?.let { g -> withContext(NonCancellable) { g.await() } }
        try {
            answer(q)
        } finally {
            answered += q
        }
    }, {})

    @Test
    fun theTabsFollowTheAbilities() {
        val none = Abilities(false, false, false, false, false)
        assertFalse(DirectoryRules.offered(none))
        assertEquals(emptyList<DirectoryKind>(), DirectoryRules.tabs(none))
        assertEquals(listOf(DirectoryKind.CHANNELS, DirectoryKind.PEOPLE, DirectoryKind.TEAMS), DirectoryRules.tabs(ALL))
        assertEquals(listOf(DirectoryKind.PEOPLE, DirectoryKind.TEAMS), DirectoryRules.tabs(ALL.copy(directoryRooms = false)))
        assertEquals(listOf(DirectoryKind.CHANNELS, DirectoryKind.TEAMS), DirectoryRules.tabs(ALL.copy(directoryPeople = false)))
    }

    @Test
    fun theSortsAreTheKindsAndTheOrderIsTheDesktops() {
        assertEquals(listOf(DirectorySort.NAME, DirectorySort.USERNAME, DirectorySort.CREATED), DirectoryRules.sorts(DirectoryKind.PEOPLE))
        assertEquals(listOf(DirectorySort.NAME, DirectorySort.MEMBERS, DirectorySort.CREATED), DirectoryRules.sorts(DirectoryKind.TEAMS))
        assertFalse(DirectoryRules.choose(DirectorySort.NAME, true, DirectorySort.NAME))
        assertTrue(DirectoryRules.choose(DirectorySort.NAME, false, DirectorySort.NAME))
        assertFalse(DirectoryRules.choose(DirectorySort.NAME, true, DirectorySort.MEMBERS))
        assertTrue(DirectoryRules.choose(DirectorySort.CREATED, false, DirectorySort.USERNAME))
    }

    @Test
    fun aRowOpensItsRoomOrItsPerson() {
        assertEquals(AppTarget.Room("R"), DirectoryRules.target(dirRow("R")))
        assertEquals(AppTarget.Room("T"), DirectoryRules.target(dirRow("T", DirectoryRowKind.Team(true))))
        assertEquals(AppTarget.User("ann"), DirectoryRules.target(dirRow("U", DirectoryRowKind.User, username = "ann")))
        assertNull(DirectoryRules.target(dirRow("U", DirectoryRowKind.User)))
        assertEquals(RoomKind.Private, DirectoryRules.kind(dirRow("R", DirectoryRowKind.Channel(true))))
        assertEquals("@ann", DirectoryRules.subtitle(dirRow("U", DirectoryRowKind.User, username = "ann")))
        assertEquals("topic R", DirectoryRules.subtitle(dirRow("R")))
        assertEquals(listOf("directory.members"), DirectoryRules.counts(dirRow("R")).map { it.key })
        assertEquals(emptyList<String>(), DirectoryRules.counts(dirRow("U", DirectoryRowKind.User)).map { it.key })
    }

    @Test
    fun theFirstTabLoadsOnceTheAbilitiesAreKnownAndATabNoLongerAllowedGivesWay() = runBlocking<Unit> {
        val m = model()
        m.abilities(Abilities(false, false, false, false, false))
        assertTrue(asked.isEmpty())
        m.abilities(ALL)
        m.state.await("first page") { it.loaded }
        assertEquals(DirectoryKind.CHANNELS, asked.single().kind)
        m.abilities(ALL.copy(directoryRooms = false))
        val st = m.state.await("people") { it.tab == DirectoryKind.PEOPLE && it.loaded }
        assertEquals(listOf(DirectoryKind.PEOPLE, DirectoryKind.TEAMS), st.tabs)
        assertTrue(st.rows.all { it.id.startsWith("PEOPLE") })
    }

    @Test
    fun theNextPageIsAskedAtItsOffsetOncePerReachUntilThereIsNoMore() = runBlocking<Unit> {
        val m = model()
        m.abilities(ALL)
        m.state.await("first page") { it.loaded && !it.loading }
        val gate = CompletableDeferred<Unit>()
        gates["CHANNELS||NAME|2"] = gate
        m.reachedEnd()
        waitUntil("page 2 asked") { asked.size == 2 }
        // The same reach again while it loads: nothing more.
        m.reachedEnd()
        m.reachedEnd()
        gate.complete(Unit)
        m.state.await("page 2") { it.rows.size == 4 && !it.loading }
        assertEquals(listOf(0uL, 2uL), asked.map { it.offset })
        m.reachedEnd()
        val last = m.state.await("page 3") { it.rows.size == 6 && !it.loading }
        assertNull(last.nextOffset)
        m.reachedEnd()
        assertEquals(listOf(0uL, 2uL, 4uL), asked.map { it.offset })
        assertEquals(6L, last.total)
    }

    @Test
    fun aNewTextDropsTheOldPagesAndAnAnswerForAnOldQueryIsIgnored() = runBlocking<Unit> {
        val m = model()
        m.abilities(ALL)
        m.state.await("first page") { it.loaded && !it.loading }
        val gate = CompletableDeferred<Unit>()
        gates["CHANNELS||NAME|2"] = gate
        m.reachedEnd()
        waitUntil("page 2 asked") { asked.size == 2 }
        m.type("dev")
        m.state.await("dev") { it.loaded && !it.loading }
        // The old query's page answers late: not shown.
        gate.complete(Unit)
        waitUntil("old page answered") { answered.size == 3 }
        val st = m.state.await("settled") { !it.loading }
        assertEquals(listOf("CHANNELS-dev-0", "CHANNELS-dev-1"), st.rows.map { it.id })
        assertEquals("dev", asked.last().text)
    }

    @Test
    fun aSortOrATabIsANewFirstPage() = runBlocking<Unit> {
        val m = model()
        m.abilities(ALL)
        m.state.await("first page") { it.loaded && !it.loading }
        m.sort(DirectorySort.MEMBERS)
        m.state.await("members") { it.sort == DirectorySort.MEMBERS && it.loaded && !it.loading }
        assertEquals(DirectorySort.MEMBERS to false, asked.last().sort to asked.last().ascending)
        // A sort the kind does not offer is not asked.
        m.sort(DirectorySort.USERNAME)
        m.selectTab(DirectoryKind.PEOPLE)
        val st = m.state.await("people") { it.tab == DirectoryKind.PEOPLE && it.loaded && !it.loading }
        assertEquals(DirectorySort.NAME, st.sort)
        assertEquals(listOf(DirectorySort.NAME, DirectorySort.MEMBERS, DirectorySort.NAME), asked.map { it.sort })
        assertEquals(listOf(0uL, 0uL, 0uL), asked.map { it.offset })
    }

    @Test
    fun aFailureSaysSoWithRetryAfterTheWait() = runBlocking<Unit> {
        answer = { throw FfiException.RateLimited(300u) }
        val m = model()
        m.abilities(ALL)
        val failed = m.state.await("failed") { it.error != null }
        assertFalse(failed.canRetry)
        m.retry()
        m.state.await("retry allowed") { it.canRetry }
        assertEquals(1, asked.size)
        answer = { q -> DirectoryPage(listOf(dirRow("A")), q.offset, 1u, null) }
        m.retry()
        val st = m.state.await("loaded") { it.loaded && !it.loading }
        assertNull(st.error)
        assertEquals(listOf("A"), st.rows.map { it.id })
    }

    @Test
    fun theDirectoryIsAScreenOverTheListNeverSaved() {
        val nav = NavState(selected = "S", directory = "S")
        val decide = { n: NavState -> ScreenRules.decide(StartState.Started, n, listOf("S"), AccountPhase.SignedIn, false) }
        assertEquals(Screen.Directory("S"), decide(nav))
        // A room opened from it is over it; back returns to it.
        val room = nav.copy(room = OpenRoom("S", "R"))
        assertEquals(Screen.Room("S", "R"), decide(room))
        assertEquals(Screen.Directory("S"), decide(ScreenRules.back(room, Screen.Room("S", "R"))!!))
        assertEquals(Screen.Home("S"), decide(ScreenRules.back(nav, Screen.Directory("S"))!!))
        assertEquals(Screen.Home("S"), decide(SavedNav.of(nav).applyTo(NavState())))
    }

    @Test
    fun aRowAPageBringsAgainIsDroppedTheFirstKept() = runBlocking<Unit> {
        // The order shifted between two pages: page 2 starts with page 1's last row.
        answer = { q ->
            val rows = if (q.offset == 0uL) listOf(dirRow("A"), dirRow("B"), dirRow("B")) else listOf(dirRow("B", joined = true), dirRow("C"))
            DirectoryPage(rows, q.offset, 5u, if (q.offset == 0uL) 3uL else null)
        }
        val m = model()
        m.abilities(ALL)
        val first = m.state.await("first page") { it.loaded && !it.loading }
        assertEquals(listOf("A", "B"), first.rows.map { it.id })
        m.reachedEnd()
        val st = m.state.await("page 2") { it.rows.size == 3 && !it.loading }
        assertEquals(listOf("A", "B", "C"), st.rows.map { it.id })
        assertFalse(st.rows[1].joined)
        assertEquals(st.rows.map(DirectoryRules::key).distinct(), st.rows.map(DirectoryRules::key))
        // A person and a room may share an id: two kinds, two rows.
        assertEquals(2, DirectoryRules.append(listOf(dirRow("X")), listOf(dirRow("X", DirectoryRowKind.User, username = "x"))).size)
    }

    @Test
    fun theNextPageIsAskedOnlyOnceTheListOnScreenReachedItsEnd() {
        val page = DirectoryState(tab = DirectoryKind.CHANNELS, rows = (0 until 25).map { dirRow("R$it") }, nextOffset = 25uL, loaded = true)
        // Two items above the rows (search, sort), 25 rows, the end line: 28 items.
        assertFalse(DirectoryRules.reached(page, lastVisible = 12, laidOut = 28, before = 2))
        assertTrue(DirectoryRules.reached(page, lastVisible = 26, laidOut = 28, before = 2))
        assertTrue(DirectoryRules.reached(page, lastVisible = 27, laidOut = 28, before = 2))
        // The first page just landed, the layout still the one of the loading list (search,
        // sort, end line): no reach.
        assertFalse(DirectoryRules.reached(page, lastVisible = 2, laidOut = 3, before = 2))
        // Nothing while a page loads (the first, or the next), after a failure, or at the last page.
        assertFalse(DirectoryRules.reached(DirectoryState(tab = DirectoryKind.CHANNELS, loading = true), 2, 3, 2))
        assertFalse(DirectoryRules.reached(page.copy(loading = true), 27, 28, 2))
        assertFalse(DirectoryRules.reached(page.copy(error = text("errors.network")), 27, 28, 2))
        assertFalse(DirectoryRules.reached(page.copy(nextOffset = null), 27, 28, 2))
        assertFalse(DirectoryRules.reached(page, null, 28, 2))
    }

    @Test
    fun aNewQueryIsANewQueryNumberAFurtherPageIsNot() = runBlocking<Unit> {
        val m = model()
        m.abilities(ALL)
        val first = m.state.await("first page") { it.loaded && !it.loading }
        m.reachedEnd()
        val more = m.state.await("page 2") { it.rows.size == 4 && !it.loading }
        // The list goes back to its top for a new query only.
        assertEquals(first.query, more.query)
        m.sort(DirectorySort.MEMBERS)
        val sorted = m.state.await("sorted") { it.sort == DirectorySort.MEMBERS && it.loaded && !it.loading }
        assertTrue(sorted.query > first.query)
    }

    @Test
    fun theSearchTakesAtMostTheFacadesLongestText() = runBlocking<Unit> {
        val m = model(pauseMs = 1)
        m.abilities(ALL)
        m.state.await("first page") { it.loaded && !it.loading }
        m.type("é".repeat(FindRules.MAX_TEXT + 10))
        val st = m.state.await("asked") { it.text.isNotEmpty() && it.loaded && !it.loading }
        assertEquals("é".repeat(FindRules.MAX_TEXT), st.text)
        assertEquals("é".repeat(FindRules.MAX_TEXT), asked.last().text)
        assertNull(st.error)
    }

    @Test
    fun aPersonIsMarkedAsAPersonNeverJoined() {
        val person = dirRow("U", DirectoryRowKind.User, username = "ann", joined = true)
        assertFalse(DirectoryRules.joined(person))
        assertEquals("room_panel.role_user", DirectoryRules.kindText(person)?.key)
        assertTrue(DirectoryRules.joined(dirRow("R", joined = true)))
        assertNull(DirectoryRules.kindText(dirRow("R")))
    }
}
