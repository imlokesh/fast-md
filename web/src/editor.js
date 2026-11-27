import { EditorState, Compartment } from '@codemirror/state';
import {
  EditorView, keymap, drawSelection, highlightActiveLine, dropCursor,
  rectangularSelection, crosshairCursor,
} from '@codemirror/view';
import { defaultKeymap, history, historyKeymap, indentWithTab } from '@codemirror/commands';
import { markdown, markdownLanguage } from '@codemirror/lang-markdown';
import { languages } from '@codemirror/language-data';
import { syntaxHighlighting, defaultHighlightStyle, bracketMatching, indentOnInput } from '@codemirror/language';
import { searchKeymap, highlightSelectionMatches } from '@codemirror/search';
import { oneDark } from '@codemirror/theme-one-dark';

const dark = matchMedia('(prefers-color-scheme: dark)');
const themeConf = new Compartment();
const themeFor = (isDark) =>
  isDark ? oneDark : syntaxHighlighting(defaultHighlightStyle, { fallback: true });

const base = EditorView.theme({
  '&': { height: '100%', fontSize: '14px' },
  '.cm-scroller': {
    fontFamily: "'Cascadia Mono', Consolas, 'Courier New', monospace",
    lineHeight: '1.6',
  },
  '.cm-content': { padding: '24px 0', maxWidth: '900px', margin: '0 auto' },
  '.cm-line': { padding: '0 24px' },
  '&.cm-focused': { outline: 'none' },
});

export function createEditor(parent, doc, onChange, onScroll) {
  const view = new EditorView({
    parent,
    state: EditorState.create({
      doc,
      extensions: [
        history(),
        drawSelection(),
        dropCursor(),
        indentOnInput(),
        bracketMatching(),
        rectangularSelection(),
        crosshairCursor(),
        highlightActiveLine(),
        highlightSelectionMatches(),
        EditorView.lineWrapping,
        markdown({ base: markdownLanguage, codeLanguages: languages }),
        themeConf.of(themeFor(dark.matches)),
        base,
        keymap.of([...defaultKeymap, ...historyKeymap, ...searchKeymap, indentWithTab]),
        EditorView.updateListener.of((u) => {
          if (u.docChanged) onChange(u.state.doc.toString());
        }),
      ],
    }),
  });
  view.scrollDOM.addEventListener('scroll', onScroll, { passive: true });
  dark.addEventListener('change', (e) =>
    view.dispatch({ effects: themeConf.reconfigure(themeFor(e.matches)) }));
  return view;
}
