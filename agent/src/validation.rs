use crate::models::{DateStatus, Job, JobStatus, VerificationStatus};
use crate::normalize::{is_india_or_open_remote, post_age_days, safe_http_url};
use chrono::NaiveDate;
use regex::Regex;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValidationResult {
    Valid,
    InvalidUrl,
    InvalidTitle,
    InvalidListing,
    NonJobPost,
    SearchOrGenericPage,
    ExpiredListing,
    NonIndiaLocation,
    UnknownDate,
    TooOld,
}

pub fn looks_like_search_listing_page(url: &str) -> bool {
    let u = url.trim().to_lowercase();
    if u.contains("google.com/search")
        || u.contains("bing.com/search")
        || u.contains("duckduckgo.com/")
        || u.contains("/login")
        || u.contains("/signin")
        || u.contains("/signup")
        || u.contains("/register")
        || u.contains("/authwall")
    {
        return true;
    }

    // LinkedIn collection, search, profile, company, or pulse pages (only /jobs/view/ or validated /posts/ allowed)
    if u.contains("linkedin.com/")
        && (u.contains("linkedin.com/jobs/search")
            || u.contains("linkedin.com/company/")
            || u.contains("linkedin.com/in/")
            || u.contains("linkedin.com/pulse/")
            || u.contains("linkedin.com/school/")
            || (u.contains("linkedin.com/jobs/") && !u.contains("/jobs/view/")))
    {
        return true;
    }

    // Generic portal directory/search result pages (not individual postings)
    if (u.contains("naukri.com/")
        && !u.contains("/job-listings-")
        && (u.contains("-jobs-in-") || u.contains("-jobs") || u.contains("/jobs-by-")))
        || (u.contains("indeed.")
            && (u.contains("/jobs?") || u.contains("/q-") || u.contains("/jobs-in-")))
        || (u.contains("glassdoor.")
            && (u.contains("-srch_") || !u.contains("/job-listing/"))
            && u.contains("/job/"))
        || ((u.contains("foundit.") || u.contains("monster"))
            && (u.contains("/search") || u.contains("/srp/") || u.contains("-jobs-in-")))
        || (u.contains("hirist.")
            && !u.contains("/j/")
            && (u.contains("/c/") || u.contains("/k/") || u.contains("/search")))
        || (u.contains("internshala.com/")
            && u.contains("/internships/")
            && !u.contains("/internship/detail/"))
        || u.contains("ambitionbox.com/")
        || u.contains("shine.com/job-search")
        || u.contains("timesjobs.com/candidate/job-search")
    {
        return true;
    }

    // Root /careers or /jobs landing pages without a specific requisition slug or query
    if let Ok(parsed) = reqwest::Url::parse(url.trim()) {
        let path = parsed.path().trim_end_matches('/').to_lowercase();
        if parsed.query().is_none()
            && matches!(
                path.as_str(),
                "" | "/careers" | "/career" | "/jobs" | "/openings" | "/vacancies"
            )
        {
            return true;
        }
    }

    false
}

pub fn is_junk_title(title: &str) -> bool {
    let t = title.trim().to_lowercase();
    if t.len() < 4 || t.len() > 160 {
        return true;
    }
    let exact_junk = [
        "jobs",
        "careers",
        "career",
        "hiring",
        "we are hiring",
        "we're hiring",
        "hiring alert",
        "job alert",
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
        "apply now",
        "vlsi",
        "semiconductor",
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
        || t.starts_with("we are hiring")
        || t.starts_with("we're hiring")
        || t.starts_with("join our team")
    {
        return true;
    }
    false
}

/// Detects LinkedIn posts/roundups, multi-opening aggregations, engagement bait,
/// career advice, and generic hiring announcements that are NOT single vacancies.
pub fn detect_non_job_post(title: &str, summary: &str, _url: &str) -> Option<&'static str> {
    let t = title.trim();
    let tl = t.to_lowercase();
    let combined = format!("{t} {summary}").to_lowercase();

    // Multi-role / count roundups in title (e.g. "RTL Design Intern Open Positions: 20", "1,000+ Open Roles")
    let count_roundup_re = Regex::new(
        r"(?i)(?:\b\d[\d,]*\+?\s*(?:open\s*(?:positions?|roles?|jobs?|vacancies|openings?)|jobs?|openings?|vacancies|roles?)\b|\b(?:open\s*(?:positions?|roles?|openings?|vacancies)|total\s+openings?)\s*[:\-–]\s*\d+)",
    )
    .unwrap();
    if count_roundup_re.is_match(t) {
        return Some("multi-position count or job roundup title");
    }

    // Plural directory / roundup headlines
    let roundup_re = Regex::new(
        r"(?i)\b(?:fresher\s+jobs|vlsi\s+(?:fresher\s+)?jobs|rtl\s+jobs|asic\s+jobs|semiconductor\s+jobs|jobs\s+in\s+[a-z]|openings\s+in\s+[a-z]|top\s+\d+\s+jobs|hiring\s+alert|job\s+alert|multiple\s+(?:openings|positions|roles|vacancies)|various\s+(?:openings|positions|roles))\b",
    )
    .unwrap();
    if roundup_re.is_match(t) {
        return Some("job collection or directory headline");
    }

    // Engagement bait / LinkedIn resume-drop posts
    let bait_phrases = [
        "comment \"interested\"",
        "comment 'interested'",
        "comment interested",
        "comment below",
        "drop your resume",
        "drop your cv",
        "like and share",
        "like & share",
        "tag someone",
        "follow for more",
        "share with your network",
    ];
    if bait_phrases.iter().any(|p| combined.contains(p)) {
        return Some("engagement-bait or resume-drop social post");
    }

    // Career advice / announcements / news / workshops
    let non_vacancy_topics = [
        "career advice",
        "interview questions",
        "interview preparation",
        "preparation roadmap",
        "salary guide",
        "webinar",
        "bootcamp",
        "campus placement report",
        "congratulations to",
        "thrilled to announce",
        "proud to announce",
    ];
    if non_vacancy_topics.iter().any(|p| combined.contains(p)) {
        return Some("career advice, news, or event announcement");
    }

    // Generic hiring announcement headline with no specific job role
    if matches!(
        tl.as_str(),
        "hiring freshers"
            | "urgent hiring"
            | "immediate hiring"
            | "hiring engineers"
            | "hiring vlsi engineers"
    ) {
        return Some("generic hiring announcement without a specific vacancy");
    }

    None
}

pub fn has_missing_or_generic_company(company: &str) -> bool {
    let c = company.trim().to_lowercase();
    c.is_empty()
        || matches!(
            c.as_str(),
            "unknown"
                | "confidential"
                | "various"
                | "multiple"
                | "hiring"
                | "stealth"
                | "n/a"
                | "na"
                | "none"
                | "linkedin"
                | "linkedin post"
                | "naukri"
                | "indeed"
                | "glassdoor"
                | "foundit"
                | "google alert"
                | "rss feed"
                | "company site"
        )
}

pub fn is_valid_linkedin_result(job: &Job) -> bool {
    let u = job.url.to_lowercase();
    if !u.contains("linkedin.com/posts") && !u.contains("linkedin.com/feed") {
        return true;
    }
    if has_missing_or_generic_company(&job.company) {
        return false;
    }
    let has_external_apply = !job.apply_url.trim().is_empty()
        && !job.apply_url.to_lowercase().contains("linkedin.com/posts")
        && !job.apply_url.to_lowercase().contains("linkedin.com/feed");
    let has_contact_or_req = !job.recruiter_email.is_empty() || !job.requisition_id.is_empty();
    let has_substantive_details = job.summary.trim().len() >= 45 && !job.location.trim().is_empty();

    has_external_apply || has_contact_or_req || has_substantive_details
}

pub fn has_closed_signal(title: &str, summary: &str) -> bool {
    let combined = format!("{title} {summary}").to_lowercase();
    [
        "no longer accepting applications",
        "this job is no longer available",
        "job no longer available",
        "job is no longer available",
        "position is no longer available",
        "no longer open",
        "job has expired",
        "job expired",
        "this job posting has expired",
        "posting has expired",
        "position has been filled",
        "position filled",
        "role has been filled",
        "this position is closed",
        "vacancy closed",
        "applications are closed",
        "applications closed",
        "application closed",
        "requisition cancelled",
        "requisition canceled",
        "requisition closed",
        "job removed",
        "this job has been removed",
        "posting has been removed",
        "couldn't find that job",
        "could not find that job",
    ]
    .iter()
    .any(|phrase| combined.contains(phrase))
}

pub fn has_bot_wall_or_login_signal(text: &str) -> bool {
    let lower = text.to_lowercase();
    [
        "cf-challenge",
        "cf_chl_opt",
        "verify you are human",
        "captcha",
        "hcaptcha",
        "recaptcha",
        "turnstile",
        "authwall",
        "sign in to view",
        "log in to view",
        "join linkedin",
        "access denied",
        "just a moment...",
        "enable javascript and cookies to continue",
    ]
    .iter()
    .any(|p| lower.contains(p))
}

/// Central strict posting-date and freshness filter (Asia/Kolkata).
/// Accepts ONLY jobs with a verified posting date within `max_post_age_days` (15 days).
/// Rejects unknown/missing/ambiguous dates (`UnknownDate`) and older listings (`TooOld`).
pub fn refresh_date_and_freshness(
    job: &mut Job,
    today: NaiveDate,
    max_post_age_days: i64,
) -> ValidationResult {
    match post_age_days(&job.posted, today) {
        Some(age) if age <= max_post_age_days => {
            job.date_status = DateStatus::VerifiedRecent;
            ValidationResult::Valid
        }
        Some(_) => {
            job.date_status = DateStatus::Older;
            job.status = JobStatus::Expired;
            job.verification_status = VerificationStatus::Closed;
            job.verification_note = format!("Posted more than {max_post_age_days} days ago");
            ValidationResult::TooOld
        }
        None => {
            job.date_status = DateStatus::DateUnknown;
            ValidationResult::UnknownDate
        }
    }
}

pub fn validate_listing_without_date(job: &mut Job) -> ValidationResult {
    if !safe_http_url(&job.url) {
        return ValidationResult::InvalidUrl;
    }
    if is_junk_title(&job.title) {
        return ValidationResult::InvalidTitle;
    }
    if looks_like_search_listing_page(&job.url) {
        return ValidationResult::SearchOrGenericPage;
    }
    if detect_non_job_post(&job.title, &job.summary, &job.url).is_some() {
        return ValidationResult::NonJobPost;
    }
    if has_closed_signal(&job.title, &job.summary) {
        job.status = JobStatus::Expired;
        job.verification_status = VerificationStatus::Closed;
        job.verification_note = "Closed/expired signal found in listing text".into();
        return ValidationResult::ExpiredListing;
    }
    if !is_india_or_open_remote(&job.location, &job.title, &job.summary) {
        return ValidationResult::NonIndiaLocation;
    }
    if has_missing_or_generic_company(&job.company) {
        return ValidationResult::InvalidListing;
    }
    if job.summary.trim().len() < 10 {
        return ValidationResult::InvalidListing;
    }
    if !is_valid_linkedin_result(job) {
        return ValidationResult::NonJobPost;
    }
    ValidationResult::Valid
}

#[cfg(test)]
pub fn validate_job(job: &mut Job, today: NaiveDate, max_post_age_days: i64) -> ValidationResult {
    let base = validate_listing_without_date(job);
    if base != ValidationResult::Valid {
        return base;
    }
    refresh_date_and_freshness(job, today, max_post_age_days)
}
