import { StatusBar } from 'expo-status-bar';
import { useEffect, useMemo, useState, useSyncExternalStore } from 'react';
import { Platform, useColorScheme, View } from 'react-native';
import { ThemeProvider } from '../design/theme';
import { AppSettings, createSettingsStorage, resolveLanguage, resolveTheme, systemLanguages } from '../kit/settings';
import { setLanguage } from '../l10n/strings';
import { usePhoneModel } from '../model/usePhoneModel';
import { loadVideoViews, startApp, usesNativePhone, type LiveApp } from '../phone/native';
import { launchApp } from './appLifecycle';
import { parseQuery } from './query';
import { SettingsContext, type SettingsValue } from './settings';
import { Shell } from './Shell';
import { FlatProvider } from './stage/surface';
import { VideoViewsProvider } from './stage/videoViews';
import { useKeyboardCommands } from './useKeyboardCommands';

function Live({ app, flat }: { app: LiveApp; flat: boolean }) {
  const { state, actions } = usePhoneModel(app.model);
  useKeyboardCommands(state, actions);
  return (
    <FlatProvider value={flat}>
      <Shell state={state} actions={actions} />
    </FlatProvider>
  );
}

/**
 * The real PhoneModel. On iOS and Android it drives the native module wisesip-expo, with its video views on the stage, launched by a deep link
 * or the launch arguments, else by the saved accounts (src/phone/native.ts). Elsewhere it drives the simulated phone, launched by
 * the address on the web (accounts, script, clock, preview, incoming; src/model/web.ts) and with no account otherwise. The theme and language are the ones chosen in the "..." menu and kept in
 * storage (src/kit/settings.ts); a theme or lang in the address wins until the menu changes it.
 */
export default function App() {
  const search = Platform.OS === 'web' ? window.location.search : '';
  const query = parseQuery(search);
  const [app, setApp] = useState<LiveApp | null>(null);
  const videoViews = useMemo(() => (usesNativePhone(Platform.OS) ? loadVideoViews() : null), []);
  const [scriptDone, setScriptDone] = useState(false);
  const [settings, setSettings] = useState<AppSettings | null>(null);
  const [addressWins, setAddressWins] = useState({ theme: true, language: true });
  useEffect(() => {
    let alive = true;
    void AppSettings.open(createSettingsStorage()).then((opened) => alive && setSettings(opened));
    return () => {
      alive = false;
    };
  }, []);
  useEffect(() => {
    let alive = true;
    const leave = launchApp(
      () => startApp(Platform.OS, search),
      (started) => {
        setApp(started);
        void started.scriptDone.then(() => alive && setScriptDone(true));
      },
    );
    return () => {
      alive = false;
      leave();
    };
  }, [search]);
  const subscribe = useMemo(() => (listener: () => void) => settings?.subscribe(listener) ?? (() => undefined), [settings]);
  const chosen = useSyncExternalStore(subscribe, () => (settings ? settings.theme + '/' + settings.language : ''));
  const [themeChoice = 'system', languageChoice = 'system'] = chosen.split('/') as [SettingsValue['theme']?, SettingsValue['language']?];
  const scheme = useColorScheme();
  const theme = (addressWins.theme ? query.theme : undefined) ?? resolveTheme(themeChoice, scheme);
  const lang = (addressWins.language ? query.lang : undefined) ?? resolveLanguage(languageChoice, systemLanguages());
  setLanguage(lang);
  const value = useMemo<SettingsValue>(
    () => ({
      theme: themeChoice,
      language: languageChoice,
      setTheme: (mode) => {
        setAddressWins((w) => ({ ...w, theme: false }));
        void settings?.setTheme(mode);
      },
      setLanguage: (choice) => {
        setAddressWins((w) => ({ ...w, language: false }));
        void settings?.setLanguage(choice);
      },
    }),
    [settings, themeChoice, languageChoice, setAddressWins],
  );
  const ready = settings !== null;
  const marker = {
    dataSet: { lang, theme, capture: query.flat ? 'flat' : 'glass', script: scriptDone && ready ? 'done' : 'running' },
  } as object;
  return (
    <SettingsContext.Provider value={value}>
      <ThemeProvider mode={theme}>
        <View style={{ flex: 1 }} testID="shell" {...marker}>
          <VideoViewsProvider value={videoViews}>{app && ready ? <Live app={app} flat={query.flat} /> : null}</VideoViewsProvider>
        </View>
        <StatusBar style={theme === 'dark' ? 'light' : 'dark'} />
      </ThemeProvider>
    </SettingsContext.Provider>
  );
}
