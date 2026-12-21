/* Test-only (a dependency of the package's test targets, never of a library, an app or the xcframework): when a test
 * bundle that links this target is loaded, before any test or static initialiser runs, it sets the private variable that
 * the SDK's DeviceHooks reads once. With it set, a phone that is given no drivers gets silent ones and a real camera,
 * microphone, speaker or audio session is refused, unless WISESIP_TEST_REAL_DEVICES=1. An SDK that is not linked with
 * this target never sees the variable and behaves the same in every process. */
#include <stdlib.h>

__attribute__((constructor)) void wisesip_test_guard_on(void) {
    setenv("WISESIP_INTERNAL_TEST_GUARD", "1", 1);
}
