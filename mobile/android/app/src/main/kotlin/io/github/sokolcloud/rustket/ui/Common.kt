package io.github.sokolcloud.rustket.ui

import androidx.annotation.StringRes
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.runtime.mutableStateOf
import androidx.compose.ui.composed
import androidx.compose.ui.focus.onFocusChanged
import kotlinx.coroutines.delay
import androidx.compose.foundation.layout.wrapContentWidth
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.ui.unit.Dp
import io.github.sokolcloud.rustket.app.LayoutRules
import io.github.sokolcloud.rustket.app.Screen
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.l10n.TextResolver
import io.github.sokolcloud.rustket.l10n.textResolver
import kotlinx.coroutines.delay

val LocalTexts = staticCompositionLocalOf<TextResolver> { error("no TextResolver provided") }

/** Provides the resolver of the generated strings, one per configuration. */
@Composable
fun ProvideTexts(content: @Composable () -> Unit) {
    val context = LocalContext.current
    val resolver = remember(context) { textResolver(context) }
    CompositionLocalProvider(LocalTexts provides resolver, content = content)
}

/** A text of the logic layer, in the user's language. */
@Composable
fun tr(text: LocalizedText): String = LocalTexts.current.resolve(text)

/**
 * A generated string. Always formatted, also without arguments: the generated files escape a
 * literal `%` as `%%`.
 */
@Composable
fun str(@StringRes id: Int, vararg args: Any): String = stringResource(id, *args)

/**
 * The content widths every screen uses ([LayoutRules]; mobile/android/README.md, "Window
 * sizes"): a screen states no width of its own, it goes through these and [boundedTo] or
 * [BoundedRows].
 */
object Widths {
    /** Forms: sign-in, settings, the profile. */
    val Form: Dp = LayoutRules.FORM_DP.dp

    /** Lists: the room list, threads, details, members, files, search results, the directory. */
    val List: Dp = LayoutRules.LIST_DP.dp

    /** The chat: timeline, composer, suggestions, typing line, unread bar. */
    val Chat: Dp = LayoutRules.CHAT_DP.dp
}

/**
 * The window as the shell measured it (dp): its size and whether the keyboard is up. Screens
 * read this, never the window themselves, so that one place decides from it.
 */
@Immutable
data class WindowLayout(val widthDp: Int, val heightDp: Int, val keyboard: Boolean)

val LocalWindowLayout = compositionLocalOf { WindowLayout(0, 0, keyboard = false) }

/**
 * How the room list opens something ([LayoutRules.listOpensAsk]): beside a screen that is not
 * the list ([beside], two panes) it first asks that screen whether it may be left ([holds]:
 * `AppCore.holdsLeave`, which shows the screen's own question) and opens nothing while it holds;
 * a row of the room that is itself the screen beside opens nothing ([LayoutRules.rowTapOpens]).
 * In one pane, or beside the list's placeholder, it opens at once.
 */
class ListGate(private val beside: Screen?, private val holds: (Screen) -> Boolean) {
    fun open(action: () -> Unit) {
        if (beside == null || !holds(beside)) action()
    }

    fun openRoom(rid: String, action: () -> Unit) {
        if (beside != null && !LayoutRules.rowTapOpens(beside, rid)) return
        open(action)
    }
}

/** The list's [ListGate]: the shell provides it to the list pane; elsewhere it opens at once. */
val LocalListGate = compositionLocalOf { ListGate(null) { false } }

/** Centred, at most [max] wide, in the width it is given (a pane, a window). */
fun Modifier.boundedTo(max: Dp): Modifier =
    this.fillMaxWidth().wrapContentWidth(Alignment.CenterHorizontally).widthIn(max = max).fillMaxWidth()

/**
 * A scrolling list whose rows are at most [max] wide and centred: [content] gets the side padding
 * ([LayoutRules.sidePaddingDp]) for its `contentPadding`, so that the list itself keeps the whole
 * width and a drag in the margin scrolls it.
 */
@Composable
fun BoundedRows(max: Dp, modifier: Modifier = Modifier, content: @Composable (side: Dp) -> Unit) {
    // It fills what it is given (a weight, a pane), as the list inside does.
    BoxWithConstraints(modifier.fillMaxSize()) {
        val side = LayoutRules.sidePaddingDp(maxWidth.value.toInt(), max.value.toInt()).dp
        content(side)
    }
}

/**
 * A form field of a [ScreenColumn] that comes into view whole, its label and supporting text
 * included: the text field itself keeps only its inner line in view, which leaves an outlined
 * field's label above the top edge in a low window. While it has the focus this asks for the
 * field's decorated bounds (this modifier's node, which holds the label's space) once the
 * keyboard has settled, again when the keyboard opens or closes or the window changes
 * ([LocalWindowLayout]'s derived flag and size, not each frame of the keyboard's animation). A
 * field already whole in view (a phone upright) does not move.
 */
fun Modifier.wholeInView(): Modifier = composed {
    val requester = remember { BringIntoViewRequester() }
    var focused by remember { mutableStateOf(false) }
    val window = LocalWindowLayout.current
    LaunchedEffect(focused, window) {
        if (!focused) return@LaunchedEffect
        // After the keyboard's travel (a new window or keyboard state starts this again): the
        // field is fitted into the viewport that stays.
        delay(SETTLE_MS)
        requester.bringIntoView()
    }
    this.bringIntoViewRequester(requester).onFocusChanged { focused = it.hasFocus }
}

/** About the keyboard's travel. */
private const val SETTLE_MS = 350L

/**
 * A screen's scrolling column: inside the bars, above the keyboard, at most [Widths.Form] wide;
 * [scroll] held by the caller when the place must outlive the screen.
 */
@Composable
fun ScreenColumn(padding: PaddingValues, scroll: ScrollState = rememberScrollState(), content: @Composable ColumnScope.() -> Unit) {
    Box(
        modifier = Modifier
            .fillMaxSize()
            .padding(padding)
            .consumeWindowInsets(padding)
            .imePadding(),
        contentAlignment = Alignment.TopCenter,
    ) {
        Column(
            modifier = Modifier
                .widthIn(max = Widths.Form)
                .fillMaxWidth()
                .verticalScroll(scroll)
                .padding(horizontal = 24.dp, vertical = 16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
            content = content,
        )
    }
}

@Composable
fun Progress(label: String) {
    Row(verticalAlignment = Alignment.CenterVertically) {
        CircularProgressIndicator(modifier = Modifier.size(20.dp), strokeWidth = 2.dp)
        Text(label, modifier = Modifier.padding(start = 12.dp), style = MaterialTheme.typography.bodyMedium)
    }
}

/** An error; a screen reader announces it when it appears or changes. */
@Composable
fun ErrorLine(text: String) {
    Text(
        text,
        color = MaterialTheme.colorScheme.error,
        style = MaterialTheme.typography.bodyMedium,
        modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
    )
}

/**
 * [clock] read every [periodMs] while the screen is resumed and [enabled] (for countdowns);
 * otherwise the time of the last read.
 */
@Composable
fun rememberNow(clock: () -> Long, enabled: Boolean, periodMs: Long = 1_000): Long {
    var now by remember { mutableLongStateOf(clock()) }
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    LaunchedEffect(enabled, lifecycle, periodMs) {
        now = clock()
        if (!enabled) return@LaunchedEffect
        lifecycle.repeatOnLifecycle(Lifecycle.State.RESUMED) {
            while (true) {
                now = clock()
                delay(periodMs)
            }
        }
    }
    return now
}
