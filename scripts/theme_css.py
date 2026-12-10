#!/usr/bin/env python3
"""Generate extra color themes from Design/tokens.json.

The shared token generator writes two palettes (light and dark). Extra themes live under the
top-level "themes" key: each names the palette it starts from ("base": "light" or "dark") and
overrides some colors. This script checks every contrast pair of tokens.json against each theme
and writes frontend/src/design/themes.css, where a theme applies with <html data-theme="NAME">.

    python3 scripts/theme_css.py          # check and write
    python3 scripts/theme_css.py --check  # check only; fails when themes.css is stale
"""
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TOKENS = ROOT / "Design" / "tokens.json"
OUTPUT = ROOT / "frontend" / "src" / "design" / "themes.css"
HEX = re.compile(r"#([0-9A-Fa-f]{6})([0-9A-Fa-f]{2})?")


def kebab(name):
    return re.sub(r"(?<=[a-z0-9])([A-Z])", r"-\1", name).lower()


def luminance(value):
    def linear(channel):
        c = int(channel, 16) / 255
        return c / 12.92 if c <= 0.04045 else ((c + 0.055) / 1.055) ** 2.4
    r, g, b = (linear(value[i:i + 2]) for i in (1, 3, 5))
    return 0.2126 * r + 0.7152 * g + 0.0722 * b


def contrast(a, b):
    low, high = sorted((luminance(a), luminance(b)))
    return (high + 0.05) / (low + 0.05)


def css_color(value):
    match = HEX.fullmatch(value)
    rgb, alpha = match.group(1).upper(), match.group(2)
    if not alpha:
        return "#" + rgb
    r, g, b = (int(rgb[i:i + 2], 16) for i in (0, 2, 4))
    return f"rgba({r}, {g}, {b}, {round(int(alpha, 16) / 255, 3)})"


def build(tokens):
    errors, blocks = [], []
    for name, theme in tokens.get("themes", {}).items():
        base = theme.get("base")
        if base not in ("light", "dark"):
            errors.append(f"themes.{name}.base: light 또는 dark가 필요합니다")
            continue
        colors = {key: pair[base] for key, pair in tokens["color"].items()}
        for key, value in theme.get("color", {}).items():
            if key not in colors:
                errors.append(f"themes.{name}.color.{key}: color에 없는 이름입니다")
            elif not HEX.fullmatch(value):
                errors.append(f"themes.{name}.color.{key}: #RRGGBB 또는 #RRGGBBAA가 필요합니다")
            else:
                colors[key] = value
        for fg, bg, need in tokens.get("contrast", []):
            if len(colors[fg]) > 7 or len(colors[bg]) > 7:
                continue
            ratio = contrast(colors[fg], colors[bg])
            if ratio < need:
                errors.append(f"대비 부족 {name}: {fg} / {bg} = {ratio:.2f} (기준 {need})")
        lines = [f":root[data-theme=\"{name}\"] {{", f"    color-scheme: {base};"]
        lines += [f"    --color-{kebab(key)}: {css_color(value)};" for key, value in colors.items()]
        blocks.append("\n".join(lines + ["}"]))
    header = "/* scripts/theme_css.py가 Design/tokens.json의 themes에서 만든 파일입니다. 손으로 고치지 마세요. */"
    return errors, header + "\n\n" + "\n\n".join(blocks) + "\n"


def main():
    errors, css = build(json.loads(TOKENS.read_text(encoding="utf-8")))
    if errors:
        print("\n".join("오류: " + e for e in errors))
        return 1
    if "--check" in sys.argv:
        if not OUTPUT.exists() or OUTPUT.read_text(encoding="utf-8") != css:
            print(f"오류: {OUTPUT.relative_to(ROOT)}: 최신이 아닙니다(다시 생성 필요)")
            return 1
        print("테마 검사 통과")
        return 0
    OUTPUT.write_text(css, encoding="utf-8")
    print(f"생성: {OUTPUT.relative_to(ROOT)}\n테마 검사 통과")
    return 0


if __name__ == "__main__":
    sys.exit(main())
