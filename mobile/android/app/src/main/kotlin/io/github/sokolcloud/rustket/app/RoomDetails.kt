package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.MessageListKind
import io.github.sokolcloud.rustket.ffi.RoomDetails
import io.github.sokolcloud.rustket.ffi.RoomKind
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

/** What the user can do with a room from its details or the room list ([RoomDetails.actions]). */
enum class RoomAction {
    FAVORITE,
    UNFAVORITE,
    HIDE,
    LEAVE,
}

/** An entry of the details screen: a list over the details, or one of the room's own screens. */
enum class DetailsEntry {
    MEMBERS,
    PINNED,
    STARRED,
    MENTIONS,
    FILES,
    THREADS,
    SEARCH,
}

/**
 * The details screen's state: the room's record as the facade last answered it ([details], null
 * before the first answer), [error] the reading's failure (with Retry), [busy] the action running
 * on the room (from this screen or another), [failure] the sentence of this screen's last action
 * that failed, where the screen shows it itself (the room list's sheet: a notice would be under it).
 */
data class DetailsState(
    val details: RoomDetails? = null,
    val error: LocalizedText? = null,
    val busy: RoomAction? = null,
    val failure: LocalizedText? = null,
) {
    // The room's name and texts are never written out.
    override fun toString(): String = "DetailsState(details=${details != null}, error=${error != null}, busy=$busy, failure=${failure != null})"
}

/**
 * The rooms' actions under way, by room: one at a time per room, whichever screen started it (the
 * details, the room list's sheet); an action outlives the screen that started it.
 */
class RoomActionGate {
    private val flow = MutableStateFlow<Map<OpenRoom, RoomAction>>(emptyMap())

    /** The action under way on [room], null when none. */
    fun busy(room: OpenRoom): Flow<RoomAction?> = flow.map { it[room] }.distinctUntilChanged()

    /** Takes [room] for [action]; false while another action of it runs. */
    fun begin(room: OpenRoom, action: RoomAction): Boolean {
        var taken = false
        flow.update {
            taken = room !in it
            if (taken) it + (room to action) else it
        }
        return taken
    }

    fun end(room: OpenRoom) = flow.update { it - room }
}

object DetailsRules {
    /** The partner of a one-to-one direct message: the screen shows their card in place of the room's texts. */
    fun partner(d: RoomDetails): String? = d.dmUsername?.takeIf { it.isNotEmpty() }

    /**
     * The entries, in order, as the desktop's: the members (not of a one-to-one direct message),
     * the pinned and starred messages, the mentions (not in a direct message, of two or more),
     * the files, and the thread list and the search where the room's top bar has them
     * ([threads], [search]). A preview has them all: a public room's stars and mentions exist.
     */
    fun entries(d: RoomDetails, threads: Boolean, search: Boolean): List<DetailsEntry> = buildList {
        if (partner(d) == null) add(DetailsEntry.MEMBERS)
        add(DetailsEntry.PINNED)
        add(DetailsEntry.STARRED)
        if (d.kind != RoomKind.Direct && d.kind != RoomKind.GroupDirect) add(DetailsEntry.MENTIONS)
        add(DetailsEntry.FILES)
        if (threads) add(DetailsEntry.THREADS)
        if (search) add(DetailsEntry.SEARCH)
    }

    /** The screen an entry puts over the details, null for one of the room's own screens. */
    fun panel(entry: DetailsEntry): PanelKind? = when (entry) {
        DetailsEntry.MEMBERS -> PanelKind.MEMBERS
        DetailsEntry.PINNED -> PanelKind.PINNED
        DetailsEntry.STARRED -> PanelKind.STARRED
        DetailsEntry.MENTIONS -> PanelKind.MENTIONS
        DetailsEntry.FILES -> PanelKind.FILES
        DetailsEntry.THREADS, DetailsEntry.SEARCH -> null
    }

    /** The actions offered now, by the facade's word only: the favourite's (as it stands), hide, leave. */
    fun actions(d: RoomDetails): List<RoomAction> = buildList {
        if (d.actions.favorite) add(if (d.favorite) RoomAction.UNFAVORITE else RoomAction.FAVORITE)
        if (d.actions.hide) add(RoomAction.HIDE)
        if (d.actions.leave) add(RoomAction.LEAVE)
    }

    /** Whether [action] asks first (a dialog with the room's name). */
    fun confirms(action: RoomAction): Boolean = action == RoomAction.HIDE || action == RoomAction.LEAVE

    /** The action's label (on the row, the sheet and the dialog's button). */
    fun label(action: RoomAction): LocalizedText = when (action) {
        RoomAction.FAVORITE -> text("room_panel.favorite")
        RoomAction.UNFAVORITE -> text("room_panel.unfavorite")
        RoomAction.HIDE -> text("room_panel.hide")
        RoomAction.LEAVE -> text("room_panel.leave")
    }

    /** The question before [action], with the room's [name] (the desktop's sentences). */
    fun question(action: RoomAction, name: String): LocalizedText? = when (action) {
        RoomAction.HIDE -> text("room_panel.confirm_hide", "room" to name)
        RoomAction.LEAVE -> text("room_panel.confirm_leave", "room" to name)
        RoomAction.FAVORITE, RoomAction.UNFAVORITE -> null
    }

    /** What the room is: its kind's name. */
    fun kind(kind: RoomKind): LocalizedText = when (kind) {
        RoomKind.Channel -> text("room_panel.type_channel")
        RoomKind.Private -> text("room_panel.type_private")
        RoomKind.Direct, RoomKind.GroupDirect -> text("room_panel.type_direct")
        RoomKind.Discussion -> text("room_panel.type_discussion")
        is RoomKind.Team -> text("room_panel.type_team")
        RoomKind.Omnichannel -> text("sidebar.omnichannel")
    }

    /** The room's marks as chips: read-only, archived, encrypted, broadcast. */
    fun marks(d: RoomDetails): List<LocalizedText> = buildList {
        if (d.readOnly) add(text("room_panel.read_only"))
        if (d.archived) add(text("room_panel.archived"))
        if (d.encrypted) add(text("room_panel.encrypted"))
        if (d.broadcast) add(text("create_room.broadcast"))
    }

    /** The member count's line, when the server sent one. */
    fun members(d: RoomDetails): LocalizedText? = d.memberCount?.let { text("room_panel.members_count", "count" to it.toLong()) }

    /** The titles of the three message lists. */
    fun listTitle(kind: PanelKind): LocalizedText? = when (kind) {
        PanelKind.PINNED -> text("room_panel.pinned")
        PanelKind.STARRED -> text("room_panel.starred")
        PanelKind.MENTIONS -> text("room_panel.mentions")
        PanelKind.FILES -> text("room_panel.files")
        PanelKind.MEMBERS -> text("room_panel.members")
        PanelKind.DETAILS -> text("room_panel.room_info")
    }

    /** The facade's list of a message list's screen, null for the other screens. */
    fun listKind(kind: PanelKind): MessageListKind? = when (kind) {
        PanelKind.PINNED -> MessageListKind.PINNED
        PanelKind.STARRED -> MessageListKind.STARRED
        PanelKind.MENTIONS -> MessageListKind.MENTIONS
        else -> null
    }

    /** A message list with nothing in it. */
    fun empty(kind: PanelKind): LocalizedText = when (kind) {
        PanelKind.PINNED -> text("room_panel.no_pinned")
        PanelKind.STARRED -> text("room_panel.no_starred")
        PanelKind.MENTIONS -> text("room_panel.no_mentions")
        PanelKind.FILES -> text("room_panel.no_files")
        else -> text("mobile.details.nothing")
    }

    /**
     * The sentence of an action that failed: a refusal its own; after a rate limit, the network,
     * a time-out or the server's error the action may have happened (the room list tells); the
     * rest as the room's errors.
     */
    fun failure(e: FfiException): LocalizedText {
        val info = ErrorText.info(e)
        return when (val kind = info.kind) {
            is ErrorKind.Refused -> ErrorText.refusal(kind.refusal, null)
            is ErrorKind.RateLimited, ErrorKind.Network, ErrorKind.Timeout, ErrorKind.Server -> text("mobile.details.unknown_outcome")
            else -> ErrorText.room(info)
        }
    }

    private val ADDRESS = Regex("""(?i)(?:https?://|mailto:)\S+""")
    private const val TRAILING = ".,;:!?)]}'\"»”’>"

    /**
     * The addresses in a room's plain text (its topic, announcement, description) that a tap
     * opens: `http`, `https` and `mailto` up to the next white space, without the punctuation
     * that ends a sentence, and only those [LinkRules] opens.
     */
    fun links(text: String): List<Pair<IntRange, String>> = ADDRESS.findAll(text).mapNotNull { m ->
        val url = m.value.trimEnd { it in TRAILING }
        if (!LinkRules.opens(url)) null else (m.range.first until m.range.first + url.length) to url
    }.toList()

    /** The sentence after an action the facade carried out (null: the screen shows it). */
    fun done(action: RoomAction): LocalizedText? = when (action) {
        RoomAction.HIDE -> text("room_panel.hidden_ok")
        RoomAction.LEAVE -> text("room_panel.left_ok")
        RoomAction.FAVORITE, RoomAction.UNFAVORITE -> null
    }
}

/**
 * The details of room [key] and its actions, for the details screen and the room list's sheet.
 * [read] (`Room.details`) is asked when the model starts and again whenever [digests] (the room
 * timeline's `RoomHeader.details_digest`) brings another value than the one last read: never for
 * the same digest twice, never by a timer. [run] carries out an action once per tap: busy until
 * the facade answers, a second tap meanwhile does nothing, nor does one on another screen of the
 * room ([gate]); nothing is shown as done before the facade's answer (the favourite's row follows
 * the details read after it). [act] calls the facade; [done] gets an action the facade carried
 * out (the screens of a hidden or left room close); [post] says a sentence. An action runs in
 * [actionScope] (the app's): it ends and does its follow-up also when this model has been closed
 * meanwhile. [failureInPlace]: a failure is the screen's own line ([DetailsState.failure]) while
 * the model is open, a notice once it is closed. [close] ends it.
 */
class RoomDetailsModel(
    val key: OpenRoom,
    private val scope: CoroutineScope,
    digests: Flow<ULong?>,
    private val read: suspend () -> RoomDetails,
    private val act: suspend (RoomAction) -> Unit,
    private val post: (LocalizedText) -> Unit,
    private val done: (RoomAction) -> Unit,
    private val log: (String) -> Unit,
    private val actionScope: CoroutineScope = scope,
    private val gate: RoomActionGate = RoomActionGate(),
    private val failureInPlace: Boolean = false,
) : PanelModel {
    private val lock = Any()
    private val stateFlow = MutableStateFlow(DetailsState())
    private var readJob: Job? = null
    private var started = false
    private var lastDigest: ULong? = null
    private var reads = 0L
    private var closed = false

    val state: StateFlow<DetailsState> = stateFlow.asStateFlow()

    /** Where the details' list was (first item, offset); the screen sets it and reads it back (a rotation, the return from an entry). */
    @Volatile
    var position: Pair<Int, Int> = 0 to 0

    init {
        scope.launch { gate.busy(key).collect { b -> stateFlow.update { it.copy(busy = b) } } }
        scope.launch {
            digests.collect { digest ->
                val again = synchronized(lock) {
                    val first = !started
                    started = true
                    val changed = digest != null && digest != lastDigest
                    if (digest != null) lastDigest = digest
                    first || changed
                }
                if (again) reload()
            }
        }
    }

    /** Reads the details again (Retry, after an action). */
    fun reload() = synchronized(lock) {
        val mine = ++reads
        readJob?.cancel()
        readJob = scope.launch {
            val answer = try {
                Result.success(read())
            } catch (e: CancellationException) {
                throw e
            } catch (e: FfiException) {
                Result.failure(e)
            }
            synchronized(lock) {
                if (mine != reads) return@launch
                answer.fold(
                    onSuccess = { d -> stateFlow.update { it.copy(details = d, error = null) } },
                    onFailure = { e ->
                        log("room details failed: ${e.javaClass.simpleName}")
                        stateFlow.update { it.copy(error = ErrorText.room(e as FfiException)) }
                    },
                )
            }
        }
    }

    /** Carries out [action] (confirmed already where it asks first); nothing while one of the room runs. */
    fun run(action: RoomAction) {
        if (!gate.begin(key, action)) return
        synchronized(lock) { stateFlow.update { it.copy(failure = null) } }
        actionScope.launch {
            val failed = try {
                act(action)
                null
            } catch (e: CancellationException) {
                throw e
            } catch (e: FfiException) {
                e
            } finally {
                // Every way out, also an exception that is not the facade's (a panic in the core).
                gate.end(key)
            }
            if (failed == null) {
                DetailsRules.done(action)?.let(post)
                if (action == RoomAction.FAVORITE || action == RoomAction.UNFAVORITE) reload()
                done(action)
            } else {
                log("room action failed: ${failed.javaClass.simpleName}")
                val sentence = DetailsRules.failure(failed)
                val shown = failureInPlace && synchronized(lock) {
                    if (!closed) stateFlow.update { it.copy(failure = sentence) }
                    !closed
                }
                if (!shown) post(sentence)
                // The state tells what happened: the favourite's row follows it.
                reload()
            }
        }
    }

    override fun close() = synchronized(lock) {
        closed = true
        reads++
        scope.cancel()
    }
}
