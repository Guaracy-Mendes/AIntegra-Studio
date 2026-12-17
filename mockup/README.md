# AIntegra UI mockup

Static, offline, clickable. Open `index.html` in a browser (no server, no network, no build step).

Useful entry points
- `#/designer/x` diagram editor (double-click a task to open its configuration window) · `#/designer/x/c1/Mapping` (opens task `c1`'s window on a tab; the Request/Response tabs open the schema editor window and the Script tab opens the script editor window: Config, Request, Response, Mapping, Script, Mock, Errors, Last run)
- `#/executions` live list · `#/executions/exe_01HZ4F8K2` failed run (tree, error chain, playback) · click the “running” row for follow-live
- `#/catalog`, `#/variables`, `#/connections`, `#/deployments`, `#/admin` · `Ctrl+K` command palette · moon/sun = theme

## Traceability (screen → PRD requirement)
| Screen / interaction | PRD IDs |
|---|---|
| Canvas, pan/zoom, minimap, drag, connect, undo/redo, containers, badges, validation strip, code view | FE-1…FE-6 |
| Palette with all groups + search + drag/double-click add | FE-2 |
| Task panel tabs; `${` autocomplete, literal/ref/script toggle, resolved preview, coalesce `a \| b` | FE-10…FE-12 |
| Schema source (Manual / JSON Schema / Upload / Catalog) per task, no catalog needed | FE-13 |
| Request → properties → response mapper | FE-14 |
| Catalog task with version pin + upgrade assistant; direct HTTP task | FE-15, FE-16 |
| Inline script field, script editor, language selector, test pane, use-site selector | FE-20…FE-22 |
| Mock tab, scenarios, test run with mocked tag | FE-30, FE-31 |
| API catalog list, upload + parse report, operations, versions + breaking diff, usage | FE-40 |
| Variables (global / environment / workflow), secure masking, audited reveal, create from `${` | FE-41 |
| Connections + test | FE-42 |
| Executions list (live, filters, status) | FE-50 |
| Task tree with iterations / try-catch, diagram overlay | FE-51 |
| Task detail: input, output, live logs, error cause chain, timeline | FE-52 |
| Step playback / Gantt / follow live | FE-53 |
| Re-run, re-run from failed task, deep links | FE-54, FE-56 |
| Version history, graph diff, publish dialog | FE-60 |
| Deployments matrix, pre-flight, rollback | FE-61 |
| Theme toggle, command palette, keyboard | FE-General (§7.8) |

Not mocked (by design): dashboards (FE-55), collaboration (FE-7), script library (FE-23).
