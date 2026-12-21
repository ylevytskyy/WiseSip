/* Test-only: this target is a dependency of the package's test targets and of nothing else (see Package.swift). Its
 * constructor turns the real-device guard of the SDK's tests on when a test bundle is loaded. Each test target refers to
 * the function below from Swift (GuardLink.swift), which makes the linker keep this object, and so its constructor, in
 * the bundle; nothing ever needs to call it. */
#ifndef WISESIP_TEST_GUARD_H
#define WISESIP_TEST_GUARD_H

/* Sets WISESIP_INTERNAL_TEST_GUARD=1; the constructor calls it once, at load. */
void wisesip_test_guard_on(void);

#endif
