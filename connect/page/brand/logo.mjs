// Writes apps/web/src/components/TaliaLogo.tsx in the build's copy of upstream, from our own
// logo files, so that the patches need not carry a drawing.
//
//   node logo.mjs <talia repository> <copy of upstream>
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const [repo, upstream] = process.argv.slice(2);

function component(name, file, viewBox, count) {
  const svg = readFileSync(join(repo, "docs/design/logo", file), "utf8");
  const paths = [
    ...svg.matchAll(/<path fill="(#[0-9a-f]{6})"( fill-rule="evenodd")? d="([^"]+)"\s*\/>/g),
  ];
  if (paths.length !== count || svg.split("<path").length !== count + 1) {
    throw new Error(`${file}: expected ${count} plain paths; update logo.mjs`);
  }
  const lines = paths.map(([, fill, evenOdd, d]) => {
    // The ink takes the colour of the text around it, so that it shows in both themes.
    const colour = fill === "#0d0d14" ? "currentColor" : fill;
    return `      <path fill="${colour}"${evenOdd ? ' fillRule="evenodd"' : ""} d="${d}" />`;
  });
  return `export function ${name}(props: SVGProps<SVGSVGElement>) {
  return (
    <svg {...props} viewBox="${viewBox}" xmlns="http://www.w3.org/2000/svg">
${lines.join("\n")}
    </svg>
  );
}
`;
}

writeFileSync(
  join(upstream, "apps/web/src/components/TaliaLogo.tsx"),
  [
    'import type { SVGProps } from "react";\n',
    component("TaliaMark", "mark.svg", "1 3 62 58", 1),
    component("TaliaName", "name.svg", "-17.43 -6 152.98 52.8", 2),
  ].join("\n"),
);
