# Rustket for Android

Jetpack Compose (Material 3) app over the shared Rust core: the UniFFI facade
`crates/rustket-ffi`, built by `build-rust.sh` and loaded as `librustket_ffi.so`.

## Prerequisites

- JDK 17 (`java` on `PATH` or `JAVA_HOME`).
- python3 (`build-rust.sh` writes the third-party notices with it).
- Android SDK at `ANDROID_HOME` (or `sdk.dir` in an untracked `local.properties`) with the
  licenses accepted. Gradle passes the NDK it resolves from either to `build-rust.sh`; run
  by hand, the script needs `ANDROID_HOME` or `ANDROID_NDK_HOME` in the environment. AGP installs missing components itself on the first build:
  SDK Platform 37.1 (`platforms/android-37.1`) and Build-Tools 36.0.0.
- Gradle itself comes from the wrapper (`gradlew`, distribution checksum pinned).
- Rust (rustup) with the targets `aarch64-linux-android`, `armv7-linux-androideabi` and
  `x86_64-linux-android`:
  `rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android`.
- cargo-ndk 4.1.2: `cargo install cargo-ndk --version 4.1.2 --locked`.
- Android NDK 27.0.12077973 (`sdkmanager "ndk;27.0.12077973"`), at
  `$ANDROID_HOME/ndk/27.0.12077973` or given by `ANDROID_NDK_HOME`. CMake is not needed.

## Build and test

```sh
cd mobile/android
./gradlew assembleDebug assembleRelease testDebugUnitTest lintDebug assembleDebugAndroidTest
```

`preBuild` depends on the task `buildRust`, which runs `build-rust.sh`; cargo decides what is
out of date (a no-op run takes a few seconds, a cold one several minutes). With
`-Prustket.skipRustBuild=true` Gradle does not run it (CI runs the script itself first, with
`RUSTKET_CARGO_FLAGS=--locked`); its outputs must then already exist.

Outputs: `app/build/outputs/apk/debug/app-debug.apk`,
`app/build/outputs/apk/release/app-release-unsigned.apk` (R8-minified, unsigned) and, with
`bundleRelease`, `app/build/outputs/bundle/release/app-release.aab` (unsigned).
After one online build everything is cached and `--offline` works.

## Release builds

Releases are built, signed and published by `.github/workflows/android-release.yml` from a
tag `android-v<version>-<build>` (`docs/mobile.md`, Releasing for Android). Locally:

```sh
# The release's version: versionName <version>+1 (1.2.3+1: versionCode 1020301), unsigned.
./gradlew -Prustket.buildNumber=1 assembleRelease bundleRelease
# Signed by Gradle (app-release.apk with v2 and v3, app-release.aab): the key from the
# environment only, never from a file in the repository or a command-line argument.
# RUSTKET_ANDROID_KEY_PASSWORD is optional (default: the keystore's password).
export RUSTKET_ANDROID_KEYSTORE=/path/outside/the/repo/rustket-release.p12
export RUSTKET_ANDROID_KEY_ALIAS=rustket
read -rs RUSTKET_ANDROID_KEYSTORE_PASSWORD && export RUSTKET_ANDROID_KEYSTORE_PASSWORD
./gradlew --no-daemon --no-configuration-cache -Prustket.buildNumber=1 assembleRelease bundleRelease
unset RUSTKET_ANDROID_KEYSTORE RUSTKET_ANDROID_KEY_ALIAS RUSTKET_ANDROID_KEYSTORE_PASSWORD
```

Setting some but not all of `RUSTKET_ANDROID_KEYSTORE`, `RUSTKET_ANDROID_KEYSTORE_PASSWORD` and
`RUSTKET_ANDROID_KEY_ALIAS` fails the build; none leaves the release build unsigned.
`--no-configuration-cache` keeps the passwords out of Gradle's configuration cache (it is
encrypted, but stays on disk); `--no-daemon` and the `unset` keep them from staying in a Gradle
daemon's environment (up to 3 hours) and in the shell.

`release-artifacts.sh` checks, signs and verifies an APK and a bundle with the SDK tools
(`check`: package, version, neither file debuggable, recorded commit (`EXPECT_REVISION`),
libraries, their GNU build IDs and the bundle's symbol files (with a `.symtab`), the third-party
notices in both, and 16 KB alignment of both;
`sign`: apksigner and jarsigner with the same `RUSTKET_ANDROID_*` variables; `verify`: signatures and the
certificate's SHA-256 against `EXPECT_CERT_SHA256`). The release workflow signs with it, and
`mobile.yml` runs all three with a key made for the job. A build records its commit only when
`GITHUB_SHA` is set (as in every workflow run): `GITHUB_SHA=$(git rev-parse HEAD) ./gradlew …`
makes a local build that `check` accepts with `EXPECT_REVISION`; without it the build records
`unknown` (docs/mobile.md, What a build records).

Lint treats warnings as errors; checks that depend on newly published versions or on the
date are disabled in `app/build.gradle.kts`.

## Versions

- Gradle: `gradle/wrapper/gradle-wrapper.properties`. Update with
  `./gradlew wrapper --gradle-version <v> --distribution-type bin --gradle-distribution-sha256-sum <sha256>`
  (checksum from `https://services.gradle.org/distributions/gradle-<v>-bin.zip.sha256`), then
  run it a second time so the wrapper jar and scripts come from the new version.
- Plugins and libraries: `gradle/libs.versions.toml`, exact versions only.
- App version: `versionName` is `[workspace.package] version` of the root `Cargo.toml` and
  `versionCode` 1. A release passes the Gradle property `rustket.buildNumber` (1 to 99):
  `versionName` `<version>+<build>`, `versionCode`
  `major * 1_000_000 + minor * 10_000 + patch * 100 + build` (`buildSrc`, `AppVersion`; it
  refuses a minor or patch above 99, a pre-release version and codes above Play's limit). Its
  unit tests (`buildSrc/src/test`) run whenever buildSrc is rebuilt, or with
  `./gradlew -p buildSrc test`.
- rustls-platform-verifier AAR (`org.rustls:rustls-platform-verifier`): its version is the
  version of the crate `rustls-platform-verifier-android` in the root `Cargo.lock`. It comes
  from a GitHub raw URL, so `gradle/verification-metadata.xml` pins its sha256 (all other
  groups are trusted). After the crate changes version, download the new `.aar` and `.pom`
  from `https://github.com/rustls/rustls-platform-verifier/raw/maven-archive/android-release-support/maven/org/rustls/rustls-platform-verifier/<v>/`,
  check them, and replace the component in `verification-metadata.xml` with their
  `sha256sum`. The build fails on a missing or wrong checksum.

## build-rust.sh

Runs from any directory, without arguments. Environment: `ANDROID_NDK_HOME` (default
`$ANDROID_HOME/ndk/27.0.12077973`; the Gradle task `buildRust` sets it from AGP's NDK
directory, i.e. `sdk.dir` or `ANDROID_HOME` and `ndkVersion`, unless it is already set), `RUSTKET_MOBILE_PROFILE` (default `mobile`),
`RUSTKET_CARGO_FLAGS` (e.g. `--locked`), and `CARGO_TARGET_DIR` when set.

1. `cargo ndk` for `arm64-v8a`, `armeabi-v7a` and `x86_64` at API 26
   (`AWS_LC_SYS_CMAKE_BUILDER=0`) into `app/build/rustJniLibs/<abi>/librustket_ffi.so`, a
   `jniLibs` directory of the `main` source set. The directory is emptied first: cargo-ndk
   skips the copy when the old file is newer. AGP stores the libraries uncompressed and
   16 KB aligned, and strips them with the same NDK (`ndkVersion`).
2. The third-party notices: `python3 -I packaging/notices.py --android` with the Rust targets
   of those ABIs writes `app/build/generated/notices/THIRD-PARTY-NOTICES.txt`, an `assets`
   directory of the `main` source set (emptied first). The Android libraries in it come from
   `notices/libraries.txt`; every build checks that each module of `releaseRuntimeClasspath`
   has a row there (`checkNoticesTable`) and that the file exists (`checkNoticesAsset`).
   Needs python3 (docs/mobile.md, Third-party notices).
3. A host debug build of the library, copied to `app/build/rustHostLib/` for the JVM unit
   tests.
4. The UniFFI Kotlin bindings (package `io.github.sokolcloud.rustket.ffi`), generated by
   `crates/rustket-uniffi-bindgen` from the host library into `app/build/generated/uniffi/`,
   a Kotlin source directory of the `main` source set.

## Tests

- JVM unit tests (`app/src/test`, `testDebugUnitTest`) call the host library through JNA:
  the test JVM gets `-Duniffi.component.rustket_ffi.libraryOverride=<abs path>` for
  `app/build/rustHostLib/librustket_ffi.{so,dylib}`, or for the directory given by
  `-Prustket.hostLibDir=<dir>`. Without the library those tests are skipped, with the reason
  in the report, unless `-Prustket.requireHostLib=true` (the default when Gradle runs
  `buildRust`, i.e. without `skipRustBuild`; CI passes it): then the test task fails. The
  test task adds `127.0.0.1` and `localhost` to `NO_PROXY`/`no_proxy` of the test JVM, so a proxy
  in the environment does not reach the local stubs; run outside Gradle, the server tests skip
  themselves when a proxy would carry requests to 127.0.0.1. `setLogSink` works once per process, so all tests share `TestLogSink`.
  Their temporary directories (`HostLibrary.tempDirs()`) are deleted when the test JVM ends.
- The M2 facade against a REST stub the tests start on 127.0.0.1 (`RestStub`,
  `com.sun.net.httpserver`; it serves the fixtures of `crates/rocketchat/tests/fixtures/`, whose
  directory the test task passes as the system property `rustket.fixturesDir`; the cache key
  holds the files' contents, not the checkout's path):
  `ServersTest` (probe, add, list, duplicate, remove, a web page, a closed port),
  `ObserverTest` (the callback thread, `AccountFlows`, a wrong password, a notice kept until
  collected, a throwing observer, removing and replacing observers), `TwoFactorTest` (an e-mail round, a wrong code,
  `cancelLogin`), `LinksTest` (`handleUrl`), `LifecycleTest` (suspend, resume, network
  changes), `SignedInTest` (a REST sign-in whose session cannot connect, `fetchAsset` and its
  cancellation, `logout`). Rooms need a connected session and are covered by the live test.
- The screens' logic without the library (`app/`): `NavigationTest` (every phase to its screen,
  back, the confirmation's delay), `TextsTest` (every error, connection, sync and login state to a
  generated sentence), `LinkRouterTest` (every `LinkOutcome`, a link handled once),
  `AppLifecycleTest` (rotation is no move to the background, the order of the lifecycle calls,
  network reports), `AppCoreTest` (the app's core object over the REST stub: a login call's error, a
  sign-out's error, a refused link ending the pending browser login, a queued browser URL of an
  ended login, the reading rule, the server's version), `RoomListTest` (each field of a row to what
  is drawn, folded sections, a list and its filter, the first load, the strip, links to rooms, the
  room screen, the settings), `RoomTimeTest`, `PictureLoaderTest`, `LetterAvatarTest`, `SearchTest`,
  `RoomListCoreTest` (search, sign-out, rooms, drafts, the room's session and links over the stub),
  `RoomTimelineTest` (a message's text to what is drawn, grouping, days, the divider, the top,
  the notes on what the core cut),
  `RoomReadingTest` (rows on screen and their reports, paging, staying in place, the unread bar, the
  jump), `RoomSessionTest` (the open room over a fake handle: visibility, detaching once, sending,
  retry and discard, mark read, the jump, a new epoch, the core's draft, the uploads beside the timeline), `AttachmentsTest` (each
  attachment kind to what is drawn, with missing fields, the nesting, a picture's place, sizes, the
  bounds of a row's texts, a file's address), `DownloadsTest` (one request per address for two
  askers, progress from another thread, cancel and its late progress, a failure kept until asked
  again, the errors' sentences, sign-out, a file the facade removed), `MediaRulesTest` (what a
  tap on each attachment kind does in each state, the type handed to another app, the viewer's
  decode rules and sampling, a decoder that fails or runs out of memory, a decode freed after its
  screen was left, the viewer's download caps, a picture shown as a file, the addresses the app
  reads, what happens to a save's document, its zoom arithmetic, the viewer's and player's place in the
  navigation, when a sound's screen is left for good), `AudioControllerTest` (the player's
  states through a fake: download first, play, pause, seek, another sound, the screen left, a
  failed download, a file that does not play, the audio focus, its loss given back and a play on
  after it), `UploadsTest` (a picked item's
  name, type and size limit known and unknown, a lying size and an endless stream, a failed or
  stopped copy, names that try to leave their directory, the start sweep, when a staged copy is
  deleted, the strip from an uploads list, the attach button by header state, the text's
  refusals), `SendSheetTest` (staging in order and at most ten, refused and unreadable items with
  their names, a provider that throws a runtime exception,
  remove, send in order with the text on the first file, a refusal kept, a refusal of the text, the
  sheet ending during a send, a copy deleted when its row leaves a room's list, the strip's
  buttons), `RoomReplyTest` (the quote bar's state, what a send passes on, each refusal's
  sentence), `MessageActionsTest` (the menu from an action list, its wait and
  `MessageGone`, a chip's tap, the quick row and the picker, who reacted, the editing state and each
  outcome of a save, the draft and reply kept aside, the leave question, delete, the link and the
  clipboard's confirmation), `FindTest` (the search's sections and lines, which answer belongs
  to which text, a `Cancelled` answer, a partial answer and its Retry, the text's limit),
  `TargetsTest` (a target's session: the room id from the handle, the handle taken once or
  detached, each failure's sentence; the room session over a target's handle, a preview; the
  screen without a list row; the navigation, a preview not restored; what each mention and link
  opens), `JoinTest` (the join bar's states, an unreadable preview, a join busy until it answers,
  a wrong code, the composer only after the header), `DirectoryTest` (tabs by abilities, sorts,
  a row's target, paging once per reach, a new query dropping old pages and late answers, a
  failure's Retry, the navigation), `NewRoomTest` (the "new" entries by abilities, what Start
  opens, the people picker's scope, limit, duplicates and rows, which answer belongs to which
  text; the form's name check after a pause, an older answer ignored, Create only for `Ok`, the
  fields sent, each refusal, the unknown outcome without a blind retry, a failed check's Retry,
  restored fields, the fields' limits; the saved state and the navigation), `StartCoreTest`
  (`AppCore`'s wiring over the REST stub with `open_target` and `create_room` answered by fakes:
  the handle an open answered is the room session's, joins through it and is detached once; an
  answer after the screen was left is closed; a created room opens by its id; Start opens once;
  a mention's tap and the user's own name; a form restored before its account comes back),
  `ShowTest` (a screen's `reveal` request: running, `Shown` scrolled to once and marked until the
  mark ends, announced once, `NotLoaded`, `Gone`, the silent endings and another error, a newer
  request replacing an older one whose late answer is ignored, the session's end; the chain of
  steps in each branch: the room on screen or another, with and without `locate`, a thread, a
  failure at each step and where the user is left, `MessageGone`; a link's tap: with a target, to
  the browser, a second tap while the first is answered; "Load older messages" after a `true`
  that showed nothing, and the app's paging going on after a `true` at once), `RoomStackTest`
  (rooms opened from inside one another: Back to where the user was, the list replacing them, at
  most eight, a room of the stack to the front, a room the facade closed, what a process death
  restores), `ShowCoreTest` (`AppCore` over the REST stub with `open_target` answered by fakes:
  the session of a room under another kept and the same after Back, each room leaving the stack
  detached once, the oldest dropped, a room of the stack to the front without a second open, a
  quote's message located and revealed, a link's room opened over the room and Back to it),
  `MessageSearchTest` (a room's search: no call for a blank text, which answer belongs to which
  text, the cancelled call of an older text, the keyboard's action, the field's limit, paging by
  `next_offset` once per reach, nothing found, each failure's sentence and its Retry, a rate
  limit's wait without a call of its own, a restored text, the rows' marks, no text in the state's
  `toString`), `SearchNavTest` (the search over its room, a hit of the room with the search behind
  it and Back to it, a thread's hit over the search, the search leaving with its room, what a
  process death keeps), `SearchCoreTest` (`AppCore` over the REST stub with the room on a fake
  handle: the search asked of the room's handle, a hit revealed at its time without `locate`, Back
  to the same search with its text, hits and place, closing it cancelling its call).
- `LiveFlowTest` walks the app's path through `AccountFlows` and `RoomFlows` against the dev
  server: alice signs in, a private room made over REST appears, a message is sent and one from
  bob arrives, older pages, read, `use {}`/`detach()`, `onClosed`, suspend and resume, sign-out,
  removing the server. It makes its own uniquely named room and deletes it. Opt-in; without the
  property it skips itself, and it skips when an environment proxy would carry requests to the
  server's host:

  ```sh
  ./gradlew testDebugUnitTest --tests '*LiveFlowTest' -Prustket.liveServer=http://localhost:3000
  ```

  Only against the local dev server (`dev/docker-compose.yml`, seeded by `dev/seed.sh`), never
  a production one. A live run is never up to date or taken from the build cache.
- Instrumented tests (`app/src/androidTest`): the Keystore secret store, `initTls`, the app's
  secrets backend, a link handed to the core once across recreated activities and a recreation
  not taken for a move to the background (`MainActivityTest`), a TLS handshake with a
  self-signed server on 127.0.0.1 run by the test (`assets/tls-test-server.p12`, which the
  platform verifier must reject: this proves the JNI path works offline; `TlsHandshakeLoopTest`
  repeats it many times and from several threads with the app's debug-level log sink), and
  `serverInfo` against a live server only when one is given:

  ```sh
  ./gradlew connectedDebugAndroidTest
  # with a server (the test never contacts one on its own):
  ./gradlew connectedDebugAndroidTest \
      -Pandroid.testInstrumentationRunnerArguments.rustket.liveServer=https://chat.example.com
  # or, with the APKs installed:
  adb shell am instrument -w -e rustket.liveServer https://chat.example.com \
      io.github.sokolcloud.rustket.test/androidx.test.runner.AndroidJUnitRunner
  ```

## Threads

A thread opens from its room: the summary under a parent ("%{count} reply", up to three faces,
"Last reply", the unread mark), "Replied in a thread" above a reply also sent to the room (the
thread then goes to that reply, paging back to it), the menu's "Reply in thread" (the composer
takes the focus), and the thread list. The thread screen (`Screen.Thread`, `NavState.thread`
over `NavState.room`) is the room screen's code over a second `RoomSession` on the thread's
handle (`AppCore.threadSession`): the parent above the replies, paging, the composer with "Also
send to channel" (`AlsoSendBox`), the message actions. A thread has one composer however it was
opened (keyed by its `tmid`), and its text, quotes and edit are kept in the activity's saved
state as the room's are. Back returns to where the thread was opened from (the room or the
list) as it was; the room's handle is not visible meanwhile.

The app has no read rule of its own for threads: the facade marks a thread read by itself. The
thread screen reports its rows as a room screen does (`set_visible`, `message_shown` for every
row laid out, the parent included, again after a reconnect, a resume and a reload), and a
thread opened at a reply reports nothing until older pages brought the reply and the list went
to it (or it was not found: then from the newest replies on).

The bell in the thread's top bar, the menu's "Follow thread" / "Unfollow thread" and the bell of
each row of the thread list call `follow_thread`, with no change before the snapshot shows it.
The room's top bar has a Threads button while threads are on there, with the room list's
indicator of its unread threads; it opens the thread list (`Screen.ThreadList`,
`NavState.threadList` over `NavState.room`; `app/ThreadList`, `ui/ThreadListScreen`) on
"Unread" while the room has unread threads, otherwise on "All". The list has the pills "All",
"Following" and "Unread" and a search field; a pill, or a search once typing pauses (350 ms), is
a new facade list (`Room.thread_list`, one `ThreadListSession` per list screen in `AppCore`), the
old one detached at once and its late words dropped. Its next page is asked for when the end of
the list comes into view. The list stays open under a thread opened from it, keeps its place,
and comes back with its pill and search text after a process death. Not there yet: a
notification that opens a thread.

## Finding and starting conversations

The room list's search finds more than the account's own rows. While the field has text, the
rows of `set_room_filter` stay as they are and two sections follow from `Account.find` (asked
after the same pause, `app/Find`: `FindSearch`, `SearchLines`, `FindRules`): "People" (those
whose direct room the list does not show; a row shows the avatar, the name, the user name and
the presence) and "Other rooms" (the account's hidden and archived rooms, marked so, and rooms
the user has not joined, marked "Not joined"). A person whose direct room the list shows (also
one made a moment ago, by its partner's user name) is not listed. The user's own visible rooms
that the core found but the list's filter did not show (the core matches more loosely, as the
desktop's switcher) come right after the list's rows, without a mark. Each person and room is
listed once, whatever the server repeats. A quiet line shows while the server is asked; a new
text drops the old rows at once and cancels its call, and an answer for an older text is never
shown; a partial answer (`complete` false, a failure, or `Cancelled`: the facade replaced the
call with another search's) shows the rows there are and "Could not ask the server" with Retry,
which takes a tap only after the facade's `retry_after_ms`: nothing is asked again by itself,
except once when the list comes back to the front with the search's text (a room opened from it
was left: `ScreenRules.listInFront`, `FindSearch.again`; its rows stay until the answer). A
text over 256 characters is not asked. The text is never logged.

A found row, a directory row, a tapped `@user` or `#room` mention (`MentionRules`; `@all`,
`@here` and the user's own name open nothing, and no tap opens a direct room with oneself) and a
`rocketchat://room` link or notification whose room the list lacks (by its id, or a channel's or
group's path by name, as the desktop: `RoomRequestRules.target`) open through
`Account.open_target` (`app/Targets`: `AppTarget`, `TargetSession`). The room screen then starts
from the target (`NavState.opening`, `Screen.Opening`): "Opening…" with the title of the row or
mention that was tapped (none for a link: its values are never shown), or the failure's sentence
with Back (`TargetText`: "This room does not exist or you cannot see it" for `UnknownRoom`, the
refusals' sentences, "There is no user with this name" for `Refused { Other }` of a user and
"Could not open the room" of a room, the usual errors), and Retry beside Back where a second try
may pass (`Network`, `Timeout`, `NotConnected`, and `RateLimited` once its wait is over). The
handle the facade returns names the room (`Room.rid`); the room's `RoomSession` takes it over
(`OpenedHandle`) instead of opening the room again, so the screen does not wait for the room
list and shows a room the list lacks (`RoomScreenRules.state` with `fromTarget`). A handle
nobody took (the screen left while it opened) is detached; leaving while the call runs cancels
it. Back from the room returns to the list, its search or the directory as they were; a room
opened from inside another room (a mention, a link) goes over it instead (Showing a message). A rotation
keeps the open; after a process death an open under way and a preview are not restored (the room
list shows), a room of the account is restored as before (`AppCore.savedNav`).

A preview (a room the user has not joined: the header's `send` is `NotJoined`) shows its
timeline where the server lets non-members read it, otherwise "Join this room to read its
messages" (or that only members can read it, without a join offer: `JoinRules.unreadable`). In
place of the composer a bar says "You are not a member of this room" with Join when
`header.join` is set, and a code field (a password field, kept only while the screen lives,
never logged or saved) when `code_required` (`JoinBar`, `JoinAction`): busy while `Room.join`
runs, a wrong code and other failures as a sentence in the bar. The composer appears on the same
screen once the header says the user is a member; the app changes nothing before. The message
menu lists what `message_actions` lists, as in any room.

The directory (`Screen.Directory`, `NavState.directory`; `app/Directory`: `DirectoryModel`,
`DirectoryRules`; `ui/Find`) is an entry of the workspace menu while
`abilities.directory_rooms` or `directory_people` is true. Its tabs are the ones the abilities
allow (Channels, People, then Teams) and stay at the top; under them one list scrolls: a search
field (asked after a pause, at most 256 characters), the sorts the kind offers in the desktop's
order and direction (the same sort again turns it round; the chips scroll sideways where they
do not fit), then the rows, so that a landscape screen shows rows. Pages of 25 are asked at the
page's `next_offset` when the list on screen reaches its end, once per reach
(`DirectoryRules.reached`: never on a layout from before the rows came). A new tab, sort or text
drops the pages loaded and shows its first page from the top; an answer for an older query is
ignored; a row a further page brings again (offset paging repeats one when the order shifts) is
dropped, the first kept. A row shows the avatar, the title, the topic (a person's user name) on
one line, the counts and "joined" (a room only; a person's mark is described as a user); a tap
opens it through `open_target`. A failure shows its sentence with Retry (after a
rate limit's wait). Tab, text, sort, pages and place survive a rotation and go when the screen is
left; the directory is not restored after a process death.

Starting a conversation (`app/NewRoom`: `NewRules`, `PeoplePicker`, `PickerLines`,
`NewRoomForm`, `FormRules`; `ui/NewRoom`). The room list has a "new" button (a floating button,
"Create new") while `abilities.create_direct`, `create_channel` or `create_private` is true; it
opens a sheet with the entries the abilities allow: "New direct message", "New channel", "New
private group". Each opens a screen over the room list (`NavState.create`, `Screen.New`, its
model in `AppCore.newScreen`, kept across a rotation). The people picker under both asks
`Account.find` with the text prefixed by `@` (the guide's people-only scope) after the search's
pause, through its own `FindSearch` (one spotlight per account: it and the room list's search
replace each other's waiting call, which ends `Cancelled`: the partial line with Retry). Its
rows are the answer's people and the direct messages the user already has (a `@` search lists
those as rooms of kind `Direct`; a direct room's `name` is the partner's user name), each user
name once, never the user's own, only for the text on screen; each is named by its display name
(a direct room's title) with the user name beside it. Its field takes 255 characters, so that
the `@` query stays one the facade takes. A tap chooses a person or takes them back; chips show
the chosen people, each with a remove button; a person is chosen once, and the picker takes at
most seven others for a direct message (the facade's default; a server that allows fewer answers
`InvalidArgument`, "Too many people for one direct message") and 100 members for a room. Start
opens one person through `open_target(User)` and several through `open_target(Users)`, as any
target ("Opening…" with the first name and "+N" for the others, then the room in the screen's
place); the screen gives way to the open in one change, so a second tap opens nothing more
(`ScreenRules.start`). The form of a channel or private group has the name, checked with
`check_room_name` after a pause (the answer under the field: free, `Invalid`, `Taken`; an answer
for an older text is ignored; a failed check says why, with Retry after a rate limit's wait),
the topic, the members, and "Read-only" and "Broadcast" with the desktop's help sentences
(broadcast turns read-only on and holds it; switched off it leaves read-only on, as the
desktop's dialog). The name takes 256 characters and the topic 1,000 (the facade's limits).
Create takes a tap only for a name checked `Ok` as it stands; it calls `create_room`, shows busy
(no shorter timeout of the app's: the facade may take ten seconds) until the screen gives way,
and opens the new room by its id once the facade answered, through `open_target(Room)` with the
name as the "Opening…" title, which does not wait for the list's row (nothing is shown as
created before; a failure to open it says why there). `NameTaken` and `NameInvalid` show under
the name, `NotAllowed` says the user may not create rooms; after `Network`, `Timeout`,
`RateLimited` or `Server` the form says that the room may have been created and to look for it
in the room list, and Create stays off until the name is changed and checked again (a room that
was made answers `Taken`). The form's fields (name, topic, members, switches) survive a rotation
and a process death (`SavedNav.form`, the activity's state, within the limits above); the busy
state does not, nor does the direct message's screen (the room list shows). A form restored
before its account is back gets its model once the account is there, and its name is checked
once the account is signed in again.

Not there yet: searching all rooms at once, teams and discussions, encrypted rooms, room details (members,
leave, favourite, notifications), and a user's profile card.

## Showing a message

A message is shown where it lives (`app/Show`: `ShowChain`, `ShowRules`, `LinkTaps`,
`LoadMoreRules`; `AppCore.showMessage`). The chain takes a room (the one on screen, one by id, or
a link's target), the message's id and what is known of its place (a search hit's thread and
time): it opens the room over the one on screen when it is another (through `open_target`; a room
already on the stack comes to the front instead), asks `Room.locate` when the place is not known,
then opens the thread over the room when the message is a reply (Back returns to the room) and
asks the thread's screen to show it, else the room's screen (a thread or the thread list over the
room gives way). A step that fails ends the chain with its sentence and leaves the user on the
last screen that opened: the "Opening…" screen says why a room did not open, `MessageGone` from
`locate` says "The message was not found: it was deleted or you cannot see it". Leaving the room
ends the chain; a newer one replaces it. The app looks into no address: which link is a
message's link, where a message lives and whether it is shown are the facade's answers.

A room or thread screen asked to show a message (`RoomSession.show`) calls `Room.reveal` on its
handle; meanwhile a loading line runs at the top and the screen stays usable. Only on `Shown` the
list goes to the row, once (a rotation does not scroll again), and marks it with a tint that fades
after three seconds; TalkBack reads the row once, without moving its focus. The row is put a
quarter of the list's height below its top (less for a taller row), so that what precedes it is in
view (`RevealPlace`). `NotLoaded` ("Couldn't find the message in the history") and `Gone` ("The
message was deleted.") are a notice; `Cancelled`, `UnknownRoom` and `NotConnected` say nothing;
another error its sentence, with Retry (the same reveal again) for the network's, a time-out's and
the server's (`UserAction.Show`). A newer
request replaces a running one and the older one's late answer is ignored. The request lives with
the room's session: it survives a rotation, not a process death.

A tap on a link in a message, a thread or an attachment's text asks `Account.link_target` first
(`AppCore.tapLink`): a link to a message of the server runs the chain (a link to a message of the
room on screen opens no second room screen), any other link goes to the browser as before. A
second tap on the same link while its target, room and place are being answered starts nothing.
A tap on a quote runs the chain in the room on screen with the quote's message id (`locate` finds
its thread and time; the quote's record names no room, so a quote of another room's message
answers `MessageGone`, which a quote tells as "This message is in another conversation or was
deleted"). A `rocketchat://room` link opens its room only: its record has no message
id (the app does not parse the link's path).

Rooms opened from inside one another form a stack (`NavState.below`, `ScreenRules`): a room
opened from a mention or a link goes over the room it was tapped in (with that room's thread or
thread list), and Back returns there as it was. The sessions of the rooms under it stay open and
hidden (`AppCore` keeps them: their place, a preview's handle), so that Back needs no second open;
what a room started stops when it goes under (a reveal, the jump to the first unread, a reply's
paging, a scroll not done: `RoomSession.hidden`), and its list starts again from its kept place
(the room screen is composed once per room, and a frame drawn with another room's view does not
replace that place: `RoomSession.listMemory`); each ends, and its handle is detached, when its
room leaves the stack. A sign-out that closes them all says so once. At most eight rooms, the
oldest dropped first; a room already on it comes to the front. A room opened from the list, its
search, the directory, "new", a `rocketchat://` link or a notice replaces what was over the list,
as before. After a process death the stack's rooms are restored by id (`SavedNav.below`), never a
preview: a preview on screen gives way to the room under it.

The room's list asks for older messages when its top is reached, once per oldest row
(`PagingTrigger`). The facade may answer `load_older` `true` with nothing older shown (it stops a
long run of pages that show nothing): then, while older messages remain and no page loads, the
top of the list offers "Load older messages", which asks again on a tap (`RoomSession.stalled`,
`LoadMoreRules`). The app's own paging (the jump to the first unread, a thread opened at a reply,
a send that quotes a message not loaded) goes on after a `true` at once and ends by
`has_more_before`.

## Searching a room

The room's top bar has "Search messages" (`SearchMessagesAction`; also in a preview, not in a
thread). It opens the search of that room over its screen (`NavState.search`, `Screen.Search`;
`app/MessageSearch`: `MessageSearch`, `MessageSearchRules`; `ui/MessageSearch`): the field in the
top bar, focused with the keyboard up when the search opens empty (not when it comes back with a
text), with a clear button, and the room's name under it; Back closes the search; a notification,
a notice's "open" or a `rocketchat://` link for its room shows the room. The text is asked with `Room.search` on the room's handle after the desktop's pause for
its search panel (350 ms), or at once with the keyboard's search action; a blank text asks
nothing and shows the desktop's hint ("Type to search messages in this room"), and the field
takes at most 256 characters (the facade's limit), so a longer text is never sent. A new text
drops the hits shown and cancels the running call's coroutine; an answer is only shown under the
text it was asked for. Pages are asked at the page's `next_offset` when the list reaches its
end, once per reach, with a progress row (never by the count of hits: the server's page may lose
messages the facade leaves out); a hit a further page repeats is shown once; "No messages found"
for an empty answer with nothing more. A hit shows the author's avatar and name, its time (with
the date when it is not today), its one-line text on at most three lines, and its marks: the
files' count (the only content of a file alone), "(edited)", "Replied in a thread". A failure of
the first page is a sentence in the list's place, of a further page a row after the hits:
`Refused { Encrypted }` the desktop's "Encrypted content cannot be searched", `Refused
{ NotAllowed }` "You cannot search the messages of this room", `InvalidArgument` "This search
could not be run. Check the pattern." (the text stays), these three without Retry (a changed text
asks again); `RateLimited` its sentence with Retry, which takes a tap only after
`retry_after_ms`; the other errors their sentence with Retry. Nothing is asked again by itself.

A tap on a hit shows its message through the chain of Showing a message with the hit's thread
and time (`AppCore.openSearchHit`, no `locate`): a hit of the room's own timeline shows the room
with the search behind it (`OpenSearch.front` false), a thread's reply opens its thread over the
search. Back from the room or the thread returns to the search with its text, hits and place as
they were (the same model; the room's search button also brings it back). The search's state
survives a rotation and goes when the search is closed or its room leaves the screen (another
room opened over it, the list). After a process death only the text is restored, with whether
the search was in front (`SavedNav.search`, `searchText`); its hits are asked again, once the
search is in front. The text and
the hits' texts are never logged (a failure logs its class only) and no hit reaches the saved
state.

## Pictures and files

Files come through `Account.download` (`docs/mobile.md`, Downloads): the facade writes them into
`<cacheDir>/rustket/downloads/…` and answers the path and the server's `content_type`; the app
never writes there, never keeps a path (it asks again; the same call answers from the disk), and
hands a file to another app only through its `FileProvider` (authority `<applicationId>.files`,
not exported, paths limited to `rustket/downloads` and `rustket/outgoing` in
`res/xml/file_paths.xml`): a `content://` address with a read grant for the one receiver, never a
`file://` address or a write grant.

- `app/Downloads` (one per account, owned by `AppCore`, so it outlives a rotation): one download
  per address whoever asks, its state as a flow (idle, running with `done`/`total`, done with the
  file, failed with the error's sentence: `DownloadErrors`), cancel, a failure tried again only
  on a tap; everything dropped at sign-out and when the account is removed. The facade's progress
  calls arrive on its callback thread and only set the flow's value, and only for the download
  that is current. `ui/Files` (`rememberFileActor`) runs a file's action once its download is
  done (kept across a rotation).
- A message's picture: a tap (also while it loads) opens the viewer (`Screen.Viewer`,
  `NavState.media` over the room or thread; `ui/ViewerScreen`); a failed one is tried again on a
  tap; a picture shown as a file in its place (an SVG, a type the app does not decode) acts as a
  file card: a tap downloads it and opens it with another app, its three-dot button has Save to
  phone, Share and "Open with" (`PictureTap.FILE`, `FileMenu`); it is never decoded by the app.
  The viewer shows the timeline's thumbnail at once and replaces it with the original once
  `download(full_url, name, 64 MiB)` is done and decoded, with progress meanwhile and a failure
  with a retry; its Save, Share and "Open with" download the original without that cap
  (`ViewerRules.cap`: the cap is for decoding only). Decoding (`ViewerRules.decode`) goes by the
  download's `content_type` with `PictureRoutes`' rules (SVG and non-images are never decoded:
  the file's actions instead), then by the bounds read first (`inJustDecodeBounds`: over
  10 000 px a side or 100 million pixels is not decoded), sampled down by powers of two so that
  neither side passes 4096 px. GIF and WebP play through `ImageDecoder` from API 28, still below.
  A decode that runs out of memory (here, in the send sheet's small pictures and in the
  timeline's loader) shows the file instead and never ends the process; the file is read through
  a stream, so a file that went is the app's own sentence with a new download, never a platform
  log line with its path; a decode that ends after its screen was left is recycled
  (`Decoding.keepOrFree`). Pinch zoom up to 8×, pan inside the edges, a double tap between
  fitted and 2.5× (`ZoomRules`); a tap hides and shows the bar (name, Save, Share, "Open with");
  the status-bar and navigation-bar icons are light over the black screen (the video's too) and
  given back as they were on leaving; Back closes it; the bitmap is freed when it is left. Not
  restored after a process death (the room is).
- A file card (`ui/FileCards`): a tap downloads it (a ring with the progress; a tap cancels) and
  opens it: `ACTION_VIEW` with the type `FileTypes.forOtherApp` gives (the download's
  `content_type`, else the extension's from `MimeTypeMap`, else `application/octet-stream`); the
  system picks or asks; with no app at all the app says so and offers Save. A second tap on a
  downloaded file opens it without a request. A long press is the message's, as anywhere else on
  the row (its menu: reply, react, delete), also for TalkBack; the file's own menu is on the
  three-dot button: "Save to phone" (the system's create-document picker, then a copy off the
  main thread; when there is nothing to copy into the document it made, after a process death or
  a download that went, or the copy fails, the document is deleted and the user told; a file
  the user chose to overwrite that nothing was written into is left as it was, and an overwrite
  cuts the old file first: `SaveRules`),
  "Share" (an `ACTION_SEND` chooser), "Open with" (a chooser); the viewer and the player have the
  same three. `TapRules` decides what a tap does.
- A sound (`FileMedia.Audio`): the card is a player (play and pause, a seek bar at least 48 dp
  high, position and length), of one size in every state: the seek row is drawn, disabled, before
  the sound is ready, and a failure takes its place. `app/Audio` (`AudioController`, behind `SoundEngine` and `AudioFocus`; the platform's
  `MediaPlayer` and `AudioManager` in `Sound.kt`): the first play downloads the file, then plays
  it from the disk; one sound at a time; the audio focus is asked for and given back, its loss
  (for good or for a while) pauses and gives the request back, a regain plays nothing by itself
  (the user taps), and a new request first gives back an older one; it stops when its room or thread screen is left for good (`MediaPlace.kept`), when the
  app goes to the background and at sign-out. A file the platform cannot play says so and keeps
  the file's menu.
- A video (`FileMedia.Video`): the card shows a play mark, the name and the size; a tap downloads
  it and opens `Screen.Video` (`ui/VideoScreen`: a `VideoView` with the platform's controls, the
  file's three actions in its bar, the position kept across a rotation; Back closes and stops
  it; the video fitted to the screen with its aspect kept, in both orientations). A file the
  platform cannot play says so and offers "Open with"; a file that went offers a new download.

Sending (`app/Uploads`, `app/SendSheet`, `ui/SendFiles`):

- The attach button (left of the composer's field, in a room and a thread) shows only while the
  header's `upload` is `Allowed`, the user may write and no message is being edited
  (`AttachRules`). It opens a sheet: "Photos and videos" (the system's photo picker, at most 10),
  "Camera" (`TakePicture` into a new file of the outgoing directory through the provider; no
  camera permission is declared or asked), "Files" (`OpenMultipleDocuments`, any type, the first
  10 taken). The pickers are registered with the screen, so an answer after a rotation finds them.
- Staging (`Staging`): each picked item is copied off the main thread into
  `<cacheDir>/rustket/outgoing/<random>/<name>`. Only `content://` addresses of other apps are
  read (never `file://`, never the app's own provider, also not as `content://0@<authority>`:
  `PickedRules`, by host). What the provider says is not trusted: the
  name is its last part without control or direction characters, at most 200 bytes with its
  extension (a missing one comes from the type: "image.jpg"), checked to stay in its directory;
  the type is passed on only when well formed (else the facade goes by the extension). A size
  known to be over `RoomHeader.upload_max_bytes` is refused before the copy; the copy writes at
  most the limit (2 GiB without one) and is stopped and removed one byte past it, so a size that
  lies or a stream that never ends writes nothing more; both say the limit in the user's units.
  A provider that fails, a runtime exception included, fails only its item ("This file could not
  be read."). An item refused before or during its copy keeps its name in the sheet ("Preparing…"
  only while it is copied without one, a neutral "File" when none is known).
- The "Send files" sheet (`SendSheet`, kept by the room's session, so a rotation keeps its files
  and text; full height): each file with a small picture (a raster image decoded sampled down,
  never an SVG) or its kind's mark, its name, size and remove button; one message field, whose
  text goes with the first file the facade takes (there is no "Also send to channel" for
  files); Send calls `send_file` once per file, in order, one at a time. A refused file stays
  with its sentence and the others go; a refusal of the text (too long, a slash command) stops
  there with the text kept; the sheet closes once every file went. Not closed while a send is
  under way; after a process death it is gone (its copies are swept, below).
- The uploads strip above the composer and its bars (a bounded place that scrolls), also where the
  user may not write now: per `UploadRow` its name, a progress bar (turning while `Waiting`) and
  Cancel; a failed one its sentence with Retry and Discard. It draws what `on_uploads` says and
  changes nothing before (`UploadStrip`).
- The copies (`StagedFiles`, one per account in `AppCore`): a copy the facade took is deleted once
  its row has left the list of its room or thread (sent, cancelled, discarded, or gone with the
  room) and never before (a retry reads it again): a list from a handle opened after the send is
  complete, a copy sent through the open handle goes only after a list held it and a later one does
  not. All of an account's copies go at a sign-out and when it is removed; a copy removed from the
  sheet, or left in it when its screen is left, at once. At start, once the accounts are restored,
  the outgoing directories no upload lists that are older than a day are removed (a file that
  finished while its room was not open stays until then, or until that room opens again).
- `AccountNotice.UploadFailed` (a file failed while its room was not open) shows "A file was not
  sent." with "Show", which opens the room (or the thread over it), where the failed row waits.

Not there yet: sharing into Rustket from another app, uploads that go on after the system stops
the app (a foreground service), end-to-end encrypted files, pictures of other hosts (link
previews, integration cards: not loaded, the owner's decision), a pager through a room's
pictures, recording a voice message. Audio and video are downloaded whole before they play, and
the app strips no EXIF (the server's setting does).

## App structure

- `RustketApp` calls `NativeBridge.initTls(applicationContext)` (plain JNI, needed by
  rustls-platform-verifier before any TLS), routes Rust logs to logcat (`AndroidLogSink`:
  Debug in debug builds, Info in release), and creates the process-wide `Rustket` with
  `KeystoreSecretStore` and the directories `files/config`, `files/data` and `cache/rustket`
  (the system's cache: it may clear it, Settings counts it as cache, and the file provider
  serves the downloads and the copies of files being sent, `rustket/outgoing`, from it; the
  `no_backup/cache` of earlier builds is removed at start).
- `KeystoreSecretStore`: one AES-256-GCM AndroidKeyStore key (StrongBox when available, no
  user authentication), entries in the private SharedPreferences file `rustket_secrets`.
  Backups are off: the key never leaves the device.
- `app/AppCore`, owned by `RustketApp`: the one `Rustket` (`start()` once, off the main thread),
  the accounts with one `AccountFlows` each for the life of the process, their notices collected
  once, the navigation state, link handling and every call the screens make (on a background
  dispatcher). `LifecycleDriver` runs `suspend()` when the last activity stops and `resume()`
  plus `secretsStatus()` when one starts again (`ForegroundTracker`, from the activity callbacks;
  a configuration change is not a move to the background); `NetworkReporter` turns the default-
  network callback into `networkChanged`.
- `MainActivity` (`singleTask`): hands each `rocketchat://` link to `handleUrl` once (`LinkGate`:
  not again for a recreated activity, a restore or a launch from the recent-apps list), opens
  browser logins in a Custom Tab, and draws `ui/AppShell`. The screen follows from the state
  (`ScreenRules`): add server, restoring, waiting for secrets, login (password form, services,
  "sign in with browser", two-factor, the pending browser login, the account confirmation),
  the room list, a room, the account screen, failed. The diagnostics
  screen (`DiagnosticsViewModel`) is in the workspace menu and on the account screen of debug
  builds. The screen on display (workspace, room, account screen; ids only) is kept in the
  activity's saved state and restored after the process was killed in the background.
- The room list (`ui/RoomListScreen`): the account's `RoomListSnapshot` turned into lines off the
  main thread (`app/RoomList`: `RoomListView`, `RowRules`, `SectionRules`), held still while a
  finger is on the list (`ListHold`); the search sends `set_room_filter` after a pause
  (`FilterSender`) and shows only a list computed for its own filter (`ListRules`), with every
  section open; folded sections per account and user for the life of the process; the room-list
  settings in a bottom sheet (`set_room_list_prefs`). Avatars and message pictures come through
  `Account.fetch_asset` only (one `PictureLoader` in `app/Pictures.kt`:
  per-account memory cache bounded in bytes (an eighth of the heap, at most 64 MiB), one download
  per image, cancelled when nothing waits, dropped at sign-out; an avatar's failure is paused, a
  message picture's is tried again only on a tap or when the account reconnects; the cache is
  emptied when the app's screens are hidden, `onTrimMemory`). The answer's
  `content_type` decides the decoder (`PictureRoutes`): SVG is never decoded, an unknown type only by
  the raster decoder; Android decodes PNG, JPEG, GIF and WebP, sampled down to the size drawn.
  Rocket.Chat's default letter avatars are read for their colour and letter, `LetterAvatars`, and
  drawn by the app; an empty avatar address draws the placeholder without a download. A
  `rocketchat://room` link opens its room by id, or by the path's room name against the rows'
  `room_name` (then their shown name), as the desktop does; once the facade says the list is
  loaded (`RoomListSnapshot.loaded`, which also tells "loading" from "no rooms") a room it lacks
  is opened through `open_target` (Finding and starting conversations). A folded section's header shows the facade's mark (`RoomSection.folded`).
- The room (`ui/RoomScreen`, `ui/MessageRow`): one `RoomSession` per room screen in `AppCore`
  (`app/RoomSession`: the `Room` handle opened once the account's list knows the room and
  detached when the screen is left for good, so a rotation keeps it), its timeline turned into
  list lines off the main thread (`app/Timeline`: grouping as the desktop, day separators, the
  unread divider, the top line), rich text to styled runs (`app/Rich`), each row's body and
  attachments to a model with bounded texts (`app/Attachments`: `MessageModels`, kept per row
  revision). Attachments (`ui/Attachments`): a picture in a place reserved from its claimed size
  (`ImageBox`, as the desktop's `fit_size`), so nothing moves when it arrives; an SVG, a non-image
  answer or one Android cannot decode (or runs out of memory) shows as a file in that place, a failed download says so and
  a tap retries (an answer that cannot be shown, too large for the facade or not a picture, shows
  the file there instead, without a retry), and a tap on a picture opens the viewer (Pictures and
  files); a file card with its kind's mark, name, size in the user's units and extension; a
  quote with author, time, text and its own attachments, tappable when it names a message (shown
  where it lives: Showing a message); an integration's card and a link preview with their link through the safe path; a
  removed file as one quiet line. The top bar's search opens the room's message search (Searching
  a room). Reactions show custom emoji as pictures (an empty place of the
  picture's size while it loads) and "+N" for the ones
  not listed (`more_reactions`). What the core's size bounds cut is said in a dimmed line
  (`RowTexts.textCut` under the body, `RowTexts.hidden` after the attachments), and a copy of a
  cut text says that it copied the beginning, also from Android 13 on (`ClipboardRules`). The
  list is laid out
  from the bottom and opens there, as the desktop does; it follows new messages only while at
  the bottom; where it was (a line's key and offset) and what it follows are kept by the session
  as plain data (`ListMemory`), the list's Compose state only in its composition, so nothing
  outlives the screen or holds an activity. The unread divider stays where it was drawn while
  the facade names none (a jump to the bottom shows the room again), as the desktop keeps it
  while the room is open (`DividerRules`). Reading (`app/Reading`): the room is visible to the
  facade only while the screen is on top, the activity resumed, its window focused and no dialog
  over it (`RoomPresence`); the rows at least half on screen are reported once per appearance, only
  from layouts made while visible, not during a fling (`VisibleRows`, `ShownReporter`,
  `ReportGate`); a jump to the bottom (the button, an own message sent while scrolled up) starts a
  new viewing, so the rows it passed over are never counted as seen; reaching the top loads older
  messages once per reach (`PagingTrigger`); the unread bar (`UnreadBarRules`) shows under the
  facade's `OlderMessages`, and under `FirstUnread` while the row of `first_unread_id` is neither on
  screen nor below the view (the button to the bottom counts it), never while the first page loads;
  under `CatchingUp` and `AskingServer` a bar not on screen yet shows after a second, or four while
  the facade asks the server, so that an incoming message does not flash it, and a bar on screen
  stays (a reconnect makes the room catch up). Its inputs travel inside the published `TimelineView`
  (`waitedLong`, `firstBelow`, `firstShown`), so that no frame mixes two states. It offers "jump to
  the first unread" (to the facade's `first_unread_id`, paging back while the state is
  `OlderMessages`) and "mark read" (without threads, as the desktop's bar). The composer
  (`app/Composer`): the field empties when a send starts and stays editable, one send at a time, a
  refused send puts its text back with the reason (kept until the text changes or the next send;
  each `Refusal` has its own sentence, a slash command the app cannot run keeps its text). Acting
  on a message (`app/Actions`: `MessageActions`, `MenuRules`, `QuickRules`; `ui/MessageActions`): a
  long press opens the message's menu as a sheet, at once, and fills it with what
  `Room.message_actions` lists, asked again each time, in the facade's order (the desktop's) plus
  "Copy text" where the desktop's menu has it; nothing in it takes a tap until the answer is in and a
  moment has passed, and `MessageGone` closes it with its sentence. A row the facade lists nothing
  for (on its way, failed, only on this device, a system or removed message) has only "Copy text"
  (or no menu). When `React` is listed the sheet starts with Rocket.Chat's mobile app's six default
  reactions (a given one is marked and its tap removes it, by its key) and "Add reaction", a small
  picker of about a hundred common emoji in the desktop's groups. A reaction chip (48 dp to touch)
  sets or removes the user's reaction where `RoomHeader.can_react` allows it, by the chip's key; it
  shows busy until the call answers and takes no second tap meanwhile, and nothing changes before the
  timeline does. A long press on a chip, the "+N" after them and "Who reacted" open a read-only sheet
  of `who_reacted` (a copy taken when it opens). "Edit" puts the message's `edit_source` into the
  composer under an "Editing message" bar with cancel; the draft and a reply being composed wait
  aside and come back when the edit is saved or cancelled (the room list's draft is never the edited
  text); the send button saves (`edit`), the field is read-only while it saves, a refusal keeps the
  text with its sentence, and an emptied text asks whether to delete the message instead. The edit is
  kept across a rotation, the background and a process death (whole, or not at all when it is longer
  than the saved state carries); back drops it, asking first when the text was changed (not while it
  saves, and the bar's cancel waits for the save too); a changed edit left another way (a link, a
  notification) waits in the room until it is opened again.
  "Delete" asks with the desktop's words and shows busy until the answer; a refusal stays in the
  dialog. "Copy link" copies `message_link`, "Copy text" the row's whole text; below Android 13 the
  app confirms a copy, from 13 on the system does. Every action runs in the room's session: an answer
  after the room was left says nothing. "Quote" (the facade's `Quote`): the composer shows each quote's author and the start of its text with a
  cancel button (at most 20 per reply, the bars scroll in a bounded place), the quotes go with the
  next send (`SendOptions.quoting`; a quote of a message above the loaded pages first loads older
  pages, since the facade quotes only rows of its timeline, while the composer says that it waits),
  come back when it is refused, and are
  kept as the text is,
  the text kept per room and user while the process lives and for the room on screen in the
  activity's saved state; the core's draft follows the field (`Room.set_draft`, the room list's
  draft mark) when typing pauses (half a second), when the room is hidden or left and at once when
  the field empties, and fills an empty field when the room opens. The account screen shows the
  server's version (`AccountInfo.server_version`) and the rule for marking rooms read
  (`mark_read_on_open`, shared by every account and the desktop) and a link to the privacy policy
  (opened through the safe path). The accent is the brand blue, a shade darker so that it reads as text (`#1366E8`; `#ADC6FF`
  on `#002E69` in the dark scheme). A room archived while open stays
  on screen with its composer's line.
- The logic of the screens (which screen, which sentence for an error or a state, where a link
  goes, the confirmation's accept delay, the lifecycle order) is in plain classes under `app/`,
  tested on the JVM (`app/*Test`).
- Strings: `res/values*/l10n.xml` and `l10n/L10nTable.kt` are generated from the desktop's
  locale files by `cargo run -p rustket-l10n` (never edit them); `l10n/TextResolver` turns the
  facade's `LocalizedText` and `TextLabel` into text (`docs/mobile.md`, Localisation). The
  diagnostics strings in `values/strings.xml` are English only (`translatable="false"`).
- Launcher icon: an adaptive icon (`res/mipmap-anydpi/ic_launcher.xml`, `ic_launcher_round.xml`)
  of two vector drawables, no PNG densities (`minSdk` 26): `drawable/ic_launcher_background.xml`,
  the blue gradient, and `drawable/ic_launcher_foreground.xml`, the white bubble with the sparks
  cut out, also the themed icon's monochrome layer. Both repeat the macOS icon (`mac_tile` in
  `crates/rustket/examples/gen_icons.rs`) by hand; when the desktop icon changes, update them as
  the foreground's comment says.
