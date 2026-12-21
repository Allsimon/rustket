package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.Author
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.FileKind
import io.github.sokolcloud.rustket.ffi.FileRow
import io.github.sokolcloud.rustket.ffi.FileShape
import io.github.sokolcloud.rustket.ffi.FilesPage
import io.github.sokolcloud.rustket.ffi.FilesQuery
import io.github.sokolcloud.rustket.ffi.MessageListKind
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.SearchPage
import io.github.sokolcloud.rustket.waitUntil
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

fun fileRow(
    id: String,
    shape: FileShape = FileShape.OTHER,
    url: String = "https://chat.example.com/file-upload/$id/f",
    name: String = "file $id",
    size: ULong = 10u,
    encrypted: Boolean = url.isEmpty(),
) = FileRow(id, name, null, size, url, 1_000L, Author("u-bob", "bob", "Bob", "", false), shape, encrypted)

/**
 * The lists over a room's details: a message list asked at once with no text and paged as the
 * search, its title and empty sentence by kind, a refusal's sentence; the files by type and name
 * (a new filter or text replacing the rows, an older answer ignored, paging once per reach), what
 * a tap on a file does by its shape and a row without an address.
 */
class PanelListsTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val asked = CopyOnWriteArrayList<String>()
    private val gates = ConcurrentHashMap<String, CompletableDeferred<Unit>>()

    @After
    fun stop() = scope.cancel()

    private fun child() = CoroutineScope(scope.coroutineContext + SupervisorJob(scope.coroutineContext[Job]))

    @Volatile private var listAnswer: (UInt) -> SearchPage = { o -> SearchPage((0 until 3).map { hit("p-$o-$it") }, (o + 25u).takeIf { it < 50u }) }

    private fun list(kind: MessageListKind = MessageListKind.PINNED) = MessageList(OpenRoom("s", "R"), child(), { o ->
        val k = "$kind|$o"
        asked += k
        gates[k]?.await()
        listAnswer(o)
    }, {})

    private fun files(pauseMs: Long = 20) = RoomFiles(OpenRoom("s", "R"), child(), pauseMs, { q: FilesQuery ->
        val k = "${q.kind}|${q.text}|${q.offset}"
        asked += k
        gates[k]?.await()
        FilesPage((0 until 2).map { fileRow("${q.kind}-${q.text}-${q.offset}-$it") }, (q.offset + 25u).takeIf { it < 50u })
    }, {})

    @Test
    fun aMessageListIsAskedAtOnceAndPagedAsTheSearch() = runBlocking<Unit> {
        val m = list()
        m.state.await("first page") { it.loaded && it.hits.size == 3 }
        assertEquals(listOf("PINNED|0"), asked.toList())
        assertEquals(SearchFooter.NONE, MessageSearchRules.footer(m.state.value))
        // The end reached: the next page once, however often the end is reached meanwhile.
        val gate = CompletableDeferred<Unit>().also { gates["PINNED|25"] = it }
        m.reachedEnd()
        waitUntil("asked") { "PINNED|25" in asked }
        // Reached again while the page is asked: nothing more (counted after its answer).
        m.reachedEnd()
        gate.complete(Unit)
        m.state.await("second page") { it.hits.size == 6 && !it.loading }
        assertNull(m.state.value.nextOffset)
        m.reachedEnd()
        assertEquals(listOf("PINNED|0", "PINNED|25"), asked.toList())
    }

    @Test
    fun anEmptyListSaysNothingHereAndARefusalItsSentence() = runBlocking<Unit> {
        listAnswer = { SearchPage(emptyList(), null) }
        val m = list(MessageListKind.STARRED)
        m.state.await("answered") { it.loaded }
        assertEquals(SearchFooter.NOTHING, MessageSearchRules.footer(m.state.value))
        assertEquals(text("room_panel.no_starred"), DetailsRules.empty(PanelKind.STARRED))
        assertEquals(text("room_panel.no_mentions"), DetailsRules.empty(PanelKind.MENTIONS))
        assertEquals(text("room_panel.pinned"), DetailsRules.listTitle(PanelKind.PINNED))
        assertEquals(MessageListKind.MENTIONS, DetailsRules.listKind(PanelKind.MENTIONS))
        assertNull(DetailsRules.listKind(PanelKind.FILES))

        listAnswer = { throw FfiException.Refused(Refusal.NOT_ALLOWED) }
        val refused = list(MessageListKind.MENTIONS)
        val s = refused.state.await("refused") { it.error != null }
        assertEquals(SearchFailure(text("room_panel.err_not_allowed"), retry = false), s.error)
        assertEquals(SearchFooter.FAILED, MessageSearchRules.footer(s))
        listAnswer = { throw FfiException.Network("down") }
        val failed = list().state.await("failed") { it.error != null }
        assertTrue(failed.error!!.retry)
    }

    @Test
    fun theFilesFilterAndTextReplaceTheRowsAndAnOlderAnswerIsIgnored() = runBlocking<Unit> {
        val m = files()
        m.state.await("all") { it.loaded && it.hits.size == 2 }
        assertEquals(listOf("ALL||0"), asked.toList())
        // A type: asked at once, the rows replaced.
        val slow = CompletableDeferred<Unit>().also { gates["IMAGES||0"] = it }
        m.filter(FileKind.IMAGES)
        waitUntil("images asked") { "IMAGES||0" in asked }
        assertTrue(m.state.value.hits.isEmpty())
        // Another type before the first answered: only its answer shows.
        m.filter(FileKind.AUDIO)
        m.state.await("audio") { it.loaded && it.hits.all { r -> r.fileId.startsWith("AUDIO") } && it.hits.size == 2 }
        slow.complete(Unit)
        // A text after the pause, of the type chosen.
        m.type("rep")
        m.state.await("by name") { it.loaded && it.hits.all { r -> r.fileId.startsWith("AUDIO-rep-") } && it.hits.size == 2 }
        assertTrue("AUDIO|rep|0" in asked)
        assertTrue(m.state.value.hits.none { it.fileId.startsWith("IMAGES") })
        // The same type again asks nothing.
        val before = asked.size
        m.filter(FileKind.AUDIO)
        assertEquals(before, asked.size)
        // Paging once per reach: reached again while the page is asked, counted after its answer.
        val two = CompletableDeferred<Unit>().also { gates["AUDIO|rep|25"] = it }
        m.reachedEnd()
        waitUntil("page two asked") { "AUDIO|rep|25" in asked }
        m.reachedEnd()
        two.complete(Unit)
        m.state.await("page two") { it.hits.size == 4 && !it.loading }
        assertEquals(1, asked.count { it == "AUDIO|rep|25" })
        // Cleared: all of the type again, at once.
        m.type("")
        m.state.await("cleared") { it.loaded && it.hits.all { r -> r.fileId.startsWith("AUDIO--") } }
    }

    @Test
    fun aTapOnAFileDoesWhatItsShapeSays() {
        assertEquals(FileTap.VIEW, FilesRules.tap(fileRow("a", FileShape.IMAGE)))
        assertEquals(FileTap.PLAY, FilesRules.tap(fileRow("a", FileShape.AUDIO)))
        assertEquals(FileTap.VIDEO, FilesRules.tap(fileRow("a", FileShape.VIDEO)))
        assertEquals(FileTap.OPEN, FilesRules.tap(fileRow("a", FileShape.OTHER)))
        // No address: nothing opens, whatever its shape, and the row says why: encrypted (its name), or not this server's.
        val sealed = fileRow("a", FileShape.IMAGE, url = "", name = "")
        assertEquals(FileTap.NONE, FilesRules.tap(sealed))
        assertNull(FilesRules.disabled(sealed))
        assertEquals(text("e2e.encrypted_file"), FilesRules.placeholder(sealed))
        val elsewhere = fileRow("a", FileShape.OTHER, url = "", encrypted = false)
        assertEquals(FileTap.NONE, FilesRules.tap(elsewhere))
        assertEquals(text("mobile.files.not_here"), FilesRules.disabled(elsewhere))
        assertNull(FilesRules.disabled(fileRow("a")))
        assertEquals("Bob", FilesRules.uploader(fileRow("a")))
        assertEquals(6, FilesRules.KINDS.size)
        assertEquals(text("room_panel.files_other"), FilesRules.label(FileKind.OTHER))
    }

    @Test
    fun onlyASmallPictureLoadsItsFileAsItsThumbnail() {
        assertTrue(FilesRules.thumbnail(fileRow("a", FileShape.IMAGE, size = 512uL * 1024uL)))
        // Larger, or of a size not known: the picture's mark.
        assertFalse(FilesRules.thumbnail(fileRow("a", FileShape.IMAGE, size = 512uL * 1024uL + 1uL)))
        assertFalse(FilesRules.thumbnail(fileRow("a", FileShape.IMAGE, size = 0uL)))
        assertFalse(FilesRules.thumbnail(fileRow("a", FileShape.IMAGE, url = "")))
        assertFalse(FilesRules.thumbnail(fileRow("a", FileShape.VIDEO)))
    }

    @Test
    fun theStateNamesNoText() = runBlocking<Unit> {
        val m = files()
        m.type("secret name")
        m.state.await("asked") { it.loaded && it.asked == "secret name" }
        assertFalse(m.state.value.toString().contains("secret"))
    }
}
