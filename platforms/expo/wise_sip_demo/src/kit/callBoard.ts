/** `user@domain` of an account. */
export type AccountKey = string;

export type CallPhase = 'dialing' | 'ringingOut' | 'incoming' | 'active';
export type CallAction = 'answer' | 'decline' | 'hold' | 'resume' | 'split' | 'hangUp';
/** Swift `Accounts.Mode`. */
export type CallMode = 'idle' | 'held' | 'private' | 'merged';
/** Swift `CallRecord.Direction`. */
export type CallDirection = 'outgoing' | 'incoming';

/** One account's call, as the call list shows it. */
export interface CallRow {
  id: AccountKey;
  accountLabel: string;
  peer: string;
  direction: CallDirection;
  phase: CallPhase;
  mode: CallMode;
  remoteHeld: boolean;
  video: boolean;
  answeredAt: Date | null;
}

/** The calls of all accounts, one row per account with a call, in first-seen order. */
export class CallBoard {
  private list: CallRow[] = [];

  get rows(): readonly CallRow[] {
    return this.list;
  }

  /** Sets the row of an account; `null` removes it. */
  set(row: CallRow | null, key: AccountKey): void {
    const index = this.list.findIndex((r) => r.id === key);
    if (row && index >= 0) this.list[index] = row;
    else if (row) this.list.push(row);
    else if (index >= 0) this.list.splice(index, 1);
  }

  /** The private row, else the first merged one, else the first. */
  get focus(): CallRow | null {
    return (
      this.list.find((r) => r.mode === 'private') ?? this.list.find((r) => r.mode === 'merged') ?? this.list[0] ?? null
    );
  }

  actions(key: AccountKey): CallAction[] {
    const row = this.list.find((r) => r.id === key);
    if (!row) return [];
    switch (row.phase) {
      case 'incoming':
        return ['answer', 'decline'];
      case 'dialing':
      case 'ringingOut':
        return ['hangUp'];
      case 'active':
        switch (row.mode) {
          case 'private':
            return ['hold', 'hangUp'];
          case 'held':
            return ['resume', 'hangUp'];
          case 'merged':
            return ['split', 'hangUp'];
          case 'idle':
            return ['hangUp'];
        }
    }
  }

  /** The active calls, when there are at least two. */
  get mergeable(): AccountKey[] {
    const active = this.list.filter((r) => r.phase === 'active');
    return active.length >= 2 ? active.map((r) => r.id) : [];
  }

  get canMerge(): boolean {
    const keys = new Set(this.mergeable);
    return keys.size > 0 && !this.list.filter((r) => keys.has(r.id)).every((r) => r.mode === 'merged');
  }
}
