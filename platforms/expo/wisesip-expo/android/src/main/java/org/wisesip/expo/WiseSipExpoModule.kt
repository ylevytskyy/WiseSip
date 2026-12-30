package org.wisesip.expo

import expo.modules.kotlin.exception.Exceptions
import expo.modules.kotlin.functions.Coroutine
import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition
import expo.modules.kotlin.records.Field
import expo.modules.kotlin.records.Record

class IceServerRecord : Record {
    @Field var kind: String = ""
    @Field var host: String = ""
    @Field var port: Int = 0
    @Field var user: String = ""
    @Field var password: String = ""

    fun server() = iceServerOf(kind, host, port, user, password)
}

class AccountRecord : Record {
    @Field var user: String = ""
    @Field var password: String = ""
    @Field var domain: String = ""
    @Field var port: Int = 5060
    @Field var transport: String = "udp"
    @Field var outboundProxy: String? = null
    @Field var caFile: String? = null
    @Field var mediaEncryption: String = "off"
    @Field var keyExchange: String = "sdes"
    @Field var ice: String = "off"
    @Field var iceServers: List<IceServerRecord> = emptyList()
    @Field var followsNetworkChanges: Boolean = false

    fun account() = accountOf(
        user, password, domain, port, transport, outboundProxy, caFile, mediaEncryption, keyExchange, ice, iceServers.map { it.server() },
        followsNetworkChanges,
    )
}

/** The Android twin of ios/WiseSipExpoModule.swift: the same functions, argument shapes, events and payloads, over the Kotlin `:wisesip`. */
class WiseSipExpoModule : Module() {
    private val hostLazy = lazy {
        val context = appContext.reactContext?.applicationContext ?: throw Exceptions.ReactContextLost()
        PhoneHost(context) { name, payload -> sendEvent(name, payload) }
    }
    private val host: PhoneHost get() = hostLazy.value

    override fun definition() = ModuleDefinition {
        Name("WiseSipExpo")

        // JavaScript asks it before it gives an account the setting: an older module would drop it in silence.
        Constant("followsNetworkChanges") { true }

        Events("onRegistrationChanged", "onCallEvent", "onMessageEvent")

        // A JavaScript reload or the end of the app destroys the module: the phone stops, so no account stays registered.
        OnDestroy { if (hostLazy.isInitialized()) hostLazy.value.stopInBackground() }

        AsyncFunction("createAccounts") Coroutine { media: String, microphoneToneHz: Int -> host.create(media, microphoneToneHz) }

        AsyncFunction("add") Coroutine { account: AccountRecord ->
            host.add(account.account())
        }

        AsyncFunction("addWithEndToEnd") Coroutine { account: AccountRecord, namespace: String -> host.addWithEndToEnd(account.account(), namespace) }

        AsyncFunction("sendText") Coroutine { phone: String, to: String, text: String -> host.sendText(phone, to, text) }

        AsyncFunction("acceptIdentity") Coroutine { phone: String, peer: String, safetyNumber: String ->
            host.decide(phone, peer, safetyNumber, accept = true)
        }

        AsyncFunction("rejectIdentity") Coroutine { phone: String, peer: String, safetyNumber: String ->
            host.decide(phone, peer, safetyNumber, accept = false)
        }

        AsyncFunction("safetyNumber") Coroutine { phone: String, peer: String -> host.safetyNumber(phone, peer) }

        AsyncFunction("forgetEndToEnd") Coroutine { namespace: String, user: String -> host.forgetEndToEnd(namespace, user) }

        AsyncFunction("remove") Coroutine { phone: String -> host.remove(phone) }

        AsyncFunction("list") Coroutine { -> host.list() }

        AsyncFunction("calls") Coroutine { -> host.calls() }

        AsyncFunction("startCall") Coroutine { phone: String, target: String, video: Boolean -> host.startCall(phone, target, video) }

        AsyncFunction("answer") Coroutine { call: String, video: Boolean -> host.answer(call, video) }

        AsyncFunction("decline") Coroutine { call: String -> host.decline(call) }

        AsyncFunction("hangUp") Coroutine { call: String -> host.hangUp(call) }

        AsyncFunction("hold") Coroutine { call: String -> host.hold(call) }

        AsyncFunction("resume") Coroutine { call: String -> host.resume(call) }

        AsyncFunction("sendDtmf") Coroutine { call: String, digits: String -> host.sendDtmf(call, digits) }

        AsyncFunction("merge") Coroutine { calls: List<String> -> host.merge(calls) }

        AsyncFunction("split") Coroutine { call: String -> host.split(call) }

        AsyncFunction("focus") Coroutine { call: String -> host.focus(call) }

        AsyncFunction("setMuted") Coroutine { phone: String, muted: Boolean -> host.setMuted(phone, muted) }

        AsyncFunction("setCameraEnabled") Coroutine { phone: String, enabled: Boolean -> host.setCameraEnabled(phone, enabled) }

        AsyncFunction("setIceServers") Coroutine { phone: String, servers: List<IceServerRecord> ->
            host.setIceServers(phone, servers.map { it.server() })
        }

        AsyncFunction("stats") Coroutine { call: String -> host.stats(call) }

        AsyncFunction("stop") Coroutine { -> host.stop() }

        View(WiseSipVideoView::class) {
            Events("onFrames")
            Prop("callId") { view: WiseSipVideoView, id: String -> view.setCall(id) }
            Prop("scaling") { view: WiseSipVideoView, scaling: String -> view.setScaling(scaling) }
        }

        View(WiseSipPreviewView::class) {}
    }
}
