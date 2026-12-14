use crate::models::JobCandidate;
use chrono::{DateTime, Duration, NaiveDate};
use chrono_tz::Asia::Kolkata;
use regex::Regex;
use serde_json::Value;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

pub fn safe_http_url(value: &str) -> bool {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.len() > 2048 {
        return false;
    }
    let Ok(url) = reqwest::Url::parse(trimmed) else {
        return false;
    };
    matches!(url.scheme(), "http" | "https")
        && url.host_str().is_some()
        && url.username().is_empty()
        && url.password().is_none()
}

pub fn is_allowed_alert_feed(value: &str) -> bool {
    let trimmed = value.trim();
    if trimmed.len() > 2048 {
        return false;
    }
    let Ok(url) = reqwest::Url::parse(trimmed) else {
        return false;
    };
    url.scheme() == "https"
        && url.host_str() == Some("www.google.com")
        && url.path().starts_with("/alerts/feeds/")
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
}

pub fn is_safe_https_url(value: &str) -> bool {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.len() > 2048 {
        return false;
    }
    let Ok(url) = reqwest::Url::parse(trimmed) else {
        return false;
    };
    let Some(host) = url.host_str() else {
        return false;
    };
    let lower_host = host.to_lowercase();
    if lower_host == "localhost"
        || lower_host.ends_with(".local")
        || lower_host.starts_with("127.")
        || lower_host.starts_with("10.")
        || lower_host.starts_with("192.168.")
        || lower_host == "::1"
    {
        return false;
    }
    url.scheme() == "https" && url.username().is_empty() && url.password().is_none()
}

pub fn canonicalize_url(value: &str) -> String {
    let trimmed = value.trim();
    let Ok(mut url) = reqwest::Url::parse(trimmed) else {
        return trimmed
            .trim_end_matches('/')
            .split('#')
            .next()
            .unwrap_or(trimmed)
            .to_lowercase();
    };
    url.set_fragment(None);
    if let Some(host) = url.host_str().map(str::to_lowercase) {
        let _ = url.set_host(Some(&host));
    }
    let stripped_pairs: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(k, _)| {
            let kl = k.to_lowercase();
            !(kl.starts_with("utm_")
                || matches!(
                    kl.as_str(),
                    "trk"
                        | "trkinfo"
                        | "refid"
                        | "trackingid"
                        | "gh_src"
                        | "fbclid"
                        | "gclid"
                        | "mc_cid"
                        | "mc_eid"
                        | "icid"
                        | "ref"
                        | "lever-source"
                        | "lever-origin"
                        | "ashby_jid"
                        | "ebp"
                        | "recommendedflavor"
                        | "currentjobid"
                        | "src"
                        | "xp"
                        | "sid"
                ))
        })
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    if stripped_pairs.is_empty() {
        url.set_query(None);
    } else {
        let mut ser = url.query_pairs_mut();
        ser.clear();
        for (k, v) in stripped_pairs {
            ser.append_pair(&k, &v);
        }
    }
    let path = url.path().to_string();
    if path.len() > 1 && path.ends_with('/') {
        url.set_path(path.trim_end_matches('/'));
    }
    url.to_string()
}

pub fn job_id(url: &str) -> String {
    let norm = canonicalize_url(url).to_lowercase();
    let mut h = DefaultHasher::new();
    norm.hash(&mut h);
    format!("{:x}", h.finish())
}

pub fn normalize_company_name(company: &str) -> String {
    let c = company.trim().to_lowercase();
    let cleaned = Regex::new(
        r"\b(inc\.?|llc|ltd\.?|limited|pvt\.?|private|corp\.?|corporation|technologies|technology|semiconductor|semiconductors|india)\b",
    )
    .unwrap()
    .replace_all(&c, " ");
    Regex::new(r"[^a-z0-9]+")
        .unwrap()
        .replace_all(&cleaned, " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn normalize_title_key(title: &str) -> String {
    let t = title.trim().to_lowercase();
    Regex::new(r"[^a-z0-9]+")
        .unwrap()
        .replace_all(&t, " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Returns a deduplication key `(title, company)` only when company is known and non-generic.
pub fn dedup_title_company_key(title: &str, company: &str) -> Option<String> {
    let nc = normalize_company_name(company);
    if nc.is_empty()
        || matches!(
            nc.as_str(),
            "unknown" | "confidential" | "hiring" | "various" | "multiple" | "stealth"
        )
    {
        return None;
    }
    let nt = normalize_title_key(title);
    if nt.is_empty() {
        return None;
    }
    Some(format!("{nt}|{nc}"))
}

pub fn normalize_city_key(location: &str) -> String {
    let l = location.trim().to_lowercase();
    if l.is_empty() || l == "india" {
        return String::new();
    }
    let aliases = [
        ("bengaluru", "bengaluru"),
        ("bangalore", "bengaluru"),
        ("hyderabad", "hyderabad"),
        ("ahmedabad", "ahmedabad"),
        ("gandhinagar", "gandhinagar"),
        ("vadodara", "vadodara"),
        ("surat", "surat"),
        ("sanand", "sanand"),
        ("dholera", "dholera"),
        ("pune", "pune"),
        ("noida", "noida"),
        ("gurugram", "gurugram"),
        ("gurgaon", "gurugram"),
        ("chennai", "chennai"),
        ("mumbai", "mumbai"),
        ("delhi", "delhi"),
        ("kolkata", "kolkata"),
        ("kochi", "kochi"),
        ("chandigarh", "chandigarh"),
        ("remote", "remote"),
    ];
    for (needle, norm) in aliases {
        if has_word(&l, needle) {
            return norm.to_string();
        }
    }
    String::new()
}

pub fn dedup_company_title_location_key(
    title: &str,
    company: &str,
    location: &str,
) -> Option<String> {
    let base = dedup_title_company_key(title, company)?;
    let city = normalize_city_key(location);
    if city.is_empty() {
        None
    } else {
        Some(format!("{base}|{city}"))
    }
}

pub fn extract_requisition_id(url: &str, title: &str, summary: &str) -> String {
    let u = url.trim();
    let patterns = [
        r"(?i)greenhouse\.io/[^/]+/jobs/(\d{5,15})",
        r"(?i)[?&]gh_jid=(\d{5,15})",
        r"(?i)jobs\.lever\.co/[^/]+/([0-9a-f-]{8,36})",
        r"(?i)jobs\.ashbyhq\.com/[^/]+/([0-9a-f-]{8,36})",
        r"(?i)jobs\.smartrecruiters\.com/[^/]+/(\d{6,20})",
        r"(?i)linkedin\.com/(?:comm/)?jobs/view/(?:[^/?]+-)?(\d{7,15})",
        r"(?i)[/_-]((?:JR|REQ|R)\d{4,12})\b",
    ];
    for pat in patterns {
        if let Some(c) = Regex::new(pat).unwrap().captures(u) {
            return c[1].to_uppercase();
        }
    }
    let combined = format!("{title} {summary}");
    let text_re = Regex::new(
        r"(?i)\b(?:req(?:uisition)?\s*(?:id|no\.?|number|#)?|job\s*(?:id|req))\s*[:#-]\s*([A-Z0-9][A-Z0-9_-]{3,20})\b",
    )
    .unwrap();
    if let Some(c) = text_re.captures(&combined) {
        return c[1].to_uppercase();
    }
    String::new()
}

pub fn dedup_company_req_key(company: &str, req_id: &str) -> Option<String> {
    let nc = normalize_company_name(company);
    let req = req_id.trim().to_lowercase();
    if nc.is_empty()
        || req.is_empty()
        || matches!(nc.as_str(), "unknown" | "confidential" | "hiring")
    {
        return None;
    }
    Some(format!("{nc}|req:{req}"))
}

pub fn is_official_job_url(url: &str) -> bool {
    let u = url.to_lowercase();
    if u.contains("linkedin.com")
        || u.contains("naukri.")
        || u.contains("indeed.")
        || u.contains("foundit.")
        || u.contains("glassdoor.")
        || u.contains("hirist.")
        || u.contains("adzuna.")
        || u.contains("jooble.")
        || u.contains("google.com")
    {
        return false;
    }
    true
}

pub fn source_priority(source: &str, url: &str) -> u8 {
    let s = source.to_lowercase();
    let u = url.to_lowercase();
    if s.contains("greenhouse")
        || s.contains("lever")
        || s.contains("ashby")
        || s.contains("smartrecruiters")
        || s.contains("workday")
        || u.contains("greenhouse.io")
        || u.contains("lever.co")
        || u.contains("ashbyhq.com")
        || u.contains("smartrecruiters.com")
        || u.contains("myworkdayjobs.com")
    {
        return 5;
    }
    if s.contains("career page") || s == "company site" {
        return 4;
    }
    if s.contains("remotive")
        || s.contains("himalayas")
        || s.contains("arbeitnow")
        || s.contains("naukri")
        || s.contains("hirist")
        || s.contains("foundit")
        || s.contains("instahyre")
    {
        return 3;
    }
    if s.contains("adzuna")
        || s.contains("jooble")
        || s.contains("indeed")
        || s.contains("glassdoor")
        || s.contains("wellfound")
    {
        return 2;
    }
    if s == "linkedin" || s.contains("google alert") || s.contains("rss") {
        return 1;
    }
    if s.contains("linkedin post")
        || u.contains("linkedin.com/posts")
        || u.contains("linkedin.com/feed")
    {
        return 0;
    }
    2
}

pub fn source_from_url(url: &str) -> String {
    let u = url.to_lowercase();
    let map = [
        ("boards.greenhouse.io", "Greenhouse"),
        ("job-boards.greenhouse.io", "Greenhouse"),
        ("greenhouse.io", "Greenhouse"),
        ("jobs.lever.co", "Lever"),
        ("lever.co", "Lever"),
        ("jobs.ashbyhq.com", "Ashby"),
        ("ashbyhq.com", "Ashby"),
        ("jobs.smartrecruiters.com", "SmartRecruiters"),
        ("smartrecruiters.com", "SmartRecruiters"),
        ("myworkdayjobs.com", "Workday"),
        ("workday", "Workday"),
        ("linkedin.com/posts", "LinkedIn post"),
        ("linkedin.com/feed", "LinkedIn post"),
        ("linkedin.", "LinkedIn"),
        ("naukri.", "Naukri"),
        ("indeed.", "Indeed"),
        ("foundit.", "Foundit"),
        ("monster", "Foundit (Monster)"),
        ("instahyre.", "Instahyre"),
        ("glassdoor.", "Glassdoor"),
        ("hirist.", "Hirist"),
        ("wellfound.", "Wellfound"),
        ("remotive.com", "Remotive"),
        ("himalayas.app", "Himalayas"),
        ("arbeitnow.com", "Arbeitnow"),
        ("jobicy.com", "Jobicy"),
        ("adzuna.", "Adzuna"),
        ("jooble.", "Jooble"),
        ("weworkremotely.", "We Work Remotely"),
        ("remoteok.", "RemoteOK"),
        ("cutshort.", "Cutshort"),
        ("shine.", "Shine"),
        ("timesjobs.", "TimesJobs"),
        ("freshersworld", "Freshersworld"),
    ];
    for (k, v) in map {
        if u.contains(k) {
            return v.to_string();
        }
    }
    "Company site".to_string()
}

pub fn decode_html_entities(s: &str) -> String {
    let mut t = s
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&nbsp;", " ")
        .replace("&ndash;", "-")
        .replace("&mdash;", "—")
        .replace("&bull;", "•")
        .replace("&rsquo;", "'")
        .replace("&lsquo;", "'")
        .replace("&rdquo;", "\"")
        .replace("&ldquo;", "\"");

    let dec_re = Regex::new(r"&#(\d+);").unwrap();
    t = dec_re
        .replace_all(&t, |caps: &regex::Captures| {
            caps[1]
                .parse::<u32>()
                .ok()
                .and_then(char::from_u32)
                .map(|c| c.to_string())
                .unwrap_or_default()
        })
        .into_owned();

    let hex_re = Regex::new(r"&#[xX]([0-9a-fA-F]+);").unwrap();
    t = hex_re
        .replace_all(&t, |caps: &regex::Captures| {
            u32::from_str_radix(&caps[1], 16)
                .ok()
                .and_then(char::from_u32)
                .map(|c| c.to_string())
                .unwrap_or_default()
        })
        .into_owned();
    t
}

pub fn strip_html(s: &str) -> String {
    let tag_re = Regex::new(r"<[^>]+>").unwrap();
    // Run entity decode before and after tag stripping to handle double-encoded RSS HTML cleanly.
    let decoded = decode_html_entities(s);
    let no_tags = tag_re.replace_all(&decoded, " ");
    let decoded2 = decode_html_entities(&no_tags);
    let no_tags2 = tag_re.replace_all(&decoded2, " ");
    let collapsed = no_tags2.split_whitespace().collect::<Vec<_>>().join(" ");
    Regex::new(r" ([:,.!?;])")
        .unwrap()
        .replace_all(&collapsed, "$1")
        .to_string()
}

/// Pull the first {...} JSON object out of a model reply (handles ```json fences and <think> tags).
pub fn parse_json_loose(text: &str) -> Option<Value> {
    let t = Regex::new(r"(?s)<think>.*?</think>")
        .unwrap()
        .replace_all(text, "")
        .to_string();
    let t = t.replace("```json", "").replace("```", "");
    let start = t.find('{')?;
    let end = t.rfind('}')?;
    if end <= start {
        return None;
    }
    serde_json::from_str(&t[start..=end]).ok()
}

/// Removes Indian mobile numbers (e.g. "+91 90000 12345", "Phone: 9000012345") from text.
pub fn scrub_phone(text: &str) -> String {
    let phone_re = Regex::new(
        r"(?i)(phone|mobile|mob|ph|tel)?\s*[:.-]?\s*(\+?91[\s-]*)?\b[6-9]\d{4}[\s-]?\d{5}\b",
    )
    .unwrap();
    if !phone_re.is_match(text) {
        return text.to_string();
    }
    let t = phone_re.replace_all(text, "").to_string();
    let t = Regex::new(r"\|\s*\|")
        .unwrap()
        .replace_all(&t, "|")
        .to_string();
    let t = Regex::new(r",\s*,")
        .unwrap()
        .replace_all(&t, ",")
        .to_string();
    Regex::new(r"(?m)^[\s,|\-]+$\n?")
        .unwrap()
        .replace_all(&t, "")
        .trim()
        .to_string()
}

/// Case-insensitive word/term matching. Safe for mixed-case terms, acronyms, and symbols.
pub fn has_word(text: &str, word: &str) -> bool {
    let hay = text.to_lowercase();
    let needle = word.trim().to_lowercase();
    if needle.is_empty() {
        return false;
    }
    if needle
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == ' ')
    {
        Regex::new(&format!(r"\b{}\b", regex::escape(&needle)))
            .map(|re| re.is_match(&hay))
            .unwrap_or(false)
    } else {
        // Use non-alphanumeric boundary around symbol-containing terms (e.g. "c++", "system-on-chip")
        let pattern = format!(r"(?:^|[^a-z0-9]){}(?:$|[^a-z0-9])", regex::escape(&needle));
        Regex::new(&pattern)
            .map(|re| re.is_match(&hay))
            .unwrap_or_else(|_| hay.contains(&needle))
    }
}

pub fn valid_email(e: &str) -> bool {
    Regex::new(r"^[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}$")
        .unwrap()
        .is_match(e.trim())
}

pub fn find_email(text: &str) -> String {
    Regex::new(r"[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}")
        .unwrap()
        .find(text)
        .map(|m| m.as_str().to_string())
        .unwrap_or_default()
}

/// Cleans portal suffixes and extracts company names from common title patterns.
pub fn tidy_title(title: &str, company: &str) -> (String, String) {
    let t = strip_html(title);
    let t = t.trim();
    let mut comp = strip_html(company).trim().to_string();

    if let Some(c) = Regex::new(r"(?i)^(.+?)\s+job\s+at\s+(.+?)\s*[-–|]\s*Instahyre$")
        .unwrap()
        .captures(t)
    {
        return (c[1].trim().to_string(), c[2].trim().to_string());
    }
    if let Some(c) = Regex::new(r"(?i)^(.+?)\s+hiring\s+(.+?)\s+Job\s+in\s+.+$")
        .unwrap()
        .captures(t)
    {
        return (c[2].trim().to_string(), c[1].trim().to_string());
    }

    let cleaned = Regex::new(
        r"(?i)\s*[|–-]\s*(LinkedIn|Naukri\.com|Naukri|Indeed|Glassdoor|Instahyre|Foundit|Shine\.com|TimesJobs|Cutshort|Hirist|Greenhouse|Lever|Ashby|Workday|SmartRecruiters|Job\s+Alert|Google\s+Alert)\s*$",
    )
    .unwrap()
    .replace(t, "")
    .trim()
    .to_string();

    if comp.is_empty() || comp.eq_ignore_ascii_case("unknown") {
        if let Some(c) = Regex::new(r"^(.+?)\s+at\s+([A-Z][A-Za-z0-9&.\- ]{1,50})$")
            .unwrap()
            .captures(&cleaned)
        {
            return (c[1].trim().to_string(), c[2].trim().to_string());
        }
        if let Some(c) = Regex::new(r"^([A-Z][A-Za-z0-9&.\- ]{1,40})\s+-\s+(.+)$")
            .unwrap()
            .captures(&cleaned)
        {
            let left = c[1].trim();
            let right = c[2].trim();
            let left_l = left.to_lowercase();
            let right_l = right.to_lowercase();
            let role_words = [
                "engineer",
                "intern",
                "designer",
                "architect",
                "trainee",
                "apprentice",
                "developer",
                "analyst",
                "specialist",
                "lead",
            ];
            let left_is_role = role_words.iter().any(|w| left_l.contains(w));
            let right_is_role = role_words.iter().any(|w| right_l.contains(w));
            if !left_is_role && right_is_role {
                comp = left.to_string();
                return (right.to_string(), comp);
            } else if left_is_role && !right_is_role && right.len() <= 40 {
                comp = right.to_string();
                return (left.to_string(), comp);
            }
        }
    }

    (cleaned, comp)
}

pub fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(if b[i] == b'+' { b' ' } else { b[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

pub fn parse_date_to_ist(raw: &str) -> Option<NaiveDate> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
        return Some(dt.with_timezone(&Kolkata).date_naive());
    }
    if let Ok(dt) = DateTime::parse_from_rfc2822(trimmed) {
        return Some(dt.with_timezone(&Kolkata).date_naive());
    }
    let lower = trimmed.to_lowercase();
    if lower.len() >= 10 {
        if let Ok(d) = NaiveDate::parse_from_str(&lower[..10], "%Y-%m-%d") {
            return Some(d);
        }
    }
    if let Some(m) = Regex::new(r"\b(\d{4})-(\d{2})-(\d{2})\b")
        .unwrap()
        .captures(&lower)
    {
        if let Some(d) = NaiveDate::from_ymd_opt(
            m[1].parse().unwrap_or(0),
            m[2].parse().unwrap_or(0),
            m[3].parse().unwrap_or(0),
        ) {
            return Some(d);
        }
    }
    let cleaned = lower
        .replace(',', " ")
        .replace("posted on", "")
        .replace("posted", "")
        .replace("updated on", "")
        .replace("published", "");
    let cleaned = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    for f in [
        "%d/%m/%Y", "%d-%m-%Y", "%m/%d/%Y", "%d %b %Y", "%d %B %Y", "%b %d %Y", "%B %d %Y",
    ] {
        if let Ok(d) = NaiveDate::parse_from_str(&cleaned, f) {
            return Some(d);
        }
    }
    if let Some(m) = Regex::new(r"\b(\d{1,2})[/-](\d{1,2})[/-](\d{4})\b")
        .unwrap()
        .captures(&lower)
    {
        let a: u32 = m[1].parse().unwrap_or(0);
        let b: u32 = m[2].parse().unwrap_or(0);
        let y: i32 = m[3].parse().unwrap_or(0);
        if let Some(d) = NaiveDate::from_ymd_opt(y, b, a) {
            return Some(d);
        }
        // Fallback for US MM/DD/YYYY when second component > 12
        if let Some(d) = NaiveDate::from_ymd_opt(y, a, b) {
            return Some(d);
        }
    }
    None
}

/// How many days ago a job was posted. Returns `None` when unknown, ambiguous, or invalid.
pub fn post_age_days(posted: &str, today: NaiveDate) -> Option<i64> {
    let t = posted.trim().to_lowercase();
    if t.is_empty()
        || matches!(
            t.as_str(),
            "unknown" | "date unknown" | "n/a" | "na" | "none" | "tbd"
        )
    {
        return None;
    }
    if let Some(d) = parse_date_to_ist(&t) {
        let diff = (today - d).num_days();
        if diff < -2 {
            // Reject obviously bogus far-future dates rather than clamping to 0
            return None;
        }
        return Some(diff.max(0));
    }
    if [
        "today",
        "just now",
        "just posted",
        "few hours",
        "hours ago",
        "hour ago",
        "hr ago",
        "hrs ago",
        "minutes ago",
        "min ago",
        "active today",
        "an hour ago",
    ]
    .iter()
    .any(|w| t.contains(w))
    {
        return Some(0);
    }
    if t.contains("yesterday") || Regex::new(r"\b(a|one)\s+day\s+ago\b").unwrap().is_match(&t) {
        return Some(1);
    }
    let re = Regex::new(r"(\d+)\s*\+?\s*(day|week|month|year|d|w|mo|yr)s?\b").unwrap();
    if let Some(c) = re.captures(&t) {
        let n: i64 = c[1].parse().unwrap_or(0);
        return Some(match &c[2] {
            "day" | "d" => n,
            "week" | "w" => n * 7,
            "month" | "mo" => n * 30,
            _ => n * 365,
        });
    }
    if Regex::new(r"\b(a|one)\s+(week|month|year)\s+ago\b")
        .unwrap()
        .is_match(&t)
    {
        return Some(if t.contains("week") {
            7
        } else if t.contains("month") {
            30
        } else {
            365
        });
    }
    None
}

pub fn normalize_posted_date(posted: &str, today: NaiveDate) -> String {
    if let Some(age) = post_age_days(posted, today) {
        (today - Duration::days(age)).format("%Y-%m-%d").to_string()
    } else {
        String::new()
    }
}

pub fn find_posted(text: &str) -> String {
    // Only extract explicit posting-date phrases; avoid false positives like "apply today".
    Regex::new(
        r"(?i)((?:posted|published|updated|active)\s*(?:on|:)?\s*(?:\d{4}-\d{2}-\d{2}|today|yesterday)|\b\d+\+?\s*(?:day|week|month|year|hour|hr)s?\s+ago\b|\b(?:a|one|an)\s+(?:day|week|month|hour)\s+ago\b|\b\d+\+?[dw]\s+ago\b|\bjust\s+posted\b)",
    )
    .unwrap()
    .find(text)
    .map(|m| m.as_str().to_string())
    .unwrap_or_default()
}

pub fn detect_employment_type(title: &str, text: &str, explicit: &str) -> String {
    let e = explicit.trim().to_lowercase();
    if !e.is_empty() {
        if e.contains("intern") {
            return "Internship".into();
        }
        if e.contains("apprentice") {
            return "Apprenticeship".into();
        }
        if e.contains("contract") || e.contains("temp") {
            return "Contract".into();
        }
        if e.contains("part") {
            return "Part-time".into();
        }
        if e.contains("full") || e.contains("permanent") || e.contains("regular") {
            return "Full-time".into();
        }
    }
    let combined = format!("{title} {text}").to_lowercase();
    let title_l = title.to_lowercase();
    if title_l.contains("intern") || has_word(&combined, "internship") {
        return "Internship".into();
    }
    if title_l.contains("apprentice") || has_word(&combined, "apprenticeship") {
        return "Apprenticeship".into();
    }
    if title_l.contains("trainee")
        || title_l.contains("graduate engineer")
        || has_word(&combined, "graduate trainee")
    {
        return "Graduate / Full-time".into();
    }
    if has_word(&combined, "contract") || has_word(&combined, "freelance") {
        return "Contract".into();
    }
    if has_word(&combined, "full-time") || has_word(&combined, "full time") {
        return "Full-time".into();
    }
    String::new()
}

/// Parse experience bounds (min_years, max_years) from title/summary if clearly mentioned.
pub fn parse_experience_range(text: &str) -> Option<(f32, f32)> {
    let lower = text.to_lowercase();
    if let Some(c) = Regex::new(r"\b(\d{1,2})\s*(?:-|to|–)\s*(\d{1,2})\s*\+?\s*(?:years?|yrs?)\b")
        .unwrap()
        .captures(&lower)
    {
        let min: f32 = c[1].parse().ok()?;
        let max: f32 = c[2].parse().ok()?;
        return Some((min, max.max(min)));
    }
    if let Some(c) = Regex::new(r"\b(\d{1,2})\s*\+?\s*(?:years?|yrs?)(?:\s+of\s+experience)?\b")
        .unwrap()
        .captures(&lower)
    {
        let min: f32 = c[1].parse().ok()?;
        return Some((min, min));
    }
    if has_word(&lower, "fresher")
        || has_word(&lower, "freshers")
        || has_word(&lower, "entry level")
        || has_word(&lower, "entry-level")
        || has_word(&lower, "new grad")
        || has_word(&lower, "graduate engineer trainee")
        || has_word(&lower, "graduate apprentice")
        || has_word(&lower, "intern")
        || has_word(&lower, "internship")
        || has_word(&lower, "0 year")
        || has_word(&lower, "0 years")
    {
        return Some((0.0, 1.0));
    }
    None
}

pub fn extract_experience_label(title: &str, summary: &str, explicit: &str) -> String {
    if !explicit.trim().is_empty() {
        return explicit.trim().to_string();
    }
    let combined = format!("{title} {summary}");
    let lower = combined.to_lowercase();
    if let Some(c) = Regex::new(r"\b(\d{1,2})\s*(?:-|to|–)\s*(\d{1,2})\s*\+?\s*(?:years?|yrs?)\b")
        .unwrap()
        .captures(&lower)
    {
        return format!("{}-{} years", &c[1], &c[2]);
    }
    if let Some(c) = Regex::new(r"\b(\d{1,2})\s*\+\s*(?:years?|yrs?)\b")
        .unwrap()
        .captures(&lower)
    {
        return format!("{}+ years", &c[1]);
    }
    if let Some(c) = Regex::new(r"\b(\d{1,2})\s*(?:years?|yrs?)\b")
        .unwrap()
        .captures(&lower)
    {
        return format!("{} years", &c[1]);
    }
    if title.to_lowercase().contains("intern") || has_word(&lower, "internship") {
        return "Intern / Fresher".into();
    }
    if has_word(&lower, "apprentice") {
        return "Apprentice / Fresher".into();
    }
    if has_word(&lower, "fresher")
        || has_word(&lower, "new grad")
        || has_word(&lower, "graduate engineer")
        || has_word(&lower, "entry level")
        || has_word(&lower, "entry-level")
    {
        return "Fresher / Graduate (0-1 yr)".into();
    }
    String::new()
}

pub fn classify_role_category(title: &str, summary: &str) -> String {
    let t = title.to_lowercase();
    let s = format!("{title} {summary}").to_lowercase();

    if t.contains("physical design")
        || t.contains("pd ")
        || t.ends_with(" pd")
        || has_word(&t, "sta")
        || has_word(&t, "cts")
        || has_word(&t, "pnr")
        || has_word(&t, "layout")
    {
        return "Physical Design".into();
    }
    if t.contains("verification")
        || t.contains("dv ")
        || has_word(&t, "dv")
        || has_word(&t, "uvm")
        || has_word(&t, "formal verification")
    {
        return "Design Verification".into();
    }
    if t.contains("fpga") {
        return "FPGA Design & Verification".into();
    }
    if t.contains("rtl") || has_word(&t, "rtl") {
        return "RTL Design".into();
    }
    if t.contains("asic") || has_word(&t, "asic") {
        return "ASIC Design".into();
    }
    if t.contains("trainee")
        || t.contains("apprentice")
        || t.contains("graduate")
        || t.contains("intern")
    {
        return "Graduate / Trainee / Intern".into();
    }
    if has_word(&s, "physical design") || has_word(&s, "floorplanning") || has_word(&s, "openlane")
    {
        return "Physical Design".into();
    }
    if has_word(&s, "design verification") || has_word(&s, "functional verification") {
        return "Design Verification".into();
    }
    if has_word(&s, "fpga") || has_word(&s, "vivado") || has_word(&s, "quartus") {
        return "FPGA Design & Verification".into();
    }
    if has_word(&s, "rtl") || has_word(&s, "verilog") || has_word(&s, "digital design") {
        return "RTL / Digital Design".into();
    }
    if has_word(&s, "asic")
        || has_word(&s, "vlsi")
        || has_word(&s, "semiconductor")
        || has_word(&s, "silicon")
    {
        return "Semiconductor Engineering".into();
    }
    "Semiconductor / ECE".into()
}

pub fn normalize_location(loc: &str, text: &str) -> String {
    let cleaned = strip_html(loc).trim().to_string();
    if !cleaned.is_empty() && !cleaned.eq_ignore_ascii_case("unknown") {
        // Normalize "Bangalore" wording gently while keeping original detail
        return cleaned;
    }
    let lower = text.to_lowercase();
    let known = [
        ("ahmedabad", "Ahmedabad, Gujarat"),
        ("gandhinagar", "Gandhinagar, Gujarat"),
        ("vadodara", "Vadodara, Gujarat"),
        ("surat", "Surat, Gujarat"),
        ("gujarat", "Gujarat"),
        ("bengaluru", "Bengaluru"),
        ("bangalore", "Bengaluru"),
        ("hyderabad", "Hyderabad"),
        ("pune", "Pune"),
        ("noida", "Noida"),
        ("gurugram", "Gurugram"),
        ("gurgaon", "Gurugram"),
        ("chennai", "Chennai"),
        ("remote", "Remote"),
        ("india", "India"),
    ];
    for (needle, label) in known {
        if has_word(&lower, needle) {
            return label.to_string();
        }
    }
    String::new()
}

/// Checks whether a job location is in India or an India-compatible remote role.
/// Drops explicitly foreign on-site roles (US/EU/APAC non-India) from global ATS boards.
pub fn is_india_or_open_remote(location: &str, title: &str, summary: &str) -> bool {
    let loc_l = location.to_lowercase();
    let combined = format!("{location} {title} {summary}").to_lowercase();

    let india_markers = [
        "india",
        "ahmedabad",
        "gandhinagar",
        "gujarat",
        "bengaluru",
        "bangalore",
        "hyderabad",
        "pune",
        "noida",
        "gurugram",
        "gurgaon",
        "delhi",
        "ncr",
        "chennai",
        "mumbai",
        "kochi",
        "thiruvananthapuram",
        "chandigarh",
        "mohali",
        "kolkata",
        "indore",
        "jaipur",
        "vadodara",
        "surat",
        "sanand",
        "dholera",
    ];
    if india_markers
        .iter()
        .any(|m| has_word(&loc_l, m) || has_word(&combined, m))
    {
        return true;
    }

    let foreign_only_markers = [
        "united states",
        "usa",
        "u.s.",
        "us only",
        "california",
        "santa clara",
        "san jose",
        "austin",
        "texas",
        "seattle",
        "boston",
        "new york",
        "toronto",
        "canada",
        "united kingdom",
        "london",
        "cambridge, uk",
        "germany",
        "munich",
        "berlin",
        "france",
        "ireland",
        "netherlands",
        "eindhoven",
        "israel",
        "tel aviv",
        "taiwan",
        "taipei",
        "hsinchu",
        "singapore",
        "malaysia",
        "penang",
        "japan",
        "tokyo",
        "china",
        "shanghai",
        "korea",
        "seoul",
        "poland",
        "sweden",
        "eu only",
        "emea only",
    ];

    if loc_l.contains("remote") {
        // Keep remote only if it doesn't explicitly restrict to a foreign country/region
        return !foreign_only_markers
            .iter()
            .any(|m| loc_l.contains(m) || has_word(&combined, m));
    }

    if loc_l.is_empty() {
        return !foreign_only_markers.iter().any(|m| has_word(&combined, m));
    }

    false
}

pub fn build_job_base(c: JobCandidate, today: NaiveDate) -> crate::models::Job {
    use crate::models::{DateStatus, JobStatus, VerificationStatus};

    let url = canonicalize_url(&c.url);
    let apply_url = if c.apply_url.trim().is_empty() {
        if is_official_job_url(&url) && safe_http_url(&url) {
            url.clone()
        } else {
            String::new()
        }
    } else {
        canonicalize_url(&c.apply_url)
    };
    let (title, company) = tidy_title(&c.title, &c.company);
    let summary = strip_html(&c.summary);
    let location = normalize_location(&c.location, &format!("{title} {summary}"));
    let posted = normalize_posted_date(&c.posted, today);
    let mut email = c.email.trim().to_string();
    if !valid_email(&email) {
        email = find_email(&summary);
    }
    let employment_type = detect_employment_type(&title, &summary, &c.employment_type);
    let experience = extract_experience_label(&title, &summary, &c.experience);
    let role_category = classify_role_category(&title, &summary);
    let source = if c.source.trim().is_empty() {
        source_from_url(&url)
    } else {
        c.source.clone()
    };
    let requisition_id = if !c.requisition_id.trim().is_empty() {
        c.requisition_id.trim().to_uppercase()
    } else {
        let from_apply = if !apply_url.is_empty() {
            extract_requisition_id(&apply_url, &title, &summary)
        } else {
            String::new()
        };
        if !from_apply.is_empty() {
            from_apply
        } else {
            extract_requisition_id(&url, &title, &summary)
        }
    };

    let verification_status = match c.status {
        JobStatus::Active => VerificationStatus::VerifiedOpen,
        JobStatus::Expired => VerificationStatus::Closed,
        JobStatus::Uncertain => VerificationStatus::Unverified,
    };
    let date_status = if !posted.is_empty() {
        DateStatus::VerifiedRecent
    } else if verification_status == VerificationStatus::VerifiedOpen {
        DateStatus::DateUnknown
    } else {
        DateStatus::Unverified
    };

    crate::models::Job {
        id: job_id(&url),
        title,
        company: if company.trim().is_empty() {
            "Unknown".into()
        } else {
            company.trim().to_string()
        },
        location,
        employment_type,
        experience,
        role_category,
        url,
        apply_url,
        source,
        secondary_sources: vec![],
        source_id: c.source_id,
        requisition_id,
        posted,
        date_status,
        summary: summary.chars().take(600).collect(),
        ai_summary: String::new(),
        required_skills: c.skills,
        salary: strip_html(&c.salary),
        score: 0,
        match_tier: String::new(),
        reason: String::new(),
        missing: vec![],
        ai: false,
        status: c.status,
        verification_status,
        verification_note: String::new(),
        evidence: strip_html(&c.evidence).chars().take(240).collect(),
        first_seen: String::new(),
        last_seen: String::new(),
        recruiter_email: email,
        cover_subject: String::new(),
        cover_letter: String::new(),
    }
}
