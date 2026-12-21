// Which screen the app shows, as the `open` and `screen` steps of a script set it (Swift MessengerKit/Automation/ScreenRoute.swift).
// The views read it; a launch without a script never changes it.
import { type ScriptStep } from './launchOptions';
import { type ChatTarget } from './chatList';
import { type Section } from './navigation';

export type { ChatTarget };

export class ScreenRoute {
  /** The section of the tab bar (or the sidebar). */
  section: Section = 'chats';
  /** The conversation on show, if any. */
  chat: ChatTarget | null = null;
  /** The contact screen (peer and safety number) of `chat` is up. */
  showsContact = false;

  /**
   * Applies a navigation step for the account `user`. False, and nothing changes, for a step that is not navigation and
   * for `conversation` and `contact` while no chat is open.
   */
  apply(step: ScriptStep, user: string): boolean {
    switch (step.kind) {
      case 'open':
        this.section = 'chats';
        this.chat = { user, peer: step.peer };
        this.showsContact = false;
        return true;
      case 'screen':
        switch (step.screen) {
          case 'chats':
            this.section = 'chats';
            this.chat = null;
            this.showsContact = false;
            return true;
          case 'calls':
            this.section = 'calls';
            this.chat = null;
            this.showsContact = false;
            return true;
          case 'conversation':
            if (!this.chat) return false;
            this.section = 'chats';
            this.showsContact = false;
            return true;
          case 'contact':
            if (!this.chat) return false;
            this.section = 'chats';
            this.showsContact = true;
            return true;
        }
        return false;
      default:
        return false;
    }
  }
}
