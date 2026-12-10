import i18n from "../../i18n";

/** US dollars, in the phone's language. Factory spend is always USD. */
export const money = (usd: number): string => new Intl.NumberFormat(i18n.language, { style: "currency", currency: "USD" }).format(usd);
