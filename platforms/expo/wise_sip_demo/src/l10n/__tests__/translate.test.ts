import { setLanguage, t } from '../strings';

describe('t', () => {
  afterEach(() => setLanguage('en'));

  it('fills %@ and %d from the arguments in order', () => {
    expect(t('accountRegisteredStatus', '21:27', 59)).toBe('Registered at 21:27 for 59 min');
  });

  it('fills %lld like %d', () => {
    expect(t('inspectorCounterLost', 7)).toBe('lost 7');
  });

  it('speaks the chosen language', () => {
    setLanguage('uk');
    expect(t('registrationOnline')).toBe('У мережі');
    expect(t('recentsMissedCount', 2)).toBe('2 пропущених');
  });

  it('leaves a lone percent sign alone', () => {
    expect(t('inspectorUnitPercent')).toBe('%');
  });
});
