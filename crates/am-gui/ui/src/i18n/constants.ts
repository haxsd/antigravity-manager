export interface Language {
  code: string;
  label: string;
  short: string;
}

export const LANGUAGES: Language[] = [
  { code: 'zh', label: '简体中文', short: 'ZH' },
  { code: 'en', label: 'English', short: 'EN' },
  { code: 'ru', label: 'Русский', short: 'RU' },
  { code: 'ja', label: '日本語', short: 'JA' },
];

export type LangCode = 'zh' | 'en' | 'ru' | 'ja';

export function normalizeLangCode(raw?: string | null): LangCode {
  if (!raw) return 'zh';
  const lower = raw.trim().toLowerCase();
  if (!lower) return 'zh';
  if (lower === 'zh' || lower.startsWith('zh-')) return 'zh';
  if (lower === 'en' || lower.startsWith('en-')) return 'en';
  if (lower === 'ru' || lower.startsWith('ru-')) return 'ru';
  if (lower === 'ja' || lower.startsWith('ja-')) return 'ja';
  return 'en';
}
