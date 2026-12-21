// Port of platforms/swift/Examples/Messenger/Tests/MessengerKitTests/ScreenRouteTests.swift (case names kept).
import { type ScriptStep } from '../launchOptions';
import { ScreenRoute } from '../screenRoute';

const open = (peer: string): ScriptStep => ({ kind: 'open', peer });
const screen = (name: 'chats' | 'conversation' | 'calls' | 'contact'): ScriptStep => ({ kind: 'screen', screen: name });

describe('ScreenRoute', () => {
  it('openShowsTheChatOfThePeerUnderTheUsersAccount', () => {
    const route = new ScreenRoute();
    route.section = 'calls';
    expect(route.apply(open('1212'), '1211')).toBe(true);
    expect(route.section).toBe('chats');
    expect(route.chat).toEqual({ user: '1211', peer: '1212' });
    expect(route.showsContact).toBe(false);
  });

  it('theChatsScreenClosesTheConversationAndTheContact', () => {
    const route = new ScreenRoute();
    route.apply(open('1212'), '1211');
    route.apply(screen('contact'), '1211');
    expect(route.apply(screen('chats'), '1211')).toBe(true);
    expect(route.section).toBe('chats');
    expect(route.chat).toBeNull();
    expect(route.showsContact).toBe(false);
  });

  it('theCallsScreenShowsTheCallLog', () => {
    const route = new ScreenRoute();
    route.apply(open('1212'), '1211');
    expect(route.apply(screen('calls'), '1211')).toBe(true);
    expect(route.section).toBe('calls');
    expect(route.chat).toBeNull();
  });

  it('theContactScreenOpensTheContactOfTheOpenChat', () => {
    const route = new ScreenRoute();
    route.apply(open('1213'), '1211');
    expect(route.apply(screen('contact'), '1211')).toBe(true);
    expect(route.showsContact).toBe(true);
    expect(route.chat).toEqual({ user: '1211', peer: '1213' });
    expect(route.apply(screen('conversation'), '1211')).toBe(true);
    expect(route.showsContact).toBe(false);
    expect(route.chat).toEqual({ user: '1211', peer: '1213' });
  });

  it('theContactScreenIsOnTheChatsSectionWhateverSectionWasUp', () => {
    const route = new ScreenRoute();
    route.apply(open('1212'), '1211');
    route.section = 'settings';
    expect(route.apply(screen('contact'), '1211')).toBe(true);
    expect(route.section).toBe('chats');
  });

  it('theCallsScreenClosesAnOpenContact', () => {
    const route = new ScreenRoute();
    route.apply(open('1212'), '1211');
    route.apply(screen('contact'), '1211');
    expect(route.showsContact).toBe(true);
    route.apply(screen('calls'), '1211');
    expect(route.showsContact).toBe(false);
  });

  it('conversationAndContactNeedAnOpenedChat', () => {
    const route = new ScreenRoute();
    expect(route.apply(screen('conversation'), '1211')).toBe(false);
    expect(route.apply(screen('contact'), '1211')).toBe(false);
    expect(route.chat).toBeNull();
    expect(route.showsContact).toBe(false);
  });

  it('aStepThatIsNotNavigationChangesNothing', () => {
    const route = new ScreenRoute();
    route.apply(open('1212'), '1211');
    expect(route.apply({ kind: 'wait', seconds: 1 }, '1211')).toBe(false);
    expect(route.apply({ kind: 'screenshot', name: 'chat-list' }, '1211')).toBe(false);
    expect(route.chat).toEqual({ user: '1211', peer: '1212' });
  });
});
