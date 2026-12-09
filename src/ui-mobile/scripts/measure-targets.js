// Browser-side layout checks for a mobile screen, with no dependencies. Paste
// the function into a devtools console, or pass it to a driver's `evaluate`
// (`page.evaluate(measureTargets)`). It returns a list of problems, empty when
// the screen is fine:
//   - the page or an element overflows the viewport sideways
//   - an element's content is wider than its box (clipped)
//   - a button, tab, radio, input or link is under 44pt in either direction
//   - a button has no accessible name
export default function measureTargets() {
  const out = [];
  const vw = window.innerWidth;
  const text = (el) => (el.getAttribute("aria-label") || el.textContent || "").trim().slice(0, 30);
  if (document.documentElement.scrollWidth > vw) out.push(`page scrollWidth ${document.documentElement.scrollWidth} > ${vw}`);
  for (const el of document.querySelectorAll("body *")) {
    const r = el.getBoundingClientRect();
    if (r.width <= 1 || r.height <= 1) continue;
    const style = getComputedStyle(el);
    if (r.right > vw + 1 || r.left < -1) out.push(`overflow x: <${el.tagName.toLowerCase()}> "${text(el)}" ${Math.round(r.left)}..${Math.round(r.right)}`);
    const scrolls = style.overflowX === "auto" || style.overflowX === "scroll";
    if (el.scrollWidth > el.clientWidth + 1 && !scrolls && el.clientWidth > 0 && el.tagName !== "HTML" && el.tagName !== "BODY") {
      out.push(`clipped: <${el.tagName.toLowerCase()}> "${text(el)}" ${el.scrollWidth}>${el.clientWidth}`);
    }
  }
  for (const el of document.querySelectorAll("button, [role=tab], [role=radio], input, a[href]")) {
    const r = el.getBoundingClientRect();
    // Hidden controls (the visually hidden sheet close, a scrim) are not touch targets.
    if (r.width <= 1 || el.getAttribute("aria-hidden") === "true") continue;
    if (r.height < 43.5 || (el.tagName === "BUTTON" && r.width < 43.5)) {
      out.push(`small target ${Math.round(r.width)}x${Math.round(r.height)}: <${el.tagName.toLowerCase()}> "${text(el)}"`);
    }
    if (el.tagName === "BUTTON" && !text(el)) out.push("unlabelled button");
  }
  return [...new Set(out)];
}
