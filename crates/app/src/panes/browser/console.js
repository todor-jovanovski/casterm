// Tells Casterm what a page writes to its console, and what goes wrong in it. It is in a page once an agent uses it.
(() => {
  const teller = webkit.messageHandlers.casterm;
  if (!teller || teller === console.casterm) return;
  Object.defineProperty(console, "casterm", { value: teller });
  const show = (value) => {
    if (typeof value === "string") return value;
    if (value instanceof Error) return `${value}\n${value.stack ?? ""}`.trim();
    if (value instanceof Node) return value.outerHTML?.slice(0, 200) ?? value.nodeName;
    try {
      return JSON.stringify(value) ?? String(value);
    } catch {
      return String(value);
    }
  };
  const tell = (level, said) => teller.postMessage(`${level}: ${said.map(show).join(" ").slice(0, 1000)}`);
  for (const level of ["debug", "log", "info", "warn", "error"]) {
    const own = console[level];
    console[level] = function (...said) {
      tell(level, said);
      return own.apply(this, said);
    };
  }
  addEventListener("error", (event) => {
    if (event.message) tell("error", [`${event.message} (${event.filename}:${event.lineno})`]);
  });
  addEventListener("unhandledrejection", (event) => tell("error", ["not handled:", event.reason]));
})();
