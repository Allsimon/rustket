package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.StorageFailure
import io.github.sokolcloud.rustket.waitUntil
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.cancel
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** The downloads of an account over a fake `Account.download`: shared, progress, cancel, failures, sign-out. */
class DownloadsTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)

    /** A download of a URL with a gate waits for it, then answers its error or a file. */
    private val gates = ConcurrentHashMap<String, CompletableDeferred<Unit>>()
    private val errors = ConcurrentHashMap<String, Throwable>()
    private val calls = CopyOnWriteArrayList<String>()
    private val cancelled = CopyOnWriteArrayList<String>()
    private val progress = ConcurrentHashMap<String, (Long, Long?) -> Unit>()
    private val present = ConcurrentHashMap.newKeySet<String>()

    private val downloads = Downloads(
        scope,
        fetch = { url, name, maxBytes, onProgress ->
            calls += "$url $name $maxBytes"
            progress[url] = onProgress
            try {
                gates[url]?.await()
            } catch (e: CancellationException) {
                cancelled += url
                throw e
            }
            errors[url]?.let { throw it }
            present += "/cache/$url"
            LocalFile("/cache/$url", "application/pdf", 10)
        },
        exists = { it in present },
    )

    @After
    fun stop() = scope.cancel()

    private fun gate(url: String) = CompletableDeferred<Unit>().also { gates[url] = it }

    private fun state(url: String) = downloads.state(url).value

    @Test
    fun twoAskersShareOneRequest() = runBlocking<Unit> {
        val gate = gate("a")
        val first = async(Dispatchers.Default) { downloads.await("a", "a.pdf") }
        val second = async(Dispatchers.Default) { downloads.await("a", "a.pdf") }
        waitUntil("the download started") { calls.size == 1 }
        assertFalse(downloads.start("a", "a.pdf"))
        gate.complete(Unit)
        assertEquals(first.await(), second.await())
        assertEquals(listOf("a a.pdf null"), calls)
        // Done and on the disk: a tap opens it without a request.
        assertFalse(downloads.start("a", "a.pdf"))
        assertEquals(1, downloads.requests)
    }

    @Test
    fun progressIsHandedToTheStateUntilDone() {
        val gate = gate("a")
        assertTrue(downloads.start("a", "a.pdf", maxBytes = 64))
        assertEquals(DownloadState.Running(0, null), state("a"))
        waitUntil("the download started") { progress["a"] != null }
        assertEquals("a a.pdf 64", calls.single())
        // From the facade's callback thread.
        val callback = Thread { progress.getValue("a")(0, 200) }
        callback.start()
        callback.join()
        assertEquals(DownloadState.Running(0, 200), state("a"))
        progress.getValue("a")(50, 200)
        assertEquals(0.25f, (state("a") as DownloadState.Running).fraction)
        gate.complete(Unit)
        waitUntil("done") { state("a") is DownloadState.Done }
        // A late call of the listener changes nothing.
        progress.getValue("a")(60, 200)
        assertEquals("/cache/a", (state("a") as DownloadState.Done).file.path)
        assertNull(DownloadState.Running(5, null).fraction)
    }

    @Test
    fun aCancelStopsTheTransferAndIgnoresItsLateProgress() {
        gate("a")
        downloads.start("a", null)
        waitUntil("the download started") { progress["a"] != null }
        downloads.cancel("a")
        assertEquals(DownloadState.Idle, state("a"))
        waitUntil("the transfer was cancelled") { cancelled == listOf("a") }
        progress.getValue("a")(10, 20)
        assertEquals(DownloadState.Idle, state("a"))
        // A tap starts it again.
        gates.remove("a")
        assertTrue(downloads.start("a", null))
        waitUntil("done") { state("a") is DownloadState.Done }
        assertEquals(2, downloads.requests)
    }

    @Test
    fun aFailureStaysUntilATapTriesAgain() = runBlocking<Unit> {
        val gate = gate("a")
        errors["a"] = FfiException.Network("reset")
        downloads.start("a", "a.pdf")
        gate.complete(Unit)
        waitUntil("failed") { state("a") is DownloadState.Failed }
        val failed = state("a") as DownloadState.Failed
        assertEquals("room_render.download_failed", failed.error.key)
        assertEquals(1, downloads.requests)
        // Asking again is the tap: a new request, which may succeed.
        errors.remove("a")
        val file = downloads.await("a", "a.pdf")
        assertEquals("/cache/a", file.path)
        assertEquals(2, downloads.requests)
    }

    @Test
    fun awaitSaysWhyItEndedWithoutAFile() = runBlocking<Unit> {
        errors["a"] = FfiException.Refused(Refusal.FILE_TOO_LARGE)
        val tooLarge = expectFailure { downloads.await("a", null, 64L shl 20) }
        assertEquals("mobile.refusal.file_too_large", tooLarge.error?.key)
        val gate = gate("b")
        val waiting = async(Dispatchers.Default) { expectFailure { downloads.await("b", null) } }
        waitUntil("the download started") { progress["b"] != null }
        downloads.cancel("b")
        assertNull(waiting.await().error)
        gate.complete(Unit)
    }

    private suspend fun expectFailure(block: suspend () -> Unit): DownloadFailed {
        try {
            block()
        } catch (e: DownloadFailed) {
            return e
        }
        throw AssertionError("expected DownloadFailed")
    }

    @Test
    fun theFacadesErrorsToSentences() {
        assertEquals("mobile.refusal.file_too_large", DownloadErrors.text(FfiException.Refused(Refusal.FILE_TOO_LARGE))?.key)
        assertEquals("room_timeline.dl_error_disk_full", DownloadErrors.text(FfiException.Storage(StorageFailure.FULL))?.key)
        assertEquals("room_timeline.dl_error_permission", DownloadErrors.text(FfiException.Storage(StorageFailure.DENIED))?.key)
        assertEquals("room_render.download_failed", DownloadErrors.text(FfiException.Server("404"))?.key)
        assertEquals("room_render.download_failed", DownloadErrors.text(IllegalStateException())?.key)
        // A cancel is the user's own doing (or a sign-out): no sentence, back to idle.
        assertNull(DownloadErrors.text(FfiException.Cancelled()))
        assertEquals(DownloadState.Idle, DownloadErrors.state(FfiException.Cancelled()))
        for (e in listOf(FfiException.Network("x"), FfiException.NotSignedIn(), FfiException.Refused(Refusal.OTHER))) {
            assertResolvable(DownloadErrors.text(e)!!)
        }
    }

    @Test
    fun anEncryptedFilesRefusalsSayTheDesktopsSentences() {
        for ((refusal, key) in listOf(
            Refusal.FILE_HASH_MISMATCH to "e2e.file_hash_mismatch",
            Refusal.FILE_KEY_MISSING to "e2e.file_key_missing",
            Refusal.IMAGE_TOO_LARGE to "e2e.image_too_large",
        )) {
            val said = DownloadErrors.text(FfiException.Refused(refusal))!!
            assertEquals("$refusal", text(key), said)
            assertEquals(DownloadState.Failed(said), DownloadErrors.state(FfiException.Refused(refusal)))
            assertResolvable(said)
        }
    }

    @Test
    fun aSignOutDropsEveryDownloadAndFile() {
        downloads.start("done", null)
        waitUntil("done") { state("done") is DownloadState.Done }
        gate("running")
        downloads.start("running", null)
        waitUntil("the download started") { progress["running"] != null }
        val flow = downloads.state("running")
        downloads.drop()
        assertEquals(DownloadState.Idle, state("done"))
        assertEquals(DownloadState.Idle, flow.value)
        waitUntil("the transfer was cancelled") { cancelled == listOf("running") }
        // A screen keeps its flow: it shows the next download of its address too.
        assertTrue(downloads.start("running", null))
        assertTrue(flow.value is DownloadState.Running)
        downloads.cancel("running")
        // After the next sign-in the file is downloaded again.
        assertTrue(downloads.start("done", null))
        waitUntil("done again") { state("done") is DownloadState.Done }
        assertEquals(4, downloads.requests)
    }

    @Test
    fun aFileTheFacadeRemovedIsDownloadedAgain() {
        downloads.start("a", null)
        waitUntil("done") { state("a") is DownloadState.Done }
        assertFalse(downloads.start("a", null))
        present.clear()
        assertTrue(downloads.start("a", null))
        waitUntil("done again") { state("a") is DownloadState.Done && downloads.requests == 2 }
    }
}
