import { LangCode, LANGUAGES, normalizeLangCode } from './constants';
import { ensureUiLocaleLoaded, tUi } from './ui';

export function ensureLocaleLoaded(lang: string): Promise<void> {
  return ensureUiLocaleLoaded(lang);
}

export function getTranslation(lang: string, keyPath: string, defaultValue?: string): string {
  const normalized = keyPath.replace(/\./g, '_');
  const translated = tUi(lang, normalized);
  if (translated !== normalized) {
    return translated;
  }
  return defaultValue !== undefined ? defaultValue : keyPath;
}

export function createTranslator(lang: string) {
  const isZh = lang === 'zh' || lang === 'zh-CN';
  const isEn = lang === 'en';

  return {
    lang,
    isZh,
    isEn,
    t: (keyPath: string, defaultValue?: string): string => {
      return getTranslation(lang, keyPath, defaultValue);
    },
    pick: <T>(options: { zh: T; en: T; [k: string]: T | undefined }): T => {
      if (options[lang] !== undefined) {
        return options[lang]!;
      }
      if (isZh) {
        return options.zh;
      }
      if (options.en !== undefined) {
        return options.en;
      }
      return options.zh;
    },
  };
}

export { LANGUAGES, normalizeLangCode };
export type { LangCode };
