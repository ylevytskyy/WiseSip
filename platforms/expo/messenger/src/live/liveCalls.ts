// Port of platforms/swift/Examples/Messenger/Sources/MessengerKit/Live/LiveCalls.swift: `CallControlling` over the phone,
// and the views' way to the call of a `CallHandleID` (its `CallInfo`: the id the video views and call controls take).
import { type CallInfo, PhoneException } from 'wisesip-expo/src/types';

import type { CallHandleID } from '../kit/appEvent';
import type { CallControlling, CallDetails } from '../kit/callCenter';
import { LiveAccounts } from './liveAccounts';

export class LiveCalls implements CallControlling {
  constructor(private readonly live: LiveAccounts) {}

  /** The newest snapshot of a call the app knows (null once it has ended and left the screen). */
  call(id: CallHandleID): CallInfo | null {
    return this.live.callInfo(id);
  }

  dial(user: string, peer: string, video: boolean): Promise<CallHandleID> {
    return this.live.startCall(user, peer, video);
  }

  async answer(id: CallHandleID, video: boolean): Promise<void> {
    await this.live.phone.answer(this.known(id).id, video);
  }

  /** Ends a call; a call that still rings is declined. */
  async hangUp(id: CallHandleID): Promise<void> {
    const call = this.known(id);
    if (call.state === 'incoming') await this.live.phone.decline(call.id);
    else await this.live.phone.hangUp(call.id);
  }

  release(id: CallHandleID): void {
    this.live.release(id);
  }

  details(id: CallHandleID): CallDetails | null {
    const call = this.live.callInfo(id);
    return call ? { peer: LiveAccounts.user(call.remote), video: call.hasVideo } : null;
  }

  private known(id: CallHandleID): CallInfo {
    const call = this.live.callInfo(id);
    if (!call) throw new PhoneException('noSuchCall');
    return call;
  }
}
