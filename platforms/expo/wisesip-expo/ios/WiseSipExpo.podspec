require 'json'
require 'fileutils'

package = JSON.parse(File.read(File.join(__dir__, '..', 'package.json')))

# Source selection (priority order):
# 1. Monorepo dev: if platforms/swift/Sources/WiseSip exists next to this package, mirror it live (symlinks), so edits to the SDK are
#    always picked up and a previously staged copy (scripts/pack-expo-sdk.sh) can never shadow it.
# 2. Self-contained: otherwise use ios/WiseSipSDK and ios/WiseSipCore.xcframework staged inside this package
#    (scripts/pack-expo-sdk.sh or an npm tarball), with no monorepo dependency.
# 3. Otherwise fail with a clear error.
mirror = File.join(__dir__, 'WiseSipSDK')
framework = File.join(__dir__, 'WiseSipCore.xcframework')
sdk = File.expand_path(File.join(__dir__, '..', '..', '..', 'swift'))
sdk_src = File.join(sdk, 'Sources', 'WiseSip')

if Dir.exist?(sdk_src)
  FileUtils.rm_rf(mirror)
  Dir.glob(File.join(sdk_src, '**', '*.swift')).sort.each do |file|
    target = File.join(mirror, file.delete_prefix(sdk_src + '/'))
    FileUtils.mkdir_p(File.dirname(target))
    File.symlink(file, target)
  end
  sdk_fw = File.join(sdk, 'WiseSipCore.xcframework')
  unless Dir.exist?(File.join(sdk_fw, 'ios-arm64-simulator'))
    raise "WiseSipExpo: #{sdk_fw} is missing ios-arm64-simulator slice. Run scripts/build-apple-xcframework.sh from the repo root."
  end
  FileUtils.rm_rf(framework) # a staged real copy or an old symlink; never keep a stale one
  File.symlink(sdk_fw, framework)
else
  staged_sdk = Dir.exist?(mirror) && !Dir.glob(File.join(mirror, '**', '*.swift')).empty?
  staged_fw = Dir.exist?(framework)
  unless staged_sdk && staged_fw
    raise "WiseSipExpo: missing bundled ios/WiseSipSDK and no monorepo SDK at #{sdk}. Run scripts/pack-expo-sdk.sh."
  end
end

Pod::Spec.new do |s|
  s.name           = 'WiseSipExpo'
  s.version        = package['version']
  s.summary        = package['description']
  s.description    = package['description']
  s.license        = 'AGPL-3.0-only'
  s.author         = 'WiseSip'
  s.homepage       = 'https://github.com/ylevytskyy/WiseSip'
  s.platforms      = { :ios => '17.0' }
  s.swift_version  = '6.0'
  s.source         = { :git => '' }
  s.static_framework = true

  s.dependency 'ExpoModulesCore'

  # The SDK's own sources are compiled into this pod (CocoaPods cannot depend on a local SwiftPM package), next to the module.
  s.source_files = '*.swift', 'WiseSipSDK/**/*.swift'
  # The Core: a static library per platform; its headers carry the module map of `import CWiseSip`.
  s.vendored_frameworks = 'WiseSipCore.xcframework'

  s.pod_target_xcconfig = {
    'DEFINES_MODULE' => 'YES',
    'SWIFT_COMPILATION_MODE' => 'wholemodule',
    'SWIFT_VERSION' => '6.0',
    # The SDK's sources use `package` access (one SwiftPM package); here they are one module of one pod.
    'OTHER_SWIFT_FLAGS' => '$(inherited) -package-name wisesip',
    # WiseSipCore.xcframework ships an arm64-only simulator slice. A generic simulator build (Release, archive,
    # `-destination 'generic/platform=iOS Simulator'`) also builds x86_64; CocoaPods then finds no xcframework slice to copy, the
    # `CWiseSip` module map never lands in XCFrameworkIntermediates, and Swift fails with "Unable to resolve module dependency: 'CWiseSip'".
    'EXCLUDED_ARCHS[sdk=iphonesimulator*]' => '$(inherited) x86_64',
  }
  # The app target links the same arm64-only static library, so it must not build x86_64 for the simulator either.
  s.user_target_xcconfig = {
    'EXCLUDED_ARCHS[sdk=iphonesimulator*]' => '$(inherited) x86_64',
  }
end
