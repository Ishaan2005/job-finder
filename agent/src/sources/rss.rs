use crate::ai::read_limited_body;
use crate::models::{JobCandidate, JobStatus, MAX_FEED_BYTES};
use crate::normalize::{
    find_posted, is_allowed_alert_feed, is_safe_https_url, pct_decode, source_from_url, strip_html,
};
use crate::sources::SourceOutcome;
use regex::Regex;
use std::time::Duration as StdDuration;

fn xml_tag(block: &str, tag: &str) -> String {
    let escaped = regex::escape(tag);
    let re = Regex::new(&format!(r"(?s)<{escaped}\b[^>]*>(.*?)</{escaped}>")).unwrap();
    re.captures(block)
        .map(|c| c[1].replace("<![CDATA[", "").replace("]]>", ""))
        .unwrap_or_default()
}

pub fn parse_rss_atom(xml: &str, is_google_alert: bool) -> Vec<JobCandidate> {
    let mut out = Vec::new();
    let item_re = Regex::new(r"(?s)<(item|entry)\b.*?</(item|entry)>").unwrap();
    let href_re = Regex::new(r#"<link[^>]*href="([^"]+)""#).unwrap();
    let apply_url_re = Regex::new(
        r#"https://[^\s"'<>]*(?:greenhouse\.io|lever\.co|ashbyhq\.com|myworkdayjobs\.com|smartrecruiters\.com|careers\.[^\s"'<>/]+)[^\s"'<>]*"#,
    )
    .unwrap();

    for m in item_re.find_iter(xml) {
        let block = m.as_str();
        let title = strip_html(&xml_tag(block, "title"));
        let mut link = strip_html(&xml_tag(block, "link"));
        if link.is_empty() {
            link = href_re
                .captures(block)
                .map(|c| c[1].replace("&amp;", "&"))
                .unwrap_or_default();
        }
        if link.contains("google.com/url") {
            if let Some(u) = link
                .split(['?', '&'])
                .find_map(|kv| kv.strip_prefix("url="))
            {
                link = pct_decode(u);
            }
        }
        let raw_desc = [
            xml_tag(block, "description"),
            xml_tag(block, "content"),
            xml_tag(block, "summary"),
        ]
        .into_iter()
        .find(|s| !s.trim().is_empty())
        .unwrap_or_default();
        let summary = strip_html(&raw_desc);

        let date_txt = [
            xml_tag(block, "pubDate"),
            xml_tag(block, "published"),
            xml_tag(block, "updated"),
            xml_tag(block, "dc:date"),
        ]
        .into_iter()
        .find(|d| !d.trim().is_empty())
        .unwrap_or_default();

        // For Google Alerts, <published>/<updated> is the alert/index timestamp, not the job's original posting date.
        let posted = if is_google_alert {
            find_posted(&summary)
        } else if !date_txt.trim().is_empty() {
            date_txt.trim().to_string()
        } else {
            find_posted(&summary)
        };

        let mut source = source_from_url(&link);
        if source == "Company site" {
            source = if is_google_alert {
                "Google Alert".into()
            } else {
                "RSS Feed".into()
            };
        }

        let apply_url = apply_url_re
            .find(&raw_desc)
            .map(|m| {
                m.as_str()
                    .trim_end_matches(['.', ',', ')', ';'])
                    .to_string()
            })
            .unwrap_or_default();

        out.push(JobCandidate {
            title,
            company: String::new(),
            location: String::new(),
            apply_url,
            url: link,
            source,
            posted,
            summary,
            status: JobStatus::Uncertain,
            authoritative: false,
            ..Default::default()
        });
    }
    out
}

pub async fn fetch_rss_feed(
    http: &reqwest::Client,
    feed_url: &str,
    is_google_alert: bool,
    label: &str,
) -> SourceOutcome {
    let kind = if is_google_alert {
        "google_alert"
    } else {
        "rss"
    };
    let valid = if is_google_alert {
        is_allowed_alert_feed(feed_url)
    } else {
        is_safe_https_url(feed_url)
    };
    if !valid {
        return SourceOutcome::err(
            label.to_string(),
            kind,
            "skipped",
            "invalid or disallowed feed URL".into(),
        );
    }

    let response = match http
        .get(feed_url)
        .timeout(StdDuration::from_secs(25))
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            return SourceOutcome::err(
                label.to_string(),
                kind,
                "unavailable",
                format!("request failed: {e}"),
            );
        }
    };
    let code = response.status().as_u16();
    if !response.status().is_success() {
        let st = if code == 429 {
            "rate_limited"
        } else {
            "unavailable"
        };
        return SourceOutcome::err(label.to_string(), kind, st, format!("HTTP {code}"));
    }
    let xml = match read_limited_body(response, MAX_FEED_BYTES).await {
        Ok(b) => b,
        Err(e) => return SourceOutcome::err(label.to_string(), kind, "error", e.to_string()),
    };

    let candidates = parse_rss_atom(&xml, is_google_alert);
    SourceOutcome::ok(label.to_string(), kind, candidates, None)
}
