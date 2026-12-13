//! Job Agent (Rust)
//! Multi-source VLSI & Semiconductor Job Discovery + Tracking Agent
//! 1. Collects jobs from official ATS APIs (Greenhouse, Lever, Ashby, SmartRecruiters, Workday),
//!    Google Alerts / RSS feeds, official career pages, public job APIs, and optional AI search.
//! 2. Normalizes, validates, deduplicates, and checks expiry against authoritative sources.
//! 3. Scores every job deterministically (case-insensitive weighted matching).
//! 4. Optionally enriches summaries, scores, skill gaps, and cover letters via configurable AI.
//! 5. Saves site/jobs.json with per-source run diagnostics for the dashboard.

mod ai;
mod models;
mod normalize;
mod scoring;
mod sources;
mod validation;

#[cfg(test)]
mod tests;

use ai::{env, read_limited_body, AiClient};
use anyhow::{anyhow, Result};
use chrono::{DateTime, Datelike, Duration, FixedOffset, Timelike, Utc};
use chrono_tz::Asia::Kolkata;
use models::{Db, Job, JobStatus, Profile, RunLog, SourceRunStats, MAX_ALERT_FEEDS, MAX_DB_BYTES};
use normalize::{
    build_job_base, dedup_title_company_key, is_allowed_alert_feed, is_safe_https_url,
    normalize_posted_date, post_age_days, scrub_phone, tidy_title,
};
use scoring::{is_relevant, keyword_score, match_tier_for_score};
use sources::{collect_all_sources, SourceOutcome};
use std::collections::{HashMap, HashSet};
use std::time::Duration as StdDuration;
use validation::{validate_job, ValidationResult};

fn jobs_data_url(value: &str) -> Option<reqwest::Url> {
    if value.len() > 2048 {
        return None;
    }
    let mut url = reqwest::Url::parse(value).ok()?;
    let host = url.host_str()?;
    if url.scheme() != "https"
        || !(host == "github.io" || host.ends_with(".github.io"))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    let path = format!("{}/jobs.json", url.path().trim_end_matches('/'));
    url.set_path(&path);
    Some(url)
}

fn next_runs_ist() -> Vec<String> {
    vec![
        "10:00 AM".into(),
        "1:00 PM".into(),
        "4:00 PM".into(),
        "8:00 PM".into(),
    ]
}

fn current_slot(now_ist: DateTime<FixedOffset>) -> usize {
    if let Some(s) = env("SLOT").and_then(|v| v.parse().ok()) {
        return s;
    }
    match now_ist.hour() {
        0..=11 => 0,
        12..=14 => 1,
        15..=17 => 2,
        _ => 3,
    }
}

async fn load_previous_db(http: &reqwest::Client, out_path: &str) -> Db {
    if let Some(pages) = env("PAGES_URL") {
        if let Some(url) = jobs_data_url(&pages) {
            for attempt in 1..=3 {
                match http
                    .get(url.clone())
                    .timeout(StdDuration::from_secs(20))
                    .send()
                    .await
                {
                    Ok(r) if r.status().is_success() => {
                        if let Ok(body) = read_limited_body(r, MAX_DB_BYTES).await {
                            if let Ok(db) = serde_json::from_str::<Db>(&body) {
                                println!("Loaded previous data from Pages: {} jobs", db.jobs.len());
                                return db;
                            }
                        }
                        println!("Previous jobs.json from Pages was invalid JSON");
                        break;
                    }
                    Ok(r) if r.status() == reqwest::StatusCode::NOT_FOUND => {
                        println!("No previous jobs.json on Pages yet (first run)");
                        break;
                    }
                    Ok(r) => {
                        println!("Pages attempt {attempt}/3 returned HTTP {}", r.status());
                    }
                    Err(e) => {
                        println!("Pages attempt {attempt}/3 failed: {e}");
                    }
                }
                if attempt < 3 {
                    tokio::time::sleep(StdDuration::from_secs(2 * attempt)).await;
                }
            }
        } else {
            println!("Ignoring invalid PAGES_URL (must be HTTPS *.github.io)");
        }
    }

    if let Ok(local) = std::fs::read_to_string(out_path) {
        if let Ok(db) = serde_json::from_str::<Db>(&local) {
            println!(
                "Loaded previous data from local {out_path}: {} jobs",
                db.jobs.len()
            );
            return db;
        }
    }

    Db::default()
}

fn merge_existing_job(existing: &mut Job, incoming: &Job, today_str: &str) {
    existing.last_seen = today_str.to_string();
    if incoming.status == JobStatus::Active {
        existing.status = JobStatus::Active;
    }
    if existing.location.is_empty() && !incoming.location.is_empty() {
        existing.location = incoming.location.clone();
    }
    if existing.posted.is_empty() && !incoming.posted.is_empty() {
        existing.posted = incoming.posted.clone();
    }
    if existing.employment_type.is_empty() && !incoming.employment_type.is_empty() {
        existing.employment_type = incoming.employment_type.clone();
    }
    if existing.experience.is_empty() && !incoming.experience.is_empty() {
        existing.experience = incoming.experience.clone();
    }
    if existing.recruiter_email.is_empty() && !incoming.recruiter_email.is_empty() {
        existing.recruiter_email = incoming.recruiter_email.clone();
    }
    if existing.summary.len() < incoming.summary.len() {
        existing.summary = incoming.summary.clone();
    }
    if existing.source_id.is_empty() && !incoming.source_id.is_empty() {
        existing.source_id = incoming.source_id.clone();
    }
}

fn summarize_zero_reason(
    total_raw: usize,
    total_validated: usize,
    total_relevant: usize,
    new_count: usize,
    already_known: usize,
    total_expired: usize,
    stats: &[SourceRunStats],
) -> String {
    if new_count > 0 {
        return String::new();
    }
    let active_sources: Vec<&SourceRunStats> =
        stats.iter().filter(|s| s.status != "skipped").collect();
    if active_sources.is_empty() {
        return "No sources enabled or configured".into();
    }
    let all_failed = active_sources.iter().all(|s| s.status != "ok");
    if all_failed {
        let rate_limited = active_sources.iter().any(|s| s.status == "rate_limited");
        if rate_limited {
            return "Rate limit reached across active sources".into();
        }
        return "Sources unavailable or returned errors".into();
    }
    if total_raw == 0 {
        return "No results returned by sources".into();
    }
    if total_validated == 0 {
        if total_expired > 0 {
            return format!(
                "All {total_expired} fetched listings were expired or older than max post age"
            );
        }
        return format!("All {total_raw} fetched listings were rejected by validation (non-India location, invalid URL/title, or search pages)");
    }
    if total_relevant == 0 {
        return format!(
            "{total_validated} valid jobs were rejected by relevance/exclusion filters"
        );
    }
    if already_known > 0 {
        return format!("All {already_known} relevant jobs were already known from previous runs");
    }
    "No new matching jobs found".into()
}

pub async fn run_pipeline(
    http: &reqwest::Client,
    p: &Profile,
    mut db: Db,
    ai: Option<&AiClient>,
    now_ist: DateTime<FixedOffset>,
) -> Db {
    let today_d = now_ist.date_naive();
    let today_str = today_d.format("%Y-%m-%d").to_string();
    let slot = current_slot(now_ist);
    let day_ordinal = now_ist.ordinal() as usize;

    println!("Running discovery for {today_str} (slot {slot})...");
    let outcomes: Vec<SourceOutcome> =
        collect_all_sources(http, p, ai, &today_str, slot, day_ordinal).await;

    // Track known jobs by canonical ID and normalized (title, company)
    let mut known_ids: HashMap<String, usize> = HashMap::new();
    let mut known_keys: HashMap<String, usize> = HashMap::new();
    for (i, j) in db.jobs.iter().enumerate() {
        known_ids.insert(j.id.clone(), i);
        if let Some(k) = dedup_title_company_key(&j.title, &j.company) {
            known_keys.insert(k, i);
        }
    }

    let mut seen_run_ids: HashSet<String> = HashSet::new();
    let mut seen_run_keys: HashSet<String> = HashSet::new();
    let mut fresh: Vec<Job> = Vec::new();
    let mut source_stats: Vec<SourceRunStats> = Vec::new();

    // Track authoritative board live IDs for expiry detection
    let mut authoritative_live_ids: HashMap<String, HashSet<String>> = HashMap::new();

    let mut total_raw = 0usize;
    let mut total_validated = 0usize;
    let mut total_relevant = 0usize;
    let mut total_known = 0usize;
    let mut total_expired = 0usize;

    for outcome in outcomes {
        let mut st = outcome.stats;
        total_raw += st.fetched;

        if let Some(board_id) = &outcome.authoritative_board_id {
            if st.status == "ok" && st.fetched > 0 {
                authoritative_live_ids.entry(board_id.clone()).or_default();
            }
        }

        for candidate in outcome.candidates {
            let mut job = build_job_base(candidate, today_d);
            if let Some(board_id) = &outcome.authoritative_board_id {
                if let Some(set) = authoritative_live_ids.get_mut(board_id) {
                    set.insert(job.id.clone());
                }
            }

            match validate_job(&mut job, today_d, p.max_post_age_days) {
                ValidationResult::Valid => {
                    st.validated += 1;
                    total_validated += 1;
                }
                ValidationResult::ExpiredListing | ValidationResult::TooOld => {
                    st.expired += 1;
                    total_expired += 1;
                    continue;
                }
                _ => continue,
            }

            if !is_relevant(p, &job) {
                continue;
            }
            st.relevant += 1;
            total_relevant += 1;

            let dedup_key = dedup_title_company_key(&job.title, &job.company);
            if seen_run_ids.contains(&job.id)
                || dedup_key
                    .as_ref()
                    .is_some_and(|k| seen_run_keys.contains(k))
            {
                st.already_known += 1;
                total_known += 1;
                continue;
            }

            seen_run_ids.insert(job.id.clone());
            if let Some(ref k) = dedup_key {
                seen_run_keys.insert(k.clone());
            }

            let existing_idx = known_ids
                .get(&job.id)
                .copied()
                .or_else(|| dedup_key.as_ref().and_then(|k| known_keys.get(k).copied()));

            if let Some(idx) = existing_idx {
                merge_existing_job(&mut db.jobs[idx], &job, &today_str);
                st.already_known += 1;
                total_known += 1;
            } else {
                keyword_score(p, &mut job);
                job.first_seen = today_str.clone();
                job.last_seen = today_str.clone();
                st.new_jobs += 1;
                fresh.push(job);
            }
        }
        source_stats.push(st);
    }

    // Mark previously active jobs from authoritative ATS boards as Expired if removed from live board
    let mut marked_expired = 0usize;
    for j in db.jobs.iter_mut() {
        if !j.source_id.is_empty() && j.status != JobStatus::Expired {
            if let Some(live_ids) = authoritative_live_ids.get(&j.source_id) {
                if !live_ids.contains(&j.id) {
                    j.status = JobStatus::Expired;
                    marked_expired += 1;
                }
            }
        }
    }
    if marked_expired > 0 {
        println!("Marked {marked_expired} closed ATS listings as expired");
    }

    fresh.sort_by_key(|job| std::cmp::Reverse(job.score));
    let new_count = fresh.len();
    db.jobs.extend(fresh);

    // Refresh deterministic scores for any un-AI-scored jobs so improvements take effect immediately
    for j in db.jobs.iter_mut() {
        let (t, c) = tidy_title(&j.title, &j.company);
        j.title = t;
        if !c.is_empty() && !c.eq_ignore_ascii_case("unknown") {
            j.company = c;
        }
        if !j.posted.is_empty() {
            let norm_p = normalize_posted_date(&j.posted, today_d);
            if !norm_p.is_empty() {
                j.posted = norm_p;
            }
        }
        if !j.ai {
            keyword_score(p, j);
        } else {
            j.match_tier = match_tier_for_score(p, j.score);
        }
    }

    // Optional AI enrichment: prioritizes new jobs first, then retries older pending jobs (!j.ai)
    if let Some(ai_client) = ai {
        let mut indices: Vec<usize> = db
            .jobs
            .iter()
            .enumerate()
            .filter(|(_, j)| !j.ai && j.status != JobStatus::Expired)
            .map(|(i, _)| i)
            .collect();
        indices.sort_by(|&a, &b| {
            db.jobs[b]
                .first_seen
                .cmp(&db.jobs[a].first_seen)
                .then(db.jobs[b].score.cmp(&db.jobs[a].score))
        });

        let mut enriched = 0usize;
        for idx in indices.into_iter().take(p.max_ai_scores_per_run) {
            if ai_client.all_text_exhausted() {
                println!(
                    "AI text quota exhausted - keeping deterministic scores for remaining jobs"
                );
                break;
            }
            match ai_client.enrich_job(p, &mut db.jobs[idx]).await {
                Ok(()) => enriched += 1,
                Err(e) => println!("  AI enrichment skipped: {e}"),
            }
            tokio::time::sleep(StdDuration::from_millis(500)).await;
        }
        println!("AI enriched jobs: {enriched}");

        let mut letter_indices: Vec<usize> = db
            .jobs
            .iter()
            .enumerate()
            .filter(|(_, j)| {
                j.cover_letter.is_empty()
                    && j.score >= p.min_score_for_cover_letter
                    && j.status != JobStatus::Expired
            })
            .map(|(i, _)| i)
            .collect();
        letter_indices.sort_by(|&a, &b| {
            db.jobs[b]
                .score
                .cmp(&db.jobs[a].score)
                .then(db.jobs[b].first_seen.cmp(&db.jobs[a].first_seen))
        });

        let mut letters = 0usize;
        for idx in letter_indices.into_iter().take(p.max_cover_letters_per_run) {
            if ai_client.all_text_exhausted() {
                println!("AI quota exhausted - skipping remaining cover letters until next run");
                break;
            }
            match ai_client.write_cover_letter(p, &mut db.jobs[idx]).await {
                Ok(()) => letters += 1,
                Err(e) => println!("  Cover letter skipped: {e}"),
            }
            tokio::time::sleep(StdDuration::from_millis(500)).await;
        }
        println!("Cover letters generated: {letters}");
    }

    // Prune jobs outside keep_days / max_post_age_days
    let cutoff = (now_ist - Duration::days(p.keep_days))
        .format("%Y-%m-%d")
        .to_string();
    let max_age = p.max_post_age_days;
    db.jobs.retain(|j| {
        (j.first_seen.is_empty() || j.first_seen >= cutoff)
            && post_age_days(&j.posted, today_d).is_none_or(|a| a <= max_age)
            && is_relevant(p, j)
    });

    if p.phone.trim().is_empty() {
        for j in db.jobs.iter_mut() {
            let cleaned = scrub_phone(&j.cover_letter);
            if cleaned != j.cover_letter {
                j.cover_letter = cleaned;
            }
        }
    }

    db.jobs.sort_by(|a, b| {
        b.first_seen
            .cmp(&a.first_seen)
            .then(b.score.cmp(&a.score))
            .then(a.title.cmp(&b.title))
    });

    let zero_reason = summarize_zero_reason(
        total_raw,
        total_validated,
        total_relevant,
        new_count,
        total_known,
        total_expired,
        &source_stats,
    );

    db.runs.push(RunLog {
        at: now_ist.format("%Y-%m-%d %H:%M").to_string(),
        found: total_relevant,
        new: new_count,
        total: db.jobs.len(),
        zero_reason,
        sources: source_stats,
    });
    let keep_runs = db.runs.len().saturating_sub(60);
    db.runs.drain(0..keep_runs);

    db.updated_at = now_ist.to_rfc3339();
    db.next_runs_ist = next_runs_ist();
    db.ai_enabled = ai.is_some();
    db.ai_provider = ai
        .map(|a| a.provider_name.clone())
        .unwrap_or_else(|| "Disabled (deterministic mode)".into());
    db.max_post_age_days = max_age;
    db.dashboard_min_score = p.dashboard_min_score;
    db.strong_threshold = p.scoring.strong_threshold;
    db.possible_threshold = p.scoring.possible_threshold;

    db
}

#[tokio::main]
async fn main() -> Result<()> {
    let profile_path = env("PROFILE_PATH").unwrap_or_else(|| "profile.json".into());
    let out_path = env("OUT_PATH").unwrap_or_else(|| "site/jobs.json".into());

    let profile_raw = std::fs::read_to_string(&profile_path)?;
    let p: Profile = serde_json::from_str(&profile_raw)?;

    if p.alert_feeds.len() > MAX_ALERT_FEEDS {
        return Err(anyhow!(
            "profile has more than {MAX_ALERT_FEEDS} alert feeds"
        ));
    }
    if p.alert_feeds.iter().any(|f| !is_allowed_alert_feed(f)) {
        return Err(anyhow!(
            "profile alert_feeds must be HTTPS Google Alerts feed URLs"
        ));
    }
    if p.rss_feeds.iter().any(|f| !is_safe_https_url(f)) {
        return Err(anyhow!("profile rss_feeds must be valid HTTPS URLs"));
    }

    let http = reqwest::Client::builder()
        .user_agent("Mozilla/5.0 (compatible; VLSI-Job-Finder/2.0; personal-noncommercial)")
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(StdDuration::from_secs(10))
        .build()?;

    let now_ist = Utc::now().with_timezone(&Kolkata).fixed_offset();
    let prev_db = load_previous_db(&http, &out_path).await;
    let ai = AiClient::from_env_and_profile(http.clone(), &p).await;
    if ai.is_none() {
        println!("AI API key not set - running in 100% deterministic mode (zero AI dependency)");
    }

    let db = run_pipeline(&http, &p, prev_db, ai.as_ref(), now_ist).await;

    if let Some(dir) = std::path::Path::new(&out_path).parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(&out_path, serde_json::to_string_pretty(&db)?)?;

    if let Some(last) = db.runs.last() {
        println!(
            "Run complete: {} relevant found, {} new, {} total saved to {}",
            last.found, last.new, last.total, out_path
        );
        if !last.zero_reason.is_empty() {
            println!("Run note: {}", last.zero_reason);
        }
    }
    Ok(())
}
