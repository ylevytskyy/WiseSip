// The app's root (Swift MessengerApp.swift): reads the launch options, makes the model over the platform's phone
// (src/phone: the native module on iOS and Android, the simulated phone on the web) and starts it (src/model/startApp.ts:
// the automation runner given automation options, else the saved accounts), then shows the shell. A start that fails
// shows why, as Swift does.
import AsyncStorage from '@react-native-async-storage/async-storage';
import { useEffect, useMemo, useState } from 'react';
import { ActivityIndicator, Linking, StyleSheet, Text, useColorScheme, View } from 'react-native';

import { ShotAcks } from '../automation/runner';
import { AppearanceStore } from '../kit/accountForm';
import type { Appearance } from '../kit/launchOptions';
import { openChatStore } from '../kit/store';
import { setLanguage } from '../l10n/strings';
import type { AppModel } from '../model/appModel';
import { startApp } from '../model/startApp';
import { platformServices, readLaunch } from '../phone';
import App from './App';
import { ModelContext } from './modelContext';
import { RouteContext, RouteStore } from './routeStore';
import { DARK, LIGHT, ThemeContext } from './theme';

type Started = { kind: 'starting' } | { kind: 'ready'; model: AppModel; appearance: Appearance } | { kind: 'failed'; reason: string };

/**
 * The gate's acknowledgements of a `screenshot` step come as links (`wisesip-messenger://ack?shot=<n>`): every link the
 * app opens goes to `acks` first, and one it takes is not otherwise handled (the app handles no other link yet).
 */
function listenForAcks(acks: ShotAcks): () => void {
  void Linking.getInitialURL().then((url) => url && acks.receive(url), () => undefined);
  const subscription = Linking.addEventListener('url', ({ url }) => acks.receive(url));
  return () => subscription.remove();
}

async function start(route: RouteStore, acks: ShotAcks): Promise<{ model: AppModel; appearance: Appearance }> {
  const launch = await readLaunch();
  if (launch.lang) setLanguage(launch.lang);
  const services = platformServices(launch);
  const { model } = await startApp({
    launch,
    phone: services.phone,
    store: openChatStore(services.dataDirectory),
    secrets: services.secrets,
    namespace: services.namespace,
    dataDirectory: services.dataDirectory,
    caFiles: services.caFiles,
    importCA: services.importCA,
    appearanceStore: new AppearanceStore(AsyncStorage),
    route: route.route,
    acks,
  });
  return { model, appearance: launch.appearance ?? 'system' };
}

export default function Root() {
  const [started, setStarted] = useState<Started>({ kind: 'starting' });
  const route = useMemo(() => new RouteStore(), []);
  const system = useColorScheme();

  useEffect(() => {
    let live = true;
    const acks = new ShotAcks();
    const stopAcks = listenForAcks(acks);
    start(route, acks).then(
      ({ model, appearance }) => live && setStarted({ kind: 'ready', model, appearance }),
      (error: unknown) => live && setStarted({ kind: 'failed', reason: error instanceof Error ? error.message : String(error) }),
    );
    return () => {
      live = false;
      stopAcks();
    };
  }, [route]);

  const appearance = started.kind === 'ready' ? started.appearance : 'system';
  const dark = appearance === 'system' ? system === 'dark' : appearance === 'dark';
  const theme = useMemo(() => ({ dark, colors: dark ? DARK : LIGHT }), [dark]);

  if (started.kind !== 'ready') {
    return (
      <View style={[styles.center, { backgroundColor: theme.colors.background }]}>
        {started.kind === 'starting' ? (
          <ActivityIndicator />
        ) : (
          <Text style={{ color: theme.colors.text }} testID="start-failed">
            {started.reason}
          </Text>
        )}
      </View>
    );
  }
  return (
    <ThemeContext.Provider value={theme}>
      <ModelContext.Provider value={started.model}>
        <RouteContext.Provider value={route}>
          <App />
        </RouteContext.Provider>
      </ModelContext.Provider>
    </ThemeContext.Provider>
  );
}

const styles = StyleSheet.create({
  center: { flex: 1, alignItems: 'center', justifyContent: 'center', padding: 20 },
});
