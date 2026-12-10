const key = "rmail.theme";
export const themes = ["strawberry", "raspberry", "blueberry"] as const;
type Theme = typeof themes[number];

// Strawberry (the default) and blueberry are the token file's light and dark palettes. Raspberry is an extra
// dark theme generated into themes.css. The attribute is always set so the device's dark mode does not switch palettes.
const slot: Record<Theme, string> = { strawberry: "light", raspberry: "raspberry", blueberry: "dark" };

function parse(value: string | null): Theme {
  if (value === "blueberry" || value === "dark") return "blueberry";
  if (value === "raspberry") return "raspberry";
  return "strawberry";
}

function apply(theme: Theme): Theme {
  document.documentElement.dataset.theme = slot[theme];
  return theme;
}

export function loadTheme(): Theme {
  try {
    return apply(parse(localStorage.getItem(key)));
  } catch {
    return apply("strawberry");
  }
}

export function selectTheme(value: string): Theme {
  const theme = apply(parse(value));
  try {
    localStorage.setItem(key, theme);
  } catch {
    // The current tab can still use the selection when storage is unavailable.
  }
  return theme;
}
