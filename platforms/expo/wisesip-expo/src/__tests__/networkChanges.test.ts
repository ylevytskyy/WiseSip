import { createPhone, type NativeWiseSip, type NativeWiseSipMessaging, type NativeWiseSipNetworkChanges } from '../phone';
import { type Account, PhoneException } from '../types';

const plain: Account = { user: '1271', password: 'pw', domain: 'h', port: 5070, transport: 'udp', outboundProxy: null };

/** A fake of the native module (the system boundary); `follows: false` is a module older than the setting. */
function fakeNative(follows: boolean) {
  const added: Account[] = [];
  const native = {
    add: async (account: Account) => { added.push(account); return '1271@h'; },
    addWithEndToEnd: async (account: Account) => { added.push(account); return { phone: '1271@h', newIdentity: false }; },
    ...(follows ? { followsNetworkChanges: true } : {}),
  } as unknown as NativeWiseSip & NativeWiseSipMessaging & Partial<NativeWiseSipNetworkChanges>;
  return { native, added };
}

describe('an account that follows network changes', () => {
  const account: Account = { ...plain, followsNetworkChanges: true };

  it('reaches the native module as it is', async () => {
    const f = fakeNative(true);
    await createPhone(f.native).add(account);
    await createPhone(f.native).addWithEndToEnd(account, 'ns');
    expect(f.added).toEqual([account, account]);
  });

  it('is refused by a native module that would drop the setting in silence', async () => {
    const f = fakeNative(false);
    await expect(createPhone(f.native).add(account)).rejects.toEqual(new PhoneException('unsupported'));
    await expect(createPhone(f.native).addWithEndToEnd(account, 'ns')).rejects.toEqual(new PhoneException('unsupported'));
    expect(f.added).toEqual([]);
  });

  it('is added to an older native module when the setting is off or absent', async () => {
    const f = fakeNative(false);
    await createPhone(f.native).add(plain);
    await createPhone(f.native).add({ ...plain, followsNetworkChanges: false });
    expect(f.added).toHaveLength(2);
  });
});
