export const units = { Byte: 1n, MByte: 1000000n, GByte: 1000000000n };
export type Unit = keyof typeof units;
const maximum = (1n << 63n) - 1n;

export function parseLimit(input: string, unit: Unit = "Byte"): string | null {
  const value = input.trim();
  if (value.length > 64 || !/^\d+(\.\d+)?$/.test(value)) return null;
  const [whole, fraction = ""] = value.split(".");
  if (unit === "Byte" && fraction) return null;
  const scale = 10n ** BigInt(fraction.length);
  const numerator = BigInt(whole + fraction) * units[unit];
  const result = numerator / scale;
  return numerator % scale || result > maximum ? null : result.toString();
}

export function displayLimit(raw: string) {
  const bytes = BigInt(raw);
  if (bytes === 0n) return { value: "0", unit: "MByte" as const };
  for (const unit of ["GByte", "MByte"] as const) {
    const factor = units[unit];
    if (bytes < factor || (bytes * 1000n) % factor !== 0n) continue;
    const fraction = (((bytes % factor) * 1000n) / factor)
      .toString()
      .padStart(3, "0")
      .replace(/0+$/, "");
    const whole = (bytes / factor).toString();
    return { value: fraction ? whole + "." + fraction : whole, unit };
  }
  return { value: raw, unit: "Byte" as const };
}
