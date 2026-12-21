import { describe, expect, it } from 'bun:test';
import { execFileSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const script = join(import.meta.dir, '..', 'strings-to-ts.mjs');
const sampleL10n = join(import.meta.dir, '..', '..', '..', 'wise_sip_demo', 'src', 'l10n');

describe('the sample string tables', () => {
  it('match what strings-to-ts.mjs generates from the Swift demo strings', () => {
    const out = mkdtempSync(join(tmpdir(), 'wisesip-l10n-'));
    try {
      execFileSync('node', [script, out]);
      for (const lang of ['en', 'uk', 'pl']) {
        const generated = readFileSync(join(out, lang + '.ts'), 'utf8');
        expect(generated).toBe(readFileSync(join(sampleL10n, lang + '.ts'), 'utf8'));
      }
    } finally {
      rmSync(out, { recursive: true, force: true });
    }
  });
});
