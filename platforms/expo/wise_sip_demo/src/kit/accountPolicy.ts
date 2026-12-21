export type AccountRefusal = 'ephemeralCLISession' | 'callInProgress' | 'duplicateAccount';
export type PhoneFollowUp = 'none' | 'reregister' | 'unregister';

export type AccountDecision =
  | { kind: 'refuse'; reason: AccountRefusal }
  | { kind: 'apply'; followUp: PhoneFollowUp };

/** The registration switches and the calls, seen by `RegistrationPolicy`. Ids are profile ids. */
export interface SwitchState {
  isEphemeralCLISession: boolean;
  switchedOn: ReadonlySet<string>;
  /** Profiles whose account has a call. */
  withCall: ReadonlySet<string>;
}

export type SwitchAction =
  | { kind: 'setRegister'; id: string; on: boolean }
  /** A null id is a new profile. */
  | { kind: 'save'; id: string | null }
  | { kind: 'delete'; id: string };

const refuse = (reason: AccountRefusal): AccountDecision => ({ kind: 'refuse', reason });
const apply = (followUp: PhoneFollowUp): AccountDecision => ({ kind: 'apply', followUp });

/** Decides what a switch, save, or delete does to the accounts, per account: only an account with a call is protected. */
export const RegistrationPolicy = {
  decide(action: SwitchAction, state: SwitchState): AccountDecision {
    if (state.isEphemeralCLISession) return refuse('ephemeralCLISession');
    switch (action.kind) {
      case 'setRegister':
        if (action.on) return apply('reregister');
        return state.withCall.has(action.id) ? refuse('callInProgress') : apply('unregister');
      case 'save':
        if (action.id === null) return apply('none');
        if (state.withCall.has(action.id)) return refuse('callInProgress');
        return apply(state.switchedOn.has(action.id) ? 'reregister' : 'none');
      case 'delete':
        if (state.withCall.has(action.id)) return refuse('callInProgress');
        return apply(state.switchedOn.has(action.id) ? 'unregister' : 'none');
    }
  },

  canModify(profileID: string | null, state: SwitchState): boolean {
    if (state.isEphemeralCLISession) return false;
    if (profileID === null) return true;
    return !state.withCall.has(profileID);
  },
};
