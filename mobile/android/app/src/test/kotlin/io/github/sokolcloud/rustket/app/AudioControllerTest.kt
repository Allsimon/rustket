package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.waitUntil
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** The app's one sound through a fake player: download first, play, pause, seek, another sound, leaving, errors. */
class AudioControllerTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)

    private inner class FakeEngine(val n: Int) : SoundEngine {
        val calls = CopyOnWriteArrayList<String>()
        @Volatile var listener: SoundListener? = null
        @Volatile var at = 0L

        override fun prepare(path: String, listener: SoundListener) {
            calls += "prepare $path"
            this.listener = listener
        }

        override fun start() {
            calls += "start"
        }

        override fun pause() {
            calls += "pause"
        }

        override fun seekTo(ms: Long) {
            calls += "seek $ms"
            at = ms
        }

        override fun position(): Long = at

        override fun release() {
            calls += "release"
        }
    }

    private val engines = CopyOnWriteArrayList<FakeEngine>()

    /**
     * The platform's focus as far as it matters here: a request not given back still holds the
     * focus, and a later request takes it from it, which that one's listener hears as a loss
     * (on the main looper, after the call: [displaced] keeps it until [deliver]).
     */
    private inner class FakeFocus : AudioFocus {
        @Volatile var grant = true
        val calls = CopyOnWriteArrayList<String>()
        @Volatile var loss: (() -> Unit)? = null
        @Volatile private var holder: (() -> Unit)? = null
        private val displaced = CopyOnWriteArrayList<() -> Unit>()

        override fun request(onLoss: () -> Unit): Boolean {
            calls += "request"
            holder?.let { displaced += it }
            loss = onLoss
            holder = onLoss.takeIf { grant }
            return grant
        }

        override fun abandon() {
            calls += "abandon"
            holder = null
        }

        /** The losses the platform sends to the requests a later one displaced. */
        fun deliver() {
            val now = displaced.toList()
            displaced.clear()
            now.forEach { it() }
        }
    }

    private val focus = FakeFocus()
    private val gates = ConcurrentHashMap<String, CompletableDeferred<Unit>>()
    private val failures = ConcurrentHashMap<String, DownloadFailed>()
    private val fetched = CopyOnWriteArrayList<String>()

    private val audio = AudioController(
        scope,
        newEngine = { FakeEngine(engines.size).also { engines += it } },
        focus = focus,
        fetch = { track ->
            fetched += track.url
            gates[track.url]?.await()
            failures[track.url]?.let { throw it }
            LocalFile("/cache/${track.url}", "audio/ogg", 100)
        },
    )

    @After
    fun stop() = scope.cancel()

    private val room = MediaPlace(OpenRoom("s", "R"), null)
    private val one = Track("s", "one.ogg", "one.ogg", room)
    private val two = Track("s", "two.ogg", "two.ogg", room)

    private fun phase() = audio.state.value?.phase

    /** Taps [track] and lets its download and preparation finish; returns its player. */
    private fun playing(track: Track, durationMs: Long = 90_000): FakeEngine {
        val before = engines.size
        audio.toggle(track)
        waitUntil("the player prepares") { engines.size == before + 1 && engines.last().listener != null }
        val engine = engines.last()
        engine.listener!!.prepared(durationMs)
        assertEquals(AudioPhase.Playing, phase())
        return engine
    }

    @Test
    fun theFirstPlayDownloadsThenPlaysTheLocalFile() {
        val gate = CompletableDeferred<Unit>().also { gates["one.ogg"] = it }
        audio.toggle(one)
        assertEquals(AudioState(one, AudioPhase.Downloading), audio.state.value)
        waitUntil("the download was asked for") { fetched == listOf("one.ogg") }
        assertTrue(engines.isEmpty())
        gate.complete(Unit)
        waitUntil("the player prepares") { phase() == AudioPhase.Preparing && engines.singleOrNull()?.listener != null }
        val engine = engines.single()
        assertEquals(listOf("prepare /cache/one.ogg"), engine.calls)
        engine.listener!!.prepared(90_000)
        assertEquals(AudioState(one, AudioPhase.Playing, 90_000), audio.state.value)
        assertEquals(listOf("prepare /cache/one.ogg", "start"), engine.calls)
        assertEquals(listOf("request"), focus.calls)
    }

    @Test
    fun pauseAndPlayOnGiveTheFocusBackAndAskAgain() {
        val engine = playing(one)
        audio.toggle(one)
        assertEquals(AudioPhase.Paused, phase())
        audio.toggle(one)
        assertEquals(AudioPhase.Playing, phase())
        assertEquals(listOf("prepare /cache/one.ogg", "start", "pause", "start"), engine.calls)
        assertEquals(listOf("request", "abandon", "request"), focus.calls)
        // Played to its end: paused at the start, the focus given back.
        engine.listener!!.completed()
        assertEquals(AudioPhase.Paused, phase())
        assertEquals("seek 0", engine.calls.last())
        assertEquals("abandon", focus.calls.last())
    }

    @Test
    fun seekMovesOnlyTheSoundNowWithinItsLength() {
        val engine = playing(one, durationMs = 10_000)
        audio.seek(one, 4_000)
        assertEquals(4_000, audio.position(one))
        audio.seek(one, 99_000)
        audio.seek(one, -5)
        audio.seek(two, 1_000)
        assertEquals(listOf("seek 4000", "seek 10000", "seek 0"), engine.calls.filter { it.startsWith("seek") })
        assertEquals(0, audio.position(two))
    }

    @Test
    fun anotherSoundStopsTheFirst() {
        val first = playing(one)
        val second = playing(two)
        assertEquals("release", first.calls.last())
        assertEquals(two, audio.state.value?.track)
        // The first player's late words change nothing.
        first.listener!!.prepared(1)
        assertEquals(two, audio.state.value?.track)
        first.listener!!.completed()
        first.listener!!.failed()
        assertEquals(AudioPhase.Playing, phase())
        assertEquals(listOf("prepare /cache/two.ogg", "start"), second.calls)
        assertEquals(listOf("request", "abandon", "request"), focus.calls)
    }

    @Test
    fun leavingTheScreenStopsItAlsoWhileItDownloads() {
        val engine = playing(one)
        audio.stopWhere { !it.place.kept(NavState(room = null)) }
        assertNull(audio.state.value)
        assertEquals("release", engine.calls.last())
        assertEquals("abandon", focus.calls.last())
        // While its download runs: the download's answer is ignored.
        val gate = CompletableDeferred<Unit>().also { gates["two.ogg"] = it }
        audio.toggle(two)
        waitUntil("the download was asked for") { fetched.contains("two.ogg") }
        audio.stopWhere { it.place == room }
        assertNull(audio.state.value)
        gate.complete(Unit)
        // A sound of another place is not touched.
        val third = playing(one)
        audio.stopWhere { it.place != room }
        assertEquals(AudioPhase.Playing, phase())
        assertEquals(2, engines.size)
        audio.stop()
        assertNull(audio.state.value)
        assertEquals("release", third.calls.last())
    }

    @Test
    fun aFailedDownloadIsTriedAgainOnATap() {
        failures["one.ogg"] = DownloadFailed(text("room_render.download_failed", "error" to text("errors.network")))
        audio.toggle(one)
        waitUntil("failed") { phase() is AudioPhase.Failed }
        val failed = phase() as AudioPhase.Failed
        assertTrue(failed.retry)
        assertEquals("room_render.download_failed", failed.error.key)
        failures.remove("one.ogg")
        playing(one)
        assertEquals(listOf("one.ogg", "one.ogg"), fetched)
        // A download cancelled from the card ends the sound quietly.
        failures["two.ogg"] = DownloadFailed(null)
        audio.toggle(two)
        waitUntil("ended") { audio.state.value == null }
    }

    @Test
    fun aFileThePlatformCannotPlaySaysSo() {
        audio.toggle(one)
        waitUntil("the player prepares") { engines.singleOrNull()?.listener != null }
        val engine = engines.single()
        engine.listener!!.failed()
        val failed = phase() as AudioPhase.Failed
        assertEquals("room_timeline.unsupported_media", failed.error.key)
        assertEquals(false, failed.retry)
        assertEquals("release", engine.calls.last())
        // A tap does not download it again.
        audio.toggle(one)
        assertEquals(phase(), failed)
        assertEquals(listOf("one.ogg"), fetched)
    }

    @Test
    fun afterALossTheFocusIsGivenBackAndAPlayOnStaysPlaying() {
        val engine = playing(one)
        // A call takes the focus for a while: paused, the request given back.
        focus.loss!!()
        assertEquals(AudioPhase.Paused, phase())
        assertEquals("abandon", focus.calls.last())
        // The call ended; nothing plays by itself. The user taps play: it plays, and stays so.
        assertEquals("pause", engine.calls.last())
        audio.toggle(one)
        focus.deliver()
        assertEquals(AudioPhase.Playing, phase())
        assertEquals("start", engine.calls.last())
        assertEquals(listOf("request", "abandon", "request"), focus.calls)
    }

    @Test
    fun aLateLossOfAnOlderRequestDoesNotPauseTheSoundNow() {
        playing(one)
        val first = focus.loss!!
        audio.toggle(one)
        audio.toggle(one)
        assertEquals(AudioPhase.Playing, phase())
        first()
        assertEquals(AudioPhase.Playing, phase())
    }

    @Test
    fun theFocusDecides() {
        val engine = playing(one)
        // Another app takes it: paused.
        focus.loss!!()
        assertEquals(AudioPhase.Paused, phase())
        assertEquals("pause", engine.calls.last())
        // Refused: it stays paused and does not start.
        focus.grant = false
        audio.toggle(one)
        assertEquals(AudioPhase.Paused, phase())
        assertEquals("pause", engine.calls.last())
    }
}
