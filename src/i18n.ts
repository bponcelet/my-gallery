// Translations. Components use `$t` / `useI18n()`; other modules import `t`.
import { createI18n } from "vue-i18n";
import en from "./locales/en";
import fr from "./locales/fr";

export type Locale = "en" | "fr";
export type LanguageSetting = "system" | Locale;
export const LOCALES: Array<{ id: Locale; name: string }> = [
  { id: "en", name: "English" },
  { id: "fr", name: "Français" },
];

export const i18n = createI18n({
  legacy: false,
  locale: "en",
  fallbackLocale: "en",
  messages: { en, fr },
});

export const t = i18n.global.t;

/** The language to use for a setting; `system` follows the OS/webview language. */
export function resolveLocale(setting: string): Locale {
  if (LOCALES.some((locale) => locale.id === setting)) return setting as Locale;
  const system = (navigator.language || "en").slice(0, 2).toLowerCase();
  return LOCALES.some((locale) => locale.id === system) ? (system as Locale) : "en";
}

export function applyLanguage(setting: string) {
  const locale = resolveLocale(setting);
  i18n.global.locale.value = locale;
  document.documentElement.lang = locale;
}

/** Active locale for `Intl` formatting. */
export function currentLocale(): Locale {
  return i18n.global.locale.value as Locale;
}
