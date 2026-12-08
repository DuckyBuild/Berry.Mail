// A failed check waits 30 seconds. Repeated failures back off to 15 minutes.
export function verificationDelayMs(attempts: number) {
  return Math.min(900, 30 * 2 ** Math.min(5, Math.max(0, attempts - 1))) * 1000;
}
