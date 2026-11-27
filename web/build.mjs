// Builds the frontend into ../assets/dist, which the Rust binary embeds.
import * as esbuild from 'esbuild';
import { cpSync, mkdirSync, rmSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';

const out = '../assets/dist';
rmSync(out, { recursive: true, force: true });
mkdirSync(`${out}/vendor/katex/fonts`, { recursive: true });

await esbuild.build({
  entryPoints: ['src/app.js'],
  bundle: true,
  splitting: true,
  format: 'esm',
  minify: true,
  target: 'chrome110',
  outdir: out,
  chunkNames: 'chunk-[hash]',
  legalComments: 'none',
});

// highlight.js themes, switched by color scheme
const hl = (n) => readFileSync(`node_modules/highlight.js/styles/${n}.min.css`, 'utf8');
writeFileSync(
  `${out}/hljs.css`,
  `@media (prefers-color-scheme: light){${hl('github')}}\n@media (prefers-color-scheme: dark){${hl('github-dark')}}\n`,
);

cpSync('src/style.css', `${out}/style.css`);
cpSync('node_modules/mermaid/dist/mermaid.min.js', `${out}/vendor/mermaid.min.js`);
cpSync('node_modules/katex/dist/katex.min.js', `${out}/vendor/katex/katex.min.js`);
cpSync('node_modules/katex/dist/katex.min.css', `${out}/vendor/katex/katex.min.css`);
for (const f of readdirSync('node_modules/katex/dist/fonts')) {
  if (f.endsWith('.woff2')) cpSync(`node_modules/katex/dist/fonts/${f}`, `${out}/vendor/katex/fonts/${f}`);
}
console.log('built', out);
