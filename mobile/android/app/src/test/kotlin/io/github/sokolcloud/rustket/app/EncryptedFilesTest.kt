package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.Attachment
import io.github.sokolcloud.rustket.ffi.FileMedia
import io.github.sokolcloud.rustket.ffi.FileShape
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** A received end-to-end encrypted file: its mark from the facade's field only, in the timeline and the room's file list. */
class EncryptedFilesTest {
    private val mark = text("e2e.encrypted_file")

    private fun encrypted(a: Attachment) = a.copy(encrypted = true)

    private fun nodes(vararg list: Attachment) = AttachmentRules.tree(list.toList()) { AttachmentRules.shown(it, null, TextBudget(10_000)) }

    @Test
    fun anEncryptedPictureAndFileCarryTheMarkAndTheirAddress() {
        val list = nodes(
            encrypted(AttachmentFixtures.image()),
            encrypted(AttachmentFixtures.file()),
            encrypted(AttachmentFixtures.file(name = "a.mp3", media = FileMedia.AUDIO)),
            encrypted(AttachmentFixtures.file(name = "v.mp4", media = FileMedia.VIDEO)),
        )
        val picture = list[0].shown as Shown.Picture
        assertTrue(picture.encrypted)
        // Opened through the same calls with the address the facade gave.
        assertEquals(AttachmentFixtures.SERVER + "/file-upload/thumb-1/cat.png", picture.url)
        assertEquals(AttachmentFixtures.SERVER + "/file-upload/1/cat.png", picture.fullUrl)
        assertEquals(mark, AttachmentRules.encryptedMark(picture))
        for (n in list.drop(1)) {
            val card = n.shown as Shown.FileCard
            assertTrue(card.encrypted)
            assertEquals(AttachmentFixtures.SERVER + "/file-upload/2/x", card.url)
            assertEquals(mark, AttachmentRules.encryptedMark(card))
        }
        assertResolvable(mark)
    }

    @Test
    fun aPlainFileHasNoMark() {
        for (n in nodes(AttachmentFixtures.image(), AttachmentFixtures.file())) {
            assertNull(AttachmentRules.encryptedMark(n.shown))
        }
        assertFalse((nodes(AttachmentFixtures.image()).single().shown as Shown.Picture).encrypted)
    }

    @Test
    fun onlyAPictureOrAFileTakesTheMark() {
        // A flag on any other attachment (the facade sets it on neither) draws nothing new.
        val list = nodes(
            encrypted(AttachmentFixtures.quote()),
            encrypted(AttachmentFixtures.card(title = "t")),
            encrypted(AttachmentFixtures.removed()),
        )
        assertEquals(3, list.size)
        for (n in list) assertNull("${n.shown}", AttachmentRules.encryptedMark(n.shown))
        assertEquals(nodes(AttachmentFixtures.quote(), AttachmentFixtures.card(title = "t"), AttachmentFixtures.removed()), list)
    }

    @Test
    fun anEncryptedPictureWithoutAThumbnailIsAMarkedCard() {
        val n = nodes(encrypted(AttachmentFixtures.image(url = ""))).single().shown as Shown.FileCard
        assertTrue(n.encrypted)
        assertEquals(AttachmentFixtures.SERVER + "/file-upload/1/cat.png", n.url)
    }

    @Test
    fun aNestedEncryptedFileKeepsItsMarkInItsPlace() {
        val list = nodes(AttachmentFixtures.quote(), encrypted(AttachmentFixtures.file(depth = 1)))
        val child = list.single().children.single().shown as Shown.FileCard
        assertTrue(child.encrypted)
    }

    @Test
    fun theFileListShowsAReadableEncryptedFileByNameWithTheMark() {
        val row = fileRow("e1", FileShape.IMAGE, name = "cat.png", encrypted = true)
        assertTrue(FilesRules.opens(row))
        assertEquals(FileTap.VIEW, FilesRules.tap(row))
        assertNull(FilesRules.placeholder(row))
        assertNull(FilesRules.disabled(row))
        assertEquals(mark, FilesRules.encryptedMark(row))
    }

    @Test
    fun theFileListShowsAnUnreadableEncryptedFileAsEncryptedFileWithoutAction() {
        val row = fileRow("e2", FileShape.OTHER, url = "", name = "", encrypted = true)
        assertFalse(FilesRules.opens(row))
        assertEquals(FileTap.NONE, FilesRules.tap(row))
        assertEquals(mark, FilesRules.placeholder(row))
        assertNull(FilesRules.disabled(row))
        // The name says it; no second mark.
        assertNull(FilesRules.encryptedMark(row))
        assertFalse(FilesRules.thumbnail(fileRow("e3", FileShape.IMAGE, url = "", name = "", size = 10u, encrypted = true)))
    }

    @Test
    fun anEncryptedRowWithANameButNoAddressSaysItCannotBeOpened() {
        val row = fileRow("e4", url = "", name = "cat.png", encrypted = true)
        assertFalse(FilesRules.opens(row))
        assertEquals(FileTap.NONE, FilesRules.tap(row))
        assertNull(FilesRules.placeholder(row))
        assertEquals(mark, FilesRules.encryptedMark(row))
        assertEquals(text("mobile.files.not_here"), FilesRules.disabled(row))
    }

    @Test
    fun theFileListsPlainRowsAreUnchanged() {
        val plain = fileRow("p1", FileShape.OTHER, name = "a.pdf", encrypted = false)
        assertTrue(FilesRules.opens(plain))
        assertNull(FilesRules.placeholder(plain))
        assertNull(FilesRules.disabled(plain))
        assertNull(FilesRules.encryptedMark(plain))
        val elsewhere = fileRow("p2", FileShape.OTHER, url = "", name = "b.pdf", encrypted = false)
        assertFalse(FilesRules.opens(elsewhere))
        assertEquals(text("mobile.files.not_here"), FilesRules.disabled(elsewhere))
        assertNull(FilesRules.encryptedMark(elsewhere))
        assertEquals(text("room_render.file"), FilesRules.placeholder(fileRow("p3", url = "", name = "", encrypted = false)))
        assertResolvable(text("mobile.files.not_here"))
        assertResolvable(text("room_render.file"))
    }
}
