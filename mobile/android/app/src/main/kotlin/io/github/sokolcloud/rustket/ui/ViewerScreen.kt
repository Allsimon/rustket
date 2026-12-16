package io.github.sokolcloud.rustket.ui

import android.app.Activity
import android.content.Context
import android.content.ContextWrapper
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.ImageDecoder
import android.graphics.drawable.Animatable
import android.graphics.drawable.AnimatedImageDrawable
import android.graphics.drawable.BitmapDrawable
import android.graphics.drawable.Drawable
import android.os.Build
import android.os.Handler
import android.os.Looper
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.detectTransformGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.material3.Button
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.RememberObserver
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.drawIntoCanvas
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.nativeCanvas
import androidx.compose.ui.graphics.painter.BitmapPainter
import androidx.compose.ui.graphics.painter.Painter
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.core.graphics.scale
import androidx.core.view.WindowCompat
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.AppCore
import io.github.sokolcloud.rustket.app.Decoding
import io.github.sokolcloud.rustket.app.DownloadState
import io.github.sokolcloud.rustket.app.FileAction
import io.github.sokolcloud.rustket.app.FileRef
import io.github.sokolcloud.rustket.app.LocalFile
import io.github.sokolcloud.rustket.app.OpenMedia
import io.github.sokolcloud.rustket.app.Screen
import io.github.sokolcloud.rustket.app.ViewerDecode
import io.github.sokolcloud.rustket.app.ViewerDecoder
import io.github.sokolcloud.rustket.app.ViewerRules
import io.github.sokolcloud.rustket.app.Zoom
import io.github.sokolcloud.rustket.app.ZoomRules
import java.io.File
import java.io.FileInputStream
import java.io.IOException
import kotlin.math.max
import kotlin.math.roundToInt
import kotlinx.coroutines.Dispatchers

/** The viewer's picture once decoded. */
private sealed interface Decoded {
    /** A still picture; recycled when the viewer leaves it. */
    class Still(val bitmap: Bitmap) : Decoded

    /** A moving picture (GIF, WebP on API 28+), played while shown. */
    class Moving(val drawable: Drawable) : Decoded

    /** Not a raster picture this viewer decodes, too large, broken or out of memory: the file's actions instead. */
    data object FileOnly : Decoded

    /** The downloaded file went (a sign-out, the facade's cleaning): a sentence and a new download. */
    data object Gone : Decoded
}

/** A header too large for the viewer ([ViewerRules.plan]), seen by the animated decoder. */
private class TooLarge : RuntimeException()

/**
 * The platform's decoders on [file] for [ViewerRules.decode]: the file is read through a stream
 * (a file that went is the app's own failure, never a platform log line with its path), sampled
 * down; GIF and WebP through `ImageDecoder` where it can play them, the still decoder otherwise
 * or when that one fails.
 */
private class PlatformViewerDecoder(private val file: LocalFile) : ViewerDecoder<Decoded> {
    override fun exists(): Boolean = File(file.path).isFile

    override fun bounds(): Pair<Int, Int>? {
        val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        FileInputStream(file.path).use { BitmapFactory.decodeStream(it, null, bounds) }
        return if (bounds.outWidth > 0 && bounds.outHeight > 0) bounds.outWidth to bounds.outHeight else null
    }

    override fun decode(plan: ViewerDecode.Decode): Decoded? {
        if (plan.animated && Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            try {
                val drawable = ImageDecoder.decodeDrawable(ImageDecoder.createSource(File(file.path))) { decoder, info, _ ->
                    if (ViewerRules.plan(file.contentType, info.size.width, info.size.height) !is ViewerDecode.Decode) throw TooLarge()
                    decoder.setTargetSampleSize(plan.sample)
                }
                when (drawable) {
                    is AnimatedImageDrawable -> return Decoded.Moving(drawable)
                    is BitmapDrawable -> drawable.bitmap?.let { return Decoded.Still(it) }
                }
            } catch (_: TooLarge) {
                return Decoded.FileOnly
            } catch (_: IOException) {
                // Below: the still decoder.
            } catch (_: RuntimeException) {
                // Below: the still decoder.
            }
        }
        val options = BitmapFactory.Options().apply { inSampleSize = plan.sample }
        val bitmap = FileInputStream(file.path).use { BitmapFactory.decodeStream(it, null, options) } ?: return null
        if (max(bitmap.width, bitmap.height) > ViewerRules.MAX_DECODED) {
            // A decoder that rounded differently: brought down to the limit.
            val s = ViewerRules.MAX_DECODED.toFloat() / max(bitmap.width, bitmap.height)
            val scaled = try {
                bitmap.scale(max(1, (bitmap.width * s).toInt()), max(1, (bitmap.height * s).toInt()))
            } catch (e: OutOfMemoryError) {
                bitmap.recycle()
                throw e
            }
            if (scaled !== bitmap) bitmap.recycle()
            return Decoded.Still(scaled)
        }
        return Decoded.Still(bitmap)
    }
}

/** [file] decoded for the viewer, off the main thread ([ViewerRules.decode]): never an SVG, never what is not a picture, never the end of the process. */
private fun decodeForViewer(file: LocalFile): Decoded =
    ViewerRules.decode(file.contentType, PlatformViewerDecoder(file), Decoded.FileOnly, Decoded.Gone)

/** What a decode no longer wanted holds: a still bitmap is recycled. */
private fun free(d: Decoded) {
    if (d is Decoded.Still) d.bitmap.recycle()
}

private val MAIN = Handler(Looper.getMainLooper())

/** Draws a [Drawable] (an animated one, playing while remembered) as a Compose painter. */
private class DrawablePainter(private val drawable: Drawable) : Painter(), RememberObserver {
    private var frames by mutableIntStateOf(0)

    private val callback = object : Drawable.Callback {
        override fun invalidateDrawable(who: Drawable) {
            frames++
        }

        override fun scheduleDrawable(who: Drawable, what: Runnable, `when`: Long) {
            MAIN.postAtTime(what, `when`)
        }

        override fun unscheduleDrawable(who: Drawable, what: Runnable) {
            MAIN.removeCallbacks(what)
        }
    }

    override val intrinsicSize: Size
        get() = Size(drawable.intrinsicWidth.toFloat(), drawable.intrinsicHeight.toFloat())

    override fun DrawScope.onDraw() {
        // Read so that each new frame draws again.
        frames
        drawIntoCanvas { canvas ->
            drawable.setBounds(0, 0, size.width.roundToInt(), size.height.roundToInt())
            drawable.draw(canvas.nativeCanvas)
        }
    }

    override fun onRemembered() {
        drawable.callback = callback
        (drawable as? Animatable)?.start()
    }

    override fun onForgotten() = stop()

    override fun onAbandoned() = stop()

    private fun stop() {
        (drawable as? Animatable)?.stop()
        drawable.callback = null
    }
}

/**
 * A picture full screen ([Screen.Viewer]): the timeline's thumbnail at once, replaced by the
 * original once its download (at most [ViewerRules.MAX_BYTES] to decode; the file's actions
 * download it whole) is done and decoded; progress
 * meanwhile, a failure with a retry (the thumbnail stays). Pinch zoom up to 8×, pan inside the
 * edges, a double tap between fitted and 2.5× ([ZoomRules]); a tap hides and shows the top bar
 * (the name, Save, Share, "Open with"). Back closes it; the bitmap is freed when it is left.
 */
@Composable
fun ViewerScreen(core: AppCore, screen: Screen.Viewer, padding: PaddingValues) {
    val media = screen.media
    val ref = remember(media) { FileRef(media.serverId, media.url, media.name) }
    // Save, Share and "Open with" want the original whatever its size; only the decode is capped.
    val actor = rememberFileActor(core, ref, ViewerRules.cap(FileAction.SAVE))
    val decodeCap = ViewerRules.cap(null)
    val startDecodable = { core.background { core.downloads(ref.serverId)?.start(ref.url, ref.name, decodeCap) } }
    // Opening is the tap that asks: a failed download is tried again too (off the main thread:
    // the start looks for the file on the disk).
    LaunchedEffect(ref) { startDecodable() }
    LightBarIcons()
    val state = actor.state.value
    val done = (state as? DownloadState.Done)?.file
    val decoded by produceState<Decoded?>(null, done) {
        value = done?.let { f -> Decoding.keepOrFree(Dispatchers.Default, ::free) { decodeForViewer(f) } }
    }
    DisposableEffect(decoded) {
        val d = decoded
        onDispose { d?.let(::free) }
    }
    val thumb = media.thumb?.let { url -> media.box?.let { box -> rememberPicture(media.serverId, url, box.longerDp.dp) } }
    val thumbBitmap = ((thumb?.value as? PictureState.Loaded)?.picture as? Picture.Bitmap)?.image
    var bar by rememberSaveable { mutableStateOf(true) }

    Box(Modifier.fillMaxSize().background(Color.Black).padding(padding)) {
        when (val d = decoded) {
            is Decoded.Still -> Zoomable(remember(d) { BitmapPainter(d.bitmap.asImageBitmap()) }, media, onTap = { bar = !bar })
            is Decoded.Moving -> Zoomable(remember(d) { DrawablePainter(d.drawable) }, media, onTap = { bar = !bar })
            Decoded.FileOnly -> NotAPicture(media, actor)
            Decoded.Gone -> FileGone(onDownload = startDecodable)
            null -> thumbBitmap?.let { Zoomable(remember(it) { BitmapPainter(it) }, media, onTap = { bar = !bar }) }
        }
        if (decoded == null) {
            Column(
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(8.dp),
                modifier = Modifier.align(Alignment.BottomCenter).padding(24.dp).widthIn(max = 480.dp),
            ) {
                when (state) {
                    is DownloadState.Running -> {
                        val line = downloadingText(state)
                        DownloadRing(state, line, Modifier.size(40.dp))
                        Text(line, color = Color.White, style = MaterialTheme.typography.bodySmall)
                    }
                    is DownloadState.Failed -> {
                        Text(tr(state.error), color = Color.White, textAlign = TextAlign.Center)
                        Button(onClick = startDecodable) {
                            Text(str(R.string.room_timeline_retry))
                        }
                    }
                    // Downloaded, being decoded; or idle until the start above.
                    else -> if (thumbBitmap == null) DownloadRing(DownloadState.Running(0, null), str(R.string.room_timeline_loading), Modifier.size(40.dp))
                }
            }
        }
        if (bar || decoded == Decoded.FileOnly || decoded == Decoded.Gone) {
            MediaBar(media.name, actor, onBack = { core.back(screen) }, modifier = Modifier.align(Alignment.TopCenter))
        }
    }
}

/** The bar over a picture or video: back, the file's name, and its actions. */
@Composable
internal fun MediaBar(name: String?, actor: FileActor, onBack: () -> Unit, modifier: Modifier = Modifier) {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = modifier.fillMaxWidth().background(Color.Black.copy(alpha = 0.6f)).padding(horizontal = 4.dp),
    ) {
        IconButton(onClick = onBack) { Icon(AppIcons.Back, contentDescription = str(R.string.login_back), tint = Color.White) }
        Text(
            name ?: str(R.string.room_render_file),
            color = Color.White,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            style = MaterialTheme.typography.titleMedium,
            modifier = Modifier.weight(1f),
        )
        IconButton(onClick = { actor.act(FileAction.SAVE) }) { Icon(AppIcons.Save, contentDescription = str(R.string.mobile_files_save), tint = Color.White) }
        IconButton(onClick = { actor.act(FileAction.SHARE) }) { Icon(AppIcons.Share, contentDescription = str(R.string.mobile_files_share), tint = Color.White) }
        IconButton(onClick = { actor.act(FileAction.OPEN_WITH) }) {
            Icon(AppIcons.OpenWith, contentDescription = str(R.string.mobile_files_open_with), tint = Color.White)
        }
    }
}

/** A file the viewer does not decode: its name and the file's actions. */
@Composable
private fun NotAPicture(media: OpenMedia, actor: FileActor) {
    Column(
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(12.dp, Alignment.CenterVertically),
        modifier = Modifier.fillMaxSize().padding(24.dp),
    ) {
        Icon(AppIcons.File, contentDescription = null, tint = Color.White, modifier = Modifier.size(48.dp))
        media.name?.let { Text(it, color = Color.White, textAlign = TextAlign.Center, maxLines = 3, overflow = TextOverflow.Ellipsis) }
        Text(str(R.string.mobile_viewer_not_a_picture), color = Color.White, textAlign = TextAlign.Center)
        Button(onClick = { actor.act(FileAction.OPEN_WITH) }) { Text(str(R.string.mobile_files_open_with)) }
        Button(onClick = { actor.act(FileAction.SAVE) }) { Text(str(R.string.mobile_files_save)) }
        Button(onClick = { actor.act(FileAction.SHARE) }) { Text(str(R.string.mobile_files_share)) }
    }
}

/** A downloaded file that is no longer on the disk: the app's sentence and a new download. */
@Composable
internal fun FileGone(onDownload: () -> Unit) {
    Column(
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(12.dp, Alignment.CenterVertically),
        modifier = Modifier.fillMaxSize().padding(24.dp),
    ) {
        Text(str(R.string.mobile_files_gone), color = Color.White, textAlign = TextAlign.Center)
        Button(onClick = onDownload) { Text(str(R.string.room_render_download)) }
    }
}

/**
 * While shown: light status-bar and navigation-bar icons over a black screen (the viewer's, the
 * video's); the bars are given back as they were when it is left.
 */
@Composable
internal fun LightBarIcons() {
    val view = LocalView.current
    DisposableEffect(view) {
        val window = view.context.activity()?.window ?: return@DisposableEffect onDispose {}
        val controller = WindowCompat.getInsetsController(window, view)
        val status = controller.isAppearanceLightStatusBars
        val navigation = controller.isAppearanceLightNavigationBars
        controller.isAppearanceLightStatusBars = false
        controller.isAppearanceLightNavigationBars = false
        onDispose {
            controller.isAppearanceLightStatusBars = status
            controller.isAppearanceLightNavigationBars = navigation
        }
    }
}

private tailrec fun Context.activity(): Activity? = when (this) {
    is Activity -> this
    is ContextWrapper -> baseContext.activity()
    else -> null
}

/** [painter] fitted into the screen, with pinch zoom, pan and a double tap ([ZoomRules]); a tap calls [onTap]. */
@Composable
private fun Zoomable(painter: Painter, media: OpenMedia, onTap: () -> Unit) {
    var box by remember { mutableStateOf(IntSize.Zero) }
    var zoom by remember(painter) { mutableStateOf(Zoom()) }
    fun fit(): Pair<Float, Float> {
        val size = painter.intrinsicSize
        return ZoomRules.fitted(size.width, size.height, box.width.toFloat(), box.height.toFloat())
    }
    val zoomLabel = str(R.string.mobile_viewer_zoom)
    val barLabel = str(R.string.mobile_viewer_toggle_bar)
    val description = media.name ?: str(R.string.preview_image)
    Image(
        painter = painter,
        contentDescription = null,
        contentScale = ContentScale.Fit,
        modifier = Modifier
            .fillMaxSize()
            .onSizeChanged { box = it }
            .semantics {
                contentDescription = description
                onClick(label = barLabel) {
                    onTap()
                    true
                }
                customActions = listOf(
                    CustomAccessibilityAction(zoomLabel) {
                        val (w, h) = fit()
                        zoom = ZoomRules.doubleTap(zoom, box.width / 2f, box.height / 2f, w, h, box.width.toFloat(), box.height.toFloat())
                        true
                    },
                )
            }
            .pointerInput(painter) {
                detectTapGestures(
                    onTap = { onTap() },
                    onDoubleTap = { at ->
                        val (w, h) = fit()
                        zoom = ZoomRules.doubleTap(zoom, at.x, at.y, w, h, box.width.toFloat(), box.height.toFloat())
                    },
                )
            }
            .pointerInput(painter) {
                detectTransformGestures { centroid, pan, factor, _ ->
                    val (w, h) = fit()
                    zoom = ZoomRules.gesture(zoom, factor, pan.x, pan.y, centroid.x, centroid.y, w, h, box.width.toFloat(), box.height.toFloat())
                }
            }
            .graphicsLayer {
                scaleX = zoom.scale
                scaleY = zoom.scale
                translationX = zoom.x
                translationY = zoom.y
            },
    )
}
