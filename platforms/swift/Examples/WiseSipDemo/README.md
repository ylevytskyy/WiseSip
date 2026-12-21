# WiseSip Demo (macOS)

Standalone macOS demo app built with SwiftUI over the `WiseSip` and `WiseSipUI` Swift packages.

## Run in Xcode

1. Make sure `platforms/swift/WiseSipCore.xcframework` is built (from repo root: `scripts/build-apple-xcframework.sh`).
2. Open `WiseSipDemo.xcodeproj` in Xcode.
3. Select the **WiseSipDemo** scheme and press **Run (⌘R)**.

The app bundle includes `Info.plist` (camera and microphone usage descriptions), localizations (`en`, `uk`, `pl`), and ad-hoc signing (`-`), so it runs directly from Xcode without any wrapper script.

## Regenerating the Xcode project

If you add or remove files, regenerate from `project.yml`:

```bash
xcodegen generate
```
