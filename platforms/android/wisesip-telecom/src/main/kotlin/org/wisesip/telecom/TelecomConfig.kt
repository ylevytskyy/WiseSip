package org.wisesip.telecom

/**
 * What [enableTelecom] needs to know. [displayName] is the name the system shows for a call whose remote has no
 * user part to show; [supportsVideo] tells Telecom whether this app's calls can carry video.
 */
data class TelecomConfig(
    val displayName: String = "Unknown caller",
    val supportsVideo: Boolean = true,
)
