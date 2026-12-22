package io.github.sokolcloud.rustket

import io.github.sokolcloud.rustket.app.StartState
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout

/**
 * Accepts the terms of use as a person would with "I agree", for the instrumented tests that need
 * a core that resumes or takes links from outside (a fresh install starts with them pending:
 * links and notification taps are dropped and the core stays suspended). Waits for the start
 * first; does nothing when they were accepted before. Fails when the acceptance was not saved.
 */
fun RustketApp.acceptTermsForTest() = runBlocking {
    withTimeout(20_000) {
        core.lifecycle.state.first { it == StartState.Started }
        if (core.terms.value.pending) core.acceptTerms()
        val end = core.terms.first { !it.saving && (!it.pending || it.failed) }
        check(!end.pending) { "the terms' acceptance was not saved" }
    }
}
