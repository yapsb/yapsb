// Display subset only. Source text goes through append(string) or el's text argument.
// Unbounded runs exclude their own opening delimiter, even on failed matches.
const tokens = /\\[\\`*_!\[\]]|`([^`]+)`|(!?)\[([^\[\]]*)\]\(([^()\s]*)\)|\*\*[^*]+\*\*|\*[^*]+\*|\b__[^_]+__\b|\b_[^_]+_\b/g;
const indent = /^(?:    |\t)/;

function cells(line) {
  const parts = line.trim().split("|");
  if (!parts[0]) parts.shift();
  if (!parts.at(-1)) parts.pop();
  return parts.map(part => part.trim());
}

export function markdown(text, { el, entity, resource }) {
  const root = el("div", "yapsb-markdown");

  function link(raw, image, label, url) {
    if (/^blob:[a-f0-9]{64}\.[a-z0-9_-]{1,190}$/.test(url)) {
      return resource(url.slice(5), label, image);
    }
    if (image) return raw;
    if (/^entity:[1-9][0-9]{0,18}$/.test(url)) {
      const id = url.slice(7);
      if (BigInt(id) <= 9223372036854775807n) return entity(id, label);
    }
    const external = /^(?:https?:\/\/[^/?#]|mailto:.)/i.test(url);
    if (!external || /[\x00-\x1f\x7f\\]/.test(url) || !URL.canParse(url)) return raw;
    const a = el("a", "", label || url);
    a.href = url;
    a.target = "_blank";
    a.rel = "noopener noreferrer";
    return a;
  }

  function inline(parent, line) {
    let offset = 0;
    for (const match of line.matchAll(tokens)) {
      const [raw, code, bang, label, url] = match;
      if (match.index > offset) parent.append(line.slice(offset, match.index));
      if (code !== undefined) parent.append(el("code", "", code));
      else if (url !== undefined) parent.append(link(raw, !!bang, label, url));
      else if (raw[0] === "\\") parent.append(raw[1]);
      else {
        // Nesting is bounded: the interior contains none of this delimiter.
        const n = raw[0] === raw[1] ? 2 : 1;
        parent.append(inline(el(n === 2 ? "strong" : "em"), raw.slice(n, -n)));
      }
      offset = match.index + raw.length;
    }
    if (offset < line.length) parent.append(line.slice(offset));
    return parent;
  }

  const lines = text.split(/\r\n?|\n/);
  let i = 0;

  function tryTable(header) {
    if (!header.includes("|") || !lines[i]?.includes("|")) return false;
    const rules = cells(lines[i]);
    if (!rules.length || !rules.every(rule => /^:?-+:?$/.test(rule))) return false;
    const titles = cells(header);
    if (titles.length !== rules.length) return false;
    i++;
    const table = el("table"), head = el("thead"), body = el("tbody");
    function row(values, tag) {
      const tr = el("tr");
      for (const value of values) tr.append(inline(el(tag), value));
      return tr;
    }
    head.append(row(titles, "th"));
    while (lines[i]?.includes("|")) {
      const values = cells(lines[i]);
      if (values.length !== titles.length) break;
      body.append(row(values, "td"));
      i++;
    }
    table.append(head, body);
    root.append(table);
    return true;
  }

  let group, block;
  while (i < lines.length) {
    const line = lines[i++];
    const fence = /^ {0,3}(`{3,}|~{3,})/.exec(line)?.[1];
    const heading = /^ {0,3}(#{1,6})[ \t]+(.*)$/.exec(line);
    if (fence || indent.test(line)) {
      const code = [];
      if (fence) {
        while (i < lines.length) {
          const next = lines[i++];
          if (/^ {0,3}(`+|~+)[ \t]*$/.exec(next)?.[1].startsWith(fence)) break;
          code.push(next);
        }
      } else {
        i--;
        while (i < lines.length && indent.test(lines[i])) code.push(lines[i++].replace(indent, ""));
      }
      const pre = el("pre");
      pre.append(el("code", "", code.join("\n")));
      root.append(pre);
    } else if (heading) {
      root.append(inline(el(`h${heading[1].length}`), heading[2]));
    } else if (line.trim() && !tryTable(line)) {
      const list = /^ {0,3}(?:[-+*]|(\d{1,9})[.)])[ \t]+/.exec(line);
      const quote = /^ {0,3}>[ \t]?/.exec(line);
      const tag = list ? (list[1] ? "ol" : "ul") : quote ? "blockquote" : "p";
      if (group !== tag) {
        group = tag;
        block = el(tag);
        if (tag === "ol") block.start = Number(list[1]);
        root.append(block);
      } else if (!list) block.append("\n");
      if (list) block.append(inline(el("li"), line.slice(list[0].length)));
      else inline(block, quote ? line.slice(quote[0].length) : line);
      continue;
    }
    group = null;
  }
  return root;
}
