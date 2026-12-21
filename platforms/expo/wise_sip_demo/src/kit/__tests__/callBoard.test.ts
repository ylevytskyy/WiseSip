import { CallBoard, type CallAction, type CallMode, type CallPhase, type CallRow } from '../callBoard';

function row(key: string, phase: CallPhase = 'active', mode: CallMode = 'private'): CallRow {
  return {
    id: key,
    accountLabel: key,
    peer: '1173',
    direction: 'outgoing',
    phase,
    mode,
    remoteHeld: false,
    video: false,
    answeredAt: null,
  };
}

describe('CallBoard', () => {
  it('rowsKeepFirstSeenOrderAndNilRemoves', () => {
    const board = new CallBoard();
    board.set(row('a@x'), 'a@x');
    board.set(row('b@x'), 'b@x');
    board.set(row('a@x', 'active', 'held'), 'a@x');
    expect(board.rows.map((r) => r.id)).toEqual(['a@x', 'b@x']);
    expect(board.rows[0].mode).toBe('held');
    board.set(null, 'a@x');
    expect(board.rows.map((r) => r.id)).toEqual(['b@x']);
    board.set(null, 'zzz');
    expect(board.rows.length).toBe(1);
  });

  it('actionTable', () => {
    const board = new CallBoard();
    const cases: [CallPhase, CallMode, CallAction[]][] = [
      ['incoming', 'idle', ['answer', 'decline']],
      ['dialing', 'idle', ['hangUp']],
      ['ringingOut', 'idle', ['hangUp']],
      ['active', 'private', ['hold', 'hangUp']],
      ['active', 'held', ['resume', 'hangUp']],
      ['active', 'merged', ['split', 'hangUp']],
      ['active', 'idle', ['hangUp']],
    ];
    for (const [phase, mode, expected] of cases) {
      board.set(row('a@x', phase, mode), 'a@x');
      expect({ phase, mode, actions: board.actions('a@x') }).toEqual({ phase, mode, actions: expected });
    }
    expect(board.actions('none')).toEqual([]);
  });

  it('mergeAndFocusRules', () => {
    const board = new CallBoard();
    expect(!board.canMerge && board.focus === null).toBe(true);
    board.set(row('a@x'), 'a@x');
    expect(board.canMerge).toBe(false);
    expect(board.mergeable).toEqual([]);
    board.set(row('b@x', 'active', 'held'), 'b@x');
    expect(board.canMerge).toBe(true);
    expect(board.mergeable).toEqual(['a@x', 'b@x']);
    expect(board.focus?.id).toBe('a@x'); // the private row
    board.set(row('a@x', 'active', 'held'), 'a@x');
    expect(board.focus?.id).toBe('a@x'); // none private: the first
    board.set(row('a@x', 'active', 'merged'), 'a@x');
    board.set(row('b@x', 'active', 'merged'), 'b@x');
    expect(board.canMerge).toBe(false);
    expect(board.focus?.id).toBe('a@x'); // first merged
    board.set(row('c@x', 'active', 'private'), 'c@x');
    expect(board.focus?.id).toBe('c@x');
    board.set(row('b@x', 'incoming', 'idle'), 'b@x');
    board.set(null, 'c@x');
    expect(board.mergeable).toEqual([]); // one active row only
  });
});
