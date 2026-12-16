package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.FileKind
import io.github.sokolcloud.rustket.ffi.FileRow
import io.github.sokolcloud.rustket.ffi.FileShape
import io.github.sokolcloud.rustket.ffi.FilesPage
import io.github.sokolcloud.rustket.ffi.FilesQuery
import io.github.sokolcloud.rustket.ffi.LocalizedText
import kotlinx.coroutines.CoroutineScope

/** The room's files' list ([Pager] of [FileRow], filtered by a [FileKind] and a name). */
typealias RoomFilesModel = Pager<FileRow>

/**
 * The files of room [key] (`Room.files`): all of them at once when the screen opens (made behind
 * another screen, [front] false: once it comes to the front), then by the type chips
 * ([Pager.filter], at once) and the name typed (after [pauseMs]); paged as the room's search.
 */
fun RoomFiles(
    key: OpenRoom,
    scope: CoroutineScope,
    pauseMs: Long,
    load: suspend (FilesQuery) -> FilesPage,
    log: (String) -> Unit,
    front: Boolean = true,
): RoomFilesModel = Pager(
    key,
    scope,
    pauseMs,
    { text, filter, offset -> load(FilesQuery(filter as? FileKind ?: FileKind.ALL, text, offset)).let { PageOf(it.rows, it.nextOffset) } },
    { it.fileId },
    log,
    front = front,
    fixed = true,
    failure = MessageListRules::failure,
    filter = FileKind.ALL,
)

/** What a tap on a file of the list does. */
enum class FileTap {
    /** A picture: the viewer. */
    VIEW,

    /** A sound: its player. */
    PLAY,

    /** A video: its player. */
    VIDEO,

    /** Any other file: downloaded, then opened by another app. */
    OPEN,

    /** No address of this server (an encrypted upload, another server's): nothing opens. */
    NONE,
}

object FilesRules {
    /**
     * The largest picture whose own file the list loads as its thumbnail (the facade gives no
     * smaller preview of a file of the list; 512 KiB): a larger one shows the picture's mark, so that a
     * page of photos does not cost tens of megabytes.
     */
    const val MAX_THUMBNAIL_BYTES: ULong = 524_288uL

    /** The type chips, in order. */
    val KINDS = listOf(FileKind.ALL, FileKind.IMAGES, FileKind.VIDEOS, FileKind.AUDIO, FileKind.TEXTS, FileKind.OTHER)

    fun label(kind: FileKind): LocalizedText = when (kind) {
        FileKind.ALL -> text("room_panel.all")
        FileKind.IMAGES -> text("room_panel.files_images")
        FileKind.VIDEOS -> text("room_panel.files_videos")
        FileKind.AUDIO -> text("room_panel.files_audio")
        FileKind.TEXTS -> text("room_panel.files_texts")
        FileKind.OTHER -> text("room_panel.files_other")
    }

    /** What a tap does: by the file's shape, nothing without an address (the facade's word). */
    fun tap(row: FileRow): FileTap = when {
        row.url.isEmpty() -> FileTap.NONE
        row.shape == FileShape.IMAGE -> FileTap.VIEW
        row.shape == FileShape.AUDIO -> FileTap.PLAY
        row.shape == FileShape.VIDEO -> FileTap.VIDEO
        else -> FileTap.OPEN
    }

    /** Whether the row shows the picture itself (its file loaded): a picture of this server known to be small enough. */
    fun thumbnail(row: FileRow): Boolean = row.shape == FileShape.IMAGE && row.url.isNotEmpty() && row.size in 1uL..MAX_THUMBNAIL_BYTES

    /** Why a row cannot be opened (no address of this server), null when it can: an encrypted upload, or a file that is not this server's. */
    fun disabled(row: FileRow): LocalizedText? = when {
        row.url.isNotEmpty() -> null
        row.encrypted -> text("mobile.files.encrypted")
        else -> text("mobile.files.not_here")
    }

    /** The uploader as the row names them: the shown name, else the user name. */
    fun uploader(row: FileRow): String? = row.uploader?.let { a -> a.name.ifEmpty { a.username.orEmpty() } }?.takeIf { it.isNotEmpty() }
}
