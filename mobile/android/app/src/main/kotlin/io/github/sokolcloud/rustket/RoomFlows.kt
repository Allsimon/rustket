package io.github.sokolcloud.rustket

import io.github.sokolcloud.rustket.ffi.RoomClosedReason
import io.github.sokolcloud.rustket.ffi.RoomObserver
import io.github.sokolcloud.rustket.ffi.TimelineSnapshot
import io.github.sokolcloud.rustket.ffi.UploadRow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

/**
 * The observer of one open room, as [StateFlow]s. A `Room` gets its observer when it is
 * opened, so this adapter is made first and passed to `Account.openRoom`; it holds no
 * reference to the room (the room holds it), and the caller ends the room as usual:
 *
 * ```
 * val flows = RoomFlows()
 * account.openRoom(rid, flows).use { room -> flows.timeline.filterNotNull().first() }
 * ```
 *
 * One instance per `openRoom` call, never reused: two rooms passed the same adapter would
 * mix their timelines and closing reasons.
 *
 * The callbacks come on the facade's thread `rustket-cb` and only set a value.
 */
class RoomFlows : RoomObserver {
    // No initial value is read from `Room.snapshot()`: a delivery that claimed an older
    // timeline before such a read could still reach this observer after it, and a timeline
    // has no total order to compare by (the header and the typing line change without its
    // version). Every timeline of the room comes through this observer, the first one right
    // after `openRoom`, one at a time and in publication order, so the value only ever moves
    // forward.
    private val timelineFlow = MutableStateFlow<TimelineSnapshot?>(null)
    private val closedFlow = MutableStateFlow<RoomClosedReason?>(null)
    private val uploadsFlow = MutableStateFlow<List<UploadRow>?>(null)

    /** The latest timeline; null until the first one arrived (right after `openRoom`). */
    val timeline: StateFlow<TimelineSnapshot?> = timelineFlow.asStateFlow()

    /**
     * Why the facade ended the room (`RoomObserver.onClosed`); null while it is open. Stays
     * null when the host ends the room itself (`detach`, `close`, `use {}`), and also when the
     * `Rustket` is closed or the account fails (`AccountPhase.Failed`): watch
     * `AccountFlows.state` for those.
     */
    val closedReason: StateFlow<RoomClosedReason?> = closedFlow.asStateFlow()

    /**
     * The uploads of this handle (`RoomObserver.onUploads`), in the order they were sent; null
     * until the first list, which every handle gets once open (possibly empty). A handle that
     * closes gets an empty list before `onClosed`.
     */
    val uploads: StateFlow<List<UploadRow>?> = uploadsFlow.asStateFlow()

    override fun onTimeline(timeline: TimelineSnapshot) {
        timelineFlow.value = timeline
    }

    override fun onUploads(uploads: List<UploadRow>) {
        uploadsFlow.value = uploads
    }

    override fun onClosed(reason: RoomClosedReason) {
        closedFlow.value = reason
    }
}
