use crate::ai::read_limited_body;
use crate::models::{CareerPageSource, JobCandidate, JobStatus, MAX_HTML_BYTES};
use crate::normalize::{
    canonicalize_url, decode_html_entities, is_safe_https_url, parse_date_to_ist, strip_html,
};
use crate::sources::SourceOutcome;
use chrono::Utc;
use chrono_tz::Asia::Kolkata;
use regex::Regex;
use serde_json::Value;
use std::time::Duration as StdDuration;

fn extract_jsonld_jobs(html: &str, default_company: &str, page_url: &str) -> Vec<JobCandidate> {
    let mut out = Vec::new();
    let script_re =
        Regex::new(r#"(?is)<script[^>]*type=["']application/ld\+json["'][^>]*>(.*?)</script>"#)
            .unwrap();

    for cap in script_re.captures_iter(html) {
        let raw = cap[1].trim();
        let Ok(val) = serde_json::from_str::<Value>(raw) else {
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
            let today_ist = Utc::now().with_timezone(&Kolkata).date_naive();
            let valid_through_expired = node["validThrough"]
                .as_str()
                .and_then(parse_date_to_ist)
                .is_some_and(|d| d < today_ist);
            let title = node["title"].as_str().unwrap_or("").to_string();
            let company = node["hiringOrganization"]["name"]
                .as_str()
                .unwrap_or(default_company)
                .to_string();
            let job_url = node["url"]
                .as_str()
                .filter(|u| !u.is_empty())
                .unwrap_or(page_url)
                .to_string();
            let posted = node["datePosted"].as_str().unwrap_or("").to_string();
            let employment_type = node["employmentType"].as_str().unwrap_or("").to_string();
            let mut summary = strip_html(node["description"].as_str().unwrap_or(""));
            if valid_through_expired {
                summary = format!("Job posting has expired. {summary}");
            }
            let location = node["jobLocation"]["address"]["addressLocality"]
                .as_str()
                .or_else(|| node["jobLocation"]["address"]["addressRegion"].as_str())
                .or_else(|| {
                    node["jobLocation"]
                        .as_array()
                        .and_then(|a| a.first())
                        .and_then(|x| x["address"]["addressLocality"].as_str())
                })
                .unwrap_or("")
                .to_string();

            out.push(JobCandidate {
                title,
                company,
                location,
                employment_type,
                apply_url: job_url.clone(),
                url: job_url,
                source: "Company Career Page".into(),
                posted,
                summary,
                status: if valid_through_expired {
                    JobStatus::Expired
                } else {
                    JobStatus::Active
                },
                authoritative: !valid_through_expired,
                ..Default::default()
            });
        }
    }
    out
}

fn resolve_href(base: &reqwest::Url, href: &str) -> Option<String> {
    let trimmed = href.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('#')
        || trimmed.starts_with("javascript:")
        || trimmed.starts_with("mailto:")
    {
        return None;
    }
    base.join(trimmed).ok().map(|u| u.to_string())
}

fn extract_career_links(html: &str, default_company: &str, page_url: &str) -> Vec<JobCandidate> {
    let Ok(base) = reqwest::Url::parse(page_url) else {
        return vec![];
    };
    let link_re = Regex::new(r#"(?is)<a[^>]*href=["']([^"']+)["'][^>]*>(.*?)</a>"#).unwrap();
    let role_keywords = [
        "rtl",
        "asic",
        "fpga",
        "vlsi",
        "physical design",
        "verification",
        "digital design",
        "semiconductor",
        "verilog",
        "graduate",
        "trainee",
        "apprentice",
        "intern",
        "silicon",
        "hardware",
    ];
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();

    for cap in link_re.captures_iter(html) {
        let href = decode_html_entities(&cap[1]);
        let anchor_text = strip_html(&cap[2]);
        let anchor_l = anchor_text.to_lowercase();
        let href_l = href.to_lowercase();

        if anchor_text.len() < 6 || anchor_text.len() > 140 {
            continue;
        }
        let looks_like_job_link = href_l.contains("/job")
            || href_l.contains("/career")
            || href_l.contains("opening")
            || href_l.contains("position")
            || href_l.contains("greenhouse.io")
            || href_l.contains("lever.co")
            || href_l.contains("ashbyhq.com")
            || href_l.contains("myworkdayjobs.com");
        if !looks_like_job_link {
            continue;
        }
        if !role_keywords.iter().any(|k| anchor_l.contains(k)) {
            continue;
        }
        let Some(full_url) = resolve_href(&base, &href) else {
            continue;
        };
        if canonicalize_url(&full_url) == canonicalize_url(page_url) {
            continue;
        }
        if !seen.insert(full_url.clone()) {
            continue;
        }
        out.push(JobCandidate {
            title: anchor_text,
            company: default_company.to_string(),
            apply_url: full_url.clone(),
            url: full_url,
            source: "Company Career Page".into(),
            summary: format!("Official career page listing at {default_company}"),
            status: JobStatus::Uncertain,
            authoritative: false,
            ..Default::default()
        });
    }
    out
}

pub fn parse_career_html(html: &str, company: &str, page_url: &str) -> Vec<JobCandidate> {
    let jsonld = extract_jsonld_jobs(html, company, page_url);
    if !jsonld.is_empty() {
        return jsonld;
    }
    extract_career_links(html, company, page_url)
}

pub async fn fetch_career_page(http: &reqwest::Client, page: &CareerPageSource) -> SourceOutcome {
    let source_name = format!("Career Page ({})", page.company);
    if !is_safe_https_url(&page.url) {
        return SourceOutcome::err(
            source_name,
            "career_page",
            "skipped",
            "career page URL must be valid HTTPS".into(),
        );
    }

    let res = match http
        .get(&page.url)
        .header("Accept", "text/html,application/xhtml+xml")
        .timeout(StdDuration::from_secs(20))
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            return SourceOutcome::err(
                source_name,
                "career_page",
                "unavailable",
                format!("request failed: {e}"),
            );
        }
    };
    let code = res.status().as_u16();
    if !res.status().is_success() {
        let status = if code == 429 {
            "rate_limited"
        } else {
            "unavailable"
        };
        return SourceOutcome::err(source_name, "career_page", status, format!("HTTP {code}"));
    }

    let html = match read_limited_body(res, MAX_HTML_BYTES).await {
        Ok(b) => b,
        Err(e) => return SourceOutcome::err(source_name, "career_page", "error", e.to_string()),
    };

    // Never attempt to bypass bot protection / CAPTCHA challenges
    let lower = html.to_lowercase();
    if lower.contains("cf-challenge")
        || lower.contains("captcha")
        || lower.contains("verify you are human")
    {
        return SourceOutcome::err(
            source_name,
            "career_page",
            "unavailable",
            "protected by anti-bot challenge (skipped respectfully)".into(),
        );
    }

    let candidates = parse_career_html(&html, &page.company, &page.url);
    SourceOutcome::ok(source_name, "career_page", candidates, None)
}
