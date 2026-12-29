// Port of platforms/swift/Examples/Messenger/Tests/MessengerKitTests/FakeAccounts.swift. The native E2E store's outcomes
// (a new identity, an unreadable state, a refused start) are scripted here; its storage is the native store tests'.
import type { Account, IceServer } from 'wisesip-expo/src/types';

import type { AccountsControlling } from '../../accountService';

export interface Added {
  account: Account;
  namespace: string;
  /** What the live adapter calls on the account's `stateSaveFailed` message event. */
  stateSaveFailed: () => void;
}

/** A scripted `AccountsControlling`: records what the service asked of the SDK, in order. */
export class FakeAccounts implements AccountsControlling {
  added: Added[] = [];
  removed: string[] = [];
  forgotten: { namespace: string; user: string }[] = [];
  /** "add:<user>@<domain>", "remove:<user>" and "forget:<user>", in the order they happened. */
  log: string[] = [];
  /** When set, every add rejects with it. */
  addError: unknown = null;
  /** Taken one per add, before `addError`: a rejection, or the add's `newIdentity`. */
  addOutcomes: ({ error: unknown } | { newIdentity: boolean })[] = [];
  /** When set, `forgetEndToEnd` rejects with it. */
  forgetError: unknown = null;
  /** Runs inside `remove`, before it returns. */
  duringRemove: (() => void) | null = null;
  /** Awaited inside `remove`, so a test can act while a remove is in flight; runs once. */
  suspendRemove: (() => Promise<void>) | null = null;

  async add(account: Account, namespace: string, stateSaveFailed: () => void): Promise<{ newIdentity: boolean }> {
    const outcome = this.addOutcomes.shift();
    if (outcome && 'error' in outcome) throw outcome.error;
    if (this.addError !== null) throw this.addError;
    this.added.push({ account, namespace, stateSaveFailed });
    this.log.push(`add:${account.user}@${account.domain}`);
    return { newIdentity: outcome?.newIdentity ?? false };
  }

  async setIceServers(user: string, servers: IceServer[]): Promise<void> {
    this.log.push(`ice:${user}:${servers.length}`);
  }

  async remove(user: string): Promise<void> {
    this.duringRemove?.();
    const hook = this.suspendRemove;
    this.suspendRemove = null;
    await hook?.();
    this.removed.push(user);
    this.log.push(`remove:${user}`);
  }

  async forgetEndToEnd(namespace: string, user: string): Promise<void> {
    if (this.forgetError !== null) throw this.forgetError;
    this.forgotten.push({ namespace, user });
    this.log.push(`forget:${user}`);
  }
}
