// What an agent sees of a page: its text, and its controls with a number each, which it clicks and types by.
(() => {
  const controls = "a[href],button,input,select,textarea,summary,[role=button],[role=link],[role=tab],[role=checkbox],[role=menuitem],[role=option],[contenteditable=true],[onclick]";
  const shown = (element) => {
    const box = element.getBoundingClientRect();
    const style = getComputedStyle(element);
    return box.width > 0 && box.height > 0 && style.visibility !== "hidden" && style.display !== "none";
  };
  const name = (element) =>
    (element.getAttribute("aria-label") || element.innerText || element.value || element.placeholder || element.title || element.alt || element.name || "")
      .replace(/\s+/g, " ").trim().slice(0, 100);
  const found = [...document.querySelectorAll(controls)].filter(shown).slice(0, 300);
  window.__casterm = found;
  const list = found.map((element, index) => {
    const kind = element.getAttribute("role") || element.tagName.toLowerCase() + (element.type && element.tagName === "INPUT" ? ":" + element.type : "");
    const more = element.tagName === "A" ? " -> " + element.getAttribute("href") : element.checked ? " (checked)" : element.disabled ? " (disabled)" : "";
    return `[${index + 1}] ${kind} "${name(element)}"${more}`;
  });
  const text = (document.body?.innerText || "").replace(/\n{3,}/g, "\n\n").slice(0, 20000);
  return { url: location.href, title: document.title, text, controls: list.join("\n") };
})()
