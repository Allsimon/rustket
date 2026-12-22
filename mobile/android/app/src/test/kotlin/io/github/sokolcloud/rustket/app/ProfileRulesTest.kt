package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.AccountDeletion
import io.github.sokolcloud.rustket.ffi.AvatarRights
import io.github.sokolcloud.rustket.ffi.CredentialFactor
import io.github.sokolcloud.rustket.ffi.CredentialRights
import io.github.sokolcloud.rustket.ffi.DeletionConfirm
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.FieldError
import io.github.sokolcloud.rustket.ffi.FieldState
import io.github.sokolcloud.rustket.ffi.OwnEmail
import io.github.sokolcloud.rustket.ffi.OwnProfile
import io.github.sokolcloud.rustket.ffi.ProfileCheck
import io.github.sokolcloud.rustket.ffi.ProfileEdits
import io.github.sokolcloud.rustket.ffi.ProfileField
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.TextValue
import java.io.File
import java.nio.file.Files
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

fun ownProfile(
    name: String = "Alice",
    nickname: String = "ali",
    bio: String = "Hello",
    nameState: FieldState = FieldState.EDITABLE,
    nicknameState: FieldState = FieldState.EDITABLE,
    bioState: FieldState = FieldState.EDITABLE,
    canSend: Boolean = true,
    avatarChange: Boolean = true,
    maxBytes: ULong = 1_000u,
    deletion: AccountDeletion = AccountDeletion(true, DeletionConfirm.PASSWORD),
) = OwnProfile(
    canSend,
    ProfileField(name, nameState, null),
    ProfileField(nickname, nicknameState, 120u),
    ProfileField(bio, bioState, 260u),
    "alice",
    OwnEmail("alice@example.org", true),
    AvatarRights(avatarChange, maxBytes),
    CredentialRights(FieldState.EDITABLE, FieldState.EDITABLE, CredentialFactor.NONE),
    deletion,
)

/** The profile screen's pure rules: edits, Save, the errors' and outcomes' sentences, the limits, the avatar copies' sweep. */
class ProfileRulesTest {
    private fun check(name: FieldError? = null, nickname: FieldError? = null, bio: FieldError? = null, changes: Boolean = true) =
        ProfileCheck(name, nickname, bio, changes)

    @Test
    fun onlyTouchedAndChangedFieldsAreEdits() {
        val p = ownProfile()
        assertEquals(ProfileEdits(null, null, null), ProfileRules.edits(ProfileForm(), p))
        assertEquals(ProfileEdits(null, "bob", null), ProfileRules.edits(ProfileForm(nickname = "bob"), p))
        // Typed back to the stored value: untouched again.
        assertEquals(ProfileEdits(null, null, "Bye"), ProfileRules.edits(ProfileForm(name = "Alice", bio = "Bye"), p))
        // An emptied field is an edit (it clears the value).
        assertEquals(ProfileEdits("", null, null), ProfileRules.edits(ProfileForm(name = ""), p))
        // What a field shows: the user's text, else the stored value.
        assertEquals("bob", ProfileRules.shown(ProfileForm(nickname = "bob"), p, ProfileInput.NICKNAME))
        assertEquals("Alice", ProfileRules.shown(ProfileForm(nickname = "bob"), p, ProfileInput.NAME))
    }

    @Test
    fun saveTakesATapExactlyWithoutErrorsWithChangesAndNothingSending() {
        assertTrue(ProfileRules.canSave(check(), sending = false))
        assertFalse(ProfileRules.canSave(check(), sending = true))
        assertFalse(ProfileRules.canSave(check(changes = false), sending = false))
        assertFalse(ProfileRules.canSave(null, sending = false))
        assertFalse(ProfileRules.canSave(check(name = FieldError.Required), sending = false))
        assertFalse(ProfileRules.canSave(check(nickname = FieldError.TooLong(120u)), sending = false))
        assertFalse(ProfileRules.canSave(check(bio = FieldError.Locked), sending = false))
    }

    @Test
    fun eachFieldErrorHasItsSentence() {
        assertEquals("account.err_required", ProfileRules.errorKey(FieldError.Required).key)
        assertEquals("account.err_name_chars", ProfileRules.errorKey(FieldError.NameChars).key)
        val long = ProfileRules.errorKey(FieldError.TooLong(260u))
        assertEquals("account.err_too_long", long.key)
        assertEquals(TextValue.Count(260), long.args.single { it.name == "max" }.value)
        assertEquals("account.locked", ProfileRules.errorKey(FieldError.Locked).key)
        assertEquals(FieldError.NameChars, ProfileRules.error(check(name = FieldError.NameChars), ProfileInput.NAME))
        assertNull(ProfileRules.error(check(name = FieldError.NameChars), ProfileInput.BIO))
    }

    @Test
    fun theRateLimitSaysTheWaitInSecondsRoundedUp() {
        fun seconds(ms: ULong?) = ProfileRules.rateLimitText(ms).let { t -> t.key to t.args.firstOrNull()?.value }
        assertEquals("account.err_rate_limited" to TextValue.Count(42), seconds(42_000u))
        assertEquals("account.err_rate_limited" to TextValue.Count(2), seconds(1_001u))
        assertEquals("account.err_rate_limited" to TextValue.Count(1), seconds(1u))
        assertEquals("account.err_rate_limited_soon" to null, seconds(null))
        assertEquals("account.err_rate_limited_soon" to null, seconds(0u))
    }

    @Test
    fun leavingAsksOnlyWithChangedFields() {
        val p = ownProfile()
        assertFalse(ProfileRules.discardAsks(ProfileForm(), p))
        assertFalse(ProfileRules.discardAsks(ProfileForm(name = "Alice"), p))
        assertTrue(ProfileRules.discardAsks(ProfileForm(name = "Alicia"), p))
        assertTrue(ProfileRules.discardAsks(ProfileForm(bio = ""), p))
        // Not read (yet): anything typed counts.
        assertFalse(ProfileRules.discardAsks(ProfileForm(), null))
        assertTrue(ProfileRules.discardAsks(ProfileForm(nickname = "x"), null))
    }

    @Test
    fun anInputTakesAtMostItsLimitInUtf16Units() {
        val p = ownProfile()
        assertEquals(120, ProfileRules.max(p.nickname))
        assertEquals(260, ProfileRules.max(p.bio))
        // The name: the facade's own bound, and no counter.
        assertEquals(ProfileRules.NAME_MAX, ProfileRules.max(p.name))
        assertFalse(ProfileRules.counted(p.name))
        assertTrue(ProfileRules.counted(p.nickname))
        // An emoji counts two; a pair is never split.
        assertEquals("ab", ProfileRules.fit("ab", "ab😀", 3))
        assertEquals("a😀", ProfileRules.fit("a", "a😀", 3))
        // What the edit put in is cut, the rest kept.
        assertEquals("axyb", ProfileRules.fit("ab", "axyzb", 4))
        // A stored value over the limit can be shortened, not lengthened.
        val long = "x".repeat(10)
        assertEquals(long.dropLast(1), ProfileRules.fit(long, long.dropLast(1), 5))
        assertEquals(long, ProfileRules.fit(long, long + "y", 5))
    }

    @Test
    fun eachOutcomeHasItsSentence() {
        fun said(w: ProfileWrite, e: Throwable) = ProfileRules.errorText(w, e)
        val save = ProfileWrite.SAVE
        val avatar = ProfileWrite.AVATAR
        val cases = listOf(
            said(save, FfiException.Refused(Refusal.NOT_ALLOWED)) to "admin.not_allowed",
            said(avatar, FfiException.Refused(Refusal.NOT_ALLOWED)) to "account.avatar_locked",
            said(ProfileWrite.RESET, FfiException.Refused(Refusal.NOT_ALLOWED)) to "account.avatar_locked",
            said(save, FfiException.Refused(Refusal.OTHER)) to "mobile.refusal.other",
            said(avatar, FfiException.Refused(Refusal.FILE_TOO_LARGE)) to "account.avatar_too_large",
            said(avatar, FfiException.Refused(Refusal.FILE_EMPTY)) to "room_composer.upload.empty",
            said(avatar, FfiException.Refused(Refusal.FILE_TYPE_NOT_ALLOWED)) to "mobile.profile.avatar_type",
            said(save, FfiException.RateLimited(30_000u)) to "account.err_rate_limited",
            said(avatar, FfiException.RateLimited(30_000u)) to "mobile.error.rate_limited_seconds",
            said(save, FfiException.NotConnected()) to "mobile.admin.not_connected",
            said(save, FfiException.NotSignedIn()) to "mobile.error.not_signed_in",
            said(save, FfiException.Unsupported("x")) to "mobile.status.unsupported",
            said(save, FfiException.InvalidArgument("x")) to "mobile.profile.invalid",
            said(avatar, FfiException.InvalidArgument("x")) to "mobile.send_files.read_failed",
        )
        for ((s, key) in cases) {
            assertEquals(key, s.text.key)
            assertTrue(s.error)
            assertFalse(key, s.unsure)
        }
        // Not known: "may have been saved" / "may have changed", for every kind that does not say nothing was done.
        for (e in listOf(FfiException.Network("x"), FfiException.Timeout(), FfiException.Server("x"), FfiException.Internal("x"), IllegalStateException())) {
            assertEquals("mobile.profile.maybe_saved", said(save, e).text.key)
            assertTrue(said(save, e).unsure)
            assertEquals("mobile.profile.avatar_maybe", said(avatar, e).text.key)
            assertTrue(said(ProfileWrite.RESET, e).unsure)
        }
        assertEquals("account.saved", ProfileRules.done(save).text.key)
        assertEquals("account.avatar_updated", ProfileRules.done(avatar).text.key)
        assertEquals("account.avatar_reset_done", ProfileRules.done(ProfileWrite.RESET).text.key)
        assertFalse(ProfileRules.done(save).error)
        // After the screen closed: a refusal says what did not change; an unknown answer as it is.
        assertEquals("mobile.profile.failed_why", ProfileRules.notice(said(save, FfiException.NotConnected())).key)
        assertEquals("mobile.profile.avatar_failed_why", ProfileRules.notice(said(avatar, FfiException.NotConnected())).key)
        assertEquals("mobile.profile.maybe_saved", ProfileRules.notice(said(save, FfiException.Timeout())).key)
        // A profile that cannot be read.
        assertEquals("mobile.error.not_signed_in", ProfileRules.readFailure(FfiException.NotSignedIn()).key)
        assertEquals("mobile.invite.not_connected", ProfileRules.readFailure(FfiException.NotConnected()).key)
    }

    @Test
    fun allFieldsLockedIsSaidOnce() {
        assertFalse(ProfileRules.allLocked(ownProfile(nameState = FieldState.LOCKED)))
        assertTrue(ProfileRules.allLocked(ownProfile(nameState = FieldState.LOCKED, nicknameState = FieldState.LOCKED, bioState = FieldState.LOCKED)))
    }

    @Test
    fun noValueOfTheFormIsWrittenOut() {
        val form = ProfileForm("Secret Name", "Zorro", "Quokka text")
        assertFalse(form.toString().contains("Secret"))
        val s = ProfileState(profile = ownProfile(name = "Secret Name", nickname = "Wombat"), form = form).toString()
        assertFalse(s, listOf("Secret", "Zorro", "Quokka", "Wombat", "alice").any { s.contains(it) })
    }

    @Test
    fun anAvatarsCopyOfAnEarlierProcessGoesAtTheStartWhateverItsAge() {
        val root = Files.createTempDirectory("profile-sweep").toFile()
        try {
            val now = 10_000_000L
            fun dir(name: String, at: Long) = File(root, name).also { it.mkdirs(); File(it, "f.jpg").apply { writeText("x"); setLastModified(at) }; it.setLastModified(at) }
            val earlierAvatar = dir(Staging.AVATAR_PREFIX + "1", now - 1_000)
            val thisProcessAvatar = dir(Staging.AVATAR_PREFIX + "2", now - 10)
            val upload = dir("3", now - 1_000)
            val removed = Staging.sweep(root, emptySet(), now, avatarsBefore = now - 100)
            assertEquals(1, removed)
            assertFalse(earlierAvatar.exists())
            assertTrue(thisProcessAvatar.exists())
            // An upload's copy waits a day, as before.
            assertTrue(upload.exists())
            // And a staged avatar copy lands in a directory of that name.
            val copy = Staging.copy(root, "a.png", "png".byteInputStream(), 10, 10, { true }, Staging.AVATAR_PREFIX)
            assertTrue(copy.parentFile!!.name.startsWith(Staging.AVATAR_PREFIX))
        } finally {
            root.deleteRecursively()
        }
    }
}
