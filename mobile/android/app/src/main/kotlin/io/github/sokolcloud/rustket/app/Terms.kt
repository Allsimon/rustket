package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.Rustket
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch

/** `Rustket.terms_pending` and `accept_terms` (tests answer them). */
interface TermsCalls {
    /** Whether the terms are still to be accepted; also before `start` (the facade's early read). */
    fun pending(): Boolean

    /** Records the acceptance; throws when it was not saved. */
    suspend fun accept()

    companion object {
        fun of(rustket: Rustket): TermsCalls = object : TermsCalls {
            override fun pending(): Boolean = rustket.termsPending()

            override suspend fun accept() = rustket.acceptTerms()
        }
    }
}

/** The terms screen's state: [pending] while they are to be accepted, [saving] while "I agree" runs, [failed] after it failed. */
data class TermsState(val pending: Boolean, val saving: Boolean = false, val failed: Boolean = false)

/**
 * Whether the terms are pending, read from the facade when the app's core is made (before its
 * first decision about resuming) and again after an acceptance; "I agree" saves once at a time.
 * [started] waits for the core's start (the facade records nothing before it), [accepted] runs
 * once the acceptance is saved and the state says so.
 */
class TermsModel(
    private val calls: TermsCalls,
    private val scope: CoroutineScope,
    private val started: suspend () -> Unit,
    private val accepted: () -> Unit,
    private val log: (String) -> Unit,
) {
    private val flow = MutableStateFlow(TermsState(pending = calls.pending()))

    val state: StateFlow<TermsState> = flow.asStateFlow()

    val pending: Boolean get() = flow.value.pending

    fun accept() {
        while (true) {
            val now = flow.value
            if (!now.pending || now.saving) return
            if (flow.compareAndSet(now, now.copy(saving = true, failed = false))) break
        }
        scope.launch {
            val saved = try {
                started()
                calls.accept()
                true
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                // Only the class: the facade's texts carry nothing of the user's, but no text is needed.
                log("terms not accepted: ${e.javaClass.simpleName}")
                false
            }
            val pending = !saved || calls.pending()
            flow.value = TermsState(pending = pending, failed = pending)
            if (!pending) accepted()
        }
    }
}
