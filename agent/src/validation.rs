use crate::models::{Job, JobStatus};
use crate::normalize::{is_india_or_open_remote, post_age_days, safe_http_url};
use chrono::NaiveDate;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValidationResult {
    Valid,
    InvalidUrl,
    InvalidTitle,
    SearchOrGenericPage,
    ExpiredListing,
    NonIndiaLocation,
    TooOld,
}

pub fn looks_like_search_listing_page(url: &str) -> bool {
    let u = url.to_lowercase();
    if u.contains("google.com/search")
        || u.contains("bing.com/search")
        || u.contains("duckduckgo.com/")
        || u.contains("/login")
        || u.contains("/signin")
        || u.contains("/signup")
        || u.contains("/register")
    {
        return true;
    }
    // Generic portal directory/search result pages (not individual postings)
    if (u.contains("naukri.com/") && u.contains("-jobs-in-"))
        || (u.contains("indeed.") && u.contains("/jobs?"))
        || (u.contains("glassdoor.") && u.contains("/job/") && u.contains("-srch_"))
        || (u.contains("linkedin.com/jobs/search"))
    {
        return true;
    }
    false
}

pub fn is_junk_title(title: &str) -> bool {
    let t = title.trim().to_lowercase();
    if t.len() < 3 || t.len() > 180 {
        return true;
    }
    let exact_junk = [
        "jobs",
        "careers",
        "career",
        "hiring",
        "open positions",
        "current openings",
        "search jobs",
        "job search",
        "sign in",
        "log in",
        "login",
        "404",
        "not found",
        "page not found",
        "access denied",
        "just a moment",
        "linkedin",
        "naukri",
        "indeed",
        "glassdoor",
        "foundit",
    ];
    if exact_junk.contains(&t.as_str()) {
        return true;
    }
    if t.starts_with("just a moment")
        || t.starts_with("access denied")
        || t.starts_with("404 ")
        || t.starts_with("sign in to ")
        || t.contains("security verification")
        || t.contains("captcha")
    {
        return true;
    }
    false
}

pub fn has_closed_signal(title: &str, summary: &str) -> bool {
    let combined = format!("{title} {summary}").to_lowercase();
    [
        "no longer accepting applications",
        "this job is no longer available",
        "job has expired",
        "position has been filled",
        "this position is closed",
        "this job posting has expired",
        "applications are closed",
    ]
    .iter()
    .any(|phrase| combined.contains(phrase))
}

pub fn validate_job(job: &mut Job, today: NaiveDate, max_post_age_days: i64) -> ValidationResult {
    if !safe_http_url(&job.url) {
        return ValidationResult::InvalidUrl;
    }
    if looks_like_search_listing_page(&job.url) {
        return ValidationResult::SearchOrGenericPage;
    }
    if is_junk_title(&job.title) {
        return ValidationResult::InvalidTitle;
    }
    if has_closed_signal(&job.title, &job.summary) {
        job.status = JobStatus::Expired;
        return ValidationResult::ExpiredListing;
    }
    if !is_india_or_open_remote(&job.location, &job.title, &job.summary) {
        return ValidationResult::NonIndiaLocation;
    }
    if let Some(age) = post_age_days(&job.posted, today) {
        if age > max_post_age_days {
            job.status = JobStatus::Expired;
            return ValidationResult::TooOld;
        }
    }
    ValidationResult::Valid
}
