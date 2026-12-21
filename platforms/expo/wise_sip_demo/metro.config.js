const { getDefaultConfig } = require('expo/metro-config');
const fs = require('fs');
const path = require('path');

const config = getDefaultConfig(__dirname);
const moduleRoot = path.resolve(__dirname, '../wisesip-expo');

// In monorepo dev (wisesip-expo as a sibling directory via file:../wisesip-expo), watch it and resolve React from this app's
// node_modules so there is a single React instance. Hierarchical lookup stays on: packages nest their own dependency versions
// (react-native needs pretty-format 29 while jest hoists 30). When installed standalone from a packed tarball, default Metro config suffices.
if (fs.existsSync(moduleRoot)) {
  config.watchFolders = [moduleRoot];
  config.resolver.nodeModulesPaths = [path.resolve(__dirname, 'node_modules')];
  config.resolver.extraNodeModules = { 'wisesip-expo': moduleRoot };
  // wisesip-expo's own node_modules (its tests install them) must never enter the bundle: a second React Native or
  // expo-modules-core there cannot see the native views the app's copy registered. Its imports then resolve from here.
  const escaped = path.join(moduleRoot, 'node_modules').replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  const defaults = config.resolver.blockList;
  config.resolver.blockList = [
    ...(defaults === undefined ? [] : Array.isArray(defaults) ? defaults : [defaults]),
    new RegExp(`^${escaped}[/\\\\]`),
  ];
}

module.exports = config;
