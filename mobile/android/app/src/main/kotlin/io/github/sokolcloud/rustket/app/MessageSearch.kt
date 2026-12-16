package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.Author
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.SearchHit
import io.github.sokolcloud.rustket.ffi.SearchPage
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

/** Why a page of a room's search failed: its sentence, and whether Retry is offered (a new text is the only way past the others). */
data class SearchFailure(val text: LocalizedText, val retry: Boolean)

/** What the search screen shows under its field, besides the hits. */
enum class SearchFooter {
    /** A blank text: what can be typed. */
    HINT,

    /** The first page is asked. */
    LOADING,

    /** The first page failed: its sentence in the list's place. */
    FAILED,

    /** The first page had no hit and there is no more. */
    NOTHING,

    /** A further page is asked: a progress row after the hits. */
    MORE,

    /** A further page failed: a row with its sentence and Retry after the hits. */
    ERROR,

    /** Nothing after the hits (the end of all hits, or more to reach). */
    NONE,
}

object MessageSearchRules {
    /** The facade's longest search text (characters); the field takes no more. */
    const val MAX_TEXT = FindRules.MAX_TEXT

    /** The pause in typing after which the text is asked: the desktop's search panel's (`room/panel.rs`, `DEBOUNCE`). */
    const val PAUSE_MS = 350L

    /** Whether [text] (trimmed) is asked at all: not blank, within [MAX_TEXT]. */
    fun askable(text: String): Boolean = FindRules.askable(text.trim())

    /**
     * The failure of a page: the facade's refusals that a second try does not pass (an
     * encrypted room, a room the user may not read, a pattern the server could not run) without
     * Retry; a rate limit and the usual errors with it.
     */
    fun failure(e: FfiException): SearchFailure {
        val info = ErrorText.info(e)
        return when (val kind = info.kind) {
            is ErrorKind.Refused -> when (kind.refusal) {
                Refusal.ENCRYPTED -> SearchFailure(text("e2e.search_hint"), retry = false)
                Refusal.NOT_ALLOWED -> SearchFailure(text("mobile.search.not_allowed"), retry = false)
                else -> SearchFailure(ErrorText.room(info), retry = true)
            }
            ErrorKind.InvalidArgument -> SearchFailure(text("mobile.search.invalid"), retry = false)
            is ErrorKind.RateLimited -> SearchFailure(ErrorText.rateLimited(kind.retryAfterMs), retry = true)
            else -> SearchFailure(ErrorText.room(info), retry = true)
        }
    }

    fun footer(s: MessageSearchState): SearchFooter = when {
        !askable(s.asked) -> SearchFooter.HINT
        s.error != null -> if (s.loaded) SearchFooter.ERROR else SearchFooter.FAILED
        s.loading -> if (s.loaded) SearchFooter.MORE else SearchFooter.LOADING
        // A page whose messages were all left out may still be followed by others.
        s.loaded && s.hits.isEmpty() && s.nextOffset == null -> SearchFooter.NOTHING
        else -> SearchFooter.NONE
    }

    /**
     * Whether the list on screen has reached its end, so that the next page is asked: the first
     * page has answered and nothing is asked or failed, there is a next page, the layout
     * ([laidOut] items, [lastVisible] the last one on screen) is of the hits in [s] and the end
     * line, and the last hit or the end line is on screen. A first page that just landed in
     * front of a stale layout reaches nothing.
     */
    fun reached(s: MessageSearchState, lastVisible: Int?, laidOut: Int): Boolean {
        if (!s.loaded || s.loading || s.error != null || s.nextOffset == null) return false
        if (lastVisible == null || laidOut != s.hits.size + 1) return false
        return lastVisible >= laidOut - 2
    }

    /** [shown] then the hits of a further [page], each message once (offset paging repeats one when messages come or go). */
    fun append(shown: List<SearchHit>, page: List<SearchHit>): List<SearchHit> = (shown + page).distinctBy { it.messageId }

    /** The author as the row names them: the shown name, else the user name. */
    fun author(a: Author): String = a.name.ifEmpty { a.username.orEmpty() }

    /** The hit's text, none when it has none (a file alone, an encrypted message). */
    fun body(hit: SearchHit): String? = hit.text.takeIf { it.isNotBlank() }

    /** "N files" when the message carries files. */
    fun files(hit: SearchHit): LocalizedText? = if (hit.files > 0u) text("mobile.search.files", "count" to hit.files.toLong()) else null

    fun edited(hit: SearchHit): LocalizedText? = if (hit.edited) text("room_render.edited") else null

    /** "Replied in a thread" for a thread's reply (it opens in its thread). */
    fun inThread(hit: SearchHit): LocalizedText? = hit.threadId?.let { text("room_timeline.in_thread") }
}

/**
 * The room search's state: what the field holds ([text]), the trimmed text the hits are of
 * ([asked]: an answer is only ever shown under its own text), the hits of the pages loaded so
 * far ([nextOffset] where the next page starts, null when the server has no more), [loading]
 * while a page is asked (or waits for the pause), [error] the last page's failure (Retry takes a
 * tap once [canRetry]). [loaded]: the first page of [asked] has answered. [query] changes with
 * each new text (the list goes back to its top).
 */
data class MessageSearchState(
    val text: String = "",
    val asked: String = "",
    val hits: List<SearchHit> = emptyList(),
    val nextOffset: UInt? = null,
    val loaded: Boolean = false,
    val loading: Boolean = false,
    val error: SearchFailure? = null,
    val canRetry: Boolean = true,
    val query: Long = 0,
) {
    // The search text and the hits' texts are never written out.
    override fun toString(): String =
        "MessageSearchState(text=${text.length}, hits=${hits.size}, next=$nextOffset, loaded=$loaded, loading=$loading, error=${error != null}, query=$query)"
}

/**
 * The search of one room's messages ([key]; `Room.search` through [load]): a new text (asked
 * after [pauseMs], or at once by [submit]) cancels the running call's coroutine and drops the
 * hits shown; an answer for an older text is ignored; no call for a blank text. The next page is
 * asked at the page's `next_offset` when the list reaches its end, once per reach
 * ([reachedEnd]); a failure waits for Retry (after a rate limit's wait), never asks by itself.
 * Lives while its screen is on the navigation (a rotation and a hit shown in the room keep it);
 * [close] ends it. [start]: the text restored after a process death, asked after the pause, or,
 * restored behind its room ([front] false), only once the search comes to the front ([toFront]).
 * A search that starts with a text never takes the focus.
 */
class MessageSearch(
    val key: OpenRoom,
    private val scope: CoroutineScope,
    private val pauseMs: Long,
    private val load: suspend (String, UInt) -> SearchPage,
    private val log: (String) -> Unit,
    start: String = "",
    front: Boolean = true,
) {
    private val lock = Any()
    private var query = 0L
    private var job: Job? = null
    private var waitJob: Job? = null
    private var asked: UInt? = null
    private var pausing = false
    private val focus = AtomicBoolean(start.isEmpty())
    /** A restored text not asked yet: the search is behind its room ([toFront]). */
    private var held = false
    private val stateFlow = MutableStateFlow(MessageSearchState())

    val state: StateFlow<MessageSearchState> = stateFlow.asStateFlow()

    /** Where the list was (first item, offset); the screen sets it and reads it back (a rotation, the return from a hit). */
    @Volatile
    var position: Pair<Int, Int> = 0 to 0

    /** The query whose first page the screen has shown from its top ([MessageSearchState.query]); a rotation does not move the list again. */
    @Volatile
    var topShown: Long = 0

    init {
        if (start.isNotEmpty()) {
            if (front) {
                type(start)
            } else {
                // The field shows it; nothing is asked while the search is not on screen.
                stateFlow.value = MessageSearchState(text = TextLimits.cut(start, MessageSearchRules.MAX_TEXT))
                held = true
            }
        }
    }

    /** The search came to the front: a text restored behind its room is asked now (after the pause). */
    fun toFront() = synchronized(lock) {
        if (!held) return
        held = false
        restart(pause = true)
    }

    /**
     * Whether the field takes the focus (the keyboard comes up): once, when the search opens
     * empty; not after a rotation or a hit, nor for a text restored after a process death.
     */
    fun takeFocus(): Boolean = focus.getAndSet(false)

    /** The field holds [input] (cut to the facade's longest text: a longer one is never asked). */
    fun type(input: String) = synchronized(lock) {
        val typed = TextLimits.cut(input, MessageSearchRules.MAX_TEXT)
        val s = stateFlow.value
        if (typed == s.text) return
        val again = typed.trim() != s.text.trim()
        stateFlow.value = s.copy(text = typed)
        if (again) restart(pause = true)
    }

    /** The keyboard's search action: a text waiting for the pause is asked now. */
    fun submit() = synchronized(lock) {
        if (pausing) page(0u, pause = false)
    }

    /** The list's last hit came on screen: the next page, if there is one and it was not asked yet. */
    fun reachedEnd() = synchronized(lock) {
        val s = stateFlow.value
        val next = s.nextOffset ?: return
        if (!s.loaded || s.loading || s.error != null || asked == next) return
        page(next, pause = false)
    }

    /** Asks again the page that failed (a failure that offers Retry, once its wait is over). */
    fun retry() = synchronized(lock) {
        val s = stateFlow.value
        val e = s.error ?: return
        if (!e.retry || !s.canRetry || s.loading) return
        page(if (s.loaded) s.nextOffset ?: return else 0u, pause = false)
    }

    fun close() = synchronized(lock) {
        query++
        scope.cancel()
    }

    /** Under [lock]: a new text; its pages start over (none for a text that is not asked). */
    private fun restart(pause: Boolean) {
        held = false
        query++
        position = 0 to 0
        asked = null
        pausing = false
        job?.cancel()
        waitJob?.cancel()
        val text = stateFlow.value.text.trim()
        stateFlow.update {
            it.copy(asked = text, hits = emptyList(), nextOffset = null, loaded = false, loading = false, error = null, canRetry = true, query = query)
        }
        if (MessageSearchRules.askable(text)) page(0u, pause)
    }

    /** Under [lock]: the page at [offset] of the text asked. */
    private fun page(offset: UInt, pause: Boolean) {
        val s = stateFlow.value
        val text = s.asked
        val mine = query
        job?.cancel()
        waitJob?.cancel()
        asked = offset
        pausing = pause
        stateFlow.value = s.copy(loading = true, error = null)
        job = scope.launch {
            if (pause) {
                delay(pauseMs)
                synchronized(lock) { if (mine == query) pausing = false }
            }
            val answer = try {
                Result.success(load(text, offset))
            } catch (e: CancellationException) {
                throw e
            } catch (e: FfiException) {
                Result.failure(e)
            }
            synchronized(lock) {
                if (mine != query) return@launch
                answer.fold(
                    onSuccess = { p ->
                        stateFlow.update {
                            it.copy(
                                hits = MessageSearchRules.append(if (offset == 0u) emptyList() else it.hits, p.hits),
                                nextOffset = p.nextOffset,
                                loaded = true,
                                loading = false,
                            )
                        }
                    },
                    onFailure = { e ->
                        // Only the class: never the text.
                        log("message search failed: ${e.javaClass.simpleName}")
                        val failure = MessageSearchRules.failure(e as FfiException)
                        val wait = (ErrorText.info(e).kind as? ErrorKind.RateLimited)?.retryAfterMs
                        // The page may be asked again (Retry).
                        asked = null
                        stateFlow.update { it.copy(loading = false, error = failure, canRetry = wait == null) }
                        if (wait != null) {
                            waitJob = scope.launch {
                                delay(wait.toLong())
                                synchronized(lock) { if (mine == query) stateFlow.update { it.copy(canRetry = true) } }
                            }
                        }
                    },
                )
            }
        }
    }
}
