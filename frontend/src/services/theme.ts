const key = "rmail.theme";
export const themes = ["system", "light", "dark"] as const;
type Theme = typeof themes[number];

function apply(value: string | null): Theme {
  const theme = value === "light" || value === "dark" ? value : "system";
  if (theme === "system") delete document.documentElement.dataset.theme;
  else document.documentElement.dataset.theme = theme;
  return theme;
}

export function loadTheme(): Theme {
  try {
    return apply(localStorage.getItem(key));
  } catch {
    return apply(null);
  }
}

export function selectTheme(value: string): Theme {
  const theme = apply(value);
  try {
    if (theme === "system") localStorage.removeItem(key);
    else localStorage.setItem(key, theme);
  } catch {
    // The current tab can still use the selection when storage is unavailable.
  }
  return theme;
}
