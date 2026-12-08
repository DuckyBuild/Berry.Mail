export function formatUnit(value: number | bigint, name: string, lang: string, digits = 0) {
  if (name === "byte") return `${value.toLocaleString(lang)} Byte`;
  return new Intl.NumberFormat(lang, {
    style: "unit",
    unit: name,
    unitDisplay: "short",
    maximumFractionDigits: digits,
  }).format(value);
}

export function formatBytes(value: number, lang: string) {
  for (const [name, factor] of [
    ["TByte", 1e12],
    ["GByte", 1e9],
    ["MByte", 1e6],
    ["KByte", 1e3],
  ] as const) {
    if (value >= factor) return `${(value / factor).toLocaleString(lang, { maximumFractionDigits: 1 })} ${name}`;
  }
  return formatUnit(value, "byte", lang);
}
