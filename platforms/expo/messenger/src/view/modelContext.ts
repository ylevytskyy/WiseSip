// The app's model for the views (Swift: `.environment(model)`): a view reads it with `useModel`, which redraws the view
// after every change of the chat, the accounts or the calls (`AppModel.subscribe`).
import { createContext, useContext, useSyncExternalStore } from 'react';

import type { AppModel } from '../model/appModel';

export const ModelContext = createContext<AppModel | null>(null);

/** One counter per model, raised by every change: what `useSyncExternalStore` compares. */
const versions = new WeakMap<AppModel, { value: number; subscribe: (listener: () => void) => () => void }>();

function versionOf(model: AppModel) {
  let entry = versions.get(model);
  if (!entry) {
    const made = {
      value: 0,
      subscribe: (listener: () => void) =>
        model.subscribe(() => {
          made.value += 1;
          listener();
        }),
    };
    versions.set(model, made);
    entry = made;
  }
  return entry;
}

export function useModel(): AppModel {
  const model = useContext(ModelContext);
  if (!model) throw new Error('useModel outside ModelContext');
  const version = versionOf(model);
  useSyncExternalStore(version.subscribe, () => version.value, () => version.value);
  return model;
}
