import { useCallback, useMemo, useSyncExternalStore } from 'react';
import type { Actions, ViewState } from '../view/state';
import type { PhoneModel } from './phoneModel';
import { toViewState } from './viewState';

/** The view state of a model, kept up to date as the model changes, with the actions its buttons call. */
export function usePhoneModel(model: PhoneModel): { state: ViewState; actions: Actions } {
  const subscribe = useCallback((listener: () => void) => model.subscribe(listener), [model]);
  const version = useSyncExternalStore(subscribe, () => model.version, () => model.version);
  // The version names what changed; the model itself is read when it did.
  // eslint-disable-next-line react-hooks/exhaustive-deps
  const state = useMemo(() => toViewState(model), [model, version]);
  return { state, actions: model.actions };
}
