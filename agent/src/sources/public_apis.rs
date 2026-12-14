use crate::ai::{env, read_limited_body};
use crate::models::{JobCandidate, JobStatus, MAX_API_RESPONSE_BYTES};
use crate::sources::SourceOutcome;
use serde_json::{json, Value};
use std::time::Duration as StdDuration;

pub async fn fetch_remotive(http: &reqwest::Client) -> SourceOutcome {
    let base = env("REMOTIVE_API_BASE")
        .unwrap_or_else(|| "https://remotive.com/api/remote-jobs".to_string());
    let mut candidates = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut had_ok = false;
    let mut last_err = String::new();
    let mut last_status = "error";

    for q in ["verilog", "fpga", "rtl", "embedded hardware"] {
        let url = format!(
            "{}?search={}",
            base.trim_end_matches('/'),
            q.replace(' ', "%20")
        );
        let res = match http
            .get(&url)
            .timeout(StdDuration::from_secs(20))
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) => {
                last_status = "unavailable";
                last_err = format!("request failed: {e}");
                continue;
            }
        };
        let code = res.status().as_u16();
        if !res.status().is_success() {
            last_status = if code == 429 {
                "rate_limited"
            } else {
                "unavailable"
            };
            last_err = format!("HTTP {code}");
            continue;
        }
        let Ok(body) = read_limited_body(res, MAX_API_RESPONSE_BYTES).await else {
            continue;
        };
        let Ok(v) = serde_json::from_str::<Value>(&body) else {
            continue;
        };
        had_ok = true;
        for j in v["jobs"].as_array().cloned().unwrap_or_default() {
            let job_url = j["url"].as_str().unwrap_or("").to_string();
            if job_url.is_empty() || !seen.insert(job_url.clone()) {
                continue;
            }
            let loc = j["candidate_required_location"]
                .as_str()
                .unwrap_or("Remote")
                .to_string();
            let loc_l = loc.to_lowercase();
            // Remotive is global remote: skip explicitly US/Americas/Europe-only roles
            if !(loc_l.contains("worldwide")
                || loc_l.contains("anywhere")
                || loc_l.contains("india")
                || loc_l.contains("apac")
                || loc_l.contains("asia")
                || loc_l == "remote"
                || loc_l.is_empty())
            {
                continue;
            }
            let tags = j["tags"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(String::from))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            candidates.push(JobCandidate {
                title: j["title"].as_str().unwrap_or("").to_string(),
                company: j["company_name"].as_str().unwrap_or("").to_string(),
                location: if loc.is_empty() {
                    "Remote".into()
                } else {
                    format!("Remote ({loc})")
                },
                employment_type: j["job_type"].as_str().unwrap_or("").to_string(),
                url: job_url,
                source: "Remotive".into(),
                posted: j["publication_date"].as_str().unwrap_or("").to_string(),
                salary: j["salary"].as_str().unwrap_or("").to_string(),
                summary: j["description"].as_str().unwrap_or("").to_string(),
                status: JobStatus::Active,
                skills: tags,
                ..Default::default()
            });
        }
        tokio::time::sleep(StdDuration::from_millis(250)).await;
    }

    if !had_ok {
        return SourceOutcome::err("Remotive API".into(), "remotive", last_status, last_err);
    }
    SourceOutcome::ok("Remotive API".into(), "remotive", candidates, None)
}

pub async fn fetch_himalayas(http: &reqwest::Client) -> SourceOutcome {
    let url = env("HIMALAYAS_API_BASE")
        .unwrap_or_else(|| "https://himalayas.app/jobs/api?limit=50".to_string());
    let res = match http
        .get(&url)
        .timeout(StdDuration::from_secs(20))
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            return SourceOutcome::err(
                "Himalayas API".into(),
                "himalayas",
                "unavailable",
                format!("request failed: {e}"),
            );
        }
    };
    let code = res.status().as_u16();
    if !res.status().is_success() {
        return SourceOutcome::err(
            "Himalayas API".into(),
            "himalayas",
            if code == 429 {
                "rate_limited"
            } else {
                "unavailable"
            },
            format!("HTTP {code}"),
        );
    }
    let body = match read_limited_body(res, MAX_API_RESPONSE_BYTES).await {
        Ok(b) => b,
        Err(e) => {
            return SourceOutcome::err("Himalayas API".into(), "himalayas", "error", e.to_string())
        }
    };
    let Ok(v) = serde_json::from_str::<Value>(&body) else {
        return SourceOutcome::err(
            "Himalayas API".into(),
            "himalayas",
            "error",
            "invalid JSON".into(),
        );
    };

    let mut candidates = Vec::new();
    for j in v["jobs"].as_array().cloned().unwrap_or_default() {
        let restrictions: Vec<String> = j["locationRestrictions"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        let loc_str = if restrictions.is_empty() {
            "Remote (Worldwide)".to_string()
        } else {
            let joined = restrictions.join(", ");
            let jl = joined.to_lowercase();
            if !jl.contains("india") && !jl.contains("worldwide") && !jl.contains("asia") {
                continue;
            }
            format!("Remote ({joined})")
        };

        let posted = j["pubDate"]
            .as_i64()
            .and_then(|ts| chrono::DateTime::from_timestamp(ts, 0))
            .map(|dt| dt.format("%Y-%m-%d").to_string())
            .unwrap_or_else(|| j["pubDate"].as_str().unwrap_or("").to_string());

        candidates.push(JobCandidate {
            title: j["title"].as_str().unwrap_or("").to_string(),
            company: j["companyName"].as_str().unwrap_or("").to_string(),
            location: loc_str,
            employment_type: j["employmentType"].as_str().unwrap_or("").to_string(),
            url: j["applicationLink"]
                .as_str()
                .or_else(|| j["guid"].as_str())
                .unwrap_or("")
                .to_string(),
            source: "Himalayas".into(),
            posted,
            summary: j["description"]
                .as_str()
                .or_else(|| j["excerpt"].as_str())
                .unwrap_or("")
                .to_string(),
            status: JobStatus::Active,
            ..Default::default()
        });
    }
    SourceOutcome::ok("Himalayas API".into(), "himalayas", candidates, None)
}

pub async fn fetch_arbeitnow(http: &reqwest::Client) -> SourceOutcome {
    let url = env("ARBEITNOW_API_BASE")
        .unwrap_or_else(|| "https://www.arbeitnow.com/api/job-board-api".to_string());
    let res = match http
        .get(&url)
        .timeout(StdDuration::from_secs(20))
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            return SourceOutcome::err(
                "Arbeitnow API".into(),
                "arbeitnow",
                "unavailable",
                format!("request failed: {e}"),
            );
        }
    };
    let code = res.status().as_u16();
    if !res.status().is_success() {
        return SourceOutcome::err(
            "Arbeitnow API".into(),
            "arbeitnow",
            if code == 429 {
                "rate_limited"
            } else {
                "unavailable"
            },
            format!("HTTP {code}"),
        );
    }
    let body = match read_limited_body(res, MAX_API_RESPONSE_BYTES).await {
        Ok(b) => b,
        Err(e) => {
            return SourceOutcome::err("Arbeitnow API".into(), "arbeitnow", "error", e.to_string())
        }
    };
    let Ok(v) = serde_json::from_str::<Value>(&body) else {
        return SourceOutcome::err(
            "Arbeitnow API".into(),
            "arbeitnow",
            "error",
            "invalid JSON".into(),
        );
    };

    let mut candidates = Vec::new();
    for j in v["data"].as_array().cloned().unwrap_or_default() {
        let remote = j["remote"].as_bool() == Some(true);
        let loc = j["location"].as_str().unwrap_or("").to_string();
        if !remote && !loc.to_lowercase().contains("india") {
            continue;
        }
        let posted = j["created_at"]
            .as_i64()
            .and_then(|ts| chrono::DateTime::from_timestamp(ts, 0))
            .map(|dt| dt.format("%Y-%m-%d").to_string())
            .unwrap_or_default();
        let tags = j["tags"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        candidates.push(JobCandidate {
            title: j["title"].as_str().unwrap_or("").to_string(),
            company: j["company_name"].as_str().unwrap_or("").to_string(),
            location: if remote && !loc.to_lowercase().contains("remote") {
                if loc.is_empty() {
                    "Remote".into()
                } else {
                    format!("{loc} (Remote)")
                }
            } else {
                loc
            },
            url: j["url"].as_str().unwrap_or("").to_string(),
            source: "Arbeitnow".into(),
            posted,
            summary: j["description"].as_str().unwrap_or("").to_string(),
            status: JobStatus::Active,
            skills: tags,
            ..Default::default()
        });
    }
    SourceOutcome::ok("Arbeitnow API".into(), "arbeitnow", candidates, None)
}

pub async fn fetch_adzuna_india(http: &reqwest::Client) -> SourceOutcome {
    let (Some(app_id), Some(app_key)) = (env("ADZUNA_APP_ID"), env("ADZUNA_APP_KEY")) else {
        return SourceOutcome::err(
            "Adzuna India API".into(),
            "adzuna",
            "skipped",
            "ADZUNA_APP_ID / ADZUNA_APP_KEY not configured (optional free-tier key)".into(),
        );
    };

    let base = env("ADZUNA_API_BASE")
        .unwrap_or_else(|| "https://api.adzuna.com/v1/api/jobs/in/search/1".to_string());
    let queries = [
        "RTL Design Engineer",
        "ASIC Design Engineer",
        "Design Verification Verilog",
        "FPGA Engineer",
        "Physical Design VLSI",
        "SoC Design Engineer",
        "Silicon Validation Engineer",
        "Graduate Engineer Trainee VLSI",
        "Graduate Apprentice Electronics Semiconductor",
    ];
    let mut candidates = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut had_ok = false;
    let mut last_err = String::new();
    let mut last_status = "error";

    for q in queries {
        let mut url = match reqwest::Url::parse(&base) {
            Ok(u) => u,
            Err(e) => {
                return SourceOutcome::err(
                    "Adzuna India API".into(),
                    "adzuna",
                    "error",
                    format!("invalid ADZUNA_API_BASE: {e}"),
                );
            }
        };
        url.query_pairs_mut()
            .append_pair("app_id", &app_id)
            .append_pair("app_key", &app_key)
            .append_pair("results_per_page", "25")
            .append_pair("what", q)
            .append_pair("content-type", "application/json");

        let res = match http
            .get(url)
            .timeout(StdDuration::from_secs(20))
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) => {
                last_status = "unavailable";
                last_err = format!("request failed: {e}");
                continue;
            }
        };
        let code = res.status().as_u16();
        if !res.status().is_success() {
            last_status = if code == 429 {
                "rate_limited"
            } else {
                "unavailable"
            };
            last_err = format!("HTTP {code}");
            if code == 401 || code == 403 || code == 429 {
                break;
            }
            continue;
        }
        let Ok(body) = read_limited_body(res, MAX_API_RESPONSE_BYTES).await else {
            continue;
        };
        let Ok(v) = serde_json::from_str::<Value>(&body) else {
            continue;
        };
        had_ok = true;
        for j in v["results"].as_array().cloned().unwrap_or_default() {
            let job_url = j["redirect_url"].as_str().unwrap_or("").to_string();
            if job_url.is_empty() || !seen.insert(job_url.clone()) {
                continue;
            }
            let min_sal = j["salary_min"].as_f64();
            let max_sal = j["salary_max"].as_f64();
            let salary = match (min_sal, max_sal) {
                (Some(a), Some(b)) if b > 0.0 => format!("INR {:.0}-{:.0}", a, b),
                _ => String::new(),
            };
            candidates.push(JobCandidate {
                title: j["title"].as_str().unwrap_or("").to_string(),
                company: j["company"]["display_name"]
                    .as_str()
                    .unwrap_or("")
                    .to_string(),
                location: j["location"]["display_name"]
                    .as_str()
                    .unwrap_or("India")
                    .to_string(),
                employment_type: j["contract_time"].as_str().unwrap_or("").to_string(),
                url: job_url,
                source: "Adzuna".into(),
                posted: j["created"].as_str().unwrap_or("").to_string(),
                salary,
                summary: j["description"].as_str().unwrap_or("").to_string(),
                status: JobStatus::Uncertain,
                ..Default::default()
            });
        }
        tokio::time::sleep(StdDuration::from_millis(300)).await;
    }

    if !had_ok {
        return SourceOutcome::err("Adzuna India API".into(), "adzuna", last_status, last_err);
    }
    SourceOutcome::ok("Adzuna India API".into(), "adzuna", candidates, None)
}

pub async fn fetch_jooble_india(http: &reqwest::Client) -> SourceOutcome {
    let Some(api_key) = env("JOOBLE_API_KEY") else {
        return SourceOutcome::err(
            "Jooble India API".into(),
            "jooble",
            "skipped",
            "JOOBLE_API_KEY not configured (optional free-tier key)".into(),
        );
    };

    let base = env("JOOBLE_API_BASE").unwrap_or_else(|| "https://jooble.org/api".to_string());
    let endpoint = format!("{}/{}", base.trim_end_matches('/'), api_key.trim());
    let queries = [
        "RTL Design Engineer",
        "ASIC Verification Verilog",
        "FPGA Physical Design VLSI",
        "SoC Silicon Validation Engineer",
        "Graduate Engineer Trainee Apprentice VLSI",
    ];
    let mut candidates = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut had_ok = false;
    let mut last_err = String::new();
    let mut last_status = "error";

    for q in queries {
        let res = match http
            .post(&endpoint)
            .json(&json!({ "keywords": q, "location": "India" }))
            .timeout(StdDuration::from_secs(20))
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) => {
                last_status = "unavailable";
                last_err = format!("request failed: {e}");
                continue;
            }
        };
        let code = res.status().as_u16();
        if !res.status().is_success() {
            last_status = if code == 429 {
                "rate_limited"
            } else {
                "unavailable"
            };
            last_err = format!("HTTP {code}");
            if code == 401 || code == 403 || code == 429 {
                break;
            }
            continue;
        }
        let Ok(body) = read_limited_body(res, MAX_API_RESPONSE_BYTES).await else {
            continue;
        };
        let Ok(v) = serde_json::from_str::<Value>(&body) else {
            continue;
        };
        had_ok = true;
        for j in v["jobs"].as_array().cloned().unwrap_or_default() {
            let job_url = j["link"].as_str().unwrap_or("").to_string();
            if job_url.is_empty() || !seen.insert(job_url.clone()) {
                continue;
            }
            candidates.push(JobCandidate {
                title: j["title"].as_str().unwrap_or("").to_string(),
                company: j["company"].as_str().unwrap_or("").to_string(),
                location: j["location"].as_str().unwrap_or("India").to_string(),
                employment_type: j["type"].as_str().unwrap_or("").to_string(),
                url: job_url,
                source: "Jooble".into(),
                posted: j["updated"].as_str().unwrap_or("").to_string(),
                salary: j["salary"].as_str().unwrap_or("").to_string(),
                summary: j["snippet"].as_str().unwrap_or("").to_string(),
                status: JobStatus::Uncertain,
                ..Default::default()
            });
        }
        tokio::time::sleep(StdDuration::from_millis(300)).await;
    }

    if !had_ok {
        return SourceOutcome::err("Jooble India API".into(), "jooble", last_status, last_err);
    }
    SourceOutcome::ok("Jooble India API".into(), "jooble", candidates, None)
}
