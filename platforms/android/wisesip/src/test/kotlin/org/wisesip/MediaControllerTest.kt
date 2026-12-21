package org.wisesip

import android.Manifest
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Test
import org.wisesip.internal.CoreEvent
import android.media.AudioDeviceInfo
import org.wisesip.media.AudioDriver
import org.wisesip.media.AudioOutput
import org.wisesip.media.BridgeMedia
import org.wisesip.media.deviceTypesOf
import org.wisesip.media.CameraDriver
import org.wisesip.media.MediaController
import org.wisesip.media.PictureSink
import java.nio.ByteBuffer

private class FakeAudio : AudioDriver {
    val log = mutableListOf<String>()

    override fun start(microphone: Boolean): Boolean {
        log += "start mic=$microphone"
        return true
    }

    override fun stop() {
        log += "stop"
    }

    override fun play(samples: ShortArray, sampleRate: Int) {
        log += "play"
    }

    override fun setRoute(route: AudioOutput) {
        log += "route $route"
    }
}

private class FakeCamera : CameraDriver {
    val log = mutableListOf<String>()

    override fun start(): Boolean {
        log += "start"
        return true
    }

    override fun stop() {
        log += "stop"
    }

    override fun reclaim() = Unit

    override fun setFacing(facing: CameraFacing) {
        log += "facing $facing"
    }
}

/** A microphone that cannot be had in one way or another, and a speaker. */
private class NoMicrophone(private val how: String) : AudioDriver {
    val log = mutableListOf<String>()

    override fun start(microphone: Boolean): Boolean {
        log += "start mic=$microphone"
        if (!microphone) return true
        if ("false" in how) return false
        throw if ("permission" in how) SecurityException("no permission") else IllegalStateException("no microphone")
    }

    override fun stop() {
        log += "stop"
        if ("stop throws" in how) throw IllegalStateException("stop")
    }

    override fun play(samples: ShortArray, sampleRate: Int) {
        log += "play"
    }
}

class MicrophoneFallbackTest {
    private val ways = listOf("false", "throws", "permission", "false, stop throws", "throws, stop throws")

    private fun quietly(body: () -> Unit) {
        val logger = java.util.logging.Logger.getLogger("WiseSip")
        logger.useParentHandlers = false
        try {
            body()
        } finally {
            logger.useParentHandlers = true
        }
    }

    @Test
    fun aMicrophoneThatCannotBeHadInWhateverWayLeavesTheSpeakerOfAPhoneAndOfAccounts() = quietly {
        for (how in ways) {
            val plain = NoMicrophone(how)
            MediaController(MediaOptions.Automatic, plain, null, { true }).run {
                update(liveCall = 1, video = false, cameraEnabled = false)
                play(ShortArray(960), 48_000)
            }
            val shared = NoMicrophone(how)
            org.wisesip.media.BridgeMedia(MediaOptions.Automatic, shared) { true }.run {
                update(activeCalls = 1)
                play(ShortArray(960), 48_000)
            }
            // What was half open is closed before the speaker opens alone.
            val wanted = listOf("start mic=true", "stop", "start mic=false", "play")
            assertEquals(how, listOf(wanted, wanted), listOf(plain.log, shared.log))
        }
    }

    @Test
    fun aPermissionThatCannotBeAskedIsAMissingOne() = quietly {
        val plain = FakeAudio()
        MediaController(MediaOptions.Automatic, plain, FakeCamera(), { throw IllegalStateException("no answer") })
            .update(liveCall = 1, video = true, cameraEnabled = true)
        val shared = FakeAudio()
        org.wisesip.media.BridgeMedia(MediaOptions.Automatic, shared) { throw IllegalStateException("no answer") }
            .update(activeCalls = 1)
        assertEquals(listOf(listOf("start mic=false"), listOf("start mic=false")), listOf(plain.log, shared.log))
    }
}

class DeviceSwitchTest {
    @Test
    fun theWishesBehindADeviceThatHangsAreOneAndTheNewestIsFollowed() {
        val inside = java.util.concurrent.CountDownLatch(1)
        val release = java.util.concurrent.CountDownLatch(1)
        val log = java.util.concurrent.CopyOnWriteArrayList<String>()
        val device = org.wisesip.media.DeviceSwitch(
            "test", { body -> kotlin.concurrent.thread(isDaemon = true) { body() } },
            { log += "open"; inside.countDown(); release.await(10, java.util.concurrent.TimeUnit.SECONDS); true },
            { log += "close" },
        )
        val first = device.refresh { true }
        assertEquals(true, inside.await(5, java.util.concurrent.TimeUnit.SECONDS))
        val looked = java.util.concurrent.CopyOnWriteArrayList<Int>()
        val later = (1..5_000).map { n -> device.refresh { looked += n; n != 5_000 } }
        assertEquals("completions kept", 1, later.distinct().size)
        assertEquals("the pass that had begun is not the one to wait for", false, later[0] === first || later[0].isCompleted)
        release.countDown()
        val until = System.nanoTime() + 5_000_000_000L
        while (!later.last().isCompleted && System.nanoTime() < until) Thread.sleep(2)
        assertEquals(listOf(true, true), listOf(first.isCompleted, later.last().isCompleted))
        assertEquals("only the newest wish is looked at", listOf(5_000), looked.toList())
        assertEquals(listOf("open", "close"), log.toList())
        assertEquals(false, device.refresh { true } === later.last())
    }
}

class DeviceRetryTest {
    private val logger = java.util.logging.Logger.getLogger("WiseSip")

    @org.junit.Before
    fun quiet() {
        logger.useParentHandlers = false
    }

    @org.junit.After
    fun loud() {
        logger.useParentHandlers = true
    }

    /** A device whose opens run [opening], with the number of the open, and fail when that says false or throws. */
    private class Device(private val opening: (Int) -> Boolean) {
        val log = java.util.concurrent.CopyOnWriteArrayList<String>()
        val switch = org.wisesip.media.DeviceSwitch(
            "test", { body -> kotlin.concurrent.thread(isDaemon = true) { body() } },
            { log += "open"; opening(log.count { it == "open" }) },
            { log += "close" },
        )

        fun follow(wanted: Boolean) = kotlinx.coroutines.runBlocking {
            kotlinx.coroutines.withTimeout(5_000) { switch.refresh { wanted }.await() }
        }
    }

    private fun failed(throwing: Boolean): Boolean = if (throwing) throw IllegalStateException("the open") else false

    @Test
    fun aWishThatComesWhileAnOpenFailsIsTriedAndOneThatComesLaterIsNot() {
        for (throwing in listOf(false, true)) {
            for (newer in listOf(true, false)) {
                val inside = java.util.concurrent.CountDownLatch(1)
                val release = java.util.concurrent.CountDownLatch(1)
                val device = Device { number ->
                    if (number == 1) {
                        inside.countDown()
                        release.await(5, java.util.concurrent.TimeUnit.SECONDS)
                    }
                    if (number <= 2) failed(throwing) else true
                }
                val name = "throwing: $throwing, the newest is wanted: $newer"
                device.switch.refresh { true } // the first call
                assertEquals(true, inside.await(5, java.util.concurrent.TimeUnit.SECONDS))
                device.switch.refresh { false } // it ends
                val last = device.switch.refresh { newer }
                release.countDown()
                kotlinx.coroutines.runBlocking { kotlinx.coroutines.withTimeout(5_000) { last.await() } }
                assertEquals(name, if (newer) 2 else 1, device.log.count { it == "open" })
                // Nothing came while the second one failed, so it is not tried again until it is wanted anew.
                if (newer) {
                    device.follow(true)
                    assertEquals(name, 2, device.log.count { it == "open" })
                    device.follow(false)
                    device.follow(true)
                    assertEquals(name, 3, device.log.count { it == "open" })
                    assertEquals(name, true, device.switch.isOpen)
                }
                assertEquals(name, if (throwing) device.log.count { it == "open" } - (if (newer) 1 else 0) else 0, device.log.count { it == "close" })
            }
        }
    }

    @Test
    fun anOpenThatFailsAndBringsANewWishEachTimeIsTriedAFewTimesAndAgainWhenItIsWantedAnew() {
        lateinit var device: Device
        device = Device {
            device.switch.refresh { true }
            false
        }
        fun opens(): Int {
            repeat(3) { device.follow(true) }
            return device.log.count { it == "open" }
        }
        val first = opens()
        assertEquals("the opens are $first", true, first in 2..5)
        device.follow(false)
        assertEquals("wanted anew", 2 * first, opens())
    }
}

/** A new call after the opens for the one before have used up all their tries. */
class NewCallRetryTest {
    @Test
    fun aCallThatBeginsDuringTheLastFailedOpenOfTheOneBeforeIsTriedAsOftenAsThat() {
        val opening = java.util.concurrent.SynchronousQueue<Int>()
        val answer = java.util.concurrent.SynchronousQueue<Boolean>()
        val opens = java.util.concurrent.atomic.AtomicInteger()
        val audio = object : AudioDriver {
            override fun start(microphone: Boolean): Boolean {
                if (microphone) return false
                opening.put(opens.incrementAndGet())
                return answer.take()
            }
            override fun stop() = Unit
            override fun play(samples: ShortArray, sampleRate: Int) = Unit
        }
        val controller = MediaController(MediaOptions.Automatic, audio, null, { true }, { body -> kotlin.concurrent.thread(isDaemon = true) { body() } })
        fun update(call: Long?) = controller.update(call, video = false, cameraEnabled = false)
        update(1)
        for (n in 1..8) {
            assertEquals("open $n", n, opening.poll(3, java.util.concurrent.TimeUnit.SECONDS))
            if (n == 4) {
                update(null)
                update(2)
            } else {
                update(if (n < 4) 1 else 2)
            }
            answer.put(false)
        }
        assertEquals("the second call has had its tries too", null, opening.poll(300, java.util.concurrent.TimeUnit.MILLISECONDS))
    }
}

class AudioRouteTest {
    @Test
    fun aRouteThatIsSetWhileAnOlderOneIsHandedOverComesAfterIt() {
        for (atOpen in listOf(true, false)) {
            val given = java.util.concurrent.CopyOnWriteArrayList<AudioOutput>()
            lateinit var controller: MediaController
            val audio = object : AudioDriver {
                override fun start(microphone: Boolean) = true
                override fun stop() = Unit
                override fun play(samples: ShortArray, sampleRate: Int) = Unit
                override fun setRoute(route: AudioOutput) {
                    if (route == AudioOutput.Earpiece) {
                        // Telecom's next choice, on its own thread, before this one is in force.
                        kotlin.concurrent.thread { controller.setRoute(AudioOutput.Speaker) }.join(2_000)
                    }
                    given += route
                }
            }
            controller = MediaController(MediaOptions.Automatic, audio, null, { true })
            if (atOpen) controller.setRoute(AudioOutput.Earpiece)
            controller.update(liveCall = 1, video = false, cameraEnabled = false)
            if (!atOpen) controller.setRoute(AudioOutput.Earpiece)
            assertEquals("at the open: $atOpen", listOf(AudioOutput.Earpiece, AudioOutput.Speaker), given.toList())
        }
    }

    @Test
    fun theDefaultRouteIsHandedToTheRunningDriverAndNotToOneThatHasJustStarted() {
        val audio = FakeAudio()
        val controller = MediaController(MediaOptions.Automatic, audio, null, { true })
        controller.update(liveCall = 1, video = false, cameraEnabled = false)
        controller.setRoute(AudioOutput.Speaker)
        controller.setRoute(AudioOutput.Default)
        assertEquals(listOf("start mic=true", "route Speaker", "route Default"), audio.log)
    }

    @Test
    fun aRouteReachesTheRunningDriverAndIsAppliedAgainAtEachStart() {
        val audio = FakeAudio()
        val controller = MediaController(MediaOptions.Automatic, audio, null, { true })

        controller.setRoute(AudioOutput.Speaker)
        assertEquals("not running: nothing to apply to", listOf<String>(), audio.log)
        controller.update(liveCall = 1, video = false, cameraEnabled = false)
        controller.setRoute(AudioOutput.Bluetooth)
        controller.update(liveCall = null, video = false, cameraEnabled = false)
        controller.update(liveCall = 2, video = false, cameraEnabled = false)

        assertEquals(
            listOf("start mic=true", "route Speaker", "route Bluetooth", "stop", "start mic=true", "route Bluetooth"),
            audio.log,
        )
    }

    @Test
    fun eachRouteIsTheDeviceTypesOfItsKindAndDefaultIsNone() {
        assertEquals(listOf(AudioDeviceInfo.TYPE_BUILTIN_EARPIECE), deviceTypesOf(AudioOutput.Earpiece))
        assertEquals(listOf(AudioDeviceInfo.TYPE_BUILTIN_SPEAKER), deviceTypesOf(AudioOutput.Speaker))
        assertEquals(
            listOf(AudioDeviceInfo.TYPE_BLUETOOTH_SCO, AudioDeviceInfo.TYPE_BLE_HEADSET),
            deviceTypesOf(AudioOutput.Bluetooth),
        )
        assertEquals(
            listOf(AudioDeviceInfo.TYPE_WIRED_HEADSET, AudioDeviceInfo.TYPE_WIRED_HEADPHONES, AudioDeviceInfo.TYPE_USB_HEADSET),
            deviceTypesOf(AudioOutput.WiredHeadset),
        )
        assertEquals(listOf<Int>(), deviceTypesOf(AudioOutput.Default))
    }
}

class MediaControllerTest {
    private val everything: (String) -> Boolean = { true }

    @Test
    fun automaticStartsEachDeviceOnceWhileAVideoCallIsActiveAndStopsItOnce() {
        val audio = FakeAudio()
        val camera = FakeCamera()
        val controller = MediaController(MediaOptions.Automatic, audio, camera, everything)

        controller.update(liveCall = null, video = true, cameraEnabled = true)
        controller.update(liveCall = 7, video = true, cameraEnabled = true)
        controller.update(liveCall = 7, video = true, cameraEnabled = true)
        controller.update(liveCall = null, video = true, cameraEnabled = true)
        controller.update(liveCall = null, video = true, cameraEnabled = true)

        assertEquals(listOf("start mic=true", "stop"), audio.log)
        assertEquals(listOf("start", "stop"), camera.log)
    }

    @Test
    fun theCameraDriverIsNeverStartedWithoutVideoOrEnabledCameraOrPermission() {
        class Case(val name: String, val video: Boolean, val enabled: Boolean, val permission: Boolean)
        for (case in listOf(
            Case("camera disabled", video = true, enabled = false, permission = true),
            Case("audio call", video = false, enabled = true, permission = true),
            Case("no camera permission", video = true, enabled = true, permission = false),
        )) {
            val audio = FakeAudio()
            val camera = FakeCamera()
            val controller = MediaController(
                MediaOptions.Automatic, audio, camera,
                { it != Manifest.permission.CAMERA || case.permission },
            )

            controller.update(liveCall = 1, video = case.video, cameraEnabled = case.enabled)
            controller.update(liveCall = null, video = case.video, cameraEnabled = case.enabled)

            assertEquals(case.name, emptyList<String>(), camera.log)
            assertEquals(case.name, listOf("start mic=true", "stop"), audio.log)
        }
    }

    @Test
    fun withoutTheMicrophonePermissionTheSpeakerStillRunsAndSyntheticAndCustomAreQuiet() {
        val silent = FakeAudio()
        MediaController(MediaOptions.Automatic, silent, FakeCamera(), { it != Manifest.permission.RECORD_AUDIO })
            .update(liveCall = 1, video = false, cameraEnabled = true)
        assertEquals(listOf("start mic=false"), silent.log)

        val synthetic = FakeAudio()
        val syntheticCamera = FakeCamera()
        MediaController(MediaOptions.Synthetic, synthetic, syntheticCamera, everything)
            .update(liveCall = 1, video = true, cameraEnabled = true)
        assertEquals(listOf("start mic=false"), synthetic.log)
        assertEquals(emptyList<String>(), syntheticCamera.log)

        val custom = FakeAudio()
        MediaController(MediaOptions.Custom, custom, FakeCamera(), everything)
            .update(liveCall = 1, video = true, cameraEnabled = true)
        assertEquals(emptyList<String>(), custom.log)
    }
}

@OptIn(ExperimentalCoroutinesApi::class)
class BridgeMediaTest {
    private val a = Account("2001", "pw", "test")
    private val b = Account("2003", "pw", "test")

    private class Rig(
        val accounts: Accounts,
        val bridge: FakeBridgeCore,
        val cores: Map<Account, FakeCore>,
        val audio: FakeAudio,
        val microphone: () -> ((ShortArray) -> Unit)?,
    )

    private fun kotlinx.coroutines.test.TestScope.rig(
        media: MediaOptions = MediaOptions.Automatic,
        permission: (String) -> Boolean = { true },
    ): Rig {
        val bridge = FakeBridgeCore()
        val cores = listOf(a, b).mapIndexed { i, user -> user to FakeCore().also { it.phoneKey = 100L + i } }.toMap()
        val audio = FakeAudio()
        var microphone: ((ShortArray) -> Unit)? = null
        val accounts = Accounts(
            media, null, bridge, { account, _ -> cores.getValue(account) },
            UnconfinedTestDispatcher(testScheduler),
            audio = { onMicrophone -> audio.also { microphone = onMicrophone } },
            hasPermission = permission,
        )
        accounts.add(a)
        accounts.add(b)
        return Rig(accounts, bridge, cores, audio) { microphone }
    }

    private fun Rig.send(account: Account, id: Long, state: CallState) =
        cores.getValue(account).send(snapshot(id = id, state = state, answered = true))

    @Test
    fun theDeviceAudioStartsOnceWithTheFirstActiveCallOfEitherAccountAndStopsOnceWithTheLast() = runTest {
        val rig = rig()
        assertEquals(emptyList<String>(), rig.audio.log)

        rig.send(a, 1, CallState.Active)
        rig.send(b, 1, CallState.Active)
        rig.bridge.emitMode(101L, 2)
        rig.send(a, 1, CallState.Active)
        assertEquals(listOf("start mic=true"), rig.audio.log)

        rig.send(a, 1, CallState.Ended(end(CallEndKind.LocalHangup)))
        assertEquals(listOf("start mic=true"), rig.audio.log)
        rig.send(b, 1, CallState.Ended(end(CallEndKind.RemoteHangup)))
        assertEquals(listOf("start mic=true", "stop"), rig.audio.log)
    }

    @Test
    fun aMicrophonePieceReachesTheBridgeAndTheBridgesAudioReachesTheSpeakerAndOnAudio() = runTest {
        val rig = rig()
        val heard = mutableListOf<Int>()
        rig.accounts.onAudio = { samples, rate -> heard += samples.size + rate }
        rig.send(a, 1, CallState.Active)

        rig.microphone()!!.invoke(ShortArray(960))
        assertEquals(listOf("pushAudio 960 48000 1"), rig.bridge.commands.toList())

        rig.bridge.onAudio!!.invoke(ShortArray(960), 48_000)
        assertEquals(listOf("start mic=true", "play"), rig.audio.log)
        assertEquals(listOf(960 + 48_000), heard)
    }

    @Test
    fun aRefusedMicrophoneLeavesTheSpeakerAndCustomLeavesTheDevicesAlone() = runTest {
        val denied = rig(permission = { it != Manifest.permission.RECORD_AUDIO })
        denied.send(a, 1, CallState.Active)
        denied.bridge.onAudio!!.invoke(ShortArray(960), 48_000)
        assertEquals(listOf("start mic=false", "play"), denied.audio.log)

        val custom = rig(media = MediaOptions.Custom)
        custom.send(a, 1, CallState.Active)
        custom.bridge.onAudio!!.invoke(ShortArray(960), 48_000)
        assertEquals(emptyList<String>(), custom.audio.log)
    }

    @Test
    fun stopAndRemoveReleaseTheDevicesToo() = runTest {
        val rig = rig()
        rig.send(a, 1, CallState.Active)
        rig.accounts.remove(a)
        assertEquals(listOf("start mic=true", "stop"), rig.audio.log)
        rig.send(b, 1, CallState.Active)
        rig.accounts.stop()
        assertEquals(listOf("start mic=true", "stop", "start mic=true", "stop"), rig.audio.log)
    }

    /** Two accounts and one fake camera; [picture] is what the camera calls with each picture. */
    private class CameraRig(
        val accounts: Accounts,
        val cores: Map<Account, FakeCore>,
        val camera: FakeCamera,
        val picture: () -> PictureSink?,
    ) {
        fun send(account: Account, id: Long, state: CallState, video: Boolean) =
            cores.getValue(account).send(snapshot(id = id, state = state, video = video, answered = true))

        fun push() = picture()!!.invoke(PixelFormat.Nv21, 640, 480, 90, listOf(ByteBuffer.allocateDirect(1)), listOf(640))

        fun pictures(account: Account) = cores.getValue(account).commands.count { it == "pushVideo 3 640 480 90" }
    }

    private fun kotlinx.coroutines.test.TestScope.cameraRig(
        media: MediaOptions = MediaOptions.Automatic,
        permission: (String) -> Boolean = { true },
    ): CameraRig {
        val cores = listOf(a, b).mapIndexed { i, user -> user to FakeCore().also { it.phoneKey = 100L + i } }.toMap()
        val camera = FakeCamera()
        var picture: PictureSink? = null
        val accounts = Accounts(
            media, null, FakeBridgeCore(), { account, _ -> cores.getValue(account) },
            UnconfinedTestDispatcher(testScheduler),
            audio = { FakeAudio() },
            hasPermission = permission,
            camera = { onPicture -> camera.also { picture = onPicture } },
        )
        accounts.add(a)
        accounts.add(b)
        return CameraRig(accounts, cores, camera) { picture }
    }

    @Test
    fun oneCameraStartsOnceForTheVideoCallsOfTwoAccountsFeedsEachAndStopsOnceWithTheLast() = runTest {
        val rig = cameraRig()
        rig.send(a, 1, CallState.Incoming, video = true)
        assertEquals("a call that only rings", emptyList<String>(), rig.camera.log)

        rig.send(a, 1, CallState.Active, video = true)
        rig.send(b, 1, CallState.Active, video = true)
        assertEquals(listOf("start"), rig.camera.log)
        rig.push()
        assertEquals(listOf(1, 1), listOf(rig.pictures(a), rig.pictures(b)))

        rig.send(a, 1, CallState.Ended(end(CallEndKind.LocalHangup)), video = true)
        assertEquals(listOf("start"), rig.camera.log)
        rig.push()
        assertEquals("only the call that is left", listOf(1, 2), listOf(rig.pictures(a), rig.pictures(b)))

        rig.send(b, 1, CallState.Ended(end(CallEndKind.RemoteHangup)), video = true)
        assertEquals(listOf("start", "stop"), rig.camera.log)
        rig.push()
        assertEquals(listOf(1, 2), listOf(rig.pictures(a), rig.pictures(b)))
    }

    @Test
    fun theCameraFollowsTheVideoOfTheCallsNotTheirAudioAndNeedsItsPermission() = runTest {
        val rig = cameraRig()
        rig.send(a, 1, CallState.Active, video = true)
        rig.send(b, 1, CallState.Active, video = false)
        rig.push()
        assertEquals("an audio call gets no picture", listOf(1, 0), listOf(rig.pictures(a), rig.pictures(b)))
        rig.send(a, 1, CallState.Active, video = false)
        assertEquals(listOf("start", "stop"), rig.camera.log)

        val denied = cameraRig(permission = { it != Manifest.permission.CAMERA })
        denied.send(a, 1, CallState.Active, video = true)
        assertEquals(emptyList<String>(), denied.camera.log)
    }

    @Test
    fun aPhoneThatRefusesAPictureDoesNotKeepItFromTheOthers() = runTest {
        val rig = cameraRig()
        rig.send(a, 1, CallState.Active, video = true)
        rig.send(b, 1, CallState.Active, video = true)
        rig.cores.getValue(a).refuseWith = PhoneError.Stopped
        rig.push()
        assertEquals(1, rig.pictures(b))
    }

    @Test
    fun theCameraRunsOnlyWhileAPhoneWithAVideoCallHasItsCameraEnabled() = runTest {
        val rig = cameraRig()
        val (phoneA, phoneB) = rig.accounts.phones.value
        rig.send(a, 1, CallState.Active, video = true)
        rig.send(b, 1, CallState.Active, video = true)
        phoneA.isCameraEnabled = false
        assertEquals(listOf("start"), rig.camera.log)
        phoneB.isCameraEnabled = false
        assertEquals(listOf("start", "stop"), rig.camera.log)
        phoneA.isCameraEnabled = true
        assertEquals(listOf("start", "stop", "start"), rig.camera.log)
    }

    @Test
    fun aRingingVideoCallBesideAnActiveAudioCallDoesNotStartTheCameraNorGetPictures() = runTest {
        val rig = cameraRig()
        rig.send(a, 1, CallState.Active, video = false)
        rig.send(a, 2, CallState.Incoming, video = true)
        rig.send(b, 1, CallState.Incoming, video = true)
        assertEquals(emptyList<String>(), rig.camera.log)
        rig.push()
        assertEquals(listOf(0, 0), listOf(rig.pictures(a), rig.pictures(b)))
        // The camera of the one that is active and has video is off; the one that rings has its camera on.
        rig.accounts.phones.value[0].isCameraEnabled = false
        rig.send(a, 1, CallState.Active, video = true)
        assertEquals(emptyList<String>(), rig.camera.log)
    }

    @Test
    fun aPhoneWithItsCameraOffGetsNoPictureWhileTheCameraRunsForAnother() = runTest {
        val rig = cameraRig()
        rig.send(a, 1, CallState.Active, video = true)
        rig.send(b, 1, CallState.Active, video = true)
        rig.accounts.phones.value[0].isCameraEnabled = false
        rig.push()
        assertEquals(listOf(0, 1), listOf(rig.pictures(a), rig.pictures(b)))
    }

    @Test
    fun aLateStartAfterTheCameraWasSwitchedOffDoesNotLeaveItOn() {
        val running = java.util.concurrent.atomic.AtomicBoolean()
        val on = java.util.concurrent.atomic.AtomicBoolean(true)
        val starting = java.util.concurrent.CountDownLatch(1)
        val switchedOff = java.util.concurrent.CountDownLatch(1)
        val camera = object : CameraDriver {
            override fun start(): Boolean {
                starting.countDown()
                switchedOff.await(5, java.util.concurrent.TimeUnit.SECONDS) // a slow device: the switch goes off meanwhile
                Thread.sleep(100)
                running.set(true)
                return true
            }
            override fun stop() = running.set(false)
            override fun reclaim() = Unit
            override fun setFacing(facing: CameraFacing) = Unit
        }
        val media = BridgeMedia(MediaOptions.Automatic, null, camera) { true }
        val first = kotlin.concurrent.thread(isDaemon = true) { media.refresh(video = { on.get() }) { 1 } }
        assertEquals(true, starting.await(5, java.util.concurrent.TimeUnit.SECONDS))
        on.set(false)
        val second = kotlin.concurrent.thread(isDaemon = true) { switchedOff.countDown(); media.refresh(video = { on.get() }) { 1 } }
        listOf(first, second).forEach { it.join(10_000) }
        assertEquals(listOf(false, false), listOf(first.isAlive, second.isAlive))
        assertEquals("the camera was left on", false, running.get())
    }

    @Test
    fun removeAndStopReleaseTheCamera() = runTest {
        val rig = cameraRig()
        rig.send(a, 1, CallState.Active, video = true)
        rig.accounts.remove(a)
        assertEquals(listOf("start", "stop"), rig.camera.log)
        rig.send(b, 1, CallState.Active, video = true)
        rig.accounts.stop()
        assertEquals(listOf("start", "stop", "start", "stop"), rig.camera.log)
        rig.push()
        assertEquals(0, rig.pictures(b))
    }

    @Test
    fun syntheticSetsTheSyntheticCameraOncePerPhoneAndOnlyAutomaticRunsTheDevice() = runTest {
        for (media in MediaOptions.entries) {
            val rig = cameraRig(media = media)
            for (account in listOf(a, b)) {
                rig.send(account, 1, CallState.Active, video = true)
                rig.send(account, 1, CallState.Ended(end(CallEndKind.LocalHangup)), video = true)
                rig.send(account, 2, CallState.Active, video = true)
            }
            val inputs = listOf(a, b).map { user -> rig.cores.getValue(user).commands.filter { it.startsWith("setInputs") } }
            val wanted = if (media == MediaOptions.Synthetic) listOf("setInputs 0 1") else emptyList()
            assertEquals("$media", listOf(wanted, wanted), inputs)
            assertEquals("$media", media == MediaOptions.Automatic, rig.camera.log.isNotEmpty())
        }
    }

    @Test
    fun aPhoneThatRefusesItsSyntheticInputsIsStoppedAndCanBeAddedAgain() = runTest {
        val cores = ArrayList<FakeCore>()
        val accounts = Accounts(
            MediaOptions.Synthetic, null, FakeBridgeCore(),
            { _, _ -> FakeCore().also { if (cores.isEmpty()) it.refuseWith = PhoneError.Unsupported; cores += it } },
            UnconfinedTestDispatcher(testScheduler),
        )
        assertEquals(PhoneError.Unsupported, assertThrows(PhoneException::class.java) { accounts.add(a) }.error)
        assertEquals(listOf("setInputs 0 1", "stop"), cores[0].commands.toList())
        assertEquals(emptyList<Account>(), accounts.list.value)
        accounts.add(a)
        assertEquals(listOf(a), accounts.list.value)
    }
}
