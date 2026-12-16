package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.InviteFailure
import io.github.sokolcloud.rustket.ffi.InviteOutcome
import io.github.sokolcloud.rustket.ffi.InviteStop
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.waitUntil
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.job
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withContext
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * "Add users" (`Room.invite`): the picker's limit and its stale answers, one send per tap, each
 * name of the outcome where it belongs, "Try again" with exactly the names not tried after the
 * rate limit's wait (virtual time), the call carried to its end when the screen is left, the
 * members asked again, nothing sent by itself.
 */
class AddPeopleTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    /** The app's scope: the invite runs here, not in the screen's. */
    private val appScope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val asked = CopyOnWriteArrayList<String>()
    private val findGates = ConcurrentHashMap<String, CompletableDeferred<Unit>>()
    private val invites = CopyOnWriteArrayList<List<String>>()
    private val posted = CopyOnWriteArrayList<LocalizedText>()
    private val refreshed = AtomicInteger()
    @Volatile private var inviteAnswer: (List<String>) -> InviteOutcome = { InviteOutcome(it, emptyList(), null) }
    @Volatile private var inviteGate: CompletableDeferred<Unit>? = null

    /** Virtual time: each wait of the rate limit is one step the test lets pass. */
    private val steps = Channel<Pair<Long, CompletableDeferred<Unit>>>(Channel.UNLIMITED)

    @After
    fun stop() {
        scope.cancel()
        appScope.cancel()
    }

    /** The scope of the last model made (its searches run there). */
    private lateinit var modelScope: CoroutineScope

    private fun model() = AddPeopleModel(
        OpenRoom("srv", "R"),
        CoroutineScope(scope.coroutineContext + SupervisorJob()).also { modelScope = it },
        0,
        { t ->
            asked += t
            findGates[t]?.let { g -> withContext(NonCancellable) { g.await() } }
            results(people = listOf(foundPerson(t.removePrefix("@"))))
        },
        {},
        me = { "me" },
        invite = { names ->
            invites += names
            // As the facade's call: a cancelled caller stops waiting (the call itself goes on).
            inviteGate?.await()
            inviteAnswer(names)
        },
        actionScope = appScope,
        post = { posted += it },
        membersChanged = { refreshed.incrementAndGet() },
        sleep = { ms ->
            val passed = CompletableDeferred<Unit>()
            steps.send(ms to passed)
            passed.await()
        },
    )

    private fun person(u: String) = Chosen(u, "Name $u")

    /** Chooses [names] in the picker. */
    private fun AddPeopleModel.choose(vararg names: String) = names.forEach { assertTrue(picker.choose(person(it))) }

    private suspend fun AddPeopleModel.ended() = state.await("ended") { !it.busy && (it.report != null || it.error != null) }

    // The picker

    @Test
    fun thePickerTakesAtMostFiftyPeople() {
        val m = model()
        assertEquals(50, InviteRules.MAX_INVITES)
        for (i in 1..50) assertTrue(m.picker.choose(person("u$i")))
        assertFalse(m.picker.choose(person("u51")))
        assertTrue(m.picker.full)
        assertEquals(50, m.picker.chosen.value.size)
        // A chip taken off makes room again.
        m.picker.remove("u7")
        assertTrue(m.picker.choose(person("u51")))
    }

    @Test
    fun anAnswerForAnOlderTextIsNeverShown() = runBlocking<Unit> {
        val m = model()
        findGates["@an"] = CompletableDeferred()
        m.picker.type("an")
        waitUntil("asked") { "@an" in asked }
        m.picker.type("ann")
        val s = m.picker.search.state.await("its own answer") { it.text == "@ann" && it.results != null }
        // The late answer for "an" comes now (its call ends): the lines stay those of "ann".
        findGates["@an"]!!.complete(Unit)
        modelScope.coroutineContext.job.children.toList().forEach { it.join() }
        val lines = PickerLines.of(m.picker.search.state.value, m.picker.typed.value, emptyList(), "me")
        assertEquals(listOf("p:ann"), lines.map { it.key })
        assertEquals("@ann", s.text)
        // A blank or one-letter text asks nothing (the find screen's rule).
        assertFalse(FindRules.askable(NewRules.query(" ")))
    }

    // Adding

    @Test
    fun addSendsTheChosenOnceAndShowsEachNameWhereItBelongs() = runBlocking<Unit> {
        val m = model()
        m.choose("a", "b", "c", "d", "e", "f", "g")
        inviteGate = CompletableDeferred()
        inviteAnswer = {
            InviteOutcome(
                added = listOf("a"),
                failed = listOf(InviteFailure("b", Refusal.UNKNOWN_USER), InviteFailure("c", Refusal.NOT_ALLOWED), InviteFailure("d", Refusal.OTHER)),
                stopped = InviteStop(ErrorInfo(ErrorKind.Network, "lost"), unsure = "e", notTried = listOf("f", "g")),
            )
        }
        m.add()
        m.state.await("busy") { it.busy }
        waitUntil("sent") { invites.size == 1 }
        // While it runs: neither Add nor Try again sends.
        m.add()
        m.tryAgain()
        inviteGate!!.complete(Unit)
        val r = m.ended().report!!
        assertEquals(listOf(listOf("a", "b", "c", "d", "e", "f", "g")), invites.toList())
        assertEquals(listOf(person("a")), r.added)
        assertEquals(
            listOf(
                person("b") to text("mobile.refusal.unknown_user"),
                person("c") to text("mobile.invite.not_allowed"),
                person("d") to text("mobile.invite.refused"),
            ),
            r.failed,
        )
        assertEquals(text("errors.network"), r.stopped)
        assertEquals(person("e"), r.unsure)
        assertEquals(listOf(person("f"), person("g")), r.notTried)
        assertNull(r.waitMs)
        for (t in r.failed.map { it.second } + listOfNotNull(r.stopped)) assertResolvable(t)
        assertResolvable(text("mobile.invite.stopped", "why" to r.stopped!!))
        // Every name sent has its place: the chips are empty; the members are asked again (somebody was added).
        assertTrue(m.picker.chosen.value.isEmpty())
        assertEquals(1, refreshed.get())
        assertTrue(posted.isEmpty())
    }

    @Test
    fun tryAgainSendsExactlyTheNamesNotTriedOnceTheWaitHasPassed() = runBlocking<Unit> {
        val m = model()
        m.choose("a", "b", "c")
        inviteAnswer = { names ->
            if (names.size == 3) {
                InviteOutcome(listOf("a"), emptyList(), InviteStop(ErrorInfo(ErrorKind.RateLimited(2_500u), null), unsure = null, notTried = listOf("b", "c")))
            } else {
                InviteOutcome(names, emptyList(), null)
            }
        }
        m.add()
        val first = m.ended()
        assertEquals(text("mobile.invite.rate_limited"), first.report!!.stopped)
        assertEquals(2_500L, first.report!!.waitMs)
        assertEquals(2_500L, first.waitLeftMs)
        assertResolvable(InviteRules.waitLine(first.waitLeftMs))
        // Before the wait has passed a tap sends nothing.
        m.tryAgain()
        // Virtual time: a second, a second, the half second left.
        val waited = mutableListOf<Long>()
        while (waited.sum() < 2_500L) {
            val (ms, passed) = steps.receive()
            m.tryAgain()
            waited += ms
            passed.complete(Unit)
            m.state.await("the wait counted down") { it.waitLeftMs == 2_500L - waited.sum() }
        }
        assertEquals(listOf(1_000L, 1_000L, 500L), waited)
        assertEquals(1, invites.size)
        m.tryAgain()
        m.state.await("added") { !it.busy && it.report?.stopped == null }
        // Exactly the names not tried, once; a second tap has nothing left to send.
        m.tryAgain()
        assertEquals(listOf(listOf("a", "b", "c"), listOf("b", "c")), invites.toList())
        assertEquals(listOf(person("b"), person("c")), m.state.value.report!!.added)
    }

    /** Lets the rate limit's wait shown now pass, step by step (virtual time). */
    private suspend fun AddPeopleModel.passTheWait() {
        while (state.value.waitLeftMs > 0) {
            val left = state.value.waitLeftMs
            val (ms, passed) = steps.receive()
            passed.complete(Unit)
            state.await("the wait counted down") { it.waitLeftMs == left - ms }
        }
    }

    @Test
    fun aNameChosenIsAlwaysSentAChipOrNotAddedYetWhateverTheOrderOfTaps() = runBlocking<Unit> {
        // The server tries the first [budget] names of a call and stops at the rate limit before the rest.
        var budget = 0
        val tried = CopyOnWriteArrayList<String>()
        inviteAnswer = { names ->
            val k = budget
            tried += names.take(k)
            val rest = names.drop(k)
            InviteOutcome(names.take(k), emptyList(), if (rest.isEmpty()) null else InviteStop(ErrorInfo(ErrorKind.RateLimited(1_500u), null), null, rest))
        }
        val chosen = mutableSetOf<String>()
        fun AddPeopleModel.pick(vararg names: String) {
            choose(*names)
            chosen += names
        }

        // Every name the user chose is at this moment tried by the server, a chip, or "not added yet".
        fun AddPeopleModel.holds(step: String) {
            val shown = state.value.report?.notTried.orEmpty().map { it.username }
            val chips = picker.chosen.value.map { it.username }
            val lost = chosen.filter { it !in tried && it !in chips && it !in shown }
            assertTrue("$step: ${lost.size} names never tried and no longer shown", lost.isEmpty())
        }

        val m = model()
        // A stop with names not tried.
        m.pick("a", "b", "c")
        budget = 1
        m.add()
        m.state.await("stopped") { !it.busy && it.waitLeftMs > 0 }
        m.holds("after the first stop")
        // Add during the wait: refused, the new chip stays.
        m.pick("d")
        m.add()
        m.holds("after Add during the wait")
        m.passTheWait()
        // Add after the wait with new chips, which stops again: the earlier names stay, after its own.
        m.pick("e")
        budget = 1
        m.add()
        m.state.await("stopped again") { !it.busy && invites.size == 2 && it.waitLeftMs > 0 }
        m.holds("after a second stop")
        assertEquals(listOf("e", "b", "c"), m.state.value.report!!.notTried.map { it.username })
        // Try again once the wait has passed, which stops once more: what it did not send stays too.
        m.passTheWait()
        budget = 1
        m.tryAgain()
        m.state.await("stopped a third time") { !it.busy && invites.size == 3 && it.waitLeftMs > 0 }
        m.holds("after Try again stopped")
        m.passTheWait()
        // An error with no outcome keeps both the chips and the names not tried.
        val before = inviteAnswer
        inviteAnswer = { throw FfiException.NotConnected() }
        m.pick("f")
        m.add()
        m.state.await("not connected") { !it.busy && it.error != null }
        m.holds("after an error")
        inviteAnswer = before
        // Add again, then Try again: everything is sent.
        budget = 10
        m.add()
        m.state.await("f added") { !it.busy && invites.size == 5 }
        m.holds("after Add")
        m.tryAgain()
        m.state.await("all added") { !it.busy && invites.size == 6 }
        m.holds("at the end")
        assertTrue(m.state.value.report!!.notTried.isEmpty())
        appScope.coroutineContext.job.children.toList().forEach { it.join() }
        // Each call as the user tapped it: Add during the wait sent nothing.
        assertEquals(
            listOf(listOf("a", "b", "c"), listOf("d", "e"), listOf("e", "b", "c"), listOf("f"), listOf("f"), listOf("b", "c")),
            invites.toList(),
        )
        assertEquals(chosen, tried.toSet())
    }

    @Test
    fun anErrorWithNothingAskedKeepsTheChipsAndANotKnownOneSaysPeopleMayHaveBeenAdded() = runBlocking<Unit> {
        val m = model()
        m.choose("a", "b")
        inviteAnswer = { throw FfiException.NotConnected() }
        m.add()
        val s = m.ended()
        assertEquals(text("mobile.invite.none_added", "why" to text("mobile.invite.not_connected")), s.error)
        assertResolvable(s.error!!)
        assertEquals(listOf("a", "b"), m.picker.chosen.value.map { it.username })
        assertEquals(0, refreshed.get())
        // A failure that may have come after some were added: said so, the members asked again.
        inviteAnswer = { throw FfiException.Timeout() }
        m.add()
        m.state.await("unsure") { !it.busy && it.error == text("mobile.invite.unsure_all") }
        assertEquals(1, refreshed.get())
        assertEquals(2, invites.size)
    }

    @Test
    fun aCallLeftBeforeItsEndGoesOnAndTheRoomsScreenSaysHowItEnded() = runBlocking<Unit> {
        val cases = listOf(
            InviteOutcome(listOf("a", "b"), emptyList(), null) to text("room_panel.users_added"),
            InviteOutcome(listOf("a"), listOf(InviteFailure("b", Refusal.UNKNOWN_USER)), null) to
                text("mobile.invite.partly", "added" to 1, "total" to 2),
            // A name whose outcome is not known is said as maybe added, not as not added.
            InviteOutcome(emptyList(), emptyList(), InviteStop(ErrorInfo(ErrorKind.Timeout, null), unsure = "a", notTried = listOf("b"))) to
                text("mobile.invite.partly_unsure", "added" to 0, "total" to 2),
        )
        for ((outcome, said) in cases) {
            posted.clear()
            invites.clear()
            val m = model()
            m.choose("a", "b")
            inviteGate = CompletableDeferred()
            inviteAnswer = { outcome }
            m.add()
            waitUntil("sent") { invites.size == 1 }
            // The screen is left: its model closes, the call goes on.
            m.close()
            inviteGate!!.complete(Unit)
            waitUntil("said") { posted.isNotEmpty() }
            assertEquals(listOf(said), posted.toList())
            assertResolvable(said)
            assertEquals(1, invites.size)
        }
        inviteGate = null
    }

    @Test
    fun aScreenOpenedAgainSendsNothingByItself() = runBlocking<Unit> {
        val m = model()
        m.choose("a")
        inviteGate = CompletableDeferred()
        m.add()
        waitUntil("sent") { invites.size == 1 }
        // Restored (a process death, or the screen opened again): idle, empty, nothing sent.
        val again = model()
        assertFalse(again.state.value.busy)
        assertTrue(again.picker.chosen.value.isEmpty())
        again.add()
        again.tryAgain()
        inviteGate!!.complete(Unit)
        m.ended()
        appScope.coroutineContext.job.children.toList().forEach { it.join() }
        assertEquals(1, invites.size)
    }

    @Test
    fun theStateWritesOutNoName() = runBlocking<Unit> {
        val m = model()
        m.picker.choose(Chosen("secretuser", "Secret Name"))
        inviteAnswer = { InviteOutcome(emptyList(), listOf(InviteFailure("secretuser", Refusal.UNKNOWN_USER)), null) }
        m.add()
        val s = m.ended()
        for (written in listOf(s.toString(), m.toString(), s.report.toString())) {
            assertFalse(written, written.contains("secret", ignoreCase = true))
        }
    }
}
