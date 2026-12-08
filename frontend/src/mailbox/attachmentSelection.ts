const mib = 1024 * 1024;
const encoder = new TextEncoder();

export function attachmentSelectionError(
  existing: readonly { bytes: number }[],
  files: readonly { name: string; size: number }[],
) {
  if (existing.length + files.length > 16) return "size_limit";
  let bytes = existing.reduce((total, file) => total + file.bytes, 0);
  for (const file of files) {
    if (!file.name.trim() || encoder.encode(file.name).length > 240 ||
        /[\\/\p{Cc}]/u.test(file.name)) return "invalid_input";
    bytes += file.size;
    if (file.size > 2 * mib || bytes > 12 * mib) return "size_limit";
  }
  return "";
}
