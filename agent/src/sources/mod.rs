pub mod ats;
pub mod career_html;
pub mod groq_search;
pub mod public_apis;
pub mod rss;

use crate::ai::AiClient;
use crate::models::{JobCandidate, Profile, SourceRunStats};
use std::time::Duration as StdDuration;

pub struct SourceOutcome {
    pub stats: SourceRunStats,
    pub candidates: Vec<JobCandidate>,
    pub authoritative_board_id: Option<String>,
}

impl SourceOutcome {
    pub fn ok(
        source: String,
        kind: &str,
        candidates: Vec<JobCandidate>,
        authoritative_board_id: Option<String>,
    ) -> Self {
        let fetched = candidates.len();
        Self {
            stats: SourceRunStats {
                source,
                kind: kind.to_string(),
                status: "ok".to_string(),
                fetched,
                ..Default::default()
            },
            candidates,
            authoritative_board_id,
        }
    }

    pub fn err(source: String, kind: &str, status: &str, note: String) -> Self {
        Self {
            stats: SourceRunStats {
                source,
                kind: kind.to_string(),
                status: status.to_string(),
                note,
                ..Default::default()
            },
            candidates: vec![],
            authoritative_board_id: None,
        }
    }
}

pub async fn collect_all_sources(
    http: &reqwest::Client,
    p: &Profile,
    ai: Option<&AiClient>,
    today: &str,
    slot: usize,
    day_ordinal: usize,
) -> Vec<SourceOutcome> {
    let mut outcomes = Vec::new();

    // 1. Official Public ATS APIs (Greenhouse, Lever, Ashby, SmartRecruiters, Workday)
    for b in &p.greenhouse_boards {
        let out = ats::fetch_greenhouse(http, b).await;
        println!(
            "  [{}] status={} fetched={}{}",
            out.stats.source,
            out.stats.status,
            out.stats.fetched,
            if out.stats.note.is_empty() {
                String::new()
            } else {
                format!(" ({})", out.stats.note)
            }
        );
        outcomes.push(out);
        tokio::time::sleep(StdDuration::from_millis(150)).await;
    }

    for b in &p.lever_boards {
        let out = ats::fetch_lever(http, b).await;
        println!(
            "  [{}] status={} fetched={}{}",
            out.stats.source,
            out.stats.status,
            out.stats.fetched,
            if out.stats.note.is_empty() {
                String::new()
            } else {
                format!(" ({})", out.stats.note)
            }
        );
        outcomes.push(out);
        tokio::time::sleep(StdDuration::from_millis(150)).await;
    }

    for b in &p.ashby_boards {
        let out = ats::fetch_ashby(http, b).await;
        println!(
            "  [{}] status={} fetched={}{}",
            out.stats.source,
            out.stats.status,
            out.stats.fetched,
            if out.stats.note.is_empty() {
                String::new()
            } else {
                format!(" ({})", out.stats.note)
            }
        );
        outcomes.push(out);
        tokio::time::sleep(StdDuration::from_millis(150)).await;
    }

    for b in &p.smartrecruiters_boards {
        let out = ats::fetch_smartrecruiters(http, b).await;
        println!(
            "  [{}] status={} fetched={}{}",
            out.stats.source,
            out.stats.status,
            out.stats.fetched,
            if out.stats.note.is_empty() {
                String::new()
            } else {
                format!(" ({})", out.stats.note)
            }
        );
        outcomes.push(out);
        tokio::time::sleep(StdDuration::from_millis(150)).await;
    }

    for b in &p.workday_boards {
        let out = ats::fetch_workday(http, b).await;
        println!(
            "  [{}] status={} fetched={}{}",
            out.stats.source,
            out.stats.status,
            out.stats.fetched,
            if out.stats.note.is_empty() {
                String::new()
            } else {
                format!(" ({})", out.stats.note)
            }
        );
        outcomes.push(out);
        tokio::time::sleep(StdDuration::from_millis(250)).await;
    }

    // 2. Google Alerts & Public RSS/Atom Feeds
    for (idx, feed) in p.alert_feeds.iter().enumerate() {
        let label = format!("Google Alert #{}", idx + 1);
        let out = rss::fetch_rss_feed(http, feed, true, &label).await;
        println!(
            "  [{}] status={} fetched={}",
            out.stats.source, out.stats.status, out.stats.fetched
        );
        outcomes.push(out);
    }

    for (idx, feed) in p.rss_feeds.iter().enumerate() {
        let label = format!("RSS Feed #{}", idx + 1);
        let out = rss::fetch_rss_feed(http, feed, false, &label).await;
        println!(
            "  [{}] status={} fetched={}",
            out.stats.source, out.stats.status, out.stats.fetched
        );
        outcomes.push(out);
    }

    // 3. Official Company Career Pages (JSON-LD / structured HTML links)
    for page in &p.career_pages {
        let out = career_html::fetch_career_page(http, page).await;
        println!(
            "  [{}] status={} fetched={}{}",
            out.stats.source,
            out.stats.status,
            out.stats.fetched,
            if out.stats.note.is_empty() {
                String::new()
            } else {
                format!(" ({})", out.stats.note)
            }
        );
        outcomes.push(out);
        tokio::time::sleep(StdDuration::from_millis(200)).await;
    }

    // 4. Public Job APIs (zero-key + optional free-tier keys)
    if p.enable_public_apis {
        for out in [
            public_apis::fetch_remotive(http).await,
            public_apis::fetch_himalayas(http).await,
            public_apis::fetch_arbeitnow(http).await,
            public_apis::fetch_adzuna_india(http).await,
            public_apis::fetch_jooble_india(http).await,
        ] {
            println!(
                "  [{}] status={} fetched={}{}",
                out.stats.source,
                out.stats.status,
                out.stats.fetched,
                if out.stats.note.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", out.stats.note)
                }
            );
            outcomes.push(out);
        }
    }

    // 5. Optional AI Web Search (Groq or configured provider)
    let ai_out = groq_search::fetch_groq_search(ai, p, today, slot, day_ordinal).await;
    println!(
        "  [{}] status={} fetched={}{}",
        ai_out.stats.source,
        ai_out.stats.status,
        ai_out.stats.fetched,
        if ai_out.stats.note.is_empty() {
            String::new()
        } else {
            format!(" ({})", ai_out.stats.note)
        }
    );
    outcomes.push(ai_out);

    outcomes
}
