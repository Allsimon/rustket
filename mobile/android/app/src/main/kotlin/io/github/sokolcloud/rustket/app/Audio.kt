package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.LocalizedText
import java.util.Locale
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch

/** A sound of a message: account [serverId], file [url] with its [name], tapped at [place]. */
data class Track(val serverId: String, val url: String, val name: String?, val place: MediaPlace) {
    override fun toString(): String = "Track"
}

/** Where the one sound of the app stands. */
sealed interface AudioPhase {
    /** Its file is being downloaded (the card shows the download's progress). */
    data object Downloading : AudioPhase

    /** The platform's player reads the file. */
    data object Preparing : AudioPhase

    data object Playing : AudioPhase

    data object Paused : AudioPhase

    /** It failed: [error] says why; [retry]: a tap downloads again (a failed download), else the file cannot be played here. */
    data class Failed(val error: LocalizedText, val retry: Boolean) : AudioPhase
}

/** The sound the app plays now: its [track], [phase] and length ([durationMs], null until known). */
data class AudioState(val track: Track, val phase: AudioPhase, val durationMs: Long? = null)

/** What [AudioController] hears from a [SoundEngine]; calls may come on any thread. */
interface SoundListener {
    /** The file is read: its length (null when the platform does not know it). */
    fun prepared(durationMs: Long?)

    /** It played to its end. */
    fun completed()

    /** The platform cannot play it. */
    fun failed()
}

/** One platform player for one file (Android's `MediaPlayer`; a fake in tests). */
interface SoundEngine {
    /** Starts reading the file at [path]; [listener] says when it is ready or failed. */
    fun prepare(path: String, listener: SoundListener)

    fun start()

    fun pause()

    fun seekTo(ms: Long)

    /** The position now, in milliseconds. */
    fun position(): Long

    /** Ends the player; no listener call after it. */
    fun release()
}

/** The app's audio focus: asked for before a sound plays, given back when it stops or pauses. */
interface AudioFocus {
    /** Asks for the focus; [onLoss] is called when another app takes it. False: refused. */
    fun request(onLoss: () -> Unit): Boolean

    fun abandon()
}

/**
 * The app's one sound at a time: a tap on a sound's card plays it (downloading it first through
 * [fetch], the account's [Downloads]), pauses it, plays it on; a tap on another sound stops the
 * first. It stops when its room or thread screen is left for good, when the app goes to the
 * background and at sign-out ([stop], [stopWhere]); no background playback. The audio focus is
 * asked for before it plays and given back when it pauses or stops; losing it pauses and gives
 * it back.
 * Every call takes [lock]; the engine's calls may come on any thread and count only for the
 * player they were made for.
 */
class AudioController(
    private val scope: CoroutineScope,
    private val newEngine: () -> SoundEngine,
    private val focus: AudioFocus,
    private val fetch: suspend (Track) -> LocalFile,
) {
    private val lock = Any()
    private val stateFlow = MutableStateFlow<AudioState?>(null)
    private var engine: SoundEngine? = null
    private var job: Job? = null
    private var focused = false
    /** Grows with each focus request: only the request now may pause the sound. */
    private var focusTicket = 0L
    /** Grows with each sound started: a late call of an older player or download is ignored. */
    private var generation = 0L

    /** The sound now; null when none. */
    val state: StateFlow<AudioState?> = stateFlow.asStateFlow()

    /** The position of [track] in milliseconds; 0 when it is not the sound now or not ready. */
    fun position(track: Track): Long = synchronized(lock) {
        if (stateFlow.value?.track != track) return 0L
        engine?.position() ?: 0L
    }

    /** A tap on [track]'s play button. */
    fun toggle(track: Track) {
        synchronized(lock) {
            val now = stateFlow.value
            if (now != null && now.track == track) {
                when (val phase = now.phase) {
                    AudioPhase.Playing -> {
                        engine?.pause()
                        giveBackFocus()
                        stateFlow.value = now.copy(phase = AudioPhase.Paused)
                        return
                    }
                    AudioPhase.Paused -> {
                        play(now)
                        return
                    }
                    // A second tap while it loads stops it.
                    AudioPhase.Downloading, AudioPhase.Preparing -> {
                        stopLocked()
                        return
                    }
                    is AudioPhase.Failed -> if (!phase.retry) return
                }
            }
            stopLocked()
            begin(track)
        }
    }

    /** Moves [track] to [ms] while it is the sound now and ready. */
    fun seek(track: Track, ms: Long) {
        synchronized(lock) {
            val now = stateFlow.value ?: return
            if (now.track != track || (now.phase != AudioPhase.Playing && now.phase != AudioPhase.Paused)) return
            val to = now.durationMs?.let { ms.coerceIn(0, it) } ?: ms.coerceAtLeast(0)
            engine?.seekTo(to)
        }
    }

    /** Stops the sound (the app goes to the background). */
    fun stop() {
        synchronized(lock) { stopLocked() }
    }

    /** Stops the sound when [match] says so (its screen left for good, its account signed out). */
    fun stopWhere(match: (Track) -> Boolean) {
        synchronized(lock) {
            val now = stateFlow.value ?: return
            if (match(now.track)) stopLocked()
        }
    }

    private fun begin(track: Track) {
        val gen = ++generation
        stateFlow.value = AudioState(track, AudioPhase.Downloading)
        job = scope.launch {
            val file = try {
                fetch(track)
            } catch (e: CancellationException) {
                throw e
            } catch (e: DownloadFailed) {
                synchronized(lock) {
                    if (gen != generation) return@launch
                    job = null
                    // A cancelled download (the card's ring) ends the sound quietly.
                    stateFlow.value = e.error?.let { AudioState(track, AudioPhase.Failed(it, retry = true)) }
                }
                return@launch
            }
            synchronized(lock) {
                if (gen != generation) return@launch
                job = null
                val player = newEngine()
                engine = player
                stateFlow.value = AudioState(track, AudioPhase.Preparing)
                player.prepare(file.path, listener(gen, track))
            }
        }
    }

    private fun listener(gen: Long, track: Track) = object : SoundListener {
        override fun prepared(durationMs: Long?) {
            synchronized(lock) {
                if (gen != generation) return
                play(AudioState(track, AudioPhase.Paused, durationMs?.takeIf { it > 0 }))
            }
        }

        override fun completed() {
            synchronized(lock) {
                if (gen != generation) return
                val now = stateFlow.value ?: return
                engine?.seekTo(0)
                giveBackFocus()
                stateFlow.value = now.copy(phase = AudioPhase.Paused)
            }
        }

        override fun failed() {
            synchronized(lock) {
                if (gen != generation) return
                engine?.release()
                engine = null
                giveBackFocus()
                stateFlow.value = AudioState(track, AudioPhase.Failed(text("room_timeline.unsupported_media"), retry = false))
            }
        }
    }

    /** Plays [now] when the focus is given; otherwise it stays paused. Under [lock]. */
    private fun play(now: AudioState) {
        val player = engine ?: return
        if (!focused) {
            val ticket = ++focusTicket
            focused = focus.request(onLoss = { synchronized(lock) { lost(ticket) } })
        }
        if (!focused) {
            stateFlow.value = now.copy(phase = AudioPhase.Paused)
            return
        }
        player.start()
        stateFlow.value = now.copy(phase = AudioPhase.Playing)
    }

    /**
     * Request [ticket] lost the focus (a call, another app's sound, for good or for a while): the
     * sound pauses and the request is given back, so that it never comes back by itself (a
     * regain does not play: the user taps) and never takes the focus from a later request of
     * this app. A loss of an older request changes nothing. Under [lock].
     */
    private fun lost(ticket: Long) {
        if (ticket != focusTicket || !focused) return
        val s = stateFlow.value
        if (s != null && s.phase == AudioPhase.Playing) {
            engine?.pause()
            stateFlow.value = s.copy(phase = AudioPhase.Paused)
        }
        giveBackFocus()
    }

    private fun giveBackFocus() {
        if (focused) {
            focused = false
            focus.abandon()
        }
    }

    private fun stopLocked() {
        generation++
        job?.cancel()
        job = null
        engine?.release()
        engine = null
        giveBackFocus()
        stateFlow.value = null
    }
}

/** A sound's position and length as the player shows them: "1:05", "1:02:03". */
object AudioTimes {
    fun format(ms: Long): String {
        val total = ms.coerceAtLeast(0) / 1000
        val h = total / 3600
        val m = total % 3600 / 60
        val sec = total % 60
        return if (h > 0) String.format(Locale.ROOT, "%d:%02d:%02d", h, m, sec) else String.format(Locale.ROOT, "%d:%02d", m, sec)
    }
}
