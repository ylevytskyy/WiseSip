import { StatsHistory, StatsSample } from '../statsHistory';

describe('StatsHistory', () => {
  it('the first sample gives no rate', () => {
    const h = new StatsHistory();
    h.append(new StatsSample({ durationMs: 1000, videoBytesSent: 50_000 }));
    expect(h.rates).toEqual([]);
    expect(h.latest).toBeNull();
  });

  it('rates are deltas over the time between samples', () => {
    const h = new StatsHistory();
    h.append(new StatsSample({ durationMs: 1000, audioReceived: 50, framesEncoded: 15, framesDecoded: 14, videoBytesSent: 100_000 }));
    h.append(new StatsSample({ durationMs: 3000, audioReceived: 150, framesEncoded: 45, framesDecoded: 40, videoBytesSent: 325_000 }));
    const r = h.latest!;
    expect(r).not.toBeNull();
    expect(r.second).toBe(3);
    expect(r.videoKbitOut).toBe(900); // 225 000 bytes in 2 s
    expect(r.fpsOut).toBe(15);
    expect(r.fpsIn).toBe(13);
    expect(r.audioPacketsIn).toBe(50);
    expect(r.lossPercent).toBe(0);
  });

  it("loss is the share of the interval's expected packets", () => {
    const h = new StatsHistory();
    h.append(new StatsSample({ durationMs: 1000, audioReceived: 50, audioLost: 0 }));
    h.append(new StatsSample({ durationMs: 2000, audioReceived: 95, audioLost: 5 }));
    expect(h.latest?.lossPercent).toBe(10);
    expect(h.totalLossPercent).toBe(5);
  });

  it('a sample that does not advance is ignored', () => {
    const h = new StatsHistory();
    h.append(new StatsSample({ durationMs: 1000 }));
    h.append(new StatsSample({ durationMs: 2000, framesEncoded: 15 }));
    h.append(new StatsSample({ durationMs: 2000, framesEncoded: 15 }));
    expect(h.rates.length).toBe(1);
  });

  it('a clock that went back starts a new call', () => {
    const h = new StatsHistory();
    h.append(new StatsSample({ durationMs: 5000, framesEncoded: 75 }));
    h.append(new StatsSample({ durationMs: 6000, framesEncoded: 90 }));
    h.append(new StatsSample({ durationMs: 1000, framesEncoded: 10 }));
    expect(h.rates).toEqual([]);
    h.append(new StatsSample({ durationMs: 2000, framesEncoded: 25 }));
    expect(h.latest?.fpsOut).toBe(15);
  });

  it('a counter that went back counts as zero', () => {
    const h = new StatsHistory();
    h.append(new StatsSample({ durationMs: 1000, framesDecoded: 30 }));
    h.append(new StatsSample({ durationMs: 2000, framesDecoded: 10 }));
    expect(h.latest?.fpsIn).toBe(0);
  });

  it('only the newest rates are kept', () => {
    const h = new StatsHistory(3);
    for (let i = 1; i <= 10; i++) h.append(new StatsSample({ durationMs: i * 1000 }));
    expect(h.rates.length).toBe(3);
    expect(h.rates.map((r) => r.second)).toEqual([8, 9, 10]);
  });

  // Not a Swift case: the two members the Swift tests do not reach.
  it('total loss is null before the first sample and zero with no packets; reset forgets everything', () => {
    const h = new StatsHistory();
    expect(h.totalLossPercent).toBeNull();
    h.append(new StatsSample({ durationMs: 1000 }));
    expect(h.totalLossPercent).toBe(0);
    h.append(new StatsSample({ durationMs: 2000 }));
    h.reset();
    expect(h.rates).toEqual([]);
    expect(h.totalLossPercent).toBeNull();
  });
});
