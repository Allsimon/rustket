package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.ArchiveAction
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.waitUntil
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Archive, unarchive and delete on the details: offered only as the facade says (and not in the
 * room list's sheet), "Edit" by `actions.edit`, each asking first with a sentence that says what
 * happens and a button named for the action, busy while it runs, each outcome's sentence.
 */
class RoomAdminActionsTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val posted = CopyOnWriteArrayList<LocalizedText>()
    private val done = CopyOnWriteArrayList<RoomAction>()
    private val reads = AtomicInteger()

    @Volatile private var actAnswer: suspend (RoomAction) -> Unit = {}

    @After
    fun stop() = scope.cancel()

    private fun model() = RoomDetailsModel(
        OpenRoom("s", "R"),
        CoroutineScope(scope.coroutineContext + SupervisorJob(scope.coroutineContext[Job])),
        MutableStateFlow<ULong?>(null),
        read = {
            reads.incrementAndGet()
            roomDetails(actions = roomActions(archive = ArchiveAction.ARCHIVE, delete = true))
        },
        act = { actAnswer(it) },
        post = { posted += it },
        done = { done += it },
        log = {},
        actionScope = scope,
    )

    @Test
    fun eachIsOfferedOnlyAsTheFacadeSaysAndOnlyOnTheDetails() {
        val none = roomDetails(actions = roomActions(favorite = false, hide = false, leave = false))
        assertTrue(DetailsRules.actions(none, admin = true).isEmpty())
        assertFalse(DetailsRules.edit(none))
        val archive = roomDetails(actions = roomActions(favorite = false, hide = false, leave = false, archive = ArchiveAction.ARCHIVE, delete = true, edit = true))
        assertEquals(listOf(RoomAction.ARCHIVE, RoomAction.DELETE), DetailsRules.actions(archive, admin = true))
        assertTrue(DetailsRules.edit(archive))
        val unarchive = roomDetails(actions = roomActions(favorite = false, hide = false, leave = false, archive = ArchiveAction.UNARCHIVE))
        assertEquals(listOf(RoomAction.UNARCHIVE), DetailsRules.actions(unarchive, admin = true))
        // The room list's sheet: favourite, hide and leave only.
        val all = roomDetails(actions = roomActions(archive = ArchiveAction.ARCHIVE, delete = true))
        assertEquals(listOf(RoomAction.FAVORITE, RoomAction.HIDE, RoomAction.LEAVE), DetailsRules.actions(all))
        assertEquals(listOf(RoomAction.FAVORITE, RoomAction.HIDE, RoomAction.LEAVE, RoomAction.ARCHIVE, RoomAction.DELETE), DetailsRules.actions(all, admin = true))
    }

    @Test
    fun eachAsksFirstWithWhatHappensAndAButtonNamedForIt() {
        for (a in listOf(RoomAction.ARCHIVE, RoomAction.UNARCHIVE, RoomAction.DELETE)) assertTrue(DetailsRules.confirms(a))
        assertEquals(text("mobile.details.confirm_archive", "room" to "x"), DetailsRules.question(RoomAction.ARCHIVE, "x"))
        assertEquals(text("mobile.details.confirm_unarchive", "room" to "x"), DetailsRules.question(RoomAction.UNARCHIVE, "x"))
        assertEquals(text("mobile.details.confirm_delete", "room" to "x"), DetailsRules.question(RoomAction.DELETE, "x"))
        // Delete's button is "Delete", in the error colour; the others' their row's label.
        assertEquals(text("admin.delete"), DetailsRules.button(RoomAction.DELETE))
        assertTrue(DetailsRules.destructive(RoomAction.DELETE))
        assertEquals(text("mobile.details.archive"), DetailsRules.button(RoomAction.ARCHIVE))
        assertEquals(text("mobile.details.unarchive"), DetailsRules.button(RoomAction.UNARCHIVE))
        assertFalse(DetailsRules.destructive(RoomAction.ARCHIVE))
        assertEquals(text("room_panel.delete"), DetailsRules.label(RoomAction.DELETE))
    }

    @Test
    fun eachIsBusyWhileItRunsAndSaysItsOutcome() = runBlocking<Unit> {
        val m = model()
        m.state.await("read") { it.details != null }
        for ((a, sentence) in listOf(
            RoomAction.ARCHIVE to "preview.system.room-archived",
            RoomAction.UNARCHIVE to "preview.system.room-unarchived",
            RoomAction.DELETE to "room_panel.deleted_ok",
        )) {
            val gate = CompletableDeferred<Unit>()
            actAnswer = { gate.await() }
            m.run(a)
            m.state.await("busy $a") { it.busy == a }
            // A second tap meanwhile: nothing.
            m.run(RoomAction.DELETE)
            gate.complete(Unit)
            waitUntil("said $a") { posted.lastOrNull() == text(sentence) }
            m.state.await("idle $a") { it.busy == null }
        }
        assertEquals(listOf(RoomAction.ARCHIVE, RoomAction.UNARCHIVE, RoomAction.DELETE), done.toList())
        assertEquals(3, posted.size)
        // Archiving changes the details: read again after each archiving.
        waitUntil("read again") { reads.get() >= 3 }
    }

    @Test
    fun eachFailureHasItsSentenceAndNothingIsDone() = runBlocking<Unit> {
        val m = model()
        m.state.await("read") { it.details != null }
        val cases = listOf(
            FfiException.Refused(Refusal.NOT_ALLOWED) to text("admin.not_allowed"),
            FfiException.NotConnected() to text("mobile.admin.not_connected"),
            FfiException.Network("down") to text("mobile.details.unknown_outcome"),
            FfiException.Timeout() to text("mobile.details.unknown_outcome"),
            FfiException.Server("500") to text("mobile.details.unknown_outcome"),
            FfiException.RateLimited(1000u) to text("mobile.details.unknown_outcome"),
            FfiException.Internal("panic") to text("mobile.details.unknown_outcome"),
        )
        var n = 0
        for (a in listOf(RoomAction.ARCHIVE, RoomAction.DELETE)) {
            for ((e, sentence) in cases) {
                actAnswer = { throw e }
                m.run(a)
                n++
                waitUntil("said $a ${e.javaClass.simpleName}") { posted.size == n }
                assertEquals(sentence, posted.last())
                m.state.await("idle") { it.busy == null }
            }
        }
        assertTrue(done.isEmpty())
    }

    @Test
    fun anExceptionThatIsNotTheFacadesMayHaveDoneItAndTheDetailsAreReadAgain() = runBlocking<Unit> {
        val m = model()
        m.state.await("read") { it.details != null }
        var n = 0
        for (a in listOf(RoomAction.ARCHIVE, RoomAction.DELETE)) {
            val before = reads.get()
            // As a panic in the core reaches the app: not an `FfiException`.
            actAnswer = { throw IllegalStateException("a panic") }
            m.run(a)
            n++
            waitUntil("said $a") { posted.size == n }
            assertEquals(text("mobile.details.unknown_outcome"), posted.last())
            waitUntil("$a: read again") { reads.get() > before }
            m.state.await("idle") { it.busy == null }
        }
        assertTrue(done.isEmpty())
        // A delete's grace for the room's end treats it as an outcome not known; a cancellation is not one.
        assertTrue(DetailsRules.unknownOutcome(IllegalStateException("a panic")))
        assertFalse(DetailsRules.unknownOutcome(kotlinx.coroutines.CancellationException("gone")))
        assertFalse(DetailsRules.unknownOutcome(FfiException.NotConnected()))
    }
}
