export function takeSetupToken(): string | undefined {
  const fragment = new URLSearchParams(location.hash.slice(1));
  if (!fragment.has("setup-token")) return undefined;
  const token = fragment.get("setup-token");
  history.replaceState(history.state, "", location.pathname + location.search);
  return token && /^[0-9a-f]{64}$/.test(token) ? token : undefined;
}
