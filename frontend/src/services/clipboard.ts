export async function copyText(value: string) {
  try {
    await navigator.clipboard.writeText(value);
    return "dnsCopied";
  } catch {
    return "dnsCopyFailed";
  }
}
