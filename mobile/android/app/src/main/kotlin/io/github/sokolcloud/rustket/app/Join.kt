package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.RoomHeader
import io.github.sokolcloud.rustket.ffi.SendAvailability
import io.github.sokolcloud.rustket.ffi.TimelineSnapshot
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch

/**
 * The bar in place of the composer of a room the user has not joined (a preview): "You are not a
 * member of this room", and Join when the header offers it ([offer]), with a code field when the
 * room asks for one ([codeRequired]); [busy] while `join` runs, [error] the last join's failure.
 */
data class JoinBarModel(
    val offer: Boolean,
    val codeRequired: Boolean,
    val busy: Boolean,
    val error: LocalizedText?,
)

object JoinRules {
    /**
     * The bar for [header], or null when the composer shows: only while the header says the user
     * is not a member (`SendAvailability.NOT_JOINED`); a join that succeeded shows the composer
     * only once the header says so.
     */
    fun bar(header: RoomHeader?, busy: Boolean, error: LocalizedText?): JoinBarModel? {
        if (header == null || header.send != SendAvailability.NOT_JOINED) return null
        val offer = header.join
        return JoinBarModel(offer != null, offer?.codeRequired == true, busy && offer != null, error.takeIf { offer != null })
    }

    /** Whether the Join button takes a tap: offered, not busy, and a code typed where one is asked. */
    fun canJoin(bar: JoinBarModel, code: String): Boolean = bar.offer && !bar.busy && (!bar.codeRequired || code.isNotBlank())

    /**
     * What the timeline of a preview says in place of its messages when the server lets no
     * non-member read it (the facade asked for no page: none loaded, none loading, no error):
     * to join where the room offers it, else that it cannot be read. Null otherwise.
     */
    fun unreadable(snapshot: TimelineSnapshot?): LocalizedText? {
        if (snapshot == null || snapshot.header.send != SendAvailability.NOT_JOINED) return null
        if (snapshot.firstPageLoaded || snapshot.loadingBefore || snapshot.historyError != null) return null
        return if (snapshot.header.join != null) text("mobile.join.to_read") else text("mobile.join.cannot_read")
    }

    /** The sentence of a failed join: a refusal by its kind (a wrong code), anything else as the room's errors. */
    fun failure(e: FfiException): LocalizedText = ErrorText.room(e)
}

/**
 * Joining the room of one session: one `join` at a time ([busy]), its failure kept ([error])
 * until the next try. The code is passed through and kept nowhere (never logged, never in the
 * activity's state). [handle] is the session's open handle, null once it is left.
 */
class JoinAction(
    private val scope: CoroutineScope,
    private val handle: () -> RoomHandle?,
    private val log: (String) -> Unit,
) {
    private val busyFlow = MutableStateFlow(false)
    private val errorFlow = MutableStateFlow<LocalizedText?>(null)

    val busy: StateFlow<Boolean> = busyFlow.asStateFlow()

    val error: StateFlow<LocalizedText?> = errorFlow.asStateFlow()

    /** Joins with [code] (null where none is asked); does nothing while a join runs. */
    fun join(code: String?) {
        if (!busyFlow.compareAndSet(false, true)) return
        errorFlow.value = null
        scope.launch {
            try {
                val h = handle() ?: throw FfiException.UnknownRoom()
                h.join(code)
            } catch (e: CancellationException) {
                throw e
            } catch (e: FfiException) {
                log("join failed: ${e.javaClass.simpleName}")
                errorFlow.value = JoinRules.failure(e)
            } catch (e: IllegalStateException) {
                // The handle was released meanwhile (the room left).
                log("join: ${e.javaClass.simpleName}")
            } finally {
                busyFlow.value = false
            }
        }
    }
}
