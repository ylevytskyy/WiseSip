#if os(iOS)
import Foundation

/// How the system's call screen presents this app.
public struct CallKitConfiguration: Sendable {
    /// The app's name on the call screen.
    public var localizedName: String
    public var supportsVideo: Bool
    /// The file name of a sound in the app's bundle; nil is the system's ringtone.
    public var ringtoneSound: String?
    /// A template image (PNG) for the call screen's button.
    public var iconTemplateImageData: Data?

    public init(
        localizedName: String = "WiseSip", supportsVideo: Bool = true, ringtoneSound: String? = nil,
        iconTemplateImageData: Data? = nil
    ) {
        self.localizedName = localizedName
        self.supportsVideo = supportsVideo
        self.ringtoneSound = ringtoneSound
        self.iconTemplateImageData = iconTemplateImageData
    }
}
#endif
