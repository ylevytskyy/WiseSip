import { startWebApp } from '../../model/web';
import { toViewState } from '../../model/viewState';
import { commandsFor, matchShortcut, performCommand, shortcutLabel, type Command, type CommandId, type KeyInput } from '../commands';

const CLOCK = 'clock=2026-01-01T07:05:13';
const ONE = '?accounts=1001:test1001&' + CLOCK;

async function commandsOf(search: string, after?: (app: Awaited<ReturnType<typeof startWebApp>>) => Promise<void> | void) {
  const app = await startWebApp(search);
  await app.scriptDone;
  await after?.(app);
  return { app, commands: commandsFor(toViewState(app.model)) };
}
const byId = (commands: Command[], id: CommandId) => commands.find((c) => c.id === id)!;
const enabledIds = (commands: Command[]) => commands.filter((c) => c.enabled).map((c) => c.id);

const key = (k: string, mods: Partial<KeyInput> = {}): KeyInput => ({ key: k, code: '', metaKey: false, ctrlKey: false, altKey: false, shiftKey: false, ...mods });

describe('the menu commands of CallCommands in WiseSipDemoApp.swift', () => {
  it('lists them in menu order with their Swift titles and shortcuts', async () => {
    const { commands } = await commandsOf('');
    expect(commands.map((c) => [c.id, c.title, shortcutLabel(c.shortcut, true)])).toEqual([
      ['manageAccounts', 'menuManageAccounts', '⌘,'],
      ['videoCall', 'menuVideoCall', '⌘D'],
      ['audioCall', 'menuAudioCall', '⇧⌘D'],
      ['mute', 'menuMute', '⇧⌘M'],
      ['camera', 'menuStopVideo', '⇧⌘V'],
      ['hold', 'menuHold', '⇧⌘H'],
      ['merge', 'callsActionMerge', '⇧⌘G'],
      ['hangUp', 'menuHangUp', '⌘.'],
      ['toggleSidebar', 'menuHideDialer', '⌃⌘S'],
      ['toggleInspector', 'menuHideInspector', '⌥⌘I'],
    ]);
  });

  it('with no account only the commands that need no call are enabled', async () => {
    const { commands } = await commandsOf('');
    expect(enabledIds(commands)).toEqual(['manageAccounts', 'mute', 'camera', 'toggleSidebar', 'toggleInspector']);
  });

  it('Video and Audio Call need a registered account, an idle line and a number', async () => {
    const empty = await commandsOf(ONE + '&script=wait=3');
    expect(enabledIds(empty.commands)).not.toContain('videoCall');
    const typed = await commandsOf(ONE + '&script=wait=3', (app) => app.model.actions.setTarget('1003'));
    expect(enabledIds(typed.commands)).toEqual(['manageAccounts', 'videoCall', 'audioCall', 'mute', 'camera', 'toggleSidebar', 'toggleInspector']);
  });

  it('while the far end rings the command is Cancel Call and Hold stays off', async () => {
    const { commands } = await commandsOf(ONE + '&script=wait=3,call=1003,wait=1');
    expect(byId(commands, 'hangUp')).toMatchObject({ title: 'menuCancelCall', enabled: true });
    expect(byId(commands, 'hold').enabled).toBe(false);
    expect(byId(commands, 'videoCall').enabled).toBe(false);
  });

  it('in an answered call Hold and Hang Up are enabled, and Hold becomes Resume once held', async () => {
    const live = await commandsOf(ONE + '&script=wait=3,call=1003,wait-calls=1,wait=4');
    expect(byId(live.commands, 'hold')).toMatchObject({ title: 'menuHold', enabled: true });
    expect(byId(live.commands, 'hangUp')).toMatchObject({ title: 'menuHangUp', enabled: true });
    const held = await commandsOf(ONE + '&script=wait=3,call=1003,wait-calls=1,wait=4,hold,wait=2');
    expect(byId(held.commands, 'hold')).toMatchObject({ title: 'menuResume', enabled: true });
  });

  it('Merge is enabled only when the board can merge', async () => {
    const one = await commandsOf(ONE + '&script=wait=3,call=1003,wait-calls=1,wait=4');
    expect(byId(one.commands, 'merge').enabled).toBe(false);
    const two = await commandsOf('?accounts=1001:test1001,1003:test1003&' + CLOCK + '&script=wait=3,call-from=1001:1005,call-from=1003:1005,wait-calls=2,wait=2');
    expect(byId(two.commands, 'merge').enabled).toBe(toViewState(two.app.model).call.canMerge);
    expect(byId(two.commands, 'merge').enabled).toBe(true);
  });

  it('Mute, Stop Video and the pane commands change their titles with the state they toggle', async () => {
    const { commands } = await commandsOf('', (app) => {
      app.model.actions.toggleMute();
      app.model.actions.toggleCamera();
      app.model.actions.toggleSidebar();
      app.model.actions.toggleInspector();
    });
    expect(commands.filter((c) => ['mute', 'camera', 'toggleSidebar', 'toggleInspector'].includes(c.id)).map((c) => c.title)).toEqual([
      'menuUnmute', 'menuStartVideo', 'menuShowDialer', 'menuShowInspector',
    ]);
  });

  it('performs a command as its menu item would, and does nothing for a disabled one', async () => {
    const { app, commands } = await commandsOf(ONE + '&script=wait=3', (a) => a.model.actions.setTarget('1003'));
    performCommand(byId(commands, 'mute'), app.model.actions);
    expect(app.model.isMuted).toBe(true);
    performCommand(byId(commands, 'toggleSidebar'), app.model.actions);
    expect(app.model.showSidebar).toBe(false);
    const idle = await commandsOf('');
    performCommand(byId(idle.commands, 'hold'), idle.app.model.actions);
    performCommand(byId(idle.commands, 'videoCall'), idle.app.model.actions);
    expect(toViewState(idle.app.model).call.rows).toEqual([]);
  });
});

describe('the shortcuts', () => {
  const ids = (e: KeyInput, mac: boolean) => matchShortcut(e, mac);

  it('on a Mac match the Swift modifiers exactly', () => {
    expect(ids(key('d', { metaKey: true }), true)).toBe('videoCall');
    expect(ids(key('D', { metaKey: true, shiftKey: true }), true)).toBe('audioCall');
    expect(ids(key('M', { metaKey: true, shiftKey: true }), true)).toBe('mute');
    expect(ids(key('V', { metaKey: true, shiftKey: true }), true)).toBe('camera');
    expect(ids(key('H', { metaKey: true, shiftKey: true }), true)).toBe('hold');
    expect(ids(key('G', { metaKey: true, shiftKey: true }), true)).toBe('merge');
    expect(ids(key('.', { metaKey: true }), true)).toBe('hangUp');
    expect(ids(key(',', { metaKey: true }), true)).toBe('manageAccounts');
    expect(ids(key('s', { metaKey: true, ctrlKey: true }), true)).toBe('toggleSidebar');
    expect(ids(key('ˆ', { code: 'KeyI', metaKey: true, altKey: true }), true)).toBe('toggleInspector');
  });

  it('ignore a key with a modifier too many or too few', () => {
    expect(ids(key('d'), true)).toBeUndefined();
    expect(ids(key('d', { metaKey: true, shiftKey: true, altKey: true }), true)).toBeUndefined();
    expect(ids(key('s', { metaKey: true }), true)).toBeUndefined();
    expect(ids(key('d', { ctrlKey: true }), true)).toBeUndefined();
  });

  it('off a Mac take Ctrl for Cmd, and Alt for the Control and Option of the two pane commands', () => {
    expect(ids(key('d', { ctrlKey: true }), false)).toBe('videoCall');
    expect(ids(key('D', { ctrlKey: true, shiftKey: true }), false)).toBe('audioCall');
    expect(ids(key('.', { ctrlKey: true }), false)).toBe('hangUp');
    expect(ids(key('s', { code: 'KeyS', ctrlKey: true, altKey: true }), false)).toBe('toggleSidebar');
    expect(ids(key('i', { code: 'KeyI', ctrlKey: true, altKey: true }), false)).toBe('toggleInspector');
    expect(ids(key('d', { metaKey: true }), false)).toBeUndefined();
  });

  it('are written as the Mac menu writes them, and with Ctrl and Alt elsewhere', async () => {
    const { commands } = await commandsOf('');
    expect(commands.map((c) => shortcutLabel(c.shortcut, false))).toEqual([
      'Ctrl+,', 'Ctrl+D', 'Ctrl+Shift+D', 'Ctrl+Shift+M', 'Ctrl+Shift+V', 'Ctrl+Shift+H', 'Ctrl+Shift+G', 'Ctrl+.', 'Ctrl+Alt+S', 'Ctrl+Alt+I',
    ]);
  });
});
