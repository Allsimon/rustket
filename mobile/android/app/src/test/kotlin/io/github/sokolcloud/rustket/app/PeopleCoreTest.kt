package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.HostLibrary
import io.github.sokolcloud.rustket.RestStub
import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.Account
import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.MembersPage
import io.github.sokolcloud.rustket.ffi.NameCheck
import io.github.sokolcloud.rustket.ffi.NewRoom
import io.github.sokolcloud.rustket.ffi.RoomKind
import io.github.sokolcloud.rustket.ffi.RoomObserver
import io.github.sokolcloud.rustket.ffi.Rustket
import io.github.sokolcloud.rustket.ffi.UserCard
import io.github.sokolcloud.rustket.ffi.UserRef
import io.github.sokolcloud.rustket.waitUntil
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

/**
 * [AppCore]'s people over a real `Rustket` and the REST stub, with the rooms on fake handles and
 * the cards from a fake `user_card`: the members over a room's details on its handle, a card from
 * a member, a mention (a room's mention still opens the room), a direct room's partner and the
 * directory; "Message" opening the direct room over what was on screen and Back returning to it as
 * it was, or asking by user name; one's own card without it; a card closed by any change of the
 * navigation, its call cancelled.
 */
class PeopleCoreTest {
    private val stubs = CopyOnWriteArrayList<RestStub>()
    private val rustkets = CopyOnWriteArrayList<Rustket>()
    private val rooms = ConcurrentHashMap<String, FakeRoom>()
    private val targets = CopyOnWriteArrayList<AppTarget>()
    /** Every `user_card` asked: "id:<id>|<rid or ->" or "name:<user name>|<rid or ->". */
    private val cards = CopyOnWriteArrayList<String>()
    private val cancelledCards = CopyOnWriteArrayList<String>()
    @Volatile private var cardAnswer: suspend (UserRef, String?) -> UserCard = { _, _ -> userCard() }
    private lateinit var core: AppCore

    private val calls = object : StartCalls {
        override suspend fun openTarget(account: Account, target: AppTarget, observer: RoomObserver): RoomHandle {
            targets += target
            val rid = when (target) {
                is AppTarget.Room -> target.rid
                is AppTarget.User -> "dm-${target.username}"
                else -> throw FfiException.UnknownRoom()
            }
            return room(rid).also { it.observer = observer }
        }

        override suspend fun createRoom(account: Account, room: NewRoom): String = throw AssertionError("no create")

        override suspend fun checkRoomName(account: Account, name: String): NameCheck = throw AssertionError("no check")

        override suspend fun userCard(account: Account, who: UserRef, rid: String?): UserCard {
            val k = (if (who is UserRef.Id) "id:${who.userId}" else "name:${(who as UserRef.Username).username}") + "|" + (rid ?: "-")
            cards += k
            try {
                return cardAnswer(who, rid)
            } catch (e: CancellationException) {
                cancelledCards += k
                throw e
            }
        }
    }

    private fun room(rid: String): FakeRoom = rooms.getOrPut(rid) { FakeRoom().apply { roomId = rid } }

    @Before
    fun assume() {
        HostLibrary.assume()
        HostLibrary.assumeNoProxyFor127()
    }

    @After
    fun stop() {
        try {
            rustkets.forEach { it.close() }
        } finally {
            stubs.forEach { it.close() }
        }
    }

    private suspend fun signedIn(): String {
        val s = RestStub().apply {
            route("POST", "/api/v1/login", RestStub.Reply.fixture(200, "login_success.json"))
            route("POST", "/api/v1/logout", RestStub.Reply.json(200, """{"status":"success","data":{}}"""))
        }.also { stubs += it }
        val r = Rustket.withMemorySecrets(HostLibrary.tempDirs()).also { rustkets += it }
        core = AppCore(
            r,
            debug = false,
            clock = { System.nanoTime() / 1_000_000 },
            log = {},
            searchPauseMs = 20,
            messageSearchPauseMs = 20,
            startCalls = calls,
        )
        core.launch()
        // As an activity's start: the core starts suspended (a process may be started for a push).
        core.toForeground()
        core.lifecycle.state.await("started") { it == StartState.Started }
        core.probe(s.url).use { core.addServer(it) }
        val entry = core.accounts.value.single()
        entry.timed.await("options") { it.snapshot.phase is AccountPhase.SignedOut && it.snapshot.login?.options != null }
        core.loginPassword(entry.serverId, "alice", "alicepass")
        entry.timed.await("signed in") { it.snapshot.phase == AccountPhase.SignedIn }
        return entry.serverId
    }

    private suspend fun onScreen(id: String, rid: String): RoomSession {
        core.nav.await("room $rid") { it.room == OpenRoom(id, rid) && it.opening == null }
        val s = core.session.await("its session") { it?.key == OpenRoom(id, rid) }!!
        s.phase.await("open") { it == RoomPhase.Open }
        return s
    }

    private fun screen(): Screen = ScreenRules.decide(StartState.Started, core.nav.value, core.accounts.value.map { it.serverId }, AccountPhase.SignedIn, false)

    @Suppress("UNCHECKED_CAST")
    private suspend fun members(key: OpenRoom): MembersModel =
        core.panels.await("the members") { it[PanelKey(key, PanelKind.MEMBERS)] != null }[PanelKey(key, PanelKind.MEMBERS)] as MembersModel

    /** A at [rid] on screen with its details and its members over them, answered. */
    private suspend fun membersOf(id: String, rid: String): MembersModel {
        val key = OpenRoom(id, rid)
        room(rid).membersAnswer = { q -> MembersPage(listOf(memberRow("u-1", listOf("owner")), memberRow("u-2")), 2u, null).takeIf { q.offset == 0u } ?: MembersPage(emptyList(), 2u, null) }
        core.openTarget(id, AppTarget.Room(rid), rid)
        onScreen(id, rid)
        core.openDetails(key)
        core.openPanel(key, PanelKind.MEMBERS)
        assertEquals(Screen.Panel(id, rid, PanelKind.MEMBERS), screen())
        val m = members(key)
        m.state.await("members") { it.loaded && it.hits.size == 2 }
        return m
    }

    @Test
    fun theMembersAreAskedOnTheRoomsHandleAndAMembersCardOpensItsDirectRoomOverThem() = runBlocking<Unit> {
        val id = signedIn()
        val key = OpenRoom(id, "A")
        val m = membersOf(id, "A")
        assertEquals(listOf("members:0"), room("A").calls.filter { it.startsWith("members:") })
        assertEquals(2uL, m.state.value.total)
        m.position = 0 to 7
        // A tap on a member: their card by id, with the room.
        cardAnswer = { _, _ -> userCard(userId = "u-1", directRid = "D") }
        core.openCard(id, CardRules.ofMember(m.state.value.hits.first()), key.rid)
        val card = core.card.await("the card") { it != null }!!
        card.state.await("shown") { it.card != null }
        assertEquals(listOf("id:u-1|A"), cards.toList())
        // "Message": the direct room over the members; the card closes.
        core.messageFrom(card)
        assertNull(core.card.value)
        onScreen(id, "D")
        assertEquals(AppTarget.Room("D"), targets.last())
        // Back: the members as they were, the same model, nothing asked again.
        core.back(screen())
        assertEquals(Screen.Panel(id, "A", PanelKind.MEMBERS), screen())
        assertSame(m, core.panels.value[PanelKey(key, PanelKind.MEMBERS)])
        assertEquals(0 to 7, m.position)
        assertEquals(1, room("A").calls.count { it.startsWith("members:") })
        // Back to the details: the members' model ends.
        core.back(screen())
        assertEquals(Screen.Panel(id, "A", PanelKind.DETAILS), screen())
        core.panels.await("ended") { PanelKey(key, PanelKind.MEMBERS) !in it }
    }

    @Test
    fun withoutADirectRoomMessageAsksByUserNameAndOnesOwnCardHasNoAction() = runBlocking<Unit> {
        val id = signedIn()
        membersOf(id, "A")
        cardAnswer = { _, _ -> userCard(username = "bob", directRid = null) }
        core.openCard(id, UserRef.Id("u-2"), "A")
        val card = core.card.await("the card") { it != null }!!
        card.state.await("shown") { it.card != null }
        core.messageFrom(card)
        onScreen(id, "dm-bob")
        assertEquals(AppTarget.User("bob"), targets.last())
        core.back(screen())
        assertEquals(Screen.Panel(id, "A", PanelKind.MEMBERS), screen())

        // One's own card: "Message" does nothing, the card stays.
        cardAnswer = { _, _ -> userCard(isMe = true, directRid = "D") }
        core.openCard(id, UserRef.Id("u-me"), "A")
        val own = core.card.await("own card") { it != null && it !== card }!!
        own.state.await("shown") { it.card != null }
        val before = targets.size
        core.messageFrom(own)
        assertSame(own, core.card.value)
        assertEquals(before, targets.size)
        assertEquals(Screen.Panel(id, "A", PanelKind.MEMBERS), screen())
    }

    @Test
    fun aUsersMentionOpensTheirCardAndARoomsMentionStillOpensTheRoom() = runBlocking<Unit> {
        val id = signedIn()
        val key = OpenRoom(id, "A")
        core.openTarget(id, AppTarget.Room("A"), "A")
        onScreen(id, "A")
        val nav = core.nav.value
        core.tapMention(key, AppTarget.User("carol"), "@carol")
        val card = core.card.await("the card") { it != null }!!
        card.state.await("shown") { it.card != null }
        assertEquals(listOf("name:carol|A"), cards.toList())
        // The room stays on screen under the card.
        assertEquals(nav, core.nav.value)
        assertEquals(Screen.Room(id, "A"), screen())
        // A room's mention opens the room over this one (the card closes with the change).
        core.tapMention(key, AppTarget.Room("B"), "#b")
        onScreen(id, "B")
        core.card.await("closed by the change") { it == null }
        assertEquals(listOf(OpenRoom(id, "A")), core.nav.value.below.map { it.room })
        // An author's card is asked by id.
        core.openCard(id, CardRules.ofAuthor(io.github.sokolcloud.rustket.ffi.Author("u-9", "nin…", "Nina", null, false))!!, "B")
        core.card.await("the author's card") { it != null }!!.state.await("shown") { it.card != null }
        assertEquals("id:u-9|B", cards.last())
    }

    @Test
    fun aCardClosesWithAnyChangeOfTheNavigationAndItsCallIsCancelled() = runBlocking<Unit> {
        val id = signedIn()
        val key = OpenRoom(id, "A")
        core.openTarget(id, AppTarget.Room("A"), "A")
        onScreen(id, "A")
        cardAnswer = { _, _ -> awaitCancellation() }
        core.openCard(id, UserRef.Id("u-1"), "A")
        val first = core.card.await("the card") { it != null }!!
        waitUntil("asked") { cards.size == 1 }
        // Another card replaces it: the first call is cancelled.
        core.openCard(id, UserRef.Id("u-2"), "A")
        waitUntil("first cancelled") { "id:u-1|A" in cancelledCards }
        val second = core.card.value!!
        assertFalse(first === second)
        waitUntil("second asked") { cards.size == 2 }
        // The screen changes (the details open): the card closes, its call cancelled.
        core.openDetails(key)
        core.card.await("closed") { it == null }
        waitUntil("second cancelled") { "id:u-2|A" in cancelledCards }
        // Closed by the user (the sheet dismissed).
        cardAnswer = { _, _ -> userCard() }
        core.openCard(id, UserRef.Id("u-3"), "A")
        core.card.await("open") { it != null }!!.state.await("shown") { it.card != null }
        core.closeCard()
        assertNull(core.card.value)
    }

    @Test
    fun aDirectRoomsDetailsShowThePartnersCardAndMessageShowsTheRoom() = runBlocking<Unit> {
        val id = signedIn()
        val key = OpenRoom(id, "D")
        room("D").detailsAnswer = { roomDetails(name = "Dave", kind = RoomKind.Direct, dmUsername = "dave", memberCount = 2u) }
        core.openTarget(id, AppTarget.Room("D"), "D")
        onScreen(id, "D")
        // Not on the navigation: no card.
        assertNull(core.partnerCard(key, "dave"))
        core.openDetails(key)
        val d = core.panels.await("details") { it[PanelKey(key, PanelKind.DETAILS)] != null }[PanelKey(key, PanelKind.DETAILS)] as RoomDetailsModel
        d.state.await("read") { it.details != null }
        cardAnswer = { _, _ -> userCard(username = "dave", directRid = "D") }
        val card = core.partnerCard(key, "dave")!!
        // The same model while the details stay (a rotation).
        assertSame(card, core.partnerCard(key, "dave"))
        card.state.await("shown") { it.card != null }
        assertEquals(listOf("name:dave|D"), cards.toList())
        // "Message": this very room, in front of its details; Back returns to them.
        core.messageFrom(card)
        assertEquals(Screen.Room(id, "D"), screen())
        core.back(screen())
        assertEquals(Screen.Panel(id, "D", PanelKind.DETAILS), screen())
        assertSame(card, core.partnerCard(key, "dave"))
        // The details left: the card ends.
        core.back(screen())
        core.panels.await("ended") { it.isEmpty() }
        assertNull(core.partnerCard(key, "dave"))
        assertEquals(1, cards.size)
        // Left while its call runs: the call is cancelled.
        cardAnswer = { _, _ -> awaitCancellation() }
        core.openDetails(key)
        core.panels.await("details again") { it[PanelKey(key, PanelKind.DETAILS)] != null }
        assertFalse(core.partnerCard(key, "dave") === card)
        waitUntil("asked again") { cards.size == 2 }
        core.back(screen())
        waitUntil("cancelled") { "name:dave|D" in cancelledCards }
    }

    @Test
    fun aPersonOfTheDirectoryIsAskedByIdWithoutARoom() = runBlocking<Unit> {
        val id = signedIn()
        core.openDirectory(id)
        val who = CardRules.ofDirectory(dirRow("u-e", io.github.sokolcloud.rustket.ffi.DirectoryRowKind.User, username = "eve"))
        assertNotNull(who)
        cardAnswer = { _, _ -> userCard(username = "eve", directRid = null) }
        core.openCard(id, who!!, null)
        val card = core.card.await("the card") { it != null }!!
        card.state.await("shown") { it.card != null }
        assertEquals(listOf("id:u-e|-"), cards.toList())
        assertEquals(Screen.Directory(id), screen())
        core.messageFrom(card)
        onScreen(id, "dm-eve")
        // Back: the directory as it was.
        core.back(screen())
        assertEquals(Screen.Directory(id), screen())
        assertTrue(core.nav.value.below.isEmpty())
    }
}
