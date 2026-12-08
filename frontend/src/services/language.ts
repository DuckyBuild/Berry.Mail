// Keep the original resource name (e.g. zh-TW) when matching a browser locale.
export function matchLocale(
  tag: string,
  available: readonly string[],
): string | undefined {
  if (!tag) return;
  try {
    const locale = new Intl.Locale(tag);
    const exact = available.find(
      (id) => id.toLowerCase() === locale.baseName.toLowerCase(),
    );
    if (exact) return exact;
    const candidates = available.filter(
      (id) => new Intl.Locale(id).language === locale.language,
    );
    const script = locale.maximize().script;
    return (
      candidates.find(
        (id) => new Intl.Locale(id).maximize().script === script,
      ) ?? candidates[0]
    );
  } catch {
    return undefined;
  }
}

export function chooseLocale(
  available: readonly string[],
  personal: string | null,
  browser: readonly string[],
  server: string,
): string {
  for (const tag of [personal, ...browser, server, "en"]) {
    const found = tag && matchLocale(tag, available);
    if (found) return found;
  }
  return "en";
}

export function translate(
  resources: Record<string, Record<string, string>>,
  locale: string,
  key: string,
) {
  return resources[locale]?.[key] ?? resources.en[key] ?? key;
}
