// Monaco is bundled locally (no CDN) so the editor works air-gapped. This module is loaded lazily.
import Editor, { loader } from '@monaco-editor/react'
import * as monaco from 'monaco-editor'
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

export default function CodeEditor({ value, language, onChange }: { value: string; language: string; onChange: (v: string) => void }) {
  return (
    <Editor height="320px" language={language} value={value} onChange={v => onChange(v ?? '')} theme="vs"
      options={{ minimap: { enabled: false }, fontSize: 13, scrollBeyondLastLine: false, automaticLayout: true, tabSize: 2, wordWrap: 'on' }} />
  )
}
