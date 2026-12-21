/** Ported from the Swift StatsHistory.swift. UInt64 counters are JS numbers (exact up to 2^53, far beyond a call's counters). */
export interface StatsSampleInit {
  durationMs: number;
  audioReceived?: number;
  audioLost?: number;
  framesEncoded?: number;
  framesDecoded?: number;
  videoBytesSent?: number;
}

/** The counters the charts are drawn from, at one moment of a call. */
export class StatsSample {
  readonly durationMs: number;
  readonly audioReceived: number;
  readonly audioLost: number;
  readonly framesEncoded: number;
  readonly framesDecoded: number;
  readonly videoBytesSent: number;

  constructor(init: StatsSampleInit) {
    this.durationMs = init.durationMs;
    this.audioReceived = init.audioReceived ?? 0;
    this.audioLost = init.audioLost ?? 0;
    this.framesEncoded = init.framesEncoded ?? 0;
    this.framesDecoded = init.framesDecoded ?? 0;
    this.videoBytesSent = init.videoBytesSent ?? 0;
  }

  /** Swift StatsSample(CallStats): the CallStats fields it reads, structurally. */
  static fromCallStats(s: {
    durationMs: number;
    audioRtpReceived: number;
    audioRtpLost: number;
    videoFramesEncoded: number;
    videoFramesDecoded: number;
    videoBytesSent: number;
  }): StatsSample {
    return new StatsSample({
      durationMs: s.durationMs,
      audioReceived: s.audioRtpReceived,
      audioLost: s.audioRtpLost,
      framesEncoded: s.videoFramesEncoded,
      framesDecoded: s.videoFramesDecoded,
      videoBytesSent: s.videoBytesSent,
    });
  }
}

/** What happened between two samples, per second. */
export interface StatsRates {
  /** The call's time at the later sample, in seconds (also its id). */
  second: number;
  videoKbitOut: number;
  fpsOut: number;
  fpsIn: number;
  audioPacketsIn: number;
  /** Lost audio packets as a share of those due in the interval, 0 to 100. */
  lossPercent: number;
}

/** Turns the running call's counters into rates, keeping the newest `capacity` of them. */
export class StatsHistory {
  private _rates: StatsRates[] = [];
  private last: StatsSample | null = null;

  constructor(readonly capacity: number = 60) {}

  get rates(): readonly StatsRates[] {
    return this._rates;
  }

  get latest(): StatsRates | null {
    return this._rates.length > 0 ? this._rates[this._rates.length - 1] : null;
  }

  /** Lost audio packets as a share of all that were due so far; null before the first sample. */
  get totalLossPercent(): number | null {
    if (this.last === null) return null;
    const due = this.last.audioReceived + this.last.audioLost;
    return due === 0 ? 0 : (this.last.audioLost * 100) / due;
  }

  reset(): void {
    this._rates = [];
    this.last = null;
  }

  append(sample: StatsSample): void {
    const previous = this.last;
    if (previous === null) {
      this.last = sample;
      return;
    }
    if (sample.durationMs < previous.durationMs) {
      // Another call's clock.
      this._rates = [];
      this.last = sample;
      return;
    }
    if (!(sample.durationMs > previous.durationMs)) return;
    const seconds = (sample.durationMs - previous.durationMs) / 1000;
    const delta = (key: 'audioReceived' | 'audioLost' | 'framesEncoded' | 'framesDecoded' | 'videoBytesSent') =>
      sample[key] > previous[key] ? sample[key] - previous[key] : 0;
    const received = delta('audioReceived');
    const lost = delta('audioLost');
    this._rates.push({
      second: sample.durationMs / 1000,
      videoKbitOut: (delta('videoBytesSent') * 8) / 1000 / seconds,
      fpsOut: delta('framesEncoded') / seconds,
      fpsIn: delta('framesDecoded') / seconds,
      audioPacketsIn: received / seconds,
      lossPercent: received + lost === 0 ? 0 : (lost * 100) / (received + lost),
    });
    if (this._rates.length > this.capacity) this._rates.splice(0, this._rates.length - this.capacity);
    this.last = sample;
  }
}
