import assert from "node:assert/strict";
import test from "node:test";
import { markdown } from "./markdown.js";

function el(tag, className = "", text = "") {
  return {
    tag, className, children: text ? [text] : [],
    append(...nodes) { this.children.push(...nodes); },
  };
}

const render = text => markdown(text, {
  el,
  entity: (id, label) => ({ ...el("entity", "", label), id }),
  resource: (id, label, image) => ({ ...el("resource", "", label), id, image }),
});
const content = node => typeof node === "string" ? node : node.children.map(content).join("");
const elements = node => node.children.filter(child => typeof child !== "string");
const tags = node => elements(node).map(child => child.tag);
const blob = "ab".repeat(32) + ".png";

test("groups consecutive blocks and renders inline formatting and table cells", () => {
  const root = render("## Title\r\n**bold** and _italic_\nnext\n\ntext\n- a\n- b\n3. c\n> quote\n> more\n\nA | B\n:---|---:\n1 | `two`");
  assert.equal(root.tag, "div");
  assert.deepEqual(tags(root), ["h2", "p", "p", "ul", "ol", "blockquote", "table"]);
  const [, p, , ul, ol, quote, table] = root.children;
  assert.deepEqual(tags(p), ["strong", "em"]);
  assert.equal(content(p), "bold and italic\nnext");
  assert.deepEqual(tags(ul), ["li", "li"]);
  assert.equal(ol.start, 3);
  assert.equal(content(quote), "quote\nmore");
  assert.deepEqual(tags(table), ["thead", "tbody"]);
  assert.deepEqual(tags(table.children[0].children[0]), ["th", "th"]);
  assert.equal(content(table.children[1]), "1two");
});

test("passes canonical stored IDs and plain labels to the host, never bytes", () => {
  const id = "9223372036854775807";
  const [p] = render(`[<b>x</b>](entity:${id}) ![pic](blob:${blob}) [file](blob:${blob})`).children;
  assert.deepEqual(elements(p).map(n => [n.tag, n.id, content(n), n.image]), [
    ["entity", id, "<b>x</b>", undefined],
    ["resource", blob, "pic", true],
    ["resource", blob, "file", false],
  ]);
});

test("code does not bind links or render markup", () => {
  const source = "[x](entity:1) **text**";
  const root = render(`\`${source}\`\n~~~txt\n${source}\n~~~\n    ${source}`);
  assert.deepEqual(tags(root), ["p", "pre", "pre"]);
  for (const node of root.children) {
    assert.deepEqual(tags(node), ["code"]);
    assert.equal(content(node), source);
  }
  const fenced = render("````md\n```\n[x](entity:1)\n````\nafter");
  assert.deepEqual(tags(fenced), ["pre", "p"]);
  assert.equal(content(fenced.children[0]), "```\n[x](entity:1)");
});

test("only HTTP(S) and mailto become external anchors", () => {
  for (const url of ["https://example.invalid/", "HTTP://example.invalid/", "mailto:user@example.invalid"]) {
    const [a] = render(`[visit](${url})`).children[0].children;
    assert.equal(a.tag, "a");
    assert.equal(a.href, url);
    assert.equal(a.target, "_blank");
    assert.equal(a.rel, "noopener noreferrer");
  }
});

test("raw HTML, unsupported syntax, images and invalid targets remain text", () => {
  const source = [
    "<img src='https://example.invalid/'> [unresolved][ref] ![x](https://example.invalid/x)",
    "![x](entity:1) [x](javascript:alert(1)) [x](data:text/html,x) [x](//example.invalid)",
    "[x](javascript:void%200) [x](https://example.invalid:bad) [x](https:///path) [x](#route)",
    "[x](entity:0) [x](entity:01) [x](entity:9223372036854775808) [x](file:1)",
    `[x](blob:abc.png) [x](blob:${blob}.txt) [x](blob:${blob.toUpperCase()})`,
    "[".repeat(50000),
  ].join("\n");
  const [p] = render(source).children;
  assert.deepEqual(tags(p), []);
  assert.equal(content(p), source);
});
