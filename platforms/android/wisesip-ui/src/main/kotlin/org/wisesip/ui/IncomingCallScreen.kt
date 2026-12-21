package org.wisesip.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Call
import androidx.compose.material.icons.filled.CallEnd
import androidx.compose.material.icons.filled.Videocam
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import org.wisesip.Call
import org.wisesip.PhoneException

/** An incoming call: who calls, and the answers ("Answer with video" only when the call has video). */
@Composable
fun IncomingCallScreen(call: Call, modifier: Modifier = Modifier) {
    val hasVideo by call.hasVideo.collectAsState()
    var error by remember(call) { mutableStateOf<String?>(null) }

    fun run(command: () -> Unit) {
        error = try {
            command()
            null
        } catch (e: PhoneException) {
            line(e.error)
        }
    }

    Box(modifier.fillMaxSize().clipToBounds()) {
        Backdrop()
        Column(Modifier.fillMaxSize(), horizontalAlignment = Alignment.CenterHorizontally) {
            Column(Modifier.weight(1f), horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.Center) {
                Avatar(call.remote, 112)
                Spacer(Modifier.height(10.dp))
                Text(call.remote, color = Color.White, fontSize = 28.sp, fontWeight = FontWeight.Bold, maxLines = 1, overflow = TextOverflow.Ellipsis)
                Spacer(Modifier.height(10.dp))
                Text(
                    if (hasVideo) "Incoming video call" else "Incoming call",
                    color = Color.White.copy(alpha = 0.85f), fontSize = 16.sp, fontWeight = FontWeight.Medium,
                )
            }
            error?.let { Text(it, color = Color.Yellow, fontSize = 13.sp, fontWeight = FontWeight.Medium, maxLines = 1) }
            Row(Modifier.padding(bottom = 28.dp), horizontalArrangement = Arrangement.spacedBy(16.dp), verticalAlignment = Alignment.Top) {
                if (hasVideo) AnswerButton("Answer with video", Icons.Filled.Videocam, Color(0xFF2EB82E)) { run { call.answer(video = true) } }
                AnswerButton("Answer", Icons.Filled.Call, Color(0xFF2EB82E)) { run { call.answer(video = false) } }
                AnswerButton("Decline", Icons.Filled.CallEnd, Color.Red) { run { call.decline() } }
            }
        }
    }
}

@Composable
private fun AnswerButton(title: String, icon: ImageVector, fill: Color, onClick: () -> Unit) {
    Column(
        Modifier
            .clickable(role = Role.Button, onClick = onClick)
            .semantics(mergeDescendants = true) { contentDescription = title },
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Box(Modifier.size(56.dp).background(fill, CircleShape), contentAlignment = Alignment.Center) {
            Icon(icon, contentDescription = null, tint = Color.White)
        }
        Spacer(Modifier.height(6.dp))
        Text(title, color = Color.White, fontSize = 12.sp, fontWeight = FontWeight.Medium)
    }
}
