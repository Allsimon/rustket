package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.Abilities
import io.github.sokolcloud.rustket.ffi.NameCheck
import io.github.sokolcloud.rustket.ffi.NewRoom
import io.github.sokolcloud.rustket.waitUntil
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * The create dialog's "Encrypted" switch: shown for a private group only where the facade's
 * abilities offer it, preset to their default, on and locked where forced; what `create_room`
 * gets is what the switch shows; the choice kept in the form's saved fields; the screen's wiring.
 */
class CreateEncryptedTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val created = CopyOnWriteArrayList<NewRoom>()

    @After
    fun stop() = scope.cancel()

    private fun abilities(offered: Boolean, default: Boolean = false, forced: Boolean = false) = Abilities(
        createChannel = true,
        createPrivate = true,
        createDirect = true,
        directoryRooms = false,
        directoryPeople = false,
        createEncrypted = offered,
        createEncryptedDefault = default,
        createEncryptedForced = forced,
    )

    private fun sub() = CoroutineScope(scope.coroutineContext + SupervisorJob())

    private fun form(isPrivate: Boolean, abilities: MutableStateFlow<Abilities?>, fields: FormFields = FormFields(name = "room")) = NewRoomForm(
        sub(),
        1,
        isPrivate,
        check = { NameCheck.OK },
        makeRoom = { room ->
            created += room
            "RID"
        },
        log = {},
        fields = fields,
        members = PeoplePicker(sub(), 1, { error("no search") }, {}, NewRules.MAX_MEMBERS, emptyList()),
        abilities = abilities,
    )

    @Test
    fun theSwitchFollowsTheAbilitiesOverEveryCombination() {
        for (isPrivate in listOf(false, true)) {
            assertNull(FormRules.encryptSwitch(isPrivate, null, true))
            for (offered in listOf(false, true)) {
                for (default in listOf(false, true)) {
                    for (forced in listOf(false, true)) {
                        for (choice in listOf(null, false, true)) {
                            val a = abilities(offered, default, forced)
                            val expected = when {
                                !isPrivate || !offered -> null
                                forced -> EncryptSwitch(on = true, locked = true)
                                else -> EncryptSwitch(on = choice ?: default, locked = false)
                            }
                            assertEquals("$isPrivate $offered $default $forced $choice", expected, FormRules.encryptSwitch(isPrivate, a, choice))
                        }
                    }
                }
            }
        }
        assertEquals(text("mobile.new.encrypted_help"), FormRules.encryptHelp(EncryptSwitch(on = false, locked = false)))
        assertEquals(text("mobile.new.encrypted_forced"), FormRules.encryptHelp(EncryptSwitch(on = true, locked = true)))
        assertResolvable(text("mobile.new.encrypted_help"))
        assertResolvable(text("mobile.new.encrypted_forced"))
        assertResolvable(text("room_panel.encrypted"))
    }

    private suspend fun createdWith(f: NewRoomForm): NewRoom {
        f.state.await("checked") { FormRules.canCreate(it) }
        val before = created.size
        f.create()
        waitUntil("created") { created.size > before }
        return created.last()
    }

    @Test
    fun aGroupIsCreatedAsTheSwitchShows() = runBlocking<Unit> {
        // Untouched: the facade's default, also when the abilities arrive after the form opened.
        val late = MutableStateFlow<Abilities?>(null)
        val f1 = form(isPrivate = true, abilities = late)
        late.value = abilities(offered = true, default = true)
        f1.state.await("the abilities") { it.abilities != null }
        assertTrue(createdWith(f1).encrypted)
        // Switched off by the person: sent off, and kept in the saved fields.
        val f2 = form(isPrivate = true, abilities = MutableStateFlow(abilities(offered = true, default = true)))
        f2.state.await("the abilities") { it.abilities != null }
        f2.encrypted(false)
        assertEquals(false, f2.fields().encrypted)
        assertFalse(createdWith(f2).encrypted)
        // Forced: the switch cannot be turned off, the group goes encrypted.
        val f3 = form(isPrivate = true, abilities = MutableStateFlow(abilities(offered = true, forced = true)), FormFields(name = "room", encrypted = false))
        f3.state.await("the abilities") { it.abilities != null }
        f3.encrypted(false)
        assertTrue(createdWith(f3).encrypted)
        // Not offered: a restored choice is not sent, the switch does nothing.
        val f4 = form(isPrivate = true, abilities = MutableStateFlow(abilities(offered = false)), FormFields(name = "room", encrypted = true))
        f4.state.await("the abilities") { it.abilities != null }
        f4.encrypted(true)
        assertFalse(createdWith(f4).encrypted)
        // A channel: never encrypted, whatever was kept.
        val f5 = form(isPrivate = false, abilities = MutableStateFlow(abilities(offered = true, default = true)), FormFields(name = "room", encrypted = true))
        f5.state.await("the abilities") { it.abilities != null }
        assertFalse(createdWith(f5).encrypted)
        // A restored choice is the switch's value.
        val f6 = form(isPrivate = true, abilities = MutableStateFlow(abilities(offered = true, default = false)), FormFields(name = "room", encrypted = true))
        f6.state.await("the abilities") { it.abilities != null }
        assertTrue(createdWith(f6).encrypted)
    }

    private fun source(path: String): String {
        val p = "src/main/kotlin/io/github/sokolcloud/rustket/$path"
        val file = listOf(java.io.File(p), java.io.File("app/$p")).firstOrNull { it.isFile } ?: error("$p not found")
        return SourceGuard.stripComments(file.readText())
    }

    /** No JVM test draws the form: a guard that it shows the rules' switch and that the account's abilities reach it. */
    @Test
    fun theFormShowsTheRulesSwitch() {
        val ui = source("ui/NewRoom.kt")
        assertTrue(ui.contains("FormRules.encryptSwitch(form.isPrivate, state.abilities, state.encrypted)?.let { sw ->"))
        assertTrue(ui.contains("tr(FormRules.encryptHelp(sw)),"))
        assertTrue(ui.contains("sw.on,"))
        assertTrue(ui.contains("enabled = enabled && !sw.locked,"))
        assertTrue(ui.contains("onChange = form::encrypted,"))
        val core = source("app/AppCore.kt")
        assertTrue(core.contains("abilities = entry.timedFlow.map { it.snapshot.abilities }.distinctUntilChanged(),"))
        val activity = source("MainActivity.kt")
        assertTrue(activity.contains("f.encrypted?.let { outState.putBoolean(KEY_NEW_ENCRYPTED, it) }"))
        assertTrue(activity.contains("encrypted = if (state.containsKey(KEY_NEW_ENCRYPTED)) state.getBoolean(KEY_NEW_ENCRYPTED) else null,"))
    }
}
