// Renders each Mermaid block of the given Markdown files to a light and a dark
// SVG, plus an index.html, for the docs-diagrams workflow (GitHub Pages).
//
// The SVGs are for slides as well as browsers: labels are SVG text (no
// foreignObject), every style is an attribute (no <style>), and each flowchart
// without a legend of its own gets legend.mmd below it.
//
// Why not plain `mmdc` (mermaid-cli reads Markdown and writes PNG or SVG):
// - it draws only what is in a block, so it cannot add the legend panel;
// - its SVG keeps <style>, <marker> and per-word <tspan> runs, which slide
//   tools draw wrongly (missing colours and arrowheads, overlapping words);
// - its PNG is a bitmap, not a vector for slides.
// The fixes below touch Mermaid's output, so check() fails the job when that
// output changes shape, instead of publishing damaged diagrams.
//
// Usage: node render.mjs <out-dir> <file.md>...

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import puppeteer from "puppeteer";
import { renderMermaid } from "@mermaid-js/mermaid-cli";

const THEMES = {
  light: { theme: "default", background: null },
  dark: { theme: "dark", background: "#0d1117" },
};

// Inherited properties are written only where they differ from the parent.
const INHERITED = [
  "fill", "fill-opacity", "stroke", "stroke-width", "stroke-dasharray",
  "stroke-opacity", "stroke-linecap", "stroke-linejoin", "font-family",
  "font-size", "font-weight", "font-style", "text-anchor", "dominant-baseline",
  "visibility",
];
const OWN = { opacity: "1", "alignment-baseline": "auto" };

const [outDir, ...inputs] = process.argv.slice(2);
if (!outDir || inputs.length === 0) {
  console.error("usage: node render.mjs <out-dir> <file.md>...");
  process.exit(2);
}

const here = path.dirname(fileURLToPath(import.meta.url));
const legend = fs.readFileSync(path.join(here, "legend.mmd"), "utf8");

function slug(text) {
  return text.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "");
}

function extractBlocks(file) {
  const blocks = [];
  let heading = path.basename(file, ".md");
  let body = null;
  for (const line of fs.readFileSync(file, "utf8").split("\n")) {
    if (body !== null) {
      if (line.trim() === "```") {
        blocks.push({ heading, source: body.join("\n") });
        body = null;
      } else {
        body.push(line);
      }
    } else if (line.trim() === "```mermaid") {
      body = [];
    } else {
      const m = line.match(/^#{1,3}\s+(.*)$/);
      if (m) heading = m[1].trim();
    }
  }
  if (body !== null) throw new Error(`${file}: unclosed mermaid block`);
  return blocks;
}

function isFlowchart(source) {
  return /^\s*(flowchart|graph)\b/m.test(source);
}

function hasEdgeLabels(source) {
  return isFlowchart(source) && /-->?\|[^|\n]+\||==>\|[^|\n]+\|/.test(source);
}

function needsLegend(source) {
  return isFlowchart(source) && !/^\s*subgraph\s+legend\b/m.test(source);
}

async function render(browser, source, theme, svgId) {
  const { data } = await renderMermaid(browser, source, "svg", {
    backgroundColor: "transparent",
    fontEmbed: false,
    svgId,
    // Labels already break with <br/>; a wide wrap keeps long names whole.
    mermaidConfig: { theme, htmlLabels: false, flowchart: { htmlLabels: false, wrappingWidth: 400 } },
  });
  return Buffer.from(data).toString("utf8");
}

// Stacks the SVGs (diagram, then legend), moves every computed style into
// attributes and drops the <style> elements. Runs in the page; throws when the
// Mermaid output is not what these fixes expect.
function compose(parts, background, inherited, own, expectEdgeLabels) {
  const fail = (what) => {
    throw new Error(`Mermaid output changed: ${what}. Check render.mjs against this Mermaid version.`);
  };
  const ns = "http://www.w3.org/2000/svg";
  const pad = 16;
  const gap = 24;
  document.body.innerHTML = parts.join("");
  const svgs = [...document.body.querySelectorAll(":scope > svg")];
  if (svgs.length !== parts.length) fail("expected one <svg> for each part");
  const boxes = svgs.map((svg) => {
    const [x, y, w, h] = (svg.getAttribute("viewBox") || "").trim().split(/[\s,]+/).map(Number);
    if (![x, y, w, h].every(Number.isFinite)) fail("the root <svg> has no viewBox");
    return { svg, x, y, w, h };
  });
  const width = Math.max(...boxes.map((b) => b.w)) + 2 * pad;
  const out = document.createElementNS(ns, "svg");
  document.body.appendChild(out);
  let top = pad;
  for (const b of boxes) {
    const g = document.createElementNS(ns, "g");
    const id = b.svg.id;
    b.svg.removeAttribute("id");
    // The Mermaid CSS selects by the svg id.
    g.setAttribute("id", id);
    g.setAttribute("transform", `translate(${pad + (width - 2 * pad - b.w) / 2 - b.x},${top - b.y})`);
    while (b.svg.firstChild) g.appendChild(b.svg.firstChild);
    out.appendChild(g);
    top += b.h + gap;
  }
  const height = top - gap + pad;

  if (out.querySelector("foreignObject")) fail("labels are HTML (foreignObject), not SVG text");

  // Mermaid writes one tspan per word, each anchored on its own; renderers
  // other than browsers (slides) then overlap the words. One run per line.
  for (const row of out.querySelectorAll("tspan")) {
    const runs = [...row.children];
    if (runs.length < 2 || !runs.every((r) => r.tagName === "tspan" && r.children.length === 0)) continue;
    const same = runs.every(
      (r) => r.getAttribute("font-style") === runs[0].getAttribute("font-style")
        && r.getAttribute("font-weight") === runs[0].getAttribute("font-weight"),
    );
    if (!same) fail("a label mixes text styles in one line");
    const text = row.textContent;
    runs.slice(1).forEach((r) => r.remove());
    runs[0].textContent = text;
  }
  if (out.querySelector("tspan > tspan + tspan")) fail("a label line still has several runs");

  const elements = [...out.querySelectorAll("*")];
  const computed = new Map(elements.map((el) => [el, getComputedStyle(el)]));
  const snapshot = new Map();
  for (const el of elements) {
    const cs = computed.get(el);
    const values = {};
    for (const p of [...inherited, ...Object.keys(own), "display"]) values[p] = cs.getPropertyValue(p);
    snapshot.set(el, values);
  }
  for (const el of elements) {
    if (!el.isConnected) continue;
    const values = snapshot.get(el);
    if (values.display === "none" && el.tagName !== "marker") {
      el.remove();
      continue;
    }
    const parent = snapshot.get(el.parentElement);
    for (const p of inherited) {
      if (values[p] && (!parent || parent[p] !== values[p])) el.setAttribute(p, values[p]);
    }
    for (const [p, initial] of Object.entries(own)) {
      if (values[p] && values[p] !== initial) el.setAttribute(p, values[p]);
    }
    el.removeAttribute("style");
  }
  out.querySelectorAll("style").forEach((s) => s.remove());

  // Slides draw markers badly or not at all, so each arrowhead (and each
  // sequence number) becomes a plain shape on its line.
  const svgNum = (v, d = 0) => (v == null || v === "" ? d : parseFloat(v));
  for (const el of [...out.querySelectorAll("[marker-start], [marker-end]")]) {
    for (const end of ["start", "end"]) {
      const ref = el.getAttribute(`marker-${end}`);
      el.removeAttribute(`marker-${end}`);
      const id = ref && ref.match(/url\(["']?#([^"')]+)["']?\)/)?.[1];
      if (!ref || ref === "none") continue;
      const marker = id && document.getElementById(id);
      if (!marker || marker.tagName !== "marker") fail(`marker ${ref} does not resolve`);
      if (typeof el.getTotalLength !== "function") fail(`a <${el.tagName}> has a marker`);
      const length = el.getTotalLength();
      const at = (d) => el.getPointAtLength(Math.min(Math.max(d, 0), length));
      const p = end === "start" ? at(0) : at(length);
      const [a1, a2] = end === "start" ? [at(0), at(0.5)] : [at(length - 0.5), at(length)];
      let angle = length > 0 ? (Math.atan2(a2.y - a1.y, a2.x - a1.x) * 180) / Math.PI : 0;
      const orient = marker.getAttribute("orient") || "0";
      if (orient === "auto-start-reverse" && end === "start") angle += 180;
      else if (orient !== "auto" && orient !== "auto-start-reverse") angle = svgNum(orient);
      const units = marker.getAttribute("markerUnits") === "userSpaceOnUse"
        ? 1 : svgNum(snapshot.get(el)?.["stroke-width"], 1);
      let fit = "";
      const vb = marker.getAttribute("viewBox");
      if (vb) {
        const [vx, vy, vw, vh] = vb.trim().split(/[\s,]+/).map(Number);
        const k = Math.min(svgNum(marker.getAttribute("markerWidth"), 3) / vw, svgNum(marker.getAttribute("markerHeight"), 3) / vh);
        fit = ` scale(${k}) translate(${-vx},${-vy})`;
      }
      const g = document.createElementNS(ns, "g");
      const own = el.getAttribute("transform");
      g.setAttribute("transform", `${own ? own + " " : ""}translate(${p.x},${p.y}) rotate(${angle}) scale(${units})${fit} translate(${-svgNum(marker.getAttribute("refX"))},${-svgNum(marker.getAttribute("refY"))})`);
      // The marker content inherits from the marker, not from the line.
      const values = snapshot.get(marker) || {};
      for (const prop of inherited) if (values[prop]) g.setAttribute(prop, values[prop]);
      for (const child of marker.children) g.appendChild(child.cloneNode(true));
      el.after(g);
    }
  }
  out.querySelectorAll("marker").forEach((m) => m.remove());
  if (out.querySelector("style, marker, foreignObject, [marker-start], [marker-mid], [marker-end]")) {
    fail("a <style>, <marker> or foreignObject is left");
  }
  if (!out.querySelector("text")) fail("no text");
  // Mermaid draws edge label backgrounds at half opacity; the line then shows
  // through the text.
  const labelBackgrounds = out.querySelectorAll(".edgeLabel rect.background");
  if (expectEdgeLabels && labelBackgrounds.length === 0) fail("no edge label backgrounds (.edgeLabel rect.background)");
  labelBackgrounds.forEach((r) => r.removeAttribute("opacity"));

  out.setAttribute("xmlns", ns);
  out.setAttribute("width", width);
  out.setAttribute("height", height);
  out.setAttribute("viewBox", `0 0 ${width} ${height}`);
  if (background) {
    const rect = document.createElementNS(ns, "rect");
    rect.setAttribute("width", "100%");
    rect.setAttribute("height", "100%");
    rect.setAttribute("fill", background);
    out.insertBefore(rect, out.firstChild);
  }
  return new XMLSerializer().serializeToString(out);
}

function indexPage(entries) {
  const items = entries
    .map(
      (e) => `<section>
  <h2>${e.title}</h2>
  <picture>
    <source srcset="${e.name}-dark.svg" media="(prefers-color-scheme: dark)">
    <img src="${e.name}-light.svg" alt="${e.title}">
  </picture>
  <p><a href="${e.name}-light.svg" download>Light SVG</a> · <a href="${e.name}-dark.svg" download>Dark SVG</a></p>
</section>`,
    )
    .join("\n");
  return `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Insight architecture diagrams</title>
<style>
  :root { color-scheme: light dark; font-family: system-ui, sans-serif; }
  body { margin: 0 auto; max-width: 1200px; padding: 16px; }
  img { max-width: 100%; height: auto; }
  section { margin-bottom: 48px; }
</style>
</head>
<body>
<h1>Insight architecture diagrams</h1>
<p>Rendered from <a href="https://github.com/constructorfabric/insight/blob/main/docs/ARCHITECTURE.md">docs/ARCHITECTURE.md</a> on main. The SVGs work in slides: the text and the styles are plain SVG.</p>
${items}
</body>
</html>
`;
}

fs.mkdirSync(outDir, { recursive: true });
const browser = await puppeteer.launch({
  headless: true,
  // GitHub-hosted Ubuntu blocks the Chrome sandbox (AppArmor). The input is
  // Markdown from this repository, rendered with Mermaid's strict security level.
  args: process.env.CI ? ["--no-sandbox"] : [],
});
const entries = [];
try {
  const page = await browser.newPage();
  const used = new Set();
  for (const file of inputs) {
    for (const block of extractBlocks(file)) {
      let name = slug(block.heading);
      for (let n = 2; used.has(name); n++) name = `${slug(block.heading)}-${n}`;
      used.add(name);
      for (const [variant, { theme, background }] of Object.entries(THEMES)) {
        const parts = [await render(browser, block.source, theme, "diagram")];
        if (needsLegend(block.source)) parts.push(await render(browser, legend, theme, "legend"));
        await page.setContent("<!doctype html><html><body></body></html>");
        const svg = await page.evaluate(compose, parts, background, INHERITED, OWN, hasEdgeLabels(block.source));
        fs.writeFileSync(path.join(outDir, `${name}-${variant}.svg`), `<?xml version="1.0" encoding="UTF-8"?>\n${svg}\n`);
      }
      entries.push({ name, title: block.heading });
      console.log(`rendered ${name}`);
    }
  }
} finally {
  await browser.close();
}
fs.writeFileSync(path.join(outDir, "index.html"), indexPage(entries));
