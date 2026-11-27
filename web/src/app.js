// fast-md frontend. Preview is server-rendered (Rust/pulldown-cmark) and inlined
// into the first page load. The editor, highlight.js, KaTeX and Mermaid are all
// loaded lazily, only when actually needed, to keep startup fast.

const init = JSON.parse(document.getElementById('init').textContent);
const $ = (s) => document.querySelector(s);
const preview = $('#preview');
const previewPane = $('#preview-pane');
const editorPane = $('#editor-pane');

let text = init.md;
let savedText = init.md;
let pendingSave = null;
let mode = 'preview';
let editor = null; // lazily-created CodeMirror instance
let editorLoading = null;
let renderQueued = false;

// Every message carries the document generation so Rust can drop stale ones.
const send = (msg) => window.ipc.postMessage(JSON.stringify({ ...msg, g: init.g }));

// ---------- preview enhancement ----------

function slugify(s, used) {
  let base = s.toLowerCase().trim().replace(/[^\p{L}\p{N}\s-]/gu, '').replace(/\s+/g, '-');
  let slug = base, i = 1;
  while (used.has(slug)) slug = `${base}-${i++}`;
  used.add(slug);
  return slug;
}

let hljsPromise = null;
let katexPromise = null;
let mermaidPromise = null;

function loadScript(src) {
  return new Promise((res, rej) => {
    const s = document.createElement('script');
    s.src = src; s.onload = res; s.onerror = rej;
    document.head.appendChild(s);
  });
}
function loadCss(href) {
  const l = document.createElement('link');
  l.rel = 'stylesheet'; l.href = href;
  document.head.appendChild(l);
}

async function enhance() {
  const used = new Set();
  preview.querySelectorAll('h1,h2,h3,h4,h5,h6').forEach((h) => {
    if (!h.id) h.id = slugify(h.textContent, used);
  });

  const code = preview.querySelectorAll('pre > code[class*="language-"]');
  const mermaidBlocks = [];
  const toHighlight = [];
  code.forEach((c) => {
    if (c.classList.contains('language-mermaid')) mermaidBlocks.push(c);
    else toHighlight.push(c);
  });

  if (toHighlight.length) {
    hljsPromise ||= import('./hl.js').then((m) => m.default);
    const hljs = await hljsPromise;
    toHighlight.forEach((c) => {
      const lang = [...c.classList].find((k) => k.startsWith('language-'))?.slice(9);
      if (lang && hljs.getLanguage(lang)) {
        c.innerHTML = hljs.highlight(c.textContent, { language: lang, ignoreIllegals: true }).value;
        c.classList.add('hljs');
      }
    });
  }

  const math = preview.querySelectorAll('.math');
  if (math.length) {
    if (!katexPromise) {
      loadCss('/_/vendor/katex/katex.min.css');
      katexPromise = loadScript('/_/vendor/katex/katex.min.js');
    }
    await katexPromise;
    math.forEach((el) => {
      try {
        window.katex.render(el.textContent, el, {
          displayMode: el.classList.contains('math-display'),
          throwOnError: false,
        });
      } catch {}
    });
  }

  if (mermaidBlocks.length) {
    if (!mermaidPromise) {
      mermaidPromise = loadScript('/_/vendor/mermaid.min.js').then(() => {
        window.mermaid.initialize({
          startOnLoad: false,
          securityLevel: 'strict',
          theme: matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'default',
        });
      });
    }
    await mermaidPromise;
    const nodes = mermaidBlocks.map((c) => {
      const div = document.createElement('div');
      div.className = 'mermaid';
      div.textContent = c.textContent;
      c.parentElement.replaceWith(div);
      return div;
    });
    try { await window.mermaid.run({ nodes }); } catch {}
  }
}

// Called from Rust with freshly rendered HTML.
let renderSeq = 0;
window.fm = {
  rendered(html) {
    const seq = ++renderSeq;
    const top = previewPane.scrollTop;
    preview.innerHTML = html;
    previewPane.scrollTop = top;
    enhance().then(() => { if (seq === renderSeq) syncScroll(); });
  },
  saved() {
    // pendingSave is null when Rust saved on its own (the "Save changes?" prompt);
    // it saved the latest text we sent, and the user can't type during that modal.
    savedText = pendingSave ?? text;
    pendingSave = null;
    // Rust marks the doc clean on save; always resend our real state in case
    // the user typed while the save was in flight.
    lastDirty = text !== savedText;
    send({ t: 'dirty', v: lastDirty });
  },
  saveFailed() { pendingSave = null; },
  setBase(href) {
    document.querySelector('base').href = href;
    preview.innerHTML = preview.innerHTML; // re-resolve relative images
  },
};

// ---------- editing ----------

let lastDirty = false;
function reportDirty() {
  const d = text !== savedText;
  if (d !== lastDirty) { lastDirty = d; send({ t: 'dirty', v: d }); }
}

function onEdit(newText) {
  text = newText;
  if (!renderQueued) {
    renderQueued = true;
    requestAnimationFrame(() => {
      renderQueued = false;
      // Don't render into the hidden preview while in pure edit mode; render on switch instead.
      const render = mode !== 'edit';
      previewStale = !render;
      send({ t: 'update', md: text, render });
      reportDirty();
    });
  }
}
let previewStale = false;

function ensureEditor() {
  if (editor) return Promise.resolve(editor);
  editorLoading ||= import('./editor.js').then(({ createEditor }) => {
    editor = createEditor(editorPane, text, onEdit, onEditorScroll);
    return editor;
  });
  return editorLoading;
}

function save() {
  if (editor) text = editor.state.doc.toString();
  pendingSave = text;
  send({ t: 'save', md: text });
}

// ---------- modes ----------

async function setMode(m) {
  mode = m;
  document.body.dataset.mode = m;
  document.querySelectorAll('#modes button').forEach((b) => {
    b.classList.toggle('active', b.dataset.mode === m);
  });
  if (m !== 'edit' && previewStale) {
    previewStale = false;
    send({ t: 'update', md: text, render: true });
  }
  if (m !== 'preview') {
    const ed = await ensureEditor();
    ed.requestMeasure();
    if (mode === m) ed.focus();
  } else {
    previewPane.focus();
  }
  syncScroll();
}

document.querySelectorAll('#modes button').forEach((b) => {
  b.addEventListener('click', () => setMode(b.dataset.mode));
});

// ---------- scroll sync (split mode, editor -> preview) ----------

function onEditorScroll() {
  if (mode === 'split') syncScroll();
}
function syncScroll() {
  if (mode !== 'split' || !editor) return;
  const s = editor.scrollDOM;
  const max = s.scrollHeight - s.clientHeight;
  const ratio = max > 0 ? s.scrollTop / max : 0;
  previewPane.scrollTop = ratio * (previewPane.scrollHeight - previewPane.clientHeight);
}

// ---------- links ----------

preview.addEventListener('click', (e) => {
  const a = e.target.closest('a');
  if (!a) return;
  const href = a.getAttribute('href');
  if (!href) return;
  e.preventDefault();
  if (href.startsWith('#')) {
    let id = href.slice(1);
    try { id = decodeURIComponent(id); } catch {}
    document.getElementById(id)?.scrollIntoView();
    return;
  }
  send({ t: 'link', href });
});

// ---------- keyboard ----------

window.addEventListener('keydown', (e) => {
  if (!e.ctrlKey || e.altKey) return;
  const k = e.key.toLowerCase();
  let handled = true;
  if (k === 's') save();
  else if (k === 'o') send({ t: 'open' });
  else if (k === '1') setMode('preview');
  else if (k === '2') setMode('edit');
  else if (k === '3') setMode('split');
  else if (k === 'e') setMode(mode === 'preview' ? 'edit' : 'preview');
  else if (k === '\\') setMode(mode === 'split' ? 'preview' : 'split');
  else handled = false;
  if (handled) { e.preventDefault(); e.stopPropagation(); }
}, true);

// ---------- startup ----------

if (!init.hasFile && !init.md) {
  preview.innerHTML =
    '<div class="empty"><h1>fast-md</h1><p>Press <kbd>Ctrl</kbd>+<kbd>O</kbd> to open a file, ' +
    'or <kbd>Ctrl</kbd>+<kbd>E</kbd> to start writing.</p></div>';
} else {
  enhance();
}
setMode('preview');
