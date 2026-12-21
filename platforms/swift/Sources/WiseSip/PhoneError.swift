import CWiseSip

/// Why a command was refused. The cases are the command errors of the call model.
public enum PhoneError: Error, Equatable, Sendable {
    case invalidArgument
    case stopped
    case notRegistered
    case busy
    case noSuchCall
    case wrongState
    case unsupported
    case inCallback
    /// A merged call cannot be held; split it first.
    case merged
    /// The call is not merged, or fewer than two calls were named for a merge.
    case notMerged
    /// The library the package was linked with speaks another version of the C ABI.
    case abiMismatch

    /// The error a `WsStatus` stands for; nil for `WS_OK`. A status this package does not know
    /// (a newer Core) is `.unsupported`.
    init?(status: WsStatus) {
        switch status {
        case Int32(WS_OK): return nil
        case Int32(WS_ERR_INVALID_ARGUMENT): self = .invalidArgument
        case Int32(WS_ERR_STOPPED): self = .stopped
        case Int32(WS_ERR_NOT_REGISTERED): self = .notRegistered
        case Int32(WS_ERR_BUSY): self = .busy
        case Int32(WS_ERR_NO_SUCH_CALL): self = .noSuchCall
        case Int32(WS_ERR_WRONG_STATE): self = .wrongState
        case Int32(WS_ERR_UNSUPPORTED): self = .unsupported
        case Int32(WS_ERR_IN_CALLBACK): self = .inCallback
        case Int32(WS_ERR_MERGED): self = .merged
        case Int32(WS_ERR_NOT_MERGED): self = .notMerged
        default: self = .unsupported
        }
    }
}
