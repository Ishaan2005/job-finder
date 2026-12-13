# VLSI & Semiconductor Job Finder – Rust Agent + Dashboard (PWA)

An automated, multi-source job discovery, scoring, and application tracking platform tailored for an Indian ECE graduate seeking entry-level opportunities in **RTL Design, ASIC Design, Design Verification, Physical Design, FPGA Design & Verification, and Semiconductor Engineering**.

You apply yourself — the agent never logs in to job portals, never bypasses CAPTCHAs/authentication, and never submits applications automatically.

---

## Architecture Overview

```
profile.json + GitHub Secrets (optional)
                 │
                 ▼
      ┌────────────────────┐
      │   Rust Job Agent   │  (agent/src/)
      └─────────┬──────────┘
                │
   1. Independent Multi-Source Discovery (sources/)
      ├── Official ATS Public APIs (Greenhouse, Lever, Ashby, SmartRecruiters, Workday)
      ├── Google Alerts & Public RSS/Atom Feeds
      ├── Official Company Career Pages (JSON-LD JobPosting & structured links)
      ├── Free Public Job APIs (Remotive, Himalayas, Arbeitnow)
      ├── Optional Free-Tier Keyed APIs (Adzuna India, Jooble India)
      └── Optional AI Web Search (Groq / OpenAI-compatible)
                │
   2. Normalization & Honest Validation (normalize.rs, validation.rs)
      ├── Canonical URL deduplication (strips tracking params)
      ├── Date parsing (ISO, RFC2822/3339, DD/MM/YYYY, relative dates)
      ├── Active / Uncertain / Expired status tracking
      └── India & compatible-remote location filtering
                │
   3. Deterministic Weighted Scoring (scoring.rs)
      └── Role (30) + Skills (30) + Experience (15) + Location (15) + Domain (10)
                │
   4. Optional AI Enrichment (ai.rs)
      └── Summary, AI fit score, skill gaps, cover letter (falls back cleanly on 429/missing key)
                │
                ▼
         site/jobs.json ──► Static PWA Dashboard (site/index.html) ──► GitHub Pages
                                  └── Cross-device tracker via Backup/Restore or Private GitHub Gist
```

### Module Structure

| Path | Purpose |
|---|---|
| `agent/src/main.rs` | Pipeline orchestration, DB merge/prune, diagnostics |
| `agent/src/models.rs` | Config, Job, RunLog, and SourceRunStats schemas |
| `agent/src/normalize.rs` | URL canonicalization, HTML/entity decoding, date & experience parsing |
| `agent/src/validation.rs` | Junk/search-page rejection, closed-listing & location validation |
| `agent/src/scoring.rs` | Case-insensitive weighted scoring (Strong / Possible / Weak) |
| `agent/src/ai.rs` | Optional OpenAI-compatible AI client (Groq by default) with quota fallback |
| `agent/src/sources/` | Modular source connectors (`ats.rs`, `rss.rs`, `public_apis.rs`, `career_html.rs`, `groq_search.rs`) |
| `profile.json` | Candidate profile, target companies/boards, scoring weights, and AI settings |
| `site/index.html` | Interactive dashboard (filters, breakdowns, run diagnostics, Gist sync, PWA) |
| `.github/workflows/job-agent.yml` | Scheduled + manual discovery and GitHub Pages deployment |
| `.github/workflows/quality.yml` | `cargo fmt`, `cargo test --locked`, `cargo clippy`, and `cargo audit` |

---

## Supported Job Sources

Each source runs **independently** — if one board, feed, or API fails or rate-limits, the remaining sources still complete normally.

### Free Sources (Zero API Keys Required)

| Source | Type | Status Guarantee | Notes |
|---|---|---|---|
| **Greenhouse Boards API** | Official Public JSON API | Confirmed Active | Fetches live boards configured in `greenhouse_boards`; marks closed postings as `expired` |
| **Lever Postings API** | Official Public JSON API | Confirmed Active | Fetches live boards configured in `lever_boards` |
| **Ashby Job Board API** | Official Public JSON API | Confirmed Active | Fetches live boards configured in `ashby_boards` |
| **SmartRecruiters API** | Official Public JSON API | Confirmed Active | Fetches live boards configured in `smartrecruiters_boards` |
| **Workday Career Portals** | Public CXS JSON Endpoint | Confirmed Active | Queries configured `workday_boards` (e.g., AMD, NVIDIA, Qualcomm, Cadence, Synopsys, Micron, Intel, Cisco) |
| **Google Alerts RSS** | Public Atom/RSS Feed | Uncertain | Add HTTPS `www.google.com/alerts/feeds/...` URLs to `alert_feeds` |
| **Public RSS / Atom Feeds** | Public RSS/Atom Feed | Uncertain | Add HTTPS job feed URLs to `rss_feeds` |
| **Official Career Pages** | Public HTML (`JobPosting` JSON-LD / links) | Active / Uncertain | Polite GET for `career_pages` (MosChip, Tessolve, eInfochips, Vicharak, Suchi Semicon, Kaynes, CGSemi); skips anti-bot challenges |
| **Remotive / Himalayas / Arbeitnow** | Free Public JSON APIs | Active | Filtered for India-compatible remote hardware/FPGA/embedded roles |

### Sources Requiring Free-Tier API Keys (Optional)

| Source | Required Secrets | Notes |
|---|---|---|
| **Adzuna India (`in`)** | `ADZUNA_APP_ID`, `ADZUNA_APP_KEY` | Official India job search API ([developer.adzuna.com](https://developer.adzuna.com)). Skipped cleanly if unset. |
| **Jooble India** | `JOOBLE_API_KEY` | Official job aggregator API ([jooble.org/api/about](https://jooble.org/api/about)). Skipped cleanly if unset. |
| **Groq / AI Enrichment & Search** | `GROQ_API_KEY` (or `AI_API_KEY` + `AI_BASE_URL`) | Optional AI summarization, fit scoring, skill gaps, cover letters, and optional web search. **Never required** — deterministic scoring and all non-AI sources work with zero AI keys. |

---

## API Keys & GitHub Secrets Setup

All secrets are **optional**. The agent discovers, validates, scores, and publishes jobs even with zero secrets configured.

In your GitHub repository: **Settings → Secrets and variables → Actions → New repository secret**:

| Secret | Required? | Purpose |
|---|---|---|
| `GROQ_API_KEY` | Optional | Free Groq key ([console.groq.com](https://console.groq.com)) for AI scoring, summaries, cover letters, and optional web search |
| `AI_API_KEY` | Optional | Overrides `GROQ_API_KEY` if using another OpenAI-compatible AI provider |
| `AI_BASE_URL` | Optional | Custom OpenAI-compatible base URL (e.g., OpenRouter or Gemini OpenAI endpoint) |
| `ADZUNA_APP_ID` & `ADZUNA_APP_KEY` | Optional | Free-tier Adzuna India API credentials |
| `JOOBLE_API_KEY` | Optional | Free-tier Jooble API key |

> **Security:** Never commit API keys into `profile.json`, `site/`, or workflow YAML files.

---

## Local Execution Instructions

1. Validate `profile.json`:
   ```bash
   python -m json.tool profile.json > /dev/null
   ```
2. Run formatting, checks, and tests (includes local mocked HTTP integration tests that consume zero API quotas):
   ```bash
   cargo fmt --manifest-path agent/Cargo.toml -- --check
   cargo check --manifest-path agent/Cargo.toml
   cargo test --locked --manifest-path agent/Cargo.toml
   ```
3. Build release binary:
   ```bash
   cargo build --release --locked --manifest-path agent/Cargo.toml
   ```
4. Run the agent locally (with or without `GROQ_API_KEY`):
   ```bash
   ./agent/target/release/job-agent
   ```
   Output is written to `site/jobs.json` (override with `OUT_PATH` and `PROFILE_PATH`).
5. Preview the dashboard locally:
   ```bash
   python -m http.server 8080 --directory site
   ```
   Open `http://localhost:8080`.

---

## GitHub Actions & Dashboard Deployment

1. Make sure the repository is **Public** (or GitHub Pro for private Pages).
2. Go to **Settings → Pages → Source: GitHub Actions**.
3. Run **Actions → Job Agent → Run workflow** for the initial build and deploy.
4. The workflow runs automatically across 4 IST time slots (10 AM, 1 PM, 4 PM, 8 PM IST) via hourly checks (`41 4-17 * * *` UTC) and preserves previous jobs from the live `PAGES_URL/jobs.json`.

### Cross-Device Application Tracking

- **Backup / Restore:** Export/import your `Saved`, `Applied`, `Interview`, `Offer`, `Rejected` statuses and edited cover letters as JSON.
- **Cloud Sync (Private GitHub Gist):** Click **Cloud Sync** in the dashboard header and enter a GitHub Personal Access Token (`gist` scope only). The token stays strictly in your browser's local storage and syncs `job-tracker-state.json` to a private Gist across all your browsers and devices.

---

## How to Add Another Job Source

1. Add configuration fields (e.g., board list or feed URL) to `Profile` in `agent/src/models.rs` and `profile.json`.
2. Create a fetch function returning `SourceOutcome` in `agent/src/sources/` (or extend `ats.rs` / `public_apis.rs`).
3. Register the source call in `collect_all_sources()` inside `agent/src/sources/mod.rs`.
4. Add unit + mocked HTTP tests in `agent/src/tests.rs`.

---

## Known Limitations

- **Client-side JS career portals:** Some Indian semiconductor company websites render openings dynamically via client-side JavaScript or third-party widgets without publishing JSON-LD or a public API. For those companies, add a **Google Alert RSS feed** (`site:company.com/careers` or `"Company" "RTL Design" India`) in `profile.json` → `alert_feeds`.
- **Workday tenant changes:** Companies occasionally rename or restructure Workday career site slugs (`host`, `tenant`, `site`). When a Workday board changes or blocks requests, it is logged as `unavailable` in the Latest Discovery Runs panel without affecting other sources.
- **No scraping behind logins:** LinkedIn Jobs/Posts require authentication for complete listings; only publicly indexed results (via Google Alerts RSS or optional AI search) are visible.
- **Public dashboard:** `site/jobs.json` and `profile.json` are public on GitHub Pages. Keep phone numbers out of `profile.json` (`phone` is scrubbed automatically from AI cover letters when empty).
