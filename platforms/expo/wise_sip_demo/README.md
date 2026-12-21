# WiseSip Expo Sample

Cross-platform SIP audio/video demo app built with Expo (React Native) over `wisesip-expo`.

## Quick Start

1. Make sure the native core is built once from the repository root:
   ```bash
   scripts/build-apple-xcframework.sh      # iOS Simulator + Device + macOS
   scripts/build-android-core.sh           # Android (optional, for Android runs)
   ```
2. Install dependencies and run directly from this folder:
   ```bash
   bun install
   npx expo run:ios
   ```
   Or for Android / Web (simulated phone UI):
   ```bash
   npx expo run:android
   npx expo start --web
   ```

## Run outside the repository

The sample can run against the packed module instead of the monorepo copy:

1. From the repository root, pack the module (stages the iOS SDK and Core into the package and writes a tarball):
   ```bash
   scripts/pack-expo-sdk.sh --tarball
   ```
   The tarball is `platforms/expo/wisesip-expo/wisesip-expo-<version>.tgz`.
2. Copy this folder somewhere else (without `node_modules`, `ios` and `android`).
3. In the copy's `package.json`, replace `"wisesip-expo": "file:../wisesip-expo"` with the tarball, for example
   `"wisesip-expo": "file:/absolute/path/to/wisesip-expo-<version>.tgz"`.
4. Install and run:
   ```bash
   bun install
   npx expo run:ios
   ```

## Scripts

- `npm run ios` — build and launch on iOS Simulator (`expo run:ios`)
- `npm run android` — build and launch on Android (`expo run:android`)
- `npm run web` — launch simulated phone UI in the browser (`expo start --web`)
- `npm test` — run unit tests (`jest`)
- `npm run lint` — run ESLint (`expo lint -- --max-warnings 0`)
