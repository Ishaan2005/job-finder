use crate::ai::read_limited_body;
use crate::models::{Job, JobStatus, VerificationStatus};
use crate::normalize::{
    canonicalize_url, find_posted, is_safe_https_url, normalize_location, normalize_posted_date,
    parse_date_to_ist, safe_http_url, strip_html,
};
use crate::validation::{
    has_bot_wall_or_login_signal, has_closed_signal, looks_like_search_listing_page,
    refresh_date_and_freshness,
};
use chrono::NaiveDate;
use regex::Regex;
use serde_json::Value;
use std::collections::HashSet;
use std::time::Duration as StdDuration;

const MAX_VERIFY_BODY_BYTES: usize = 262_144;
const MAX_REDIRECT_HOPS: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageCheckOutcome {
    VerifiedOpen,
    Closed,
    Inaccessible,
}

#[derive(Debug, Default)]
pub struct PageMetadata {
    pub posted: String,
    pub location: String,
    pub summary: String,
    pub apply_url: String,
    pub valid_through_expired: bool,
    pub has_jsonld_job: bool,
}

fn is_allowed_verify_url(url: &str) -> bool {
    if cfg!(test) {
        safe_http_url(url)
    } else {
        is_safe_https_url(url)
    }
}

fn domain_of(url: &str) -> String {
    reqwest::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_lowercase))
        .unwrap_or_default()
}

fn is_hard_closed_redirect(url: &str) -> bool {
    let u = url.to_lowercase();
    u.contains("/404")
        || u.contains("not-found")
        || u.contains("job-expired")
        || u.contains("job_expired")
        || u.contains("expired-job")
        || u.contains("/closed")
}

fn is_login_or_block_redirect(url: &str) -> bool {
    let u = url.to_lowercase();
    u.contains("/login")
        || u.contains("/signin")
        || u.contains("/authwall")
        || u.contains("/checkpoint")
        || u.contains("captcha")
}

fn extract_page_metadata(html: &str, url: &str, today: NaiveDate) -> PageMetadata {
    let mut meta = PageMetadata::default();
    let is_linkedin_post = {
        let u = url.to_lowercase();
        u.contains("linkedin.com/posts") || u.contains("linkedin.com/feed")
    };
    let script_re =
        Regex::new(r#"(?is)<script[^>]*type=["']application/ld\+json["'][^>]*>(.*?)</script>"#)
            .unwrap();

    for cap in script_re.captures_iter(html) {
        let Ok(val) = serde_json::from_str::<Value>(cap[1].trim()) else {
            continue;
        };
        let mut nodes = Vec::new();
        match &val {
            Value::Array(arr) => nodes.extend(arr.iter().cloned()),
            Value::Object(obj) => {
                if let Some(Value::Array(graph)) = obj.get("@graph") {
                    nodes.extend(graph.iter().cloned());
                } else {
                    nodes.push(val.clone());
                }
            }
            _ => {}
        }
        for node in nodes {
            let ty = node["@type"].as_str().unwrap_or("");
            if !ty.eq_ignore_ascii_case("JobPosting") {
                continue;
            }
            meta.has_jsonld_job = true;
            if let Some(vt) = node["validThrough"].as_str() {
                if let Some(d) = parse_date_to_ist(vt) {
                    if d < today {
                        meta.valid_through_expired = true;
                    }
                }
            }
            if meta.posted.is_empty() {
                if let Some(dp) = node["datePosted"].as_str() {
                    meta.posted = normalize_posted_date(dp, today);
                }
            }
            if meta.summary.is_empty() {
                if let Some(desc) = node["description"].as_str() {
                    meta.summary = strip_html(desc);
                }
            }
            if meta.location.is_empty() {
                let loc = node["jobLocation"]["address"]["addressLocality"]
                    .as_str()
                    .or_else(|| node["jobLocation"]["address"]["addressRegion"].as_str())
                    .or_else(|| {
                        node["jobLocation"]
                            .as_array()
                            .and_then(|a| a.first())
                            .and_then(|x| x["address"]["addressLocality"].as_str())
                    })
                    .unwrap_or("");
                meta.location = normalize_location(loc, &meta.summary);
            }
            if meta.apply_url.is_empty() {
                if let Some(u) = node["url"].as_str() {
                    if safe_http_url(u) {
                        meta.apply_url = canonicalize_url(u);
                    }
                }
            }
        }
    }

    // Do not treat social post article:published_time as the vacancy's posting date
    if meta.posted.is_empty() && !is_linkedin_post {
        let meta_date_re = Regex::new(
            r#"(?is)<meta[^>]+(?:name|property)=["'](?:datePosted|publish_date|article:published_time|og:article:published_time)["'][^>]+content=["']([^"']+)["']"#,
        )
        .unwrap();
        if let Some(c) = meta_date_re.captures(html) {
            meta.posted = normalize_posted_date(&c[1], today);
        }
    }

    if meta.posted.is_empty() && !is_linkedin_post {
        let time_re = Regex::new(r#"(?is)<time[^>]+datetime=["']([^"']+)["']"#).unwrap();
        if let Some(c) = time_re.captures(html) {
            meta.posted = normalize_posted_date(&c[1], today);
        }
    }

    if meta.posted.is_empty() {
        let text = strip_html(html);
        let found = find_posted(&text);
        if !found.is_empty() {
            meta.posted = normalize_posted_date(&found, today);
        }
    }

    meta
}

fn page_mentions_job(title: &str, page_text: &str) -> bool {
    let lower_page = page_text.to_lowercase();
    let stop_words = [
        "engineer",
        "intern",
        "trainee",
        "senior",
        "junior",
        "associate",
        "india",
        "remote",
        "hybrid",
        "entry",
        "level",
        "fresher",
        "graduate",
    ];
    let tokens: Vec<String> = title
        .to_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| w.len() >= 3 && !stop_words.contains(w))
        .map(String::from)
        .collect();

    if tokens.is_empty() {
        return title
            .to_lowercase()
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|w| w.len() >= 3)
            .any(|w| lower_page.contains(w));
    }
    tokens.iter().any(|tok| lower_page.contains(tok))
}

async fn safe_get_following_redirects(
    http: &reqwest::Client,
    start_url: &str,
) -> Result<(u16, String, String), String> {
    let mut current = start_url.to_string();
    for _hop in 0..=MAX_REDIRECT_HOPS {
        if !is_allowed_verify_url(&current) {
            return Err("disallowed or non-HTTPS redirect URL".into());
        }
        let res = http
            .get(&current)
            .header("Accept", "text/html,application/xhtml+xml,application/json")
            .timeout(StdDuration::from_secs(12))
            .send()
            .await
            .map_err(|e| format!("request failed: {e}"))?;

        let status = res.status().as_u16();
        if res.status().is_redirection() {
            let Some(loc) = res
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
            else {
                return Ok((status, current, String::new()));
            };
            let next = reqwest::Url::parse(&current)
                .and_then(|base| base.join(loc))
                .map(|u| u.to_string())
                .map_err(|_| "invalid redirect location".to_string())?;
            if is_hard_closed_redirect(&next) {
                return Ok((404, next, String::new()));
            }
            if is_login_or_block_redirect(&next) {
                return Ok((403, next, String::new()));
            }
            current = next;
            continue;
        }
        let body = if status == 200 {
            read_limited_body(res, MAX_VERIFY_BODY_BYTES)
                .await
                .unwrap_or_default()
        } else {
            String::new()
        };
        return Ok((status, current, body));
    }
    Err("too many redirects".into())
}

pub async fn check_single_url(
    http: &reqwest::Client,
    url: &str,
    job_title: &str,
    today: NaiveDate,
    blocked_domains: &mut HashSet<String>,
) -> (PageCheckOutcome, String, Option<PageMetadata>) {
    let dom = domain_of(url);
    if !dom.is_empty() && blocked_domains.contains(&dom) {
        return (
            PageCheckOutcome::Inaccessible,
            format!("Domain {dom} blocked earlier in this run"),
            None,
        );
    }

    let (status, final_url, body) = match safe_get_following_redirects(http, url).await {
        Ok(v) => v,
        Err(e) => {
            return (PageCheckOutcome::Inaccessible, e, None);
        }
    };

    if status == 404 || status == 410 || is_hard_closed_redirect(&final_url) {
        return (
            PageCheckOutcome::Closed,
            format!("Job page returned HTTP {status} (removed or expired)"),
            None,
        );
    }

    if status != 200 {
        if !dom.is_empty() && matches!(status, 403 | 429 | 999) {
            blocked_domains.insert(dom);
        }
        return (
            PageCheckOutcome::Inaccessible,
            format!("Job page blocked or unavailable (HTTP {status})"),
            None,
        );
    }

    if looks_like_search_listing_page(&final_url) {
        return (
            PageCheckOutcome::Inaccessible,
            "Redirected to generic search or login page".into(),
            None,
        );
    }

    if has_bot_wall_or_login_signal(&body) {
        if !dom.is_empty() {
            blocked_domains.insert(dom);
        }
        return (
            PageCheckOutcome::Inaccessible,
            "Protected by login wall or anti-bot challenge".into(),
            None,
        );
    }

    let stripped = strip_html(&body);
    if has_closed_signal(job_title, &stripped) {
        return (
            PageCheckOutcome::Closed,
            "Official job page indicates vacancy is closed or filled".into(),
            None,
        );
    }

    let meta = extract_page_metadata(&body, &final_url, today);
    if meta.valid_through_expired {
        return (
            PageCheckOutcome::Closed,
            "JobPosting validThrough date has passed".into(),
            Some(meta),
        );
    }

    if !meta.has_jsonld_job && !page_mentions_job(job_title, &stripped) {
        return (
            PageCheckOutcome::Inaccessible,
            "Page loaded but did not contain clear evidence of this specific role".into(),
            Some(meta),
        );
    }

    (
        PageCheckOutcome::VerifiedOpen,
        "Live job page verified open".into(),
        Some(meta),
    )
}

fn apply_verified_metadata(job: &mut Job, meta: PageMetadata) {
    if job.posted.is_empty() && !meta.posted.is_empty() {
        job.posted = meta.posted;
    }
    if job.location.is_empty() && !meta.location.is_empty() {
        job.location = meta.location;
    }
    if job.summary.len() < 80 && meta.summary.len() > job.summary.len() {
        job.summary = meta.summary.chars().take(600).collect();
    }
    if job.apply_url.is_empty() && !meta.apply_url.is_empty() {
        job.apply_url = meta.apply_url;
    }
}

/// Verifies a job's live URLs (`apply_url` first when distinct, then `url`).
/// Never rejects a listing solely because a site blocks automated requests.
pub async fn verify_job_live(
    http: &reqwest::Client,
    job: &mut Job,
    today: NaiveDate,
    max_post_age_days: i64,
    blocked_domains: &mut HashSet<String>,
) {
    // Stage 0: deterministic closed-text check
    if has_closed_signal(&job.title, &job.summary) {
        job.status = JobStatus::Expired;
        job.verification_status = VerificationStatus::Closed;
        job.verification_note = "Closed signal found in listing text".into();
        return;
    }

    let mut urls_to_check = Vec::new();
    if !job.apply_url.trim().is_empty() && safe_http_url(&job.apply_url) {
        urls_to_check.push(job.apply_url.clone());
    }
    if safe_http_url(&job.url) && !urls_to_check.contains(&job.url) {
        urls_to_check.push(job.url.clone());
    }

    let mut any_inaccessible_note = String::new();
    for check_url in urls_to_check {
        let (outcome, note, meta) =
            check_single_url(http, &check_url, &job.title, today, blocked_domains).await;
        if let Some(m) = meta {
            apply_verified_metadata(job, m);
        }
        match outcome {
            PageCheckOutcome::Closed => {
                job.status = JobStatus::Expired;
                job.verification_status = VerificationStatus::Closed;
                job.verification_note = note;
                return;
            }
            PageCheckOutcome::VerifiedOpen => {
                job.status = JobStatus::Active;
                job.verification_status = VerificationStatus::VerifiedOpen;
                job.verification_note = note;
                let _ = refresh_date_and_freshness(job, today, max_post_age_days);
                return;
            }
            PageCheckOutcome::Inaccessible => {
                if any_inaccessible_note.is_empty() {
                    any_inaccessible_note = note;
                }
            }
        }
    }

    job.status = JobStatus::Uncertain;
    job.verification_status = VerificationStatus::Unverified;
    job.verification_note = if any_inaccessible_note.is_empty() {
        "Listing availability could not be verified".into()
    } else {
        any_inaccessible_note
    };
    let _ = refresh_date_and_freshness(job, today, max_post_age_days);
}
