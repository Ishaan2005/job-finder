use crate::ai::AiClient;
use crate::models::{JobCandidate, JobStatus, Profile};
use crate::normalize::{parse_json_loose, source_from_url};
use crate::sources::SourceOutcome;
use serde_json::json;

pub struct GroqSearchBatch {
    pub accepted: Vec<JobCandidate>,
    pub raw_results: usize,
    pub non_job_rejected: usize,
}

fn is_individual_vacancy_class(cls: &str) -> bool {
    let c = cls.trim().to_lowercase().replace([' ', '-', '/'], "_");
    matches!(
        c.as_str(),
        "individual_job_vacancy" | "individual_vacancy" | "job_vacancy"
    )
}

pub fn parse_groq_search_json(text: &str) -> Option<GroqSearchBatch> {
    let v = parse_json_loose(text)?;
    let arr = v["jobs"].as_array()?;
    let mut batch = GroqSearchBatch {
        accepted: Vec::new(),
        raw_results: arr.len(),
        non_job_rejected: 0,
    };

    for j in arr {
        let s = |k: &str| j[k].as_str().unwrap_or("").trim().to_string();
        let classification = s("classification");
        let evidence = s("evidence");

        // Require explicit classification as individual_job_vacancy with non-empty evidence
        if !is_individual_vacancy_class(&classification) || evidence.len() < 8 {
            batch.non_job_rejected += 1;
            continue;
        }

        let url = s("url");
        let apply_url = s("apply_url");
        let preferred_source = if !apply_url.is_empty() {
            source_from_url(&apply_url)
        } else {
            source_from_url(&url)
        };

        let raw_posted = s("posted");
        let lower_posted = raw_posted.to_lowercase();
        let posted = if ["index", "crawl", "cache", "retriev", "discover", "unknown"]
            .iter()
            .any(|k| lower_posted.contains(k))
        {
            String::new()
        } else {
            raw_posted
        };

        batch.accepted.push(JobCandidate {
            title: s("title"),
            company: s("company"),
            location: s("location"),
            employment_type: s("employment_type"),
            experience: s("experience"),
            source: preferred_source,
            url,
            apply_url,
            requisition_id: s("requisition_id"),
            posted,
            salary: s("salary"),
            email: s("contact_email"),
            summary: s("summary"),
            evidence,
            status: JobStatus::Uncertain,
            authoritative: false,
            ..Default::default()
        });
    }

    Some(batch)
}

async fn run_single_query(
    ai: &AiClient,
    query: &str,
    today: &str,
    max_age: i64,
) -> anyhow::Result<GroqSearchBatch> {
    if ai.search_models.is_empty() || ai.all_search_exhausted() {
        return Err(anyhow::anyhow!(
            "no AI search models available or quota exhausted"
        ));
    }

    let system = "You extract ONLY verified individual VLSI/semiconductor job vacancies from web search results. \
Today is TODAY. Prefer official company career pages, ATS links (Greenhouse, Lever, Ashby, Workday, SmartRecruiters), or direct individual job pages over LinkedIn posts. \
Classify every candidate into EXACTLY ONE of: \
\"individual_job_vacancy\", \"general_hiring_announcement\", \"job_collection_roundup\", \"career_advice_discussion\", \"irrelevant_result\". \
REJECT and NEVER convert LinkedIn roundups (e.g. \"20 open positions\", \"1000+ jobs\"), general hiring announcements, \"comment interested\" posts, career advice, or search-result pages into individual jobs. \
Require concrete evidence (specific single role, named employer, and application link or requisition details). \
STRICT DATE RULE: Only include jobs posted within the last MAXAGE days where the actual job publication date is explicitly stated on the vacancy itself. NEVER use search-engine indexing date, crawl/cache date, or the discovery date of a LinkedIn general post as `posted`. Leave `posted` empty if the vacancy's actual posting date is unknown. Never invent URLs, companies, dates, or emails. \
Reply ONLY with JSON: {\"jobs\":[{\"classification\":\"individual_job_vacancy|general_hiring_announcement|job_collection_roundup|career_advice_discussion|irrelevant_result\",\"evidence\":\"exact proof from page of a single open role + employer + apply method\",\"title\":\"\",\"company\":\"\",\"location\":\"\",\"url\":\"\",\"apply_url\":\"official career/ATS apply URL if available else empty\",\"requisition_id\":\"\",\"posted\":\"YYYY-MM-DD or explicit text like 3 days ago from the job posting itself, else empty\",\"experience\":\"\",\"employment_type\":\"\",\"salary\":\"\",\"contact_email\":\"\",\"summary\":\"required skills, tech stack, experience and domain (max 50 words)\"}]}"
        .replace("TODAY", today)
        .replace("MAXAGE", &max_age.to_string());

    let user = format!(
        "Search the web for individual entry-level/fresher/0-2 year VLSI or semiconductor job vacancies (preferring official company career pages and direct job listings from the last {max_age} days) for: {query}"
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
        if let Some(batch) = parse_groq_search_json(&reply.text) {
            return Ok(batch);
        }
        last = anyhow::anyhow!("non-JSON search reply from {model}");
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
    let mut total_raw = 0usize;
    let mut total_non_job_rejected = 0usize;
    let mut had_ok = false;
    let mut last_err = String::new();
    let mut rate_limited = false;

    for q in queries {
        match run_single_query(ai, q, today, p.max_post_age_days).await {
            Ok(batch) => {
                had_ok = true;
                total_raw += batch.raw_results;
                total_non_job_rejected += batch.non_job_rejected;
                println!(
                    "  AI query \"{q}\" -> {} raw, {} individual vacancies, {} non-job rejected",
                    batch.raw_results,
                    batch.accepted.len(),
                    batch.non_job_rejected
                );
                candidates.extend(batch.accepted);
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
    let mut out = SourceOutcome::ok("AI Web Search".into(), "groq_search", candidates, None);
    out.stats.fetched = total_raw.max(out.candidates.len() + total_non_job_rejected);
    out.stats.non_job_rejected = total_non_job_rejected;
    out
}
