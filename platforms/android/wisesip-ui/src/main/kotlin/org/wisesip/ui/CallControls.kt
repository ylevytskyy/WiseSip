package org.wisesip.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.CallEnd
import androidx.compose.material.icons.filled.Dialpad
import androidx.compose.material.icons.filled.Mic
import androidx.compose.material.icons.filled.MicOff
import androidx.compose.material.icons.filled.Pause
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.Videocam
import androidx.compose.material.icons.filled.VideocamOff
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight

/**
 * The buttons of a call: mute, camera, hold or resume, keypad, end. It holds no call: the owner passes
 * the state to show and what each button runs. [onMute] and [onCamera] are null when no phone is known
 * (the button is left out); the camera button is shown for a call with video only. Each of them gets
 * what the button asks for (`onMute(true)` mutes). Every button has its title as content description.
 */
@Composable
fun CallControls(
    isMuted: Boolean,
    isCameraEnabled: Boolean,
    isHeld: Boolean,
    hasVideo: Boolean,
    onMute: ((Boolean) -> Unit)?,
    onCamera: ((Boolean) -> Unit)?,
    onHold: () -> Unit,
    onResume: () -> Unit,
    onDigit: (String) -> Unit,
    onEnd: () -> Unit,
    modifier: Modifier = Modifier,
) {
    var showsKeypad by remember { mutableStateOf(false) }
    Column(
        modifier
            .background(Color.Black.copy(alpha = 0.45f), RoundedCornerShape(24.dp))
            .padding(horizontal = 18.dp, vertical = 12.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        if (showsKeypad) {
            Keypad(onDigit)
            Spacer(Modifier.height(12.dp))
        }
        Row(horizontalArrangement = Arrangement.spacedBy(14.dp), verticalAlignment = Alignment.Top) {
            if (onMute != null) {
                ControlButton(if (isMuted) "Unmute" else "Mute", if (isMuted) Icons.Filled.MicOff else Icons.Filled.Mic, isMuted) {
                    onMute(!isMuted)
                }
            }
            if (onCamera != null && hasVideo) {
                ControlButton(
                    if (isCameraEnabled) "Stop video" else "Start video",
                    if (isCameraEnabled) Icons.Filled.Videocam else Icons.Filled.VideocamOff,
                    !isCameraEnabled,
                ) { onCamera(!isCameraEnabled) }
            }
            ControlButton(if (isHeld) "Resume" else "Hold", if (isHeld) Icons.Filled.PlayArrow else Icons.Filled.Pause, isHeld) {
                if (isHeld) onResume() else onHold()
            }
            ControlButton("Keypad", Icons.Filled.Dialpad, showsKeypad) { showsKeypad = !showsKeypad }
            ControlButton("End", Icons.Filled.CallEnd, false, fill = Color.Red) { onEnd() }
        }
    }
}

@Composable
private fun ControlButton(title: String, icon: ImageVector, isOn: Boolean, fill: Color? = null, onClick: () -> Unit) {
    Column(
        Modifier
            .clickable(role = Role.Button, onClick = onClick)
            .semantics(mergeDescendants = true) { contentDescription = title },
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Box(
            Modifier.size(48.dp).background(fill ?: if (isOn) Color.White else Color.White.copy(alpha = 0.18f), CircleShape),
            contentAlignment = Alignment.Center,
        ) {
            Icon(icon, contentDescription = null, tint = if (isOn && fill == null) Color.Black else Color.White)
        }
        Spacer(Modifier.height(5.dp))
        Text(title, color = Color.White, fontSize = 11.sp, fontWeight = FontWeight.Medium)
    }
}

@Composable
private fun Keypad(onDigit: (String) -> Unit) {
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        for (row in listOf(listOf("1", "2", "3"), listOf("4", "5", "6"), listOf("7", "8", "9"), listOf("*", "0", "#"))) {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                for (key in row) {
                    Box(
                        Modifier
                            .width(48.dp).height(40.dp)
                            .background(Color.White.copy(alpha = 0.18f), RoundedCornerShape(10.dp))
                            .clickable(role = Role.Button) { onDigit(key) }
                            .semantics(mergeDescendants = true) { contentDescription = "Key $key" },
                        contentAlignment = Alignment.Center,
                    ) {
                        Text(key, color = Color.White, fontSize = 20.sp, fontWeight = FontWeight.Medium)
                    }
                }
            }
        }
    }
}
