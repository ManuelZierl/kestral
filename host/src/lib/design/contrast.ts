// Refuses colour sets that would hide text, including the controls that undo them.

import type { ThemeColors, ThemeColorToken } from "$lib/design/colors";
import { themeColorLabel } from "$lib/design/colors";

type Rgba = [number, number, number, number];

/** Below this a label is not merely faint but unreadable. */
const MINIMUM = 3;

/** Text colours and the fills they sit on. */
const PAIRS: [ThemeColorToken, ThemeColorToken][] = [
  ["text", "bgGradientA"],
  ["text", "bgGradientB"],
  ["text", "surface"],
  ["text", "surfaceRaised"],
  ["text", "surfaceMuted"],
  ["textMuted", "surfaceRaised"],
  ["accentContrast", "accent"],
  ["dangerText", "dangerSoft"],
  ["sidebarText", "sidebarBgA"],
  ["sidebarText", "sidebarBgB"],
  ["chromeText", "chromeBg"],
  ["chromeText", "chromeDeny"],
  ["chromeText", "chromePanelBg"],
  ["chromeApproveText", "chromeApprove"],
  ["chromeAccentContrast", "chromeAccent"],
];

function parse(value: string): Rgba {
  const trimmed = value.trim();
  if (trimmed.startsWith("#")) {
    let digits = trimmed.slice(1);
    if (digits.length <= 4) digits = [...digits].map((digit) => digit + digit).join("");
    const byte = (at: number) => Number.parseInt(digits.slice(at, at + 2), 16);
    return [byte(0), byte(2), byte(4), digits.length === 8 ? byte(6) / 255 : 1];
  }
  const parts = trimmed.slice(trimmed.indexOf("(") + 1, -1).split(/[\s,/]+/).filter(Boolean);
  const number = (part: string, full: number) =>
    part.endsWith("%") ? (Number.parseFloat(part) / 100) * full : Number.parseFloat(part);
  return [
    number(parts[0], 255),
    number(parts[1], 255),
    number(parts[2], 255),
    parts[3] === undefined ? 1 : number(parts[3], 1),
  ];
}

function over(top: Rgba, bottom: Rgba): Rgba {
  const mix = (index: number) => top[index] * top[3] + bottom[index] * (1 - top[3]);
  return [mix(0), mix(1), mix(2), 1];
}

function luminance(color: Rgba): number {
  const channel = (value: number) => {
    const scaled = value / 255;
    return scaled <= 0.04045 ? scaled / 12.92 : ((scaled + 0.055) / 1.055) ** 2.4;
  };
  return 0.2126 * channel(color[0]) + 0.7152 * channel(color[1]) + 0.0722 * channel(color[2]);
}

export function contrastRatio(text: string, fill: string, page: string): number {
  const background = over(parse(fill), over(parse(page), [255, 255, 255, 1]));
  const [light, dark] = [luminance(over(parse(text), background)), luminance(background)]
    .sort((a, b) => b - a);
  return (light + 0.05) / (dark + 0.05);
}

/** The pairs that cannot be read, described for the owner. */
export function unreadablePairs(colors: ThemeColors): string[] {
  return PAIRS
    .filter(([text, fill]) => contrastRatio(colors[text], colors[fill], colors.bgGradientB) < MINIMUM)
    .map(([text, fill]) => `${themeColorLabel(text)} on ${themeColorLabel(fill).toLowerCase()}`);
}

export function readabilityError(colors: ThemeColors): string | null {
  const pairs = unreadablePairs(colors);
  return pairs.length === 0
    ? null
    : `These colors could not be read, so they were not saved: ${pairs.join("; ")}.`;
}
