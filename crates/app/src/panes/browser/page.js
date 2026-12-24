// What agents see of a page, and how they find what is on it. It runs in a world of its own, which shares the page's
// elements with the page's scripts and nothing else, and it stays as long as the document, and with it the references.
globalThis.casterm ??= (() => {
  const SKIPPED = new Set(["SCRIPT", "STYLE", "NOSCRIPT", "TEMPLATE", "HEAD", "META", "LINK", "TITLE"]);
  const TAGS = {
    BUTTON: "button", SUMMARY: "button", TEXTAREA: "textbox", OPTION: "option", NAV: "navigation", MAIN: "main",
    ASIDE: "complementary", FORM: "form", UL: "list", OL: "list", MENU: "list", LI: "listitem", TABLE: "table",
    TR: "row", TD: "cell", TH: "columnheader", IMG: "img", DIALOG: "dialog", P: "paragraph", ARTICLE: "article",
    FIELDSET: "group", PROGRESS: "progressbar", METER: "meter", IFRAME: "iframe", VIDEO: "video", AUDIO: "audio",
    CANVAS: "canvas", HR: "separator", H1: "heading", H2: "heading", H3: "heading", H4: "heading", H5: "heading",
    H6: "heading",
  };
  const INPUTS = {
    checkbox: "checkbox", radio: "radio", range: "slider", number: "spinbutton", search: "searchbox", file: "file field",
    button: "button", submit: "button", reset: "button", image: "button",
  };
  /** What is used rather than read, and so gets a reference. */
  const USED = new Set(["button", "link", "textbox", "searchbox", "combobox", "listbox", "option", "checkbox", "radio",
    "switch", "slider", "spinbutton", "tab", "menuitem", "menuitemcheckbox", "menuitemradio", "treeitem", "file field"]);
  /** What is looked at by itself. */
  const PARTS = new Set(["dialog", "alertdialog", "form", "table", "grid", "iframe", "img", "canvas", "video", "main", "menu"]);
  /** What is called by the words in it. */
  const NAMED_BY_WORDS = new Set(["button", "link", "heading", "option", "tab", "menuitem", "menuitemcheckbox",
    "menuitemradio", "treeitem", "switch", "checkbox", "radio"]);
  /** Fields whose value is chosen rather than typed. */
  const CHOSEN = new Set(["date", "time", "datetime-local", "month", "week", "color", "range"]);
  const MOST_OPTIONS = 20;
  const MOST_ELEMENTS = 20000;
  /** How long an element may take until it can be used. */
  const READY_WITHIN = 5000;

  const elements = new Map();
  const numbers = new WeakMap();
  let last = 0;
  let changedAt = performance.now();
  new MutationObserver(() => (changedAt = performance.now()))
    .observe(document, { subtree: true, childList: true, attributes: true, characterData: true });

  const pause = (time) => new Promise((done) => setTimeout(done, time));
  const words = (text) => text.replace(/\s+/g, " ").trim();
  const cut = (text, most) => (text.length > most ? `${text.slice(0, most)}…` : text);
  /** The document in a frame, unless it is another site's. */
  const inside = (frame) => {
    try {
      return frame.contentDocument?.body ? frame.contentDocument : null;
    } catch {
      return null;
    }
  };
  const styleOf = (element) => element.ownerDocument.defaultView?.getComputedStyle(element);
  const parentOf = (element) => element.assignedSlot ?? element.parentElement ?? element.getRootNode().host ?? null;
  const within = (element, holder) => {
    for (let at = element; at; at = parentOf(at)) if (at === holder) return true;
    return false;
  };
  const childrenOf = (element) => {
    if (element.shadowRoot) return element.shadowRoot.childNodes;
    const given = element.tagName === "SLOT" ? element.assignedNodes() : [];
    return given.length ? given : element.childNodes;
  };

  const roleOf = (element) => {
    const given = element.getAttribute("role")?.trim().split(/\s+/)[0];
    if (given && given !== "presentation" && given !== "none") return given;
    switch (element.tagName) {
      case "A": return element.hasAttribute("href") ? "link" : "";
      case "INPUT": return element.type === "hidden" ? "" : element.list ? "combobox" : INPUTS[element.type] ?? "textbox";
      case "SELECT": return element.multiple || element.size > 1 ? "listbox" : "combobox";
      case "SECTION": return element.hasAttribute("aria-label") || element.hasAttribute("aria-labelledby") ? "region" : "";
      default: return TAGS[element.tagName] ?? (element.isContentEditable && !element.parentElement?.isContentEditable ? "textbox" : "");
    }
  };

  /** The words in an element as one reads them, with those that stand for pictures and without those of its fields. */
  const wordsIn = (node, most = 200) => {
    let found = "";
    const read = (node) => {
      if (found.length > most) return;
      if (node.nodeType === 3) return void (found += node.data);
      if (node.nodeType !== 1 || SKIPPED.has(node.tagName) || node.getAttribute("aria-hidden") === "true") return;
      if (["SELECT", "TEXTAREA", "INPUT"].includes(node.tagName)) return;
      const style = styleOf(node);
      if (!style || style.display === "none" || style.visibility === "hidden") return;
      const label = node.getAttribute("aria-label") ?? node.alt ?? (node.tagName === "svg" && node.querySelector("title")?.textContent);
      if (label) return void (found += ` ${label} `);
      if (style.display !== "inline") found += " ";
      childrenOf(node).forEach(read);
      if (style.display !== "inline") found += " ";
    };
    childrenOf(node).forEach(read);
    return cut(words(found), most);
  };

  const nameOf = (element, role) => {
    const root = element.getRootNode();
    const by = element.getAttribute("aria-labelledby")?.split(/\s+/).map((id) => root.getElementById?.(id)).filter(Boolean);
    if (by?.length) return words(by.map((it) => wordsIn(it)).join(" "));
    const label = element.getAttribute("aria-label")?.trim();
    if (label) return label;
    if (element.labels?.length) {
      const said = words([...element.labels].map((it) => wordsIn(it)).join(" "));
      if (said) return said;
    }
    if (element.alt) return element.alt;
    if (element.tagName === "INPUT" && role === "button") return element.value || element.type;
    const own = { FIELDSET: "legend", TABLE: "caption" }[element.tagName];
    const said = own ? element.querySelector(own) : NAMED_BY_WORDS.has(role) ? element : null;
    return (said && wordsIn(said)) || words(element.title || element.placeholder || element.getAttribute("name") || "");
  };

  const refer = (element) => {
    let number = numbers.get(element);
    if (!number) {
      number = ++last;
      numbers.set(element, number);
    }
    elements.set(number, { element: new WeakRef(element), role: roleOf(element), name: nameOf(element, roleOf(element)) });
    return `e${number}`;
  };

  const statesOf = (element, role) => {
    const says = (name) => element.getAttribute(`aria-${name}`);
    const states = [];
    if (role === "heading") states.push(`level=${says("level") ?? element.tagName[1]}`);
    if (element.checked || says("checked") === "true") states.push("checked");
    if (says("checked") === "mixed" || element.indeterminate) states.push("mixed");
    if (element.disabled || says("disabled") === "true") states.push("disabled");
    if (says("expanded")) states.push(says("expanded") === "true" ? "expanded" : "collapsed");
    if (element.tagName === "SUMMARY") states.push(element.parentElement?.open ? "expanded" : "collapsed");
    if (says("selected") === "true" || says("current") && says("current") !== "false") states.push("selected");
    if (says("pressed") === "true") states.push("pressed");
    if (says("invalid") === "true") states.push("invalid");
    if (element.readOnly) states.push("readonly");
    if (element.getRootNode().activeElement === element) states.push("focused");
    return states;
  };

  /** What a field holds. A password is only said to be there. */
  const valueOf = (element, role) => {
    if (element.type === "password") return element.value ? "(filled in)" : "";
    if (element.tagName === "SELECT") {
      const options = [...element.options].map((it) => words(it.label));
      const more = options.length - MOST_OPTIONS;
      const listed = options.slice(0, MOST_OPTIONS).join(", ") + (more > 0 ? ` and ${more} more` : "");
      return `${[...element.selectedOptions].map((it) => words(it.label)).join(", ") || "nothing"} (of ${listed})`;
    }
    if (element.type === "file") return [...(element.files ?? [])].map((it) => it.name).join(", ");
    if (["textbox", "searchbox", "combobox", "spinbutton", "slider"].includes(role)) {
      return cut(words(element.value ?? element.getAttribute("aria-valuenow") ?? (element.isContentEditable ? element.innerText : "")), 500);
    }
    return "";
  };

  const isClickable = (element, style) => {
    if (element.hasAttribute("onclick") || (element.hasAttribute("tabindex") && element.tabIndex >= 0)) return true;
    const holder = parentOf(element);
    return style.cursor === "pointer" && !(holder && styleOf(holder)?.cursor === "pointer");
  };

  /** The page, or a part of it, as lines: `- role "name" [state] [ref=e5]: text`, each under what holds it. */
  const look = (reference) => {
    const lines = [];
    let seen = 0;
    /** Words that stand beside each other until something else comes. */
    let said = "";
    const say = (depth) => {
      const text = words(said);
      if (text) lines.push(`${"  ".repeat(depth)}- text: ${cut(text, 1000)}`);
      said = "";
    };
    const readAll = (element, depth, tells) => {
      for (const child of childrenOf(element)) {
        if (child.nodeType === 3) said += tells ? child.data : "";
        else if (child.nodeType === 1) read(child, depth, tells);
      }
    };
    /** Reads an element, without its text where that is told as something's name. */
    const read = (element, depth, tells) => {
      if (++seen > MOST_ELEMENTS || SKIPPED.has(element.tagName) || element.getAttribute("aria-hidden") === "true") return;
      const style = styleOf(element);
      if (!style || style.display === "none") return;
      const shown = style.visibility === "visible";
      const [role, isInline] = [shown ? roleOf(element) : "", style.display.startsWith("inline")];
      const isUsed = USED.has(role) || (shown && !role && isClickable(element, style));
      if (!role && !isUsed) {
        if (!isInline) say(depth);
        readAll(element, depth, tells && shown && !element.control);
        if (!isInline) say(depth);
        return;
      }
      say(depth);
      const name = nameOf(element, role || "button");
      const states = statesOf(element, role).map((it) => ` [${it}]`).join("");
      const mark = isUsed || PARTS.has(role) ? ` [ref=${refer(element)}]` : "";
      const called = NAMED_BY_WORDS.has(role) || isUsed || PARTS.has(role) || role === "group" || role === "region";
      const line = `${"  ".repeat(depth)}- ${role || "clickable"}${called && name ? ` ${JSON.stringify(cut(name, 200))}` : ""}${states}${mark}`;
      const at = lines.push(line) - 1;
      const value = valueOf(element, role);
      if (role === "link") lines[at] += ` -> ${cut(element.getAttribute("href") ?? "", 80)}`;
      if (value) lines[at] += `: ${value}`;
      if (["SELECT", "TEXTAREA", "INPUT", "VIDEO", "AUDIO", "CANVAS", "IMG"].includes(element.tagName) || role === "textbox") return;
      if (role === "iframe") {
        const frame = inside(element);
        if (frame) readAll(frame.body, depth + 1, true);
        else lines[at] += ": another site's, which cannot be read";
      } else {
        readAll(element, depth + 1, tells);
      }
      say(depth + 1);
      // One text in it is said on its own line, and not again where it is the name.
      if (lines.length === at + 2 && lines[at + 1].trimStart().startsWith("- text: ")) {
        const text = lines.pop().trimStart().slice("- text: ".length);
        if (!called || text !== name) lines[at] += `: ${text}`;
      }
      if (lines.length === at + 1 && lines[at].trimStart() === `- ${role}`) lines.pop();
    };
    if (reference) read(find(reference), 0, true);
    else if (document.body) readAll(document.body, 0, true);
    say(0);
    return { url: location.href, title: document.title, page: lines.join("\n") };
  };

  /** The element of a reference, or the only one that is like it, where the page has made it anew. */
  const find = (reference) => {
    const known = elements.get(Number(String(reference).replace(/^\[?(?:ref=)?e|\]$/g, "")));
    if (!known) throw new Error(`the page has no ${reference}; look at it again`);
    const element = known.element.deref();
    if (element?.isConnected) return element;
    look();
    const alike = [...elements.values()].filter((it) => it.role === known.role && it.name === known.name && it.element.deref()?.isConnected);
    if (known.name && alike.length === 1) return alike[0].element.deref();
    throw new Error(`${reference}, ${known.role || "clickable"} "${known.name}", is no longer there; look at the page again`);
  };

  /** Where an element is in the view of the page, whatever frames it is in. */
  const boxOf = (element) => {
    const box = [...element.getClientRects()].find((it) => it.width > 0 && it.height > 0) ?? element.getBoundingClientRect();
    let [x, y] = [box.x, box.y];
    for (let frame = element.ownerDocument.defaultView?.frameElement; frame; frame = frame.ownerDocument.defaultView?.frameElement) {
      const outer = frame.getBoundingClientRect();
      x += outer.x + frame.clientLeft;
      y += outer.y + frame.clientTop;
    }
    return { x, y, width: box.width, height: box.height };
  };

  /** What a click at a place in the view would meet. */
  const hit = (x, y) => {
    let [root, found] = [document, null];
    for (;;) {
      const met = root.elementFromPoint(x, y);
      if (!met || met === found) return found;
      found = met;
      const frame = met.tagName === "IFRAME" && inside(met);
      if (frame) {
        const outer = met.getBoundingClientRect();
        x -= outer.x + met.clientLeft;
        y -= outer.y + met.clientTop;
        root = frame;
      } else if (met.shadowRoot) {
        root = met.shadowRoot;
      } else {
        return found;
      }
    }
  };

  const describe = (element) => {
    for (let at = element; at; at = parentOf(at)) {
      const role = roleOf(at);
      if (role && role !== "paragraph" || !parentOf(at)) return `${role || at.tagName.toLowerCase()} "${cut(nameOf(at, role) || wordsIn(at), 60)}" [ref=${refer(at)}]`;
    }
    return "something";
  };

  /** What is to be clicked, where it was then, and whether it was. */
  let aimed = null;
  const aim = (element, box) => {
    const mine = (aimed = { element, box, met: false });
    const see = (event) => (mine.met ||= within(event.composedPath()[0], element));
    element.ownerDocument.addEventListener("click", see, { capture: true, once: true });
  };
  /** Whether a click went elsewhere since the page moved under it. */
  const missed = () => {
    if (!aimed || aimed.met || !aimed.element.isConnected) return false;
    const now = boxOf(aimed.element);
    return now.width > 0 && (now.x !== aimed.box.x || now.y !== aimed.box.y);
  };

  /** Waits until an element is in view, at rest, enabled and under nothing else, and says where it is. */
  const ready = async (reference, { covered = false } = {}) => {
    let element = find(reference);
    // A field that is drawn by something else, as many checkboxes are, is used by its label.
    const stand = () => {
      const { width, height } = boxOf(element);
      return width > 1 && height > 1 && styleOf(element)?.opacity !== "0" ? element : element.labels?.[0] ?? element;
    };
    const until = performance.now() + READY_WITHIN;
    for (let before = null, why = ""; ; ) {
      element = find(reference);
      const target = stand();
      // What lies under the page's header, which stays at the top, is out from under it in the middle.
      if (why.startsWith("is covered")) target.scrollIntoView({ block: "center", inline: "nearest", behavior: "instant" });
      else target.scrollIntoViewIfNeeded(true);
      const box = boxOf(target);
      const [x, y] = [box.x + box.width / 2, box.y + box.height / 2];
      const over = hit(x, y);
      if (!box.width || !box.height || styleOf(target)?.visibility === "hidden") why = "cannot be seen";
      else if (element.disabled || element.getAttribute("aria-disabled") === "true") why = "is disabled";
      else if (!before || before.x !== box.x || before.y !== box.y) why = "does not rest";
      else if (!covered && !(over && within(over, target))) why = `is covered by ${over ? describe(over) : "nothing one could click"}`;
      else {
        aim(target, box);
        return { ...box, at: [x, y], tag: element.tagName, type: element.type ?? "", isChosen: element.tagName === "INPUT" && CHOSEN.has(element.type) && element.type !== "range", draggable: !!element.closest("[draggable=true]") };
      }
      if (performance.now() > until) throw new Error(`${reference} ${why}`);
      before = box;
      await pause(why === "does not rest" ? 40 : 100);
    }
  };

  const tell = (element, ...events) => events.forEach((name) => element.dispatchEvent(new Event(name, { bubbles: true })));
  const setValue = (element, value) => {
    // Past the setter frameworks put on the element, so that they notice the change.
    const own = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(element), "value");
    own?.set ? own.set.call(element, value) : (element.value = value);
    tell(element, "input", "change");
  };

  const fill = async (reference, text) => {
    const box = await ready(reference, { covered: true });
    const element = find(reference);
    const page = element.ownerDocument;
    if (element.tagName === "SELECT") throw new Error(`${reference} is a list; use select`);
    if (element.type === "file") throw new Error(`${reference} takes files; use upload`);
    if (element.readOnly) throw new Error(`${reference} cannot be changed`);
    element.focus();
    if (CHOSEN.has(element.type)) {
      setValue(element, text);
    } else if (element.tagName === "TEXTAREA" || (element.tagName === "INPUT" && !["checkbox", "radio", "button", "submit"].includes(element.type))) {
      element.select();
      page.execCommand(text ? "insertText" : "delete", false, text);
      // A field may have its own form of what is typed, but it is never left empty.
      if (text && !element.value) setValue(element, text);
    } else if (element.isContentEditable) {
      page.getSelection().selectAllChildren(element);
      page.execCommand(text ? "insertText" : "delete", false, text);
    } else {
      throw new Error(`${reference} takes no text`);
    }
    return box;
  };

  const choose = async (reference, wanted) => {
    const box = await ready(reference, { covered: true });
    const element = find(reference);
    if (element.tagName !== "SELECT") throw new Error(`${reference} is no list of the browser's own; click it, and then what you want in it`);
    const options = [...element.options];
    const chosen = wanted.map((want) => {
      const same = (it) => words(it.label).toLowerCase() === want.toLowerCase();
      const option = options.find((it) => it.value === want) ?? options.find(same);
      if (!option) throw new Error(`there is no "${want}"; there are ${options.map((it) => words(it.label)).join(", ")}`);
      return option;
    });
    element.focus();
    options.forEach((it) => (it.selected = chosen.includes(it)));
    tell(element, "input", "change");
    return box;
  };

  const isChecked = (reference) => {
    const element = find(reference);
    return element.checked ?? element.getAttribute("aria-checked") === "true";
  };

  /** Moves the pointer or presses its right button by script, where the system would open something or takes no moves. */
  const point = async (reference, names) => {
    const box = await ready(reference);
    const [clientX, clientY] = box.at;
    const over = hit(clientX, clientY);
    const button = names.includes("contextmenu") ? 2 : 0;
    for (const name of names) {
      const how = { bubbles: !name.endsWith("enter"), cancelable: true, composed: true, clientX, clientY, button };
      over.dispatchEvent(new (name.startsWith("pointer") ? PointerEvent : MouseEvent)(name, how));
    }
    return box;
  };

  const drop = async (from, to) => {
    const [source, target] = [find(from), find(to)];
    await ready(from, { covered: true });
    const dataTransfer = new DataTransfer();
    const fire = (element, name) => {
      const box = boxOf(element);
      const [clientX, clientY] = [box.x + box.width / 2, box.y + box.height / 2];
      element.dispatchEvent(new DragEvent(name, { bubbles: true, cancelable: true, composed: true, dataTransfer, clientX, clientY }));
    };
    fire(source, "dragstart");
    await pause(50);
    ["dragenter", "dragover", "drop"].forEach((name) => fire(target, name));
    fire(source, "dragend");
    return boxOf(target);
  };

  const scroll = async (to) => {
    if (/^\[?(ref=)?e\d+\]?$/.test(to)) {
      find(to).scrollIntoView({ block: "center", behavior: "instant" });
      return;
    }
    // What scrolls is often not the page but the largest part of it.
    const scrolls = (it) => it.scrollHeight > it.clientHeight + 1 && ["auto", "scroll"].includes(styleOf(it)?.overflowY);
    const page = document.scrollingElement ?? document.body;
    const parts = page.scrollHeight > innerHeight + 1 ? [] : [...document.querySelectorAll("body *")].filter(scrolls);
    const part = parts.sort((a, b) => b.clientWidth * b.clientHeight - a.clientWidth * a.clientHeight)[0] ?? page;
    const height = Math.min(part.clientHeight, innerHeight);
    const top = { up: part.scrollTop - height * 0.9, down: part.scrollTop + height * 0.9, top: 0, bottom: part.scrollHeight }[to];
    if (top === undefined) throw new Error(`scroll to an element such as e5, or up, down, top or bottom, and not "${to}"`);
    part.scrollTo({ top, behavior: "instant" });
  };

  return {
    look, find, ready, missed, fill, choose, isChecked, point, drop, scroll,
    says: (text) => (document.body?.innerText ?? "").toLowerCase().includes(text.toLowerCase()),
    box: (reference) => {
      find(reference).scrollIntoView({ block: "center", behavior: "instant" });
      return boxOf(find(reference));
    },
    /** Whether a list of the browser's own has the focus, in whatever frame. */
    isOnList: () => {
      let at = document.activeElement;
      for (let next = at; next; next = next.shadowRoot?.activeElement ?? (next.tagName === "IFRAME" ? inside(next)?.activeElement : null)) at = next;
      return at?.tagName === "SELECT";
    },
    /** Where to let go of what is dragged, which is in view already. */
    middle: (reference) => {
      const box = boxOf(find(reference));
      const [x, y] = [box.x + box.width / 2, box.y + box.height / 2];
      if (x < 0 || y < 0 || x > innerWidth || y > innerHeight) {
        throw new Error(`${reference} is not in view with what is dragged; \`resize\` gives the page a view with room for both`);
      }
      return [x, y];
    },
    /** For how long nothing has changed. */
    rests: () => performance.now() - changedAt,
  };
})();
