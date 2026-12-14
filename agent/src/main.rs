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
mod verify;

#[cfg(test)]
mod tests;

use ai::{env, read_limited_body, AiClient};
use anyhow::{anyhow, Result};
use chrono::{DateTime, Datelike, FixedOffset, Timelike, Utc};
use chrono_tz::Asia::Kolkata;
use models::{
    Db, Job, JobStatus, PipelineDiagnostics, Profile, RunLog, SourceRunStats, VerificationStatus,
    MAX_ALERT_FEEDS, MAX_DB_BYTES,
};
use normalize::{
    build_job_base, dedup_company_req_key, dedup_company_title_location_key,
    dedup_title_company_key, is_allowed_alert_feed, is_official_job_url, is_safe_https_url,
    job_id, normalize_city_key, normalize_posted_date, post_age_days, scrub_phone,
    source_priority, tidy_title,
};
use scoring::{is_relevant, keyword_score, match_tier_for_score};
use sources::{collect_all_sources, SourceOutcome};
use std::collections::{HashMap, HashSet};
use std::time::Duration as StdDuration;
use validation::{
    detect_non_job_post, has_closed_signal, has_missing_or_generic_company, is_junk_title,
    is_valid_linkedin_result, looks_like_search_listing_page, refresh_date_and_freshness,
    validate_listing_without_date, ValidationResult,
};
use verify::verify_job_live;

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

const MAX_LIVE_CHECKS_PER_RUN: usize = 30;
const MAX_AI_CLASSIFY_PER_RUN: usize = 12;

fn add_secondary_source(list: &mut Vec<String>, src: &str, primary_src: &str) {
    let trimmed = src.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case(primary_src)
        || list.iter().any(|x| x.eq_ignore_ascii_case(trimmed))
    {
        return;
    }
    list.push(trimmed.to_string());
}

fn same_city_or_unconstrained(a_loc: &str, b_loc: &str) -> bool {
    let ca = normalize_city_key(a_loc);
    let cb = normalize_city_key(b_loc);
    ca.is_empty() || cb.is_empty() || ca == cb
}

fn find_duplicate_index(jobs: &[Job], candidate: &Job) -> Option<usize> {
    let apply_id = if !candidate.apply_url.is_empty() {
        Some(job_id(&candidate.apply_url))
    } else {
        None
    };
    let req_key = dedup_company_req_key(&candidate.company, &candidate.requisition_id);
    let ctl_key =
        dedup_company_title_location_key(&candidate.title, &candidate.company, &candidate.location);
    let tc_key = dedup_title_company_key(&candidate.title, &candidate.company);

    for (idx, existing) in jobs.iter().enumerate() {
        if existing.id == candidate.id {
            return Some(idx);
        }
        if !existing.apply_url.is_empty()
            && (existing.apply_url == candidate.url
                || (!candidate.apply_url.is_empty() && existing.apply_url == candidate.apply_url))
        {
            return Some(idx);
        }
        if let Some(ref aid) = apply_id {
            if existing.id == *aid {
                return Some(idx);
            }
        }
        if let (Some(rk), Some(ek)) = (
            &req_key,
            dedup_company_req_key(&existing.company, &existing.requisition_id),
        ) {
            if rk == &ek {
                return Some(idx);
            }
        }
        if let (Some(ck), Some(ek)) = (
            &ctl_key,
            dedup_company_title_location_key(
                &existing.title,
                &existing.company,
                &existing.location,
            ),
        ) {
            if ck == &ek {
                return Some(idx);
            }
        }
        if let (Some(tk), Some(ek)) = (
            &tc_key,
            dedup_title_company_key(&existing.title, &existing.company),
        ) {
            if tk == &ek && same_city_or_unconstrained(&existing.location, &candidate.location) {
                return Some(idx);
            }
        }
    }
    None
}

fn merge_duplicate_job(
    existing: &mut Job,
    incoming: &Job,
    today_str: &str,
    preserve_existing_id: bool,
) {
    existing.last_seen = today_str.to_string();

    let incoming_prio = source_priority(&incoming.source, &incoming.url);
    let existing_prio = source_priority(&existing.source, &existing.url);

    if incoming_prio > existing_prio {
        let old_src = existing.source.clone();
        existing.source = incoming.source.clone();
        add_secondary_source(&mut existing.secondary_sources, &old_src, &existing.source);
        if !incoming.apply_url.is_empty() {
            existing.apply_url = incoming.apply_url.clone();
        } else if is_official_job_url(&incoming.url) {
            existing.apply_url = incoming.url.clone();
        }
        if !preserve_existing_id {
            existing.url = incoming.url.clone();
            existing.id = incoming.id.clone();
        } else if !is_official_job_url(&existing.url) && is_official_job_url(&incoming.url) {
            existing.url = incoming.url.clone();
        }
        if !incoming.source_id.is_empty() {
            existing.source_id = incoming.source_id.clone();
        }
    } else {
        add_secondary_source(
            &mut existing.secondary_sources,
            &incoming.source,
            &existing.source,
        );
        if existing.apply_url.is_empty() && !incoming.apply_url.is_empty() {
            existing.apply_url = incoming.apply_url.clone();
        } else if !existing.apply_url.is_empty()
            && !is_official_job_url(&existing.apply_url)
            && !incoming.apply_url.is_empty()
            && is_official_job_url(&incoming.apply_url)
        {
            existing.apply_url = incoming.apply_url.clone();
        }
    }

    for sec in &incoming.secondary_sources {
        add_secondary_source(&mut existing.secondary_sources, sec, &existing.source);
    }

    if incoming.verification_status == VerificationStatus::VerifiedOpen
        || incoming.status == JobStatus::Active
    {
        existing.status = JobStatus::Active;
        existing.verification_status = VerificationStatus::VerifiedOpen;
        if !incoming.verification_note.is_empty() {
            existing.verification_note = incoming.verification_note.clone();
        }
    }
    if existing.location.is_empty() && !incoming.location.is_empty() {
        existing.location = incoming.location.clone();
    }
    if existing.posted.is_empty() && !incoming.posted.is_empty() {
        existing.posted = incoming.posted.clone();
        existing.date_status = incoming.date_status;
    }
    if existing.employment_type.is_empty() && !incoming.employment_type.is_empty() {
        existing.employment_type = incoming.employment_type.clone();
    }
    if existing.experience.is_empty() && !incoming.experience.is_empty() {
        existing.experience = incoming.experience.clone();
    }
    if existing.requisition_id.is_empty() && !incoming.requisition_id.is_empty() {
        existing.requisition_id = incoming.requisition_id.clone();
    }
    if existing.recruiter_email.is_empty() && !incoming.recruiter_email.is_empty() {
        existing.recruiter_email = incoming.recruiter_email.clone();
    }
    if existing.summary.len() < incoming.summary.len() {
        existing.summary = incoming.summary.clone();
    }
    if existing.evidence.is_empty() && !incoming.evidence.is_empty() {
        existing.evidence = incoming.evidence.clone();
    }
    if existing.source_id.is_empty() && !incoming.source_id.is_empty() {
        existing.source_id = incoming.source_id.clone();
    }
}

fn needs_ai_classification(job: &Job) -> bool {
    let s = job.source.to_lowercase();
    s.contains("linkedin") || s.contains("google alert") || s.contains("rss")
}

fn summarize_zero_reason(
    diag: &PipelineDiagnostics,
    new_count: usize,
    already_known: usize,
    max_age: i64,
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
    if diag.search_results_retrieved == 0 {
        return "No results returned by sources".into();
    }
    if diag.passed_freshness_filter == 0 {
        return format!(
            "No listings passed the strict {max_age}-day posting-date & expiry filter (unknown_date={}, older_than_{max_age}d={}, expired={}, non_job={})",
            diag.unknown_date_rejected,
            diag.older_than_max_age_rejected,
            diag.expired_listings_rejected,
            diag.non_job_posts_rejected
        );
    }
    if diag.skill_matched_jobs == 0 {
        return "Valid recent jobs were rejected by relevance/exclusion filters".into();
    }
    if already_known > 0 {
        return format!("All {already_known} recent relevant jobs were already known from previous runs");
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
    let max_age = p.max_post_age_days;

    println!("Running discovery for {today_str} IST (slot {slot}, strict max_post_age_days={max_age})...");
    let outcomes: Vec<SourceOutcome> =
        collect_all_sources(http, p, ai, &today_str, slot, day_ordinal).await;

    let mut fresh: Vec<Job> = Vec::new();
    let mut source_stats: Vec<SourceRunStats> = Vec::new();
    let mut authoritative_live_ids: HashMap<String, HashSet<String>> = HashMap::new();
    let mut blocked_domains: HashSet<String> = HashSet::new();
    let mut live_checks_done = 0usize;
    let mut ai_classify_done = 0usize;
    let skip_live_verify = env("DISABLE_LIVE_VERIFY").as_deref() == Some("1");

    let mut diag = PipelineDiagnostics::default();
    let mut total_known = 0usize;

    for outcome in outcomes {
        let mut st = outcome.stats;
        diag.search_results_retrieved += st.fetched;
        diag.non_job_posts_rejected += st.non_job_rejected;

        if let Some(board_id) = &outcome.authoritative_board_id {
            if st.status == "ok" && st.fetched > 0 {
                authoritative_live_ids.entry(board_id.clone()).or_default();
            }
        }

        for candidate in outcome.candidates {
            let is_authoritative = candidate.authoritative;
            let mut job = build_job_base(candidate, today_d);
            if is_authoritative {
                job.verification_status = VerificationStatus::VerifiedOpen;
                job.status = JobStatus::Active;
                job.verification_note =
                    "Confirmed open via official ATS or structured career feed".into();
            }

            if let Some(board_id) = &outcome.authoritative_board_id {
                if let Some(set) = authoritative_live_ids.get_mut(board_id) {
                    set.insert(job.id.clone());
                }
            }

            match validate_listing_without_date(&mut job) {
                ValidationResult::Valid => {}
                ValidationResult::NonJobPost | ValidationResult::SearchOrGenericPage => {
                    st.non_job_rejected += 1;
                    diag.non_job_posts_rejected += 1;
                    continue;
                }
                ValidationResult::ExpiredListing => {
                    st.expired += 1;
                    diag.expired_listings_rejected += 1;
                    continue;
                }
                ValidationResult::InvalidUrl
                | ValidationResult::InvalidTitle
                | ValidationResult::InvalidListing
                | ValidationResult::NonIndiaLocation
                | ValidationResult::UnknownDate
                | ValidationResult::TooOld => {
                    diag.invalid_listings_rejected += 1;
                    continue;
                }
            }

            // Optional AI classification for ambiguous social/RSS/alert items before scoring
            if !is_authoritative && needs_ai_classification(&job) {
                if let Some(ai_client) = ai {
                    if ai_classify_done < MAX_AI_CLASSIFY_PER_RUN && !ai_client.all_text_exhausted()
                    {
                        ai_classify_done += 1;
                        match ai_client.classify_candidate(&mut job).await {
                            Ok(true) => {}
                            Ok(false) => {
                                st.non_job_rejected += 1;
                                diag.non_job_posts_rejected += 1;
                                continue;
                            }
                            Err(e) => println!("  AI classification skipped: {e}"),
                        }
                    }
                }
            }

            diag.vacancies_extracted += 1;

            // Fast-path reject already-known older postings or authoritative boards missing a date
            match post_age_days(&job.posted, today_d) {
                Some(age) if age > max_age => {
                    st.too_old_rejected += 1;
                    diag.older_than_max_age_rejected += 1;
                    continue;
                }
                None if is_authoritative || skip_live_verify => {
                    st.unknown_date_rejected += 1;
                    diag.unknown_date_rejected += 1;
                    continue;
                }
                _ => {}
            }

            if !is_relevant(p, &job) {
                continue;
            }

            // Multi-stage live URL verification for non-authoritative sources
            if !is_authoritative && !skip_live_verify && live_checks_done < MAX_LIVE_CHECKS_PER_RUN
            {
                live_checks_done += 1;
                verify_job_live(http, &mut job, today_d, max_age, &mut blocked_domains).await;
                if job.status == JobStatus::Expired
                    || job.verification_status == VerificationStatus::Closed
                {
                    st.expired += 1;
                    diag.expired_listings_rejected += 1;
                    continue;
                }
            }

            // Central strict 15-day posting-date & freshness filter (no source may bypass)
            match refresh_date_and_freshness(&mut job, today_d, max_age) {
                ValidationResult::Valid => {
                    diag.passed_freshness_filter += 1;
                    diag.passed_expiry_validation += 1;
                }
                ValidationResult::TooOld => {
                    st.too_old_rejected += 1;
                    diag.older_than_max_age_rejected += 1;
                    continue;
                }
                _ => {
                    st.unknown_date_rejected += 1;
                    diag.unknown_date_rejected += 1;
                    continue;
                }
            }

            st.validated += 1;
            st.relevant += 1;
            diag.skill_matched_jobs += 1;

            if let Some(idx) = find_duplicate_index(&fresh, &job) {
                merge_duplicate_job(&mut fresh[idx], &job, &today_str, false);
                st.already_known += 1;
                total_known += 1;
                diag.duplicates_removed += 1;
                continue;
            }

            if let Some(idx) = find_duplicate_index(&db.jobs, &job) {
                merge_duplicate_job(&mut db.jobs[idx], &job, &today_str, true);
                st.already_known += 1;
                total_known += 1;
                diag.duplicates_removed += 1;
                continue;
            }

            keyword_score(p, &mut job);
            job.first_seen = today_str.clone();
            job.last_seen = today_str.clone();
            st.new_jobs += 1;
            fresh.push(job);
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
                    j.verification_status = VerificationStatus::Closed;
                    j.verification_note = "Removed from official ATS board".into();
                    marked_expired += 1;
                    diag.expired_listings_rejected += 1;
                }
            }
        }
    }
    if marked_expired > 0 {
        println!("Marked {marked_expired} closed ATS listings as expired");
    }

    // Re-verify a bounded batch of existing non-ATS jobs in db.jobs
    if !skip_live_verify {
        for j in db.jobs.iter_mut() {
            if live_checks_done >= MAX_LIVE_CHECKS_PER_RUN {
                break;
            }
            if j.source_id.is_empty()
                && j.status != JobStatus::Expired
                && j.last_seen != today_str
            {
                live_checks_done += 1;
                verify_job_live(http, j, today_d, max_age, &mut blocked_domains).await;
                if j.status == JobStatus::Expired {
                    diag.expired_listings_rejected += 1;
                }
            }
        }
    }

    fresh.sort_by_key(|job| std::cmp::Reverse(job.score));
    let new_count = fresh.len();
    db.jobs.extend(fresh);

    // Strictly clean up existing db.jobs: remove >15 days, unknown date, expired, or non-job records
    db.jobs.retain(|j| {
        if j.status == JobStatus::Expired || j.verification_status == VerificationStatus::Closed {
            return false;
        }
        let Some(age) = post_age_days(&j.posted, today_d) else {
            diag.unknown_date_rejected += 1;
            return false;
        };
        if age > max_age {
            diag.older_than_max_age_rejected += 1;
            return false;
        }
        let valid_structure = !looks_like_search_listing_page(&j.url)
            && !is_junk_title(&j.title)
            && detect_non_job_post(&j.title, &j.summary, &j.url).is_none()
            && !has_closed_signal(&j.title, &j.summary)
            && !has_missing_or_generic_company(&j.company)
            && is_valid_linkedin_result(j);

        valid_structure && is_relevant(p, j)
    });

    // Refresh deterministic scores, normalization, and date statuses after cleanup
    for j in db.jobs.iter_mut() {
        let (t, c) = tidy_title(&j.title, &j.company);
        j.title = t;
        if !c.is_empty() && !c.eq_ignore_ascii_case("unknown") {
            j.company = c;
        }
        let norm_p = normalize_posted_date(&j.posted, today_d);
        if !norm_p.is_empty() {
            j.posted = norm_p;
        }
        if j.status == JobStatus::Active && j.verification_status == VerificationStatus::Unverified
        {
            j.verification_status = VerificationStatus::VerifiedOpen;
        }
        let _ = refresh_date_and_freshness(j, today_d, max_age);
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

    if p.phone.trim().is_empty() {
        for j in db.jobs.iter_mut() {
            let cleaned = scrub_phone(&j.cover_letter);
            if cleaned != j.cover_letter {
                j.cover_letter = cleaned;
            }
        }
    }

    db.jobs.sort_by(|a, b| {
        b.posted
            .cmp(&a.posted)
            .then(b.score.cmp(&a.score))
            .then(a.title.cmp(&b.title))
    });

    diag.final_jobs_saved = db.jobs.len();

    for j in &db.jobs {
        let age = post_age_days(&j.posted, today_d).unwrap_or(0);
        println!(
            "  Accepted: \"{}\" @ {} | posted={} ({}d ago) | verify={:?}",
            j.title, j.company, j.posted, age, j.verification_status
        );
    }

    println!(
        "Pipeline diagnostics: retrieved={} extracted={} unknown_date_rejected={} older_than_{}d_rejected={} expired_rejected={} non_job_rejected={} invalid_rejected={} duplicates_removed={} passed_freshness={} passed_expiry={} final_saved={}",
        diag.search_results_retrieved,
        diag.vacancies_extracted,
        diag.unknown_date_rejected,
        max_age,
        diag.older_than_max_age_rejected,
        diag.expired_listings_rejected,
        diag.non_job_posts_rejected,
        diag.invalid_listings_rejected,
        diag.duplicates_removed,
        diag.passed_freshness_filter,
        diag.passed_expiry_validation,
        diag.final_jobs_saved
    );

    let zero_reason = summarize_zero_reason(&diag, new_count, total_known, max_age, &source_stats);

    db.runs.push(RunLog {
        at: now_ist.format("%Y-%m-%d %H:%M").to_string(),
        found: diag.skill_matched_jobs,
        new: new_count,
        total: db.jobs.len(),
        zero_reason,
        diagnostics: diag,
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
