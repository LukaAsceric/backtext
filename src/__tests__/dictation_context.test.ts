import { describe, expect, it } from 'vitest';
import { describeDictationContext } from '../lib/dictationContext';
import type { DictationContextInfo } from '../types';

const base: DictationContextInfo = {
  status: 'applied',
  app_category: 'email',
  style: 'formal',
  field_text_used: true,
  name_hints: 3,
  site: 'mail.google.com',
};

describe('describeDictationContext', () => {
  it('names the detected context, the applied style and the learning result', () => {
    expect(describeDictationContext({ ...base, auto_learn: 'learned' }, 'de')).toEqual([
      'E-Mail',
      'Stil Formell',
      'mail.google.com',
      'Feldtext berücksichtigt',
      '3 Begriffe aus dem Fenster',
      'Wort gelernt',
    ]);
  });

  it('says why no context was used', () => {
    const none = { ...base, field_text_used: false, name_hints: 0, site: null };
    expect(describeDictationContext({ ...none, status: 'off' }, 'de')).toEqual(['Smart Context aus']);
    expect(describeDictationContext({ ...none, status: 'unavailable' }, 'de')[0]).toBe(
      'Kein Kontext lesbar',
    );
    expect(describeDictationContext({ ...none, status: 'blocked' }, 'en')[0]).toBe(
      'Context blocked by Privacy Shield',
    );
  });
});
