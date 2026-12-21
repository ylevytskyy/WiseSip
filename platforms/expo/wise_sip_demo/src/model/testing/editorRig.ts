import { AccountStore, MemoryStorage, type KeyValueStorage } from '../../kit/accountStore';
import { makeDraft, type AccountDraft } from '../../kit/accountProfile';
import { parseLaunchArgs } from '../../kit/launch';
import { InMemorySecretStore, type SecretStore } from '../../kit/secrets';
import { ManualClock, SimulatedPhone } from '../../phone/simulated';
import { PhoneModel } from '../phoneModel';
import { toViewState } from '../viewState';
import { flush, START } from './rig';

export interface EditorRigOptions {
  /** The saved profiles, in order; each is saved with its password and its register switch as given. Domain and port default to the test PBX. */
  profiles?: Partial<AccountDraft>[];
  storage?: KeyValueStorage;
  secrets?: SecretStore;
  launchArgs?: string[];
  /** Launch with --synthetic (the default); the sign-in form saves no profile then. */
  synthetic?: boolean;
  /** The simulated registrar (SimulatedPhone's option): a refusal for an account, or null to accept it. */
  registrar?: ConstructorParameters<typeof SimulatedPhone>[0] extends infer O ? (O extends { registrar?: infer R } ? R : never) : never;
}

/** A PhoneModel with saved profiles (not a command-line session), over a simulated phone and a manual clock. */
export async function makeEditorRig(options: EditorRigOptions = {}) {
  const clock = new ManualClock(START);
  const sim = new SimulatedPhone({ clock, registerDelayMs: 300, ringDelayMs: 500, answerDelayMs: 1500, ...(options.registrar ? { registrar: options.registrar } : {}) });
  const secrets = options.secrets ?? new InMemorySecretStore();
  const storage = options.storage ?? new MemoryStorage();
  const store = await AccountStore.open({ storage, secrets });
  for (const p of options.profiles ?? []) await store.save(makeDraft({ domain: '127.0.0.1', portText: '5070', password: 'pw', ...p }));
  const launch = parseLaunchArgs([...(options.synthetic === false ? [] : ['--synthetic']), ...(options.launchArgs ?? [])]);
  const model = await PhoneModel.create({ phone: sim, clock, launch, store });
  await flush();
  const advance = async (ms: number) => {
    clock.advance(ms);
    await flush();
  };
  return { clock, sim, model, store, secrets, storage, advance, view: () => toViewState(model) };
}
export type EditorRig = Awaited<ReturnType<typeof makeEditorRig>>;
