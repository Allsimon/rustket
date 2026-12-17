package io.github.sokolcloud.rustket.ui

import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.unit.dp

/**
 * Keeps a focused field's typing place visible in the scrolling column it sits in, above the
 * keyboard, as its text grows (a landscape screen at a large font has room for a few lines only).
 * With the cursor at the end, the field's last [BAND] (its last line and what is under it, the
 * counter) is brought into view; elsewhere the field itself. Apply it to the field's modifier.
 */
@Composable
fun Modifier.cursorInView(value: TextFieldValue): Modifier {
    val requester = remember { BringIntoViewRequester() }
    var focused by remember { mutableStateOf(false) }
    var height by remember { mutableIntStateOf(0) }
    val band = with(LocalDensity.current) { BAND.toPx() }
    LaunchedEffect(value.text, value.selection, focused, height) {
        if (!focused || height == 0) return@LaunchedEffect
        if (value.selection.end >= value.text.length) {
            requester.bringIntoView(Rect(0f, (height - band).coerceAtLeast(0f), 1f, height.toFloat()))
        } else {
            requester.bringIntoView()
        }
    }
    return this
        .bringIntoViewRequester(requester)
        .onFocusChanged { focused = it.hasFocus }
        .onSizeChanged { height = it.height }
}

private val BAND = 96.dp
