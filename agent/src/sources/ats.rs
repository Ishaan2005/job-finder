use crate::ai::{env, read_limited_body};
use crate::models::{
    AshbyBoard, GreenhouseBoard, JobCandidate, JobStatus, LeverBoard, SmartRecruitersBoard,
    WorkdayBoard, MAX_API_RESPONSE_BYTES,
};
use crate::sources::SourceOutcome;
use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use std::time::Duration as StdDuration;

fn status_from_http(code: u16) -> &'static str {
    if code == 429 {
        "rate_limited"
    } else if code == 404 || code == 403 || code >= 500 {
        "unavailable"
    } else {
        "error"
    }
}

pub async fn fetch_greenhouse(http: &reqwest::Client, board: &GreenhouseBoard) -> SourceOutcome {
    let base = env("GREENHOUSE_API_BASE")
        .unwrap_or_else(|| "https://boards-api.greenhouse.io/v1/boards".to_string());
    let url = format!(
        "{}/{}/jobs?content=true",
        base.trim_end_matches('/'),
        board.board_token.trim()
    );
    let source_id = format!("greenhouse:{}", board.board_token.trim().to_lowercase());
    let source_name = format!("Greenhouse ({})", board.company);

    let res = match http
        .get(&url)
        .timeout(StdDuration::from_secs(20))
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            return SourceOutcome::err(
                source_name,
                "greenhouse",
                "unavailable",
                format!("request failed: {e}"),
            );
        }
    };
    let code = res.status().as_u16();
    if !res.status().is_success() {
        return SourceOutcome::err(
            source_name,
            "greenhouse",
            status_from_http(code),
            format!("HTTP {code}"),
        );
    }
    let body = match read_limited_body(res, MAX_API_RESPONSE_BYTES).await {
        Ok(b) => b,
        Err(e) => return SourceOutcome::err(source_name, "greenhouse", "error", e.to_string()),
    };
    let Ok(v) = serde_json::from_str::<Value>(&body) else {
        return SourceOutcome::err(source_name, "greenhouse", "error", "invalid JSON".into());
    };

    let mut candidates = Vec::new();
    for j in v["jobs"].as_array().cloned().unwrap_or_default() {
        let title = j["title"].as_str().unwrap_or("").to_string();
        let job_url = j["absolute_url"].as_str().unwrap_or("").to_string();
        let location = j["location"]["name"].as_str().unwrap_or("").to_string();
        let posted = j["first_published"]
            .as_str()
            .or_else(|| j["updated_at"].as_str())
            .unwrap_or("")
            .to_string();
        let content = j["content"].as_str().unwrap_or("").to_string();
        let dept = j["departments"]
            .as_array()
            .and_then(|a| a.first())
            .and_then(|d| d["name"].as_str())
            .unwrap_or("");
        let summary = if dept.is_empty() {
            content
        } else {
            format!("Department: {dept}. {content}")
        };

        let req_id = j["id"]
            .as_i64()
            .map(|id| id.to_string())
            .or_else(|| j["id"].as_str().map(String::from))
            .unwrap_or_default();
        candidates.push(JobCandidate {
            title,
            company: board.company.clone(),
            location,
            apply_url: job_url.clone(),
            url: job_url,
            source: "Greenhouse".into(),
            source_id: source_id.clone(),
            requisition_id: req_id,
            posted,
            summary,
            status: JobStatus::Active,
            authoritative: true,
            ..Default::default()
        });
    }

    SourceOutcome::ok(source_name, "greenhouse", candidates, Some(source_id))
}

pub async fn fetch_lever(http: &reqwest::Client, board: &LeverBoard) -> SourceOutcome {
    let base =
        env("LEVER_API_BASE").unwrap_or_else(|| "https://api.lever.co/v0/postings".to_string());
    let url = format!(
        "{}/{}?mode=json",
        base.trim_end_matches('/'),
        board.site.trim()
    );
    let source_id = format!("lever:{}", board.site.trim().to_lowercase());
    let source_name = format!("Lever ({})", board.company);

    let res = match http
        .get(&url)
        .timeout(StdDuration::from_secs(20))
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            return SourceOutcome::err(
                source_name,
                "lever",
                "unavailable",
                format!("request failed: {e}"),
            );
        }
    };
    let code = res.status().as_u16();
    if !res.status().is_success() {
        return SourceOutcome::err(
            source_name,
            "lever",
            status_from_http(code),
            format!("HTTP {code}"),
        );
    }
    let body = match read_limited_body(res, MAX_API_RESPONSE_BYTES).await {
        Ok(b) => b,
        Err(e) => return SourceOutcome::err(source_name, "lever", "error", e.to_string()),
    };
    let Ok(arr) = serde_json::from_str::<Vec<Value>>(&body) else {
        return SourceOutcome::err(source_name, "lever", "error", "invalid JSON array".into());
    };

    let mut candidates = Vec::new();
    for j in arr {
        let title = j["text"].as_str().unwrap_or("").to_string();
        let job_url = j["hostedUrl"]
            .as_str()
            .or_else(|| j["applyUrl"].as_str())
            .unwrap_or("")
            .to_string();
        let location = j["categories"]["location"]
            .as_str()
            .unwrap_or("")
            .to_string();
        let commitment = j["categories"]["commitment"]
            .as_str()
            .unwrap_or("")
            .to_string();
        let posted = j["createdAt"]
            .as_i64()
            .and_then(DateTime::from_timestamp_millis)
            .map(|dt: DateTime<Utc>| dt.format("%Y-%m-%d").to_string())
            .unwrap_or_default();
        let mut desc = j["descriptionPlain"].as_str().unwrap_or("").to_string();
        if let Some(lists) = j["lists"].as_array() {
            for l in lists {
                if let Some(c) = l["content"].as_str() {
                    desc.push(' ');
                    desc.push_str(c);
                }
            }
        }

        let apply_url = j["applyUrl"]
            .as_str()
            .filter(|u| !u.is_empty())
            .unwrap_or(&job_url)
            .to_string();
        let req_id = j["id"].as_str().unwrap_or("").to_string();
        candidates.push(JobCandidate {
            title,
            company: board.company.clone(),
            location,
            employment_type: commitment,
            apply_url,
            url: job_url,
            source: "Lever".into(),
            source_id: source_id.clone(),
            requisition_id: req_id,
            posted,
            summary: desc,
            status: JobStatus::Active,
            authoritative: true,
            ..Default::default()
        });
    }

    SourceOutcome::ok(source_name, "lever", candidates, Some(source_id))
}

pub async fn fetch_ashby(http: &reqwest::Client, board: &AshbyBoard) -> SourceOutcome {
    let base = env("ASHBY_API_BASE")
        .unwrap_or_else(|| "https://api.ashbyhq.com/posting-api/job-board".to_string());
    let url = format!("{}/{}", base.trim_end_matches('/'), board.board.trim());
    let source_id = format!("ashby:{}", board.board.trim().to_lowercase());
    let source_name = format!("Ashby ({})", board.company);

    let res = match http
        .get(&url)
        .timeout(StdDuration::from_secs(20))
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            return SourceOutcome::err(
                source_name,
                "ashby",
                "unavailable",
                format!("request failed: {e}"),
            );
        }
    };
    let code = res.status().as_u16();
    if !res.status().is_success() {
        return SourceOutcome::err(
            source_name,
            "ashby",
            status_from_http(code),
            format!("HTTP {code}"),
        );
    }
    let body = match read_limited_body(res, MAX_API_RESPONSE_BYTES).await {
        Ok(b) => b,
        Err(e) => return SourceOutcome::err(source_name, "ashby", "error", e.to_string()),
    };
    let Ok(v) = serde_json::from_str::<Value>(&body) else {
        return SourceOutcome::err(source_name, "ashby", "error", "invalid JSON".into());
    };

    let mut candidates = Vec::new();
    for j in v["jobs"].as_array().cloned().unwrap_or_default() {
        if j["isListed"].as_bool() == Some(false) {
            continue;
        }
        let title = j["title"].as_str().unwrap_or("").to_string();
        let job_url = j["jobUrl"]
            .as_str()
            .or_else(|| j["applyUrl"].as_str())
            .unwrap_or("")
            .to_string();
        let mut location = j["location"].as_str().unwrap_or("").to_string();
        if j["isRemote"].as_bool() == Some(true) && !location.to_lowercase().contains("remote") {
            if location.is_empty() {
                location = "Remote".into();
            } else {
                location = format!("{location} (Remote)");
            }
        }
        let employment_type = j["employmentType"].as_str().unwrap_or("").to_string();
        let posted = j["publishedAt"].as_str().unwrap_or("").to_string();
        let summary = j["descriptionPlain"]
            .as_str()
            .or_else(|| j["descriptionHtml"].as_str())
            .unwrap_or("")
            .to_string();

        let apply_url = j["applyUrl"]
            .as_str()
            .filter(|u| !u.is_empty())
            .unwrap_or(&job_url)
            .to_string();
        let req_id = j["id"].as_str().unwrap_or("").to_string();
        candidates.push(JobCandidate {
            title,
            company: board.company.clone(),
            location,
            employment_type,
            apply_url,
            url: job_url,
            source: "Ashby".into(),
            source_id: source_id.clone(),
            requisition_id: req_id,
            posted,
            summary,
            status: JobStatus::Active,
            authoritative: true,
            ..Default::default()
        });
    }

    SourceOutcome::ok(source_name, "ashby", candidates, Some(source_id))
}

pub async fn fetch_smartrecruiters(
    http: &reqwest::Client,
    board: &SmartRecruitersBoard,
) -> SourceOutcome {
    let base = env("SMARTRECRUITERS_API_BASE")
        .unwrap_or_else(|| "https://api.smartrecruiters.com/v1/companies".to_string());
    let url = format!(
        "{}/{}/postings?limit=100",
        base.trim_end_matches('/'),
        board.identifier.trim()
    );
    let source_id = format!("smartrecruiters:{}", board.identifier.trim().to_lowercase());
    let source_name = format!("SmartRecruiters ({})", board.company);

    let res = match http
        .get(&url)
        .timeout(StdDuration::from_secs(20))
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            return SourceOutcome::err(
                source_name,
                "smartrecruiters",
                "unavailable",
                format!("request failed: {e}"),
            );
        }
    };
    let code = res.status().as_u16();
    if !res.status().is_success() {
        return SourceOutcome::err(
            source_name,
            "smartrecruiters",
            status_from_http(code),
            format!("HTTP {code}"),
        );
    }
    let body = match read_limited_body(res, MAX_API_RESPONSE_BYTES).await {
        Ok(b) => b,
        Err(e) => {
            return SourceOutcome::err(source_name, "smartrecruiters", "error", e.to_string())
        }
    };
    let Ok(v) = serde_json::from_str::<Value>(&body) else {
        return SourceOutcome::err(
            source_name,
            "smartrecruiters",
            "error",
            "invalid JSON".into(),
        );
    };

    let mut candidates = Vec::new();
    for j in v["content"].as_array().cloned().unwrap_or_default() {
        let title = j["name"].as_str().unwrap_or("").to_string();
        let id = j["id"].as_str().unwrap_or("");
        let job_url = j["ref"]
            .as_str()
            .filter(|u| u.starts_with("http") && !u.contains("api.smartrecruiters.com"))
            .map(String::from)
            .unwrap_or_else(|| {
                if id.is_empty() {
                    String::new()
                } else {
                    format!(
                        "https://jobs.smartrecruiters.com/{}/{}",
                        board.identifier.trim(),
                        id
                    )
                }
            });
        let city = j["location"]["city"].as_str().unwrap_or("");
        let country = j["location"]["country"].as_str().unwrap_or("");
        let remote = j["location"]["remote"].as_bool() == Some(true);
        let mut location = match (city.is_empty(), country.is_empty()) {
            (false, false) => format!("{city}, {country}"),
            (false, true) => city.to_string(),
            (true, false) => country.to_string(),
            (true, true) => String::new(),
        };
        if remote && !location.to_lowercase().contains("remote") {
            location = if location.is_empty() {
                "Remote".into()
            } else {
                format!("{location} (Remote)")
            };
        }
        let posted = j["releasedDate"].as_str().unwrap_or("").to_string();
        let employment_type = j["typeOfEmployment"]["label"]
            .as_str()
            .unwrap_or("")
            .to_string();
        let exp = j["experienceLevel"]["label"]
            .as_str()
            .unwrap_or("")
            .to_string();
        let dept = j["department"]["label"].as_str().unwrap_or("");
        let summary = if dept.is_empty() {
            title.clone()
        } else {
            format!("Department: {dept}. Role: {title}")
        };

        candidates.push(JobCandidate {
            title,
            company: board.company.clone(),
            location,
            employment_type,
            experience: exp,
            apply_url: job_url.clone(),
            url: job_url,
            source: "SmartRecruiters".into(),
            source_id: source_id.clone(),
            requisition_id: id.to_string(),
            posted,
            summary,
            status: JobStatus::Active,
            authoritative: true,
            ..Default::default()
        });
    }

    SourceOutcome::ok(source_name, "smartrecruiters", candidates, Some(source_id))
}

pub async fn fetch_workday(http: &reqwest::Client, board: &WorkdayBoard) -> SourceOutcome {
    let source_name = format!("Workday ({})", board.company);
    let source_id = format!("workday:{}", board.tenant.trim().to_lowercase());
    let base_override = env("WORKDAY_API_BASE");

    let queries: Vec<String> = if board.queries.is_empty() {
        vec![
            "RTL".into(),
            "ASIC".into(),
            "Verification".into(),
            "FPGA".into(),
            "Physical Design".into(),
            "SoC".into(),
            "Silicon Validation".into(),
            "Graduate".into(),
            "Apprentice".into(),
        ]
    } else {
        board.queries.clone()
    };

    let endpoint = match &base_override {
        Some(b) => format!(
            "{}/wday/cxs/{}/{}/jobs",
            b.trim_end_matches('/'),
            board.tenant.trim(),
            board.site.trim()
        ),
        None => format!(
            "https://{}/wday/cxs/{}/{}/jobs",
            board.host.trim(),
            board.tenant.trim(),
            board.site.trim()
        ),
    };
    let web_base = match &base_override {
        Some(b) => format!("{}/en-US/{}", b.trim_end_matches('/'), board.site.trim()),
        None => format!("https://{}/en-US/{}", board.host.trim(), board.site.trim()),
    };

    let mut candidates = Vec::new();
    let mut seen_paths = std::collections::HashSet::new();
    let mut had_success = false;
    let mut last_err = String::new();
    let mut last_status = "error";

    for q in &queries {
        let payload = json!({
            "appliedFacets": {},
            "limit": 20,
            "offset": 0,
            "searchText": q
        });
        let res = match http
            .post(&endpoint)
            .header("Accept", "application/json")
            .json(&payload)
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
            last_status = status_from_http(code);
            last_err = format!("HTTP {code}");
            if code == 429 || code == 403 {
                break;
            }
            continue;
        }
        let body = match read_limited_body(res, MAX_API_RESPONSE_BYTES).await {
            Ok(b) => b,
            Err(e) => {
                last_status = "error";
                last_err = e.to_string();
                continue;
            }
        };
        let Ok(v) = serde_json::from_str::<Value>(&body) else {
            last_status = "error";
            last_err = "invalid JSON".into();
            continue;
        };
        had_success = true;
        for j in v["jobPostings"].as_array().cloned().unwrap_or_default() {
            let ext_path = j["externalPath"].as_str().unwrap_or("").trim();
            if ext_path.is_empty() || !seen_paths.insert(ext_path.to_string()) {
                continue;
            }
            let title = j["title"].as_str().unwrap_or("").to_string();
            let location = j["locationsText"].as_str().unwrap_or("").to_string();
            let posted = j["postedOn"].as_str().unwrap_or("").to_string();
            let bullet_text = j["bulletFields"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str())
                        .collect::<Vec<_>>()
                        .join(" · ")
                })
                .unwrap_or_default();
            let job_url = if ext_path.starts_with("http") {
                ext_path.to_string()
            } else {
                format!("{web_base}{ext_path}")
            };

            let req_id = crate::normalize::extract_requisition_id(&job_url, &title, &bullet_text);
            candidates.push(JobCandidate {
                title,
                company: board.company.clone(),
                location,
                apply_url: job_url.clone(),
                url: job_url,
                source: "Workday".into(),
                source_id: source_id.clone(),
                requisition_id: req_id,
                posted,
                summary: bullet_text,
                status: JobStatus::Active,
                authoritative: true,
                ..Default::default()
            });
        }
        tokio::time::sleep(StdDuration::from_millis(900)).await;
    }

    if !had_success {
        return SourceOutcome::err(source_name, "workday", last_status, last_err);
    }
    SourceOutcome::ok(source_name, "workday", candidates, None)
}
