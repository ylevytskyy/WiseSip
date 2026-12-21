package org.wisesip.ui

import android.os.SystemClock
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.delay
import org.wisesip.Call
import org.wisesip.CallEnd
import org.wisesip.CallEndKind
import org.wisesip.CallState
import org.wisesip.Phone
import org.wisesip.PhoneError
import org.wisesip.PhoneException

/**
 * A call on the screen: the remote picture (or the remote's name), your own picture in a corner, the
 * state as text and the controls. [phone] is the call's phone: without it there is no mute, no camera
 * button and no own picture, which is there only while the call is active and the phone's own camera on
 * (see [LocalPreviewView]). A command the Core refuses shows as one line of text.
 */
@Composable
fun CallScreen(call: Call, phone: Phone? = null, modifier: Modifier = Modifier) {
    val state by call.state.collectAsState()
    val hasVideo by call.hasVideo.collectAsState()
    val isOnHold by call.isOnHold.collectAsState()
    val isRemoteOnHold by call.isRemoteOnHold.collectAsState()
    var error by remember(call) { mutableStateOf<String?>(null) }
    var isMuted by remember(phone) { mutableStateOf(phone?.isMuted ?: false) }
    val isCameraEnabled = phone?.cameraEnabled?.collectAsState()?.value ?: true
    var seconds by remember(call) { mutableIntStateOf(0) }
    val isEnded = state is CallState.Ended
    val isActive = state == CallState.Active

    LaunchedEffect(call, isActive) {
        if (isActive) {
            val start = SystemClock.elapsedRealtime()
            while (true) {
                seconds = ((SystemClock.elapsedRealtime() - start) / 1000).toInt()
                delay(1000)
            }
        }
    }

    fun run(command: () -> Unit) {
        error = try {
            command()
            null
        } catch (e: PhoneException) {
            line(e.error)
        }
    }

    val showsRemoteVideo = hasVideo && isActive
    Box(modifier.fillMaxSize().clipToBounds()) {
        Backdrop()
        if (showsRemoteVideo && !isRemoteOnHold) VideoView(call, Modifier.fillMaxSize())
        Column(
            Modifier.fillMaxSize().padding(top = if (showsRemoteVideo) 18.dp else 0.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = if (showsRemoteVideo) Arrangement.Top else Arrangement.Center,
        ) {
            if (!(showsRemoteVideo && !isOnHold && !isRemoteOnHold)) {
                Avatar(call.remote, 112)
                Spacer(Modifier.height(8.dp))
            }
            Text(
                call.remote, color = Color.White, fontSize = 28.sp, fontWeight = FontWeight.Bold,
                fontFamily = FontFamily.SansSerif, maxLines = 1, overflow = TextOverflow.Ellipsis,
            )
            Spacer(Modifier.height(8.dp))
            StatusText(
                when (val current = state) {
                    CallState.Calling -> "Calling…"
                    CallState.Ringing -> "Ringing…"
                    CallState.Incoming -> "Incoming call"
                    CallState.Active -> when {
                        isOnHold -> "On hold"
                        isRemoteOnHold -> "Held by the other side"
                        else -> clock(seconds)
                    }
                    is CallState.Ended -> endText(current.end)
                },
            )
        }
        Column(Modifier.fillMaxSize(), horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.Bottom) {
            if (phone?.camera != null && isCameraEnabled && hasVideo && isActive) {
                Row(Modifier.fillMaxWidth().padding(horizontal = 20.dp), horizontalArrangement = Arrangement.End) {
                    LocalPreviewView(
                        phone,
                        Modifier.size(width = 160.dp, height = 120.dp)
                            .clip(RoundedCornerShape(12.dp))
                            .border(1.dp, Color.White.copy(alpha = 0.4f), RoundedCornerShape(12.dp)),
                    )
                }
                Spacer(Modifier.height(8.dp))
            }
            error?.let { Text(it, color = Color.Yellow, fontSize = 13.sp, fontWeight = FontWeight.Medium, maxLines = 1) }
            if (!isEnded) {
                CallControls(
                    isMuted = isMuted,
                    isCameraEnabled = isCameraEnabled,
                    isHeld = isOnHold,
                    hasVideo = hasVideo,
                    onMute = phone?.let { p -> { value: Boolean -> isMuted = value; p.isMuted = value } },
                    onCamera = phone?.let { p -> { value: Boolean -> p.isCameraEnabled = value } },
                    onHold = { run { call.hold() } },
                    onResume = { run { call.resume() } },
                    onDigit = { digit -> run { call.sendDtmf(digit) } },
                    onEnd = { run { call.hangUp() } },
                )
                Spacer(Modifier.height(20.dp))
            } else {
                Spacer(Modifier.height(20.dp))
            }
        }
    }
}

@Composable
private fun StatusText(text: String) {
    Text(
        text, color = Color.White.copy(alpha = 0.85f), fontSize = 16.sp, fontWeight = FontWeight.Medium,
        modifier = Modifier.background(Color.Black.copy(alpha = 0.35f), RoundedCornerShape(50)).padding(horizontal = 12.dp, vertical = 4.dp),
    )
}

internal fun clock(seconds: Int): String = "%02d:%02d".format(maxOf(0, seconds) / 60, maxOf(0, seconds) % 60)

/** The kind of the end decides the text; the Core's reason only fills in for a kind this package does not know. */
internal fun endText(end: CallEnd): String = when (end.kind) {
    CallEndKind.LocalHangup -> "You ended the call"
    CallEndKind.RemoteHangup -> "The other side ended the call"
    CallEndKind.Declined, CallEndKind.LocalDeclined -> "Declined"
    CallEndKind.Busy -> "Busy"
    CallEndKind.NotFound -> "Not found"
    CallEndKind.Rejected -> end.sipStatus?.let { "Rejected ($it)" } ?: "Rejected"
    CallEndKind.NoAnswer -> "No answer"
    CallEndKind.Missed -> "Missed"
    CallEndKind.Cancelled -> "Cancelled"
    CallEndKind.Network -> "Network error"
    CallEndKind.Media -> "Media error"
    CallEndKind.InvalidTarget -> "Invalid number"
    CallEndKind.MediaTimeout -> "No media"
    CallEndKind.SessionExpired -> "Session expired"
    CallEndKind.NoAck -> "No acknowledgement"
    CallEndKind.RegistrationLost -> "Registration lost"
    CallEndKind.PhoneStopped -> "Phone stopped"
}

/** One line for the screen. */
internal fun line(error: PhoneError): String = when (error) {
    PhoneError.WrongState -> "Not possible in this state of the call."
    PhoneError.NoSuchCall -> "The call is over."
    PhoneError.Stopped -> "The phone is stopped."
    PhoneError.NotRegistered -> "The phone is not registered."
    PhoneError.Busy -> "The phone is busy."
    else -> "The command was refused ($error)."
}

/** Dark, with two soft lights. */
@Composable
internal fun Backdrop() {
    Canvas(Modifier.fillMaxSize()) {
        drawRect(Brush.verticalGradient(listOf(Color(0.07f, 0.07f, 0.14f), Color(0.02f, 0.03f, 0.07f))))
        drawRect(Brush.radialGradient(listOf(Color(0x59A020F0).copy(alpha = 0.35f), Color.Transparent), Offset.Zero, 500f * density))
        drawRect(
            Brush.radialGradient(
                listOf(Color(0xFF00FFFF).copy(alpha = 0.22f), Color.Transparent), Offset(size.width, size.height), 500f * density,
            ),
        )
    }
}

/** The first letter of a name on a coloured disc. */
@Composable
internal fun Avatar(name: String, size: Int) {
    Box(
        Modifier.size(size.dp).clip(CircleShape)
            .background(Brush.linearGradient(listOf(Color(0xFFA020F0), Color(0xFF00BFFF)))),
        contentAlignment = Alignment.Center,
    ) {
        Text(
            (name.firstOrNull() ?: '?').uppercase(), color = Color.White, fontSize = (size * 0.45f).sp, fontWeight = FontWeight.Bold,
        )
    }
}
