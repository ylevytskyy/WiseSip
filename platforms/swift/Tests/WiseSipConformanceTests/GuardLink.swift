import WiseSipTestGuard

/// Keeps the test guard's object in this test bundle: the linker takes an archive's object only for a symbol that is
/// referred to, and the guard's constructor (which sets the variable the SDK's guard reads) must be in the bundle so
/// that it runs when the bundle loads, with SwiftPM and with Xcode. The function is never called here.
let wisesipTestGuardLink: @convention(c) () -> Void = wisesip_test_guard_on
