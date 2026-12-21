import Foundation

/// The time of a log line or a registration: hours, minutes and seconds, two digits each, 24-hour
/// whatever the system's clock setting (as the Expo sample).
public enum LogTime {
    /// `timeZone` is read at each call, so a change of the system's time zone shows from the next line on.
    public static func string(_ date: Date, timeZone: TimeZone = .autoupdatingCurrent) -> String {
        let style = Date.VerbatimFormatStyle(
            format: "\(hour: .twoDigits(clock: .twentyFourHour, hourCycle: .zeroBased)):\(minute: .twoDigits):\(second: .twoDigits)",
            timeZone: timeZone, calendar: Calendar(identifier: .gregorian)
        )
        return date.formatted(style)
    }
}
