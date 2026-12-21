// Config plugin of wisesip-expo for Android: makes the Kotlin SDK (platforms/android/wisesip) a Gradle project of the generated android app,
// as platforms/android/README.md says an app includes it, and gives it the version catalog `libs` that its build file reads.
// The app's own Android Gradle Plugin applies (the build file's `alias(libs.plugins.android.library)` must name no version, since the
// plugin is on the classpath already); the library versions are those of platforms/android/gradle/libs.versions.toml.
// Option: { sdkDir } the directory of the Kotlin SDK project (relative to the app); by default the one next to this module in the repository.
// Outside the repository (the module is in node_modules, no SDK next to it) and without sdkDir, :wisesip is not included: the app gets
// mavenLocal() and the module's build file takes org.wisesip:wisesip from there (run ./gradlew publishToMavenLocal in platforms/android).
const fs = require('fs');
const path = require('path');

function loadConfigPlugins() {
  try {
    return require('expo/config-plugins');
  } catch {
    return require(require.resolve('expo/config-plugins', { paths: [process.cwd()] }));
  }
}
const { withSettingsGradle, withProjectBuildGradle } = loadConfigPlugins();

const MARK = '// wisesip-android';

/** platforms/android of the repository this module is in (the module is platforms/expo/wisesip-expo). */
const defaultSdkDir = path.resolve(__dirname, '../../../android');

/** Whether a directory is the Kotlin SDK project: the version catalog and the :wisesip module. */
function isSdkDir(dir) {
  return fs.existsSync(path.join(dir, 'gradle/libs.versions.toml')) && fs.existsSync(path.join(dir, 'wisesip'));
}

/** The SDK project directory, or null when the SDK comes from Maven (no sdkDir and no SDK at the default place). */
function resolveSdkDir({ projectRoot, sdkDir, defaultDir = defaultSdkDir }) {
  if (sdkDir) {
    const dir = path.resolve(projectRoot, sdkDir);
    if (!isSdkDir(dir)) throw new Error('withWiseSipAndroid: sdkDir ' + dir + ' has no gradle/libs.versions.toml and wisesip/');
    return dir;
  }
  return isSdkDir(defaultDir) ? defaultDir : null;
}

/** Appended to the app's build.gradle when :wisesip is a project. */
function projectGradleBlock() {
  // The generated gradle.properties turn off the Android plugin's built-in Kotlin (the Expo modules apply kotlin-android), and the
  // build file of :wisesip relies on that built-in Kotlin: so it gets the Kotlin plugin here.
  return `\n${MARK}\nproject(':wisesip') { pluginManager.withPlugin('com.android.library') { apply plugin: 'org.jetbrains.kotlin.android' } }\n`;
}

/** Appended to the app's build.gradle when the SDK comes from Maven. */
function mavenLocalBlock() {
  // Only org.wisesip comes from mavenLocal(), and org.wisesip comes from nowhere else (no public repository can shadow it).
  return `\n${MARK}\nallprojects { repositories { exclusiveContent { forRepository { mavenLocal() }; filter { includeGroup('org.wisesip') } } } }\n`;
}

function versionIn(toml, name) {
  const m = new RegExp('^' + name + '\\s*=\\s*"([^"]+)"', 'm').exec(toml);
  if (!m) throw new Error('withWiseSipAndroid: no version "' + name + '" in libs.versions.toml');
  return m[1];
}

/** The text added to the app's settings.gradle. */
function settingsGradleBlock({ coroutines, junit, relativeSdk }) {
  return `
${MARK}
dependencyResolutionManagement {
  versionCatalogs {
    create("libs") {
      plugin("android-library", "com.android.library").version { }
      library("kotlinx-coroutines-core", "org.jetbrains.kotlinx:kotlinx-coroutines-core:${coroutines}")
      library("kotlinx-coroutines-test", "org.jetbrains.kotlinx:kotlinx-coroutines-test:${coroutines}")
      library("junit", "junit:junit:${junit}")
    }
  }
}
include(':wisesip')
project(':wisesip').projectDir = new File(rootDir, '${relativeSdk}')
`;
}

function withWiseSipAndroid(config, options) {
  const sdkDir = options && options.sdkDir;
  config = withProjectBuildGradle(config, (cfg) => {
    if (!cfg.modResults.contents.includes(MARK)) {
      const sdk = resolveSdkDir({ projectRoot: cfg.modRequest.projectRoot, sdkDir });
      cfg.modResults.contents += sdk ? projectGradleBlock() : mavenLocalBlock();
    }
    return cfg;
  });
  return withSettingsGradle(config, (cfg) => {
    if (cfg.modResults.contents.includes(MARK)) return cfg;
    const sdk = resolveSdkDir({ projectRoot: cfg.modRequest.projectRoot, sdkDir });
    if (!sdk) return cfg; // from Maven: nothing to include
    const toml = fs.readFileSync(path.join(sdk, 'gradle/libs.versions.toml'), 'utf8');
    const relativeSdk = path
      .relative(cfg.modRequest.platformProjectRoot, path.join(sdk, 'wisesip'))
      .split(path.sep)
      .join('/');
    cfg.modResults.contents += settingsGradleBlock({ coroutines: versionIn(toml, 'coroutines'), junit: versionIn(toml, 'junit'), relativeSdk });
    return cfg;
  });
}

module.exports = withWiseSipAndroid;
module.exports.versionIn = versionIn;
module.exports.settingsGradleBlock = settingsGradleBlock;
module.exports.defaultSdkDir = defaultSdkDir;
module.exports.resolveSdkDir = resolveSdkDir;
module.exports.projectGradleBlock = projectGradleBlock;
module.exports.mavenLocalBlock = mavenLocalBlock;
