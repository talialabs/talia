// A component of a checkout, bundled with the packages a checkout of the web app already has, and
// the style sheet its classes ask for. Nothing is installed and neither checkout is written to.
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, readdirSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";

/** `use` gets the web app's `src` as it is at `ref`, in a folder that goes again afterwards. */
export async function sourceAt(repo, ref, use) {
  const work = mkdtempSync(join(tmpdir(), "parts-video-source-"));
  try {
    const archive = execFileSync("git", ["-C", repo, "archive", ref, "apps/web/src"], {
      maxBuffer: 1 << 28,
    });
    execFileSync("tar", ["-x", "-C", work], { input: archive });
    return await use(join(work, "apps", "web", "src"));
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
}

/** A package from the store of the web app's checkout, whoever there depends on it. */
function load(packages, name) {
  const store = join(packages, "node_modules", ".pnpm");
  const prefix = `${name.replace("/", "+")}@`;
  const found = readdirSync(store).filter((one) => one.startsWith(prefix)).sort().at(-1);
  if (!found) throw new Error(`${name} is not in ${store}`);
  return createRequire(join(store, found, "node_modules", name, "package.json"))(name);
}

/**
 * `script` runs `entry` (TSX). `stubs` are modules of the component's that bring the app with them,
 * each with what stands for it. `style` has `source`'s `index.css` for the words of `files`.
 */
export async function bundle({ packages, source, entry, stubs, files }) {
  const modules = join(packages, "apps", "web", "node_modules");
  const work = mkdtempSync(join(tmpdir(), "parts-video-bundle-"));
  try {
    symlinkSync(modules, join(work, "node_modules"));
    const alias = {
      "~/lib/utils":
        'import { cx } from "class-variance-authority";\nimport { twMerge } from "tailwind-merge";\nexport const cn = (...inputs) => twMerge(cx(inputs));\n',
      ...stubs,
    };
    const paths = new Map(
      Object.entries(alias).map(([name, code], at) => {
        const path = join(work, `stub-${at}.tsx`);
        writeFileSync(path, code);
        return [name, path];
      }),
    );
    writeFileSync(join(work, "entry.tsx"), entry);
    const built = await load(packages, "esbuild").build({
      entryPoints: [join(work, "entry.tsx")],
      bundle: true,
      write: false,
      format: "iife",
      jsx: "automatic",
      nodePaths: [modules],
      define: { "process.env.NODE_ENV": '"production"' },
      plugins: [
        {
          name: "stubs",
          setup(build) {
            build.onResolve({ filter: /.*/ }, (asked) =>
              paths.has(asked.path) ? { path: paths.get(asked.path) } : undefined,
            );
            // What the component imports by the app's own short name.
            build.onResolve({ filter: /^~\// }, (asked) =>
              paths.has(asked.path)
                ? undefined
                : build.resolve(`./${asked.path.slice(2)}`, { kind: asked.kind, resolveDir: source }),
            );
          },
        },
      ],
    });
    const { compile } = load(packages, "@tailwindcss/node");
    const sheet = readFileSync(join(source, "index.css"), "utf8");
    // The sheets it imports from beside itself.
    for (const [, name] of sheet.matchAll(/@import "\.\/([^"]+)"/g)) {
      writeFileSync(join(work, name), readFileSync(join(source, name)));
    }
    const compiler = await compile(sheet, { base: work, onDependency() {} });
    const words = files.map((file) => readFileSync(join(source, file), "utf8")).join("\n");
    return {
      script: built.outputFiles[0].text.replaceAll("</script", "<\\/script"),
      // Some classes have quotes inside (`[class*='size-']`): both ways of cutting.
      style: compiler.build([...words.split(/[\s"'`]+/), ...words.split(/[\s"`]+/)]),
    };
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
}
