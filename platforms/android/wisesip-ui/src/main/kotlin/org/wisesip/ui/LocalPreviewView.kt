package org.wisesip.ui

import android.Manifest
import android.content.pm.PackageManager
import androidx.camera.view.PreviewView
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.content.ContextCompat
import androidx.lifecycle.compose.LifecycleStartEffect
import org.wisesip.CameraFacing
import org.wisesip.Phone
import org.wisesip.media.showCamera

/**
 * What the camera of [phone] sees, mirrored for the front camera like a mirror. It shows the camera that the SDK has
 * open for the phone's calls and never opens one: it is black while the camera is closed (no active call with video,
 * [Phone.isCameraEnabled] is false, another phone's call has taken the camera, the app does not hold the CAMERA
 * permission, the device has no camera), and always for a phone whose pictures are synthetic or the app's own.
 */
@Composable
fun LocalPreviewView(phone: Phone, modifier: Modifier = Modifier) {
    val context = LocalContext.current
    val facing = phone.cameraFacing
    val isEnabled by phone.cameraEnabled.collectAsState()
    val granted = ContextCompat.checkSelfPermission(context, Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED
    Box(modifier.background(Color.Black).clipToBounds().semantics { contentDescription = "Your camera" }) {
        if (granted && isEnabled) {
            val view = remember(context) { PreviewView(context).apply { scaleType = PreviewView.ScaleType.FILL_CENTER } }
            var hasSize by remember(view) { mutableStateOf(false) }
            var isShown by remember(view, phone) { mutableStateOf(false) }
            AndroidView(
                { view },
                Modifier.onSizeChanged { hasSize = it.width > 0 && it.height > 0 }
                    .graphicsLayer(scaleX = if (facing == CameraFacing.Front) -1f else 1f),
            )
            // The view keeps the last picture of a camera that has closed.
            if (!isShown) Box(Modifier.matchParentSize().background(Color.Black))
            // Only while the view can give a surface: see showCamera.
            if (hasSize) {
                LifecycleStartEffect(view, phone) {
                    val preview = phone.showCamera(view.surfaceProvider) { isShown = it }
                    onStopOrDispose {
                        preview.close()
                        isShown = false
                    }
                }
            }
        }
    }
}
