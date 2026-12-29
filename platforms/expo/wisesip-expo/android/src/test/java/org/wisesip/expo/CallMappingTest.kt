package org.wisesip.expo

import java.lang.reflect.Proxy
import kotlinx.coroutines.flow.MutableStateFlow
import org.junit.Assert.assertEquals
import org.junit.Test
import org.wisesip.Call
import org.wisesip.Direction
import org.wisesip.MediaPath

/** The twin of `CallMappingTests.swift` for the snapshot of a call. Only the SDK can make and change a [Call], so the test goes by reflection. */
class CallMappingTest {
    private fun call(direction: Direction): Call {
        val constructor = Call::class.java.declaredConstructors.single { !it.isSynthetic }
        val core = constructor.parameterTypes[5]
        val noCore = Proxy.newProxyInstance(core.classLoader, arrayOf(core)) { _, method, _ -> error("${method.name} is not for this test") }
        val nothing: () -> Unit = {}
        return constructor.newInstance(7L, direction, "1003", "abc@host", true, noCore, null, null, nothing, nothing) as Call
    }

    @Suppress("UNCHECKED_CAST")
    private fun Call.show(flow: String, path: MediaPath) {
        val field = Call::class.java.getDeclaredField(flow).apply { isAccessible = true }
        (field.get(this) as MutableStateFlow<MediaPath>).value = path
    }

    @Test fun a_call_is_told_with_every_field() {
        assertEquals(
            mapOf(
                "id" to "1001@h/7", "account" to "1001@h", "direction" to "incoming", "remote" to "1003", "sipCallId" to "abc@host",
                "hasVideo" to true, "isOnHold" to false, "isRemoteOnHold" to false, "mode" to "idle", "audioPath" to "normal",
                "videoPath" to "normal", "state" to "incoming",
            ),
            callInfo("1001@h", call(Direction.Incoming)),
        )
    }

    @Test fun the_way_of_each_stream_is_told() {
        val call = call(Direction.Outgoing)
        fun told() = callInfo("1001@h", call).let { listOf(it["audioPath"], it["videoPath"]) }
        call.show("mutableAudioPath", MediaPath.Interrupted)
        assertEquals(listOf("interrupted", "normal"), told())
        call.show("mutableVideoPath", MediaPath.Failed)
        assertEquals(listOf("interrupted", "failed"), told())
        call.show("mutableAudioPath", MediaPath.Normal)
        assertEquals(listOf("normal", "failed"), told())
    }
}
