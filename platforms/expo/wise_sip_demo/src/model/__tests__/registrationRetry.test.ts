import { makeEditorRig } from '../testing/editorRig';
import { makeRig } from '../testing/rig';

type Refusal = { status: number | null; reason: string } | null;
const NO_ROUTE: Refusal = { status: null, reason: 'transport error: No route to host (os error 65)' };

/** A registrar whose answer can be changed, and how often it was asked. */
function registrar(first: Refusal) {
  const r = { answer: first, asked: 0, registrar: () => { r.asked += 1; return r.answer; } };
  return r;
}

describe('an account whose registration failed', () => {
  it('registers again by itself once the network lets it (iOS: Local Network allowed after the first refusal)', async () => {
    const server = registrar(NO_ROUTE);
    const { model, advance } = await makeRig({ users: ['1001'], sim: { registrar: server.registrar } });
    await advance(300);
    expect(model.sessions[0].status.registration.kind).toBe('failed');
    server.answer = null;
    await advance(1999);
    expect(server.asked).toBe(1);
    await advance(1);
    await advance(300);
    expect(server.asked).toBe(2);
    expect(model.sessions.map((s) => s.isRegistered)).toEqual([true]);
  });

  it('waits longer after each failure, 30 s at most, and from the start again after a success', async () => {
    let answer: Refusal = NO_ROUTE;
    const times: number[] = [];
    const { model, sim, clock, advance } = await makeRig({
      users: ['1001'],
      sim: { registrar: () => { times.push(clock.now()); return answer; } },
    });
    const run = async (ms: number) => { for (let t = 0; t < ms; t += 100) await advance(100); };
    await run(95000);
    // Each gap is the wait and the 300 ms the simulated server takes to answer.
    expect(times.slice(1).map((t, i) => t - times[i] - 300)).toEqual([2000, 4000, 8000, 16000, 30000, 30000]);
    answer = null;
    await run(31000);
    expect(model.sessions[0].isRegistered).toBe(true);
    const lostAt = clock.now();
    sim.loseRegistration(model.sessions[0].key, 'timeout');
    await run(3000);
    expect(times[times.length - 1] - lostAt - 300).toBe(2000);
    expect(model.sessions[0].isRegistered).toBe(true);
  });

  it('is not tried again when the server refused the password', async () => {
    const server = registrar({ status: 403, reason: 'Forbidden' });
    const { model, advance } = await makeRig({ users: ['1001'], sim: { registrar: server.registrar } });
    await advance(300);
    await advance(120000);
    expect(server.asked).toBe(1);
    expect(model.sessions[0].status.registration.kind).toBe('failed');
  });

  it('retries each account for itself', async () => {
    let down = true;
    const asked: string[] = [];
    const { model, advance } = await makeRig({
      users: ['1001', '1003'],
      sim: { registrar: (a) => { asked.push(a.user); return a.user === '1003' && down ? NO_ROUTE : null; } },
    });
    await advance(300);
    down = false;
    await advance(2000);
    await advance(300);
    expect(asked.filter((u) => u === '1001')).toHaveLength(1);
    expect(asked.filter((u) => u === '1003')).toHaveLength(2);
    expect(model.sessions.every((s) => s.isRegistered)).toBe(true);
  });

  it('stays off when it was switched off while it waited', async () => {
    const server = registrar(NO_ROUTE);
    const { model, store, advance } = await makeEditorRig({ profiles: [{ user: '1001', register: true }], registrar: server.registrar });
    await advance(300);
    expect(server.asked).toBe(1);
    await model.setRegister(false, store.profiles[0].id);
    await advance(120000);
    expect(server.asked).toBe(1);
    expect(model.sessions).toHaveLength(0);
  });

  it('waits from the start again when it was switched off and on by hand', async () => {
    const server = registrar(NO_ROUTE);
    const { model, store, advance } = await makeEditorRig({ profiles: [{ user: '1001', register: true }], registrar: server.registrar });
    for (const wait of [300, 2000, 300, 4000, 300]) await advance(wait);
    expect(server.asked).toBe(3);
    const id = store.profiles[0].id;
    await model.setRegister(false, id);
    await model.setRegister(true, id);
    await advance(0);
    await advance(300);
    expect(server.asked).toBe(4);
    await advance(2000);
    await advance(300);
    expect(server.asked).toBe(5);
  });

  it('waits from the start again when it was switched off just as a new try began', async () => {
    const times: number[] = [];
    const rig = await makeEditorRig({ profiles: [{ user: '1001', register: true }], registrar: () => { times.push(rig.clock.now()); return NO_ROUTE; } });
    await rig.advance(300);
    const id = rig.store.profiles[0].id;
    // A real phone takes a while to go: the new one waits for it.
    const remove = rig.sim.remove.bind(rig.sim);
    let gone = () => {};
    const held = new Promise<void>((resolve) => (gone = resolve));
    jest.spyOn(rig.sim, 'remove').mockImplementationOnce(async (phone) => { await held; await remove(phone); });
    await rig.advance(2000);
    expect(rig.model.sessions).toHaveLength(0);
    await rig.model.setRegister(false, id);
    gone();
    await rig.advance(0);
    await rig.model.setRegister(true, id);
    for (let t = 0; t < 3000; t += 100) await rig.advance(100);
    expect(times).toHaveLength(3);
    expect(times[2] - times[1] - 300).toBe(2000);
  });

  it('is not tried again after the app went away', async () => {
    const server = registrar(NO_ROUTE);
    const { model, advance } = await makeRig({ users: ['1001'], sim: { registrar: server.registrar } });
    await advance(300);
    await model.shutdown();
    await advance(120000);
    expect(server.asked).toBe(1);
  });
});
