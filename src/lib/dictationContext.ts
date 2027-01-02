import type { DictationContextInfo } from '../types';

type Lang = 'de' | 'en';

const CATEGORY: Record<DictationContextInfo['app_category'], Record<Lang, string>> = {
  email: { de: 'E-Mail', en: 'Email' },
  work_chat: { de: 'Work-Chat', en: 'Work chat' },
  personal_chat: { de: 'Privater Chat', en: 'Personal chat' },
  code_terminal: { de: 'Code', en: 'Code' },
  other: { de: 'Allgemein', en: 'General' },
};

const STYLE: Record<DictationContextInfo['style'], Record<Lang, string>> = {
  auto: { de: 'Stil Auto', en: 'Auto style' },
  formal: { de: 'Stil Formell', en: 'Formal style' },
  casual: { de: 'Stil Locker', en: 'Casual style' },
  very_casual: { de: 'Stil Sehr locker', en: 'Very casual style' },
  excited: { de: 'Stil Begeistert', en: 'Excited style' },
};

const AUTO_LEARN: Record<NonNullable<DictationContextInfo['auto_learn']>, Record<Lang, string>> = {
  learned: { de: 'Wort gelernt', en: 'Word learned' },
  no_correction: { de: 'keine Korrektur erkannt', en: 'no correction detected' },
  field_unreadable: {
    de: 'Auto-Lernen: Textfeld nicht lesbar',
    en: 'Auto-learn: text field not readable',
  },
  text_not_found: {
    de: 'Auto-Lernen: Diktat im Feld nicht gefunden',
    en: 'Auto-learn: dictation not found in field',
  },
  blocked: { de: 'Auto-Lernen: durch Privacy Shield gesperrt', en: 'Auto-learn: blocked by Privacy Shield' },
};

/** Short parts for the dictation history: what Smart Context saw and what it changed. */
export function describeDictationContext(ctx: DictationContextInfo, lang: Lang): string[] {
  const de = lang === 'de';
  const parts: string[] = [];
  if (ctx.edited_selection) {
    parts.push(de ? 'Anweisung für markierten Text' : 'Instruction for selected text');
    if (ctx.site) parts.push(ctx.site);
    return parts;
  }
  if (ctx.status === 'off') {
    parts.push(de ? 'Smart Context aus' : 'Smart Context off');
  } else {
    if (ctx.status === 'unavailable') {
      parts.push(de ? 'Kein Kontext lesbar' : 'No context readable');
    } else if (ctx.status === 'blocked') {
      parts.push(de ? 'Kontext durch Privacy Shield gesperrt' : 'Context blocked by Privacy Shield');
    }
    parts.push(CATEGORY[ctx.app_category][lang], STYLE[ctx.style][lang]);
    if (ctx.site) parts.push(ctx.site);
    if (ctx.field_text_used) parts.push(de ? 'Feldtext berücksichtigt' : 'field text used');
    if (ctx.name_hints > 0) {
      parts.push(de ? `${ctx.name_hints} Begriffe aus dem Fenster` : `${ctx.name_hints} terms from window`);
    }
  }
  if (ctx.auto_learn) parts.push(AUTO_LEARN[ctx.auto_learn][lang]);
  return parts;
}
