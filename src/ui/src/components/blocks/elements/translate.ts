// No imports from the kit: `vite.kit.config.ts` (a Node build file) uses
// this module too. The signature is `BlockHost["t"]`.
type TranslateParams = Record<string, string | number>;
type Translate = (key: string, params?: TranslateParams) => string;

/**
 * A `t` for the kit from a flat key → template table (the kit's `rich_block_*`
 * and `rich_status_*` strings from the `en` chat locale). `{{name}}` is
 * replaced by the param of that name; a missing key reads as the key, as
 * i18next does.
 */
export function makeTranslate(strings: Readonly<Record<string, string>>): Translate {
  return (key: string, params?: TranslateParams) => {
    const template = Object.prototype.hasOwnProperty.call(strings, key) ? strings[key] : key;
    if (!params) return template;
    return template.replace(/\{\{\s*([A-Za-z0-9_]+)\s*\}\}/g, (whole, name: string) =>
      Object.prototype.hasOwnProperty.call(params, name) ? String(params[name]) : whole,
    );
  };
}

/** The keys the kit looks up: everything it draws, and nothing else. */
export function isKitStringKey(key: string): boolean {
  return key.startsWith("rich_block_") || key.startsWith("rich_status_");
}

/** `locale` narrowed to the kit's keys, for bundling. */
export function kitStrings(locale: Readonly<Record<string, unknown>>): Record<string, string> {
  const out: Record<string, string> = {};
  for (const [key, value] of Object.entries(locale)) {
    if (isKitStringKey(key) && typeof value === "string") out[key] = value;
  }
  return out;
}
