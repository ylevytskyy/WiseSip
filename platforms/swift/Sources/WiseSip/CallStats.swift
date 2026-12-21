import CWiseSip

/// The counters of an answered call, mirroring `WsStats`.
public struct CallStats: Sendable, Equatable {
    public var hasVideo: Bool
    public var durationMs: UInt64
    public var audioRtpSent: UInt64
    public var audioRtpReceived: UInt64
    public var audioRtpLost: UInt64
    public var videoRtpSent: UInt64
    public var videoRtpReceived: UInt64
    public var videoFramesEncoded: UInt64
    public var videoFramesDecoded: UInt64
    public var videoKeyframesSent: UInt64
    public var videoPliSent: UInt64
    public var videoPliReceived: UInt64
    public var videoBytesSent: UInt64

    init(_ raw: WsStats) {
        hasVideo = raw.has_video != 0
        durationMs = raw.duration_ms
        audioRtpSent = raw.audio_rtp_sent
        audioRtpReceived = raw.audio_rtp_received
        audioRtpLost = raw.audio_rtp_lost
        videoRtpSent = raw.video_rtp_sent
        videoRtpReceived = raw.video_rtp_received
        videoFramesEncoded = raw.video_frames_encoded
        videoFramesDecoded = raw.video_frames_decoded
        videoKeyframesSent = raw.video_keyframes_sent
        videoPliSent = raw.video_pli_sent
        videoPliReceived = raw.video_pli_received
        videoBytesSent = raw.video_bytes_sent
    }
}
