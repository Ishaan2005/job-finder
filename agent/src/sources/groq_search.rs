use crate::ai::AiClient;
use crate::models::{JobCandidate, JobStatus, Profile};
use crate::normalize::{find_posted, parse_json_loose, source_from_url};
use crate::sources::SourceOutcome;
use serde_json::json;

fn looks_like_job_page(url: &str) -> bool {
    let u = url.to_lowercase();
    let job_sites = [
        "linkedin.com/jobs",
        "linkedin.com/posts",
        "linkedin.com/feed/update",
        "naukri.com",
        "indeed.",
        "foundit.",
        "instahyre.com",
        "glassdoor.",
        "hirist.",
        "wellfound.",
        "greenhouse.io",
        "lever.co",
        "workday",
        "smartrecruiters",
        "ashbyhq",
    ];
    job_sites.iter().any(|s| u.contains(s)) || u.contains("/job") || u.contains("career")
}

async fn run_single_query(
    ai: &AiClient,
    query: &str,
    today: &str,
    max_age: i64,
) -> anyhow::Result<Vec<JobCandidate>> {
    if ai.search_models.is_empty() || ai.all_search_exhausted() {
        return Err(anyhow::anyhow!(
            "no AI search models available or quota exhausted"
        ));
    }

    let system = "You find real, currently open VLSI/semiconductor job postings using web search. \
Today is TODAY. Only include jobs POSTED IN THE LAST MAXAGE DAYS; skip anything older. \
Only include jobs actually found in search results, with the exact URL of the posting. Never invent jobs, URLs, posting dates or emails. \
Reply ONLY with JSON: {\"jobs\":[{\"title\":\"\",\"company\":\"\",\"location\":\"\",\"url\":\"\",\"posted\":\"YYYY-MM-DD or text like 3 days ago, else empty\",\
\"experience\":\"\",\"employment_type\":\"\",\"salary\":\"\",\"contact_email\":\"\",\"summary\":\"required skills, tech stack, experience and domain (max 45 words)\"}]}"
        .replace("TODAY", today)
        .replace("MAXAGE", &max_age.to_string());

    let user = format!(
        "Search the web and list up to 10 entry-level/fresher/0-2 year VLSI or semiconductor job postings from the last {max_age} days for: {query}"
    );
    let messages = json!([
        {"role": "system", "content": system},
        {"role": "user", "content": user}
    ]);

    let mut last = anyhow::anyhow!("no search model available");
    for model in &ai.search_models {
        if ai.is_exhausted(model) {
            continue;
        }
        let extra = if model.starts_with("openai/gpt-oss") {
            json!({ "tools": [{ "type": "browser_search" }], "tool_choice": "required", "reasoning_effort": "low", "max_completion_tokens": 2800 })
        } else {
            json!({ "max_completion_tokens": 2800 })
        };
        let reply = match ai.chat(model, messages.clone(), extra).await {
            Ok(r) => r,
            Err(e) => {
                last = e;
                continue;
            }
        };
        let mut out = Vec::new();
        if let Some(v) = parse_json_loose(&reply.text) {
            for j in v["jobs"].as_array().cloned().unwrap_or_default() {
                let s = |k: &str| j[k].as_str().unwrap_or("").to_string();
                let url = s("url");
                out.push(JobCandidate {
                    title: s("title"),
                    company: s("company"),
                    location: s("location"),
                    employment_type: s("employment_type"),
                    experience: s("experience"),
                    source: source_from_url(&url),
                    url,
                    posted: s("posted"),
                    salary: s("salary"),
                    email: s("contact_email"),
                    summary: s("summary"),
                    status: JobStatus::Uncertain,
                    ..Default::default()
                });
            }
        }
        if out.is_empty() {
            for (title, url, snippet) in &reply.pages {
                if looks_like_job_page(url) {
                    let clean_title = title.split(" | ").next().unwrap_or(title).to_string();
                    out.push(JobCandidate {
                        title: clean_title,
                        source: source_from_url(url),
                        url: url.clone(),
                        posted: find_posted(snippet),
                        summary: snippet.clone(),
                        status: JobStatus::Uncertain,
                        ..Default::default()
                    });
                }
            }
        }
        if out.is_empty() && reply.pages.is_empty() && parse_json_loose(&reply.text).is_none() {
            last = anyhow::anyhow!("non-JSON search reply from {model}");
            continue;
        }
        return Ok(out);
    }
    Err(last)
}

pub async fn fetch_groq_search(
    ai: Option<&AiClient>,
    p: &Profile,
    today: &str,
    slot: usize,
    day_ordinal: usize,
) -> SourceOutcome {
    if !p.enable_ai_search || !p.ai.enable_search || p.searches.is_empty() {
        return SourceOutcome::err(
            "AI Web Search".into(),
            "groq_search",
            "skipped",
            "disabled or no search queries configured".into(),
        );
    }
    let Some(ai) = ai else {
        return SourceOutcome::err(
            "AI Web Search".into(),
            "groq_search",
            "skipped",
            "AI API key not configured (optional)".into(),
        );
    };
    if ai.search_models.is_empty() {
        return SourceOutcome::err(
            "AI Web Search".into(),
            "groq_search",
            "skipped",
            "configured AI provider has no web-search models".into(),
        );
    }

    let per_run = p.searches_per_run.max(1).min(p.searches.len());
    let run_no = day_ordinal * 4 + slot;
    let mut queries = Vec::new();
    for i in 0..per_run {
        queries.push(&p.searches[(run_no * per_run + i) % p.searches.len()]);
    }

    let mut candidates = Vec::new();
    let mut had_ok = false;
    let mut last_err = String::new();
    let mut rate_limited = false;

    for q in queries {
        match run_single_query(ai, q, today, p.max_post_age_days).await {
            Ok(items) => {
                had_ok = true;
                println!("  AI query \"{q}\" -> {} raw items", items.len());
                candidates.extend(items);
            }
            Err(e) => {
                let msg = e.to_string();
                if msg.contains("limit") || msg.contains("quota") || msg.contains("429") {
                    rate_limited = true;
                }
                println!("  AI query \"{q}\" failed: {msg}");
                last_err = msg;
                if ai.all_search_exhausted() {
                    break;
                }
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(800)).await;
    }

    if !had_ok {
        let status = if rate_limited {
            "rate_limited"
        } else {
            "unavailable"
        };
        return SourceOutcome::err("AI Web Search".into(), "groq_search", status, last_err);
    }
    SourceOutcome::ok("AI Web Search".into(), "groq_search", candidates, None)
}
