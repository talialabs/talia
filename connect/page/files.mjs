// What rename.mjs and check.mjs share: the files of a built page and what kind each is.
import { readdirSync } from "node:fs";
import { join, relative } from "node:path";

export function filesOf(root) {
  return readdirSync(root, { recursive: true, withFileTypes: true })
    .filter((entry) => entry.isFile())
    .map((entry) => relative(root, join(entry.parentPath, entry.name)))
    .sort();
}

export function kindOf(file) {
  if (/\.m?js$/.test(file)) return "script";
  if (/\.(html|webmanifest|json|css|svg|txt)$/.test(file) || /(^|\/)(_headers|_redirects|LICENSE[^/.]*)$/.test(file)) {
    return "page";
  }
  return "binary";
}

// Packed data, not words: a long run of printable characters without a space, or of base64.
export const isBlob = (text) =>
  (text.length >= 200 && /^[\x21-\x7e]*$/.test(text)) || /^[A-Za-z0-9+/]{60,}={0,2}$/.test(text);

// A library's program kept as text, which a worker runs: its variables are called anything.
export const isProgram = (text) => text.length > 1000 && /\bfunction\s*[\w$]*\(/.test(text);
