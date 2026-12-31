// Charts: a Vega-Lite specification becomes an SVG picture.
import { parse, View, Warn, logger } from "vega";
import { compile } from "vega-lite";

const INK = "#191919";
const MUTED = "#666666";
const FONT = "Roboto, Helvetica, Arial, sans-serif";
/** The defaults of every chart. A specification may override each of them. */
const config = {
  background: "#ffffff",
  font: FONT,
  padding: 12,
  view: { continuousWidth: 560, continuousHeight: 320, discreteWidth: { step: 44 }, discreteHeight: { step: 30 }, stroke: null },
  title: { color: INK, subtitleColor: MUTED, fontSize: 16, fontWeight: 600, subtitleFontSize: 12, anchor: "start", offset: 14 },
  axis: {
    labelColor: MUTED, titleColor: MUTED, labelFontSize: 12, titleFontSize: 12, titleFontWeight: "normal",
    gridColor: "#e7e7e7", domainColor: "#c2c2c2", ticks: false, labelPadding: 6, titlePadding: 10,
  },
  axisBand: { grid: false, labelAngle: 0, labelOverlap: true },
  axisPoint: { grid: false, labelAngle: 0, labelOverlap: true },
  axisQuantitative: { domain: false, tickCount: 6 },
  legend: { labelColor: MUTED, titleColor: MUTED, labelFontSize: 12, titleFontSize: 12, titleFontWeight: "normal" },
  range: {
    // A fixed order that people with colour blindness can tell apart.
    category: ["#257de0", "#f47230", "#00b894", "#f2a600", "#ee7fac", "#008a17", "#6a4ce2", "#ec4647"],
    ramp: ["#cce3fd", "#6aabf1", "#257de0", "#0e3d7e"],
    heatmap: ["#cce3fd", "#6aabf1", "#257de0", "#0e3d7e"],
    diverging: ["#1b64be", "#efefef", "#c4531a"],
  },
  mark: { color: "#257de0" },
  bar: { cornerRadiusEnd: 4, discreteBandSize: { band: 0.6 } },
  line: { strokeWidth: 2, strokeJoin: "round", strokeCap: "round" },
  point: { filled: true, size: 60, stroke: "#ffffff", strokeWidth: 1 },
  area: { opacity: 0.25, line: true },
  arc: { stroke: "#ffffff", strokeWidth: 2 },
  text: { color: INK, fontSize: 12 },
};

const merged = (base, over) => {
  if (!over || typeof over !== "object" || Array.isArray(over)) return over === undefined ? base : over;
  const result = { ...base };
  for (const [key, value] of Object.entries(over)) {
    result[key] = base?.[key] && typeof base[key] === "object" && !Array.isArray(base[key]) ? merged(base[key], value) : value;
  }
  return result;
};

/** Every address in a specification. A chart has only the data of the program. */
function refuseAddresses(value) {
  if (!value || typeof value !== "object") return;
  if (typeof value.url === "string") throw new Error("A chart cannot load data or pictures from an address. Put the rows in data.values.");
  for (const [key, part] of Object.entries(value)) if (key !== "values") refuseAddresses(part);
}

async function svg(spec) {
  refuseAddresses(spec);
  const warnings = [];
  const log = logger(Warn, "warn", (_method, _level, values) => warnings.push(values.join(" ")));
  const { spec: full } = compile({ ...spec, config: merged(config, spec.config) }, { logger: log });
  const nothing = { load: () => Promise.reject(new Error("no network")), sanitize: () => Promise.reject(new Error("no links")) };
  const view = new View(parse(full), { renderer: "none", loader: nothing, logger: log });
  const picture = await view.toSVG();
  view.finalize();
  for (const text of new Set(warnings)) print(`Chart warning: ${text}`);
  if (/\bNaN\b/.test(picture)) print("Chart warning: some positions are not numbers. Check that the field names exist and hold numbers.");
  return picture;
}

globalThis.__library.chart = { svg };
