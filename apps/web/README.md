# Suitrun TMS — Web

Vite + React 19 + TypeScript SPA for Suitrun test management.

## Stack

- Vite 8, React 19, TypeScript
- TanStack Router, Query, Table, Virtual
- Tailwind CSS v4 (`@tailwindcss/vite`)
- Lucide icons
- react-i18next
- Hand-written UI primitives under `src/components/ui` (shadcn-style)

## Scripts

```bash
npm install
npm run dev        # http://localhost:5173 — proxies /api → localhost:8080
npm run build
npm run preview
npm run typecheck
```

## API

Fetch client: `src/api/client.ts`  
Types: `src/api/types.ts` (hand-written until OpenAPI codegen exists)

Base path: `/api/v1`  
Dev proxy (Vite): `/api` → `http://localhost:8080`

Until the API is up, screens use local mock data from `src/api/mock.ts`. Demo login accepts any email/password and stores a token in `localStorage`.

## Routes

| Path | Screen |
|------|--------|
| `/login` | Login |
| `/` | Project dashboard |
| `/repository` | Case repository (tree + virtualized table + detail) |
| `/cases/:caseId` | Case editor |
| `/runs` | Runs list |
| `/runs/new` | Create run wizard |
| `/runs/:runId` | Execution (shortcuts P/F/B/R/J/K/A/Q) |
| `/plans` | Plans |
| `/milestones` | Milestones |
| `/requirements` | Requirements |
| `/reports` | Reports |
| `/admin` | Users, roles, custom fields, integrations |

## Design tokens

Light/dark CSS variables in `src/index.css`:

- `--bg`, `--bg-elevated`, `--fg`, `--fg-muted`, `--border`, `--accent`
- Status: `--status-passed|failed|blocked|retest|untested`
- Fonts: IBM Plex Sans + IBM Plex Mono
- Density: 32px rows, 4px spacing scale
