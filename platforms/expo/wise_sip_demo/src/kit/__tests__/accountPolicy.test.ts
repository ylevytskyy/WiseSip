import { RegistrationPolicy, type SwitchState } from '../accountPolicy';

function switchState(o: { ephemeral?: boolean; on?: string[]; withCall?: string[] } = {}): SwitchState {
  return {
    isEphemeralCLISession: o.ephemeral ?? false,
    switchedOn: new Set(o.on ?? []),
    withCall: new Set(o.withCall ?? []),
  };
}
const refuse = (reason: string) => ({ kind: 'refuse', reason });
const apply = (followUp: string) => ({ kind: 'apply', followUp });

describe('RegistrationPolicy', () => {
  it('switchEphemeralRefusesEverything', () => {
    const id = 'ID-1';
    const s = switchState({ ephemeral: true, on: [id] });
    expect(RegistrationPolicy.decide({ kind: 'setRegister', id, on: true }, s)).toEqual(refuse('ephemeralCLISession'));
    expect(RegistrationPolicy.decide({ kind: 'save', id }, s)).toEqual(refuse('ephemeralCLISession'));
    expect(RegistrationPolicy.decide({ kind: 'delete', id }, s)).toEqual(refuse('ephemeralCLISession'));
    expect(RegistrationPolicy.canModify(id, s)).toBe(false);
    expect(RegistrationPolicy.canModify(null, s)).toBe(false);
  });

  it('switchTableTwoAccountsOnlyTheOneWithACallIsRefused', () => {
    const busy = 'BUSY', idle = 'IDLE', off = 'OFF';
    const s = switchState({ on: [busy, idle], withCall: [busy] });
    expect(RegistrationPolicy.decide({ kind: 'setRegister', id: busy, on: false }, s)).toEqual(refuse('callInProgress'));
    expect(RegistrationPolicy.decide({ kind: 'save', id: busy }, s)).toEqual(refuse('callInProgress'));
    expect(RegistrationPolicy.decide({ kind: 'delete', id: busy }, s)).toEqual(refuse('callInProgress'));
    expect(RegistrationPolicy.canModify(busy, s)).toBe(false);

    expect(RegistrationPolicy.decide({ kind: 'setRegister', id: idle, on: false }, s)).toEqual(apply('unregister'));
    expect(RegistrationPolicy.decide({ kind: 'save', id: idle }, s)).toEqual(apply('reregister'));
    expect(RegistrationPolicy.decide({ kind: 'delete', id: idle }, s)).toEqual(apply('unregister'));
    expect(RegistrationPolicy.canModify(idle, s)).toBe(true);

    expect(RegistrationPolicy.decide({ kind: 'setRegister', id: off, on: true }, s)).toEqual(apply('reregister'));
    expect(RegistrationPolicy.decide({ kind: 'save', id: off }, s)).toEqual(apply('none'));
    expect(RegistrationPolicy.decide({ kind: 'save', id: null }, s)).toEqual(apply('none'));
    expect(RegistrationPolicy.decide({ kind: 'delete', id: off }, s)).toEqual(apply('none'));
    expect(RegistrationPolicy.canModify(null, s)).toBe(true);
  });
});
