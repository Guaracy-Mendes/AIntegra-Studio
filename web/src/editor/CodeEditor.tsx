// Monaco is bundled locally (no CDN) so the editor works air-gapped. This module is loaded lazily.
import Editor, { loader } from '@monaco-editor/react'
import * as monaco from 'monaco-editor'
import { filterSuggestions, getSuggestions, partialRef } from '../expr/refs'
// @ts-ignore
import editorWorker from 'monaco-editor/editor/editor.worker?worker'
// @ts-ignore: the language contribution ships without typings
import { javascriptDefaults } from 'monaco-editor/language/typescript/monaco.contribution'
// @ts-ignore
import tsWorker from 'monaco-editor/language/typescript/ts.worker?worker'
// @ts-ignore
import jsonWorker from 'monaco-editor/language/json/json.worker?worker'
// @ts-ignore: registers the JSON language service (folding, validation) for the design and sample-body editors
import 'monaco-editor/language/json/monaco.contribution'

;(self as any).MonacoEnvironment = {
  getWorker: (_: string, label: string) => label === 'typescript' || label === 'javascript' ? new tsWorker() : label === 'json' ? new jsonWorker() : new editorWorker(),
}
loader.config({ monaco })

// Script scope documented to the editor so completion knows the names (see aintegra-script).
;(javascriptDefaults as any).addExtraLib(`
declare const body: any; declare const headers: Record<string, any>; declare const props: Record<string, any>;
declare const vars: Record<string, any>; declare const secrets: Record<string, string>; declare const item: any; declare const env: Record<string, string>;
declare const log: { info(m: any): void; warn(m: any): void; error(m: any): void; debug(m: any): void };
`, 'aintegra-scope.d.ts')
;(javascriptDefaults as any).setDiagnosticsOptions({ noSemanticValidation: false, noSyntaxValidation: false })

// `${…}` references (FE-11): the same suggestions as the expression fields, in SQL, text, JSON and script editors.
for (const lang of ['sql', 'plaintext', 'json', 'javascript']) {
  monaco.languages.registerCompletionItemProvider(lang, {
    triggerCharacters: ['{', '.'],
    provideCompletionItems(model, position) {
      const line = model.getValueInRange({ startLineNumber: position.lineNumber, startColumn: 1, endLineNumber: position.lineNumber, endColumn: position.column })
      const p = partialRef(line, line.length)
      if (!p) return { suggestions: [] }
      const range = { startLineNumber: position.lineNumber, endLineNumber: position.lineNumber, startColumn: p.start + 1, endColumn: position.column }
      const closed = model.getValueInRange({ ...range, startColumn: position.column, endColumn: position.column + 1 }) === '}'
      return {
        suggestions: filterSuggestions(p.token, getSuggestions()).map((s, i) => ({
          label: s.ref, kind: monaco.languages.CompletionItemKind.Variable, detail: s.kind + (s.detail ? ` · ${s.detail}` : ''),
          insertText: s.ref + (closed ? '' : '}'), range, sortText: String(i).padStart(3, '0'),
        })),
      }
    },
  })
}

export default function CodeEditor({ value, language, onChange }: { value: string; language: string; onChange: (v: string) => void }) {
  return (
    <Editor height="320px" language={language} value={value} onChange={v => onChange(v ?? '')} theme="vs"
      options={{ minimap: { enabled: false }, fontSize: 13, scrollBeyondLastLine: false, automaticLayout: true, tabSize: 2, wordWrap: 'on' }} />
  )
}
