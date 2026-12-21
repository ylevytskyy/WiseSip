const path = require('path');
const fs = require('fs');
const os = require('os');
const { versionIn, settingsGradleBlock, defaultSdkDir, resolveSdkDir, mavenLocalBlock, projectGradleBlock } = require('../withWiseSipAndroid');

const toml = ['[versions]', 'coroutines = "1.11.0"', 'junit = "4.13.2"', ''].join('\n');

describe('the WiseSip Android config plugin', () => {
  it('reads a version from the SDK version catalog', () => {
    expect(versionIn(toml, 'coroutines')).toBe('1.11.0');
  });

  it('refuses a catalog without the version', () => {
    expect(() => versionIn(toml, 'nothing')).toThrow('no version "nothing"');
  });

  it('includes :wisesip from the given directory with the catalog the SDK build file reads', () => {
    const block = settingsGradleBlock({ coroutines: '1.11.0', junit: '4.13.2', relativeSdk: '../../android/wisesip' });
    expect(block).toContain('// wisesip-android');
    expect(block).toContain('org.jetbrains.kotlinx:kotlinx-coroutines-core:1.11.0');
    expect(block).toContain('junit:junit:4.13.2');
    expect(block).toContain("include(':wisesip')");
    expect(block).toContain("new File(rootDir, '../../android/wisesip')");
  });

  it('finds the SDK next to the module in the repository', () => {
    expect(path.basename(defaultSdkDir)).toBe('android');
    expect(require('fs').existsSync(path.join(defaultSdkDir, 'gradle/libs.versions.toml'))).toBe(true);
  });

  describe('where the SDK comes from', () => {
    const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'wisesip-plugin-'));
    const sdk = path.join(tmp, 'sdk');
    fs.mkdirSync(path.join(sdk, 'gradle'), { recursive: true });
    fs.mkdirSync(path.join(sdk, 'wisesip'));
    fs.writeFileSync(path.join(sdk, 'gradle/libs.versions.toml'), toml);

    it('uses the monorepo SDK when the default directory holds it', () => {
      expect(resolveSdkDir({ projectRoot: tmp, defaultDir: sdk })).toBe(sdk);
    });

    it('uses no project when the default directory is no SDK (the module is in node_modules): Maven', () => {
      expect(resolveSdkDir({ projectRoot: tmp, defaultDir: path.join(tmp, 'android') })).toBeNull();
    });

    it('an explicit sdkDir is always used, relative to the app', () => {
      expect(resolveSdkDir({ projectRoot: tmp, sdkDir: 'sdk', defaultDir: path.join(tmp, 'nope') })).toBe(sdk);
    });

    it('an explicit sdkDir that is no SDK is an error, not a silent Maven fallback', () => {
      expect(() => resolveSdkDir({ projectRoot: tmp, sdkDir: 'missing', defaultDir: sdk })).toThrow('sdkDir');
    });

    it('adds mavenLocal to every project of the app in Maven mode', () => {
      expect(mavenLocalBlock()).toContain('// wisesip-android');
      expect(mavenLocalBlock()).toMatch(/allprojects[\s\S]*exclusiveContent[\s\S]*mavenLocal\(\)[\s\S]*includeGroup\('org\.wisesip'\)/);
      expect(mavenLocalBlock()).not.toContain("project(':wisesip')");
    });

    it('applies the Kotlin plugin to :wisesip only when it is a project', () => {
      expect(projectGradleBlock()).toContain("project(':wisesip')");
    });
  });

  it('is what the module offers as its app.plugin.js', () => {
    expect(typeof require('../../app.plugin.js')).toBe('function');
  });
});
