use crate::ai::{parse_candidate_classification, AiClient};
use crate::models::{
    AshbyBoard, CareerPageSource, DateStatus, Db, GreenhouseBoard, Job, JobCandidate, JobStatus,
    LeverBoard, Profile, ScoringConfig, VerificationStatus,
};
use crate::normalize::{
    build_job_base, canonicalize_url, dedup_title_company_key, find_posted, has_word,
    is_allowed_alert_feed, job_id, post_age_days, safe_http_url, scrub_phone, tidy_title,
};
use crate::scoring::{is_relevant, keyword_score};
use crate::sources::career_html::parse_career_html;
use crate::sources::groq_search::parse_groq_search_json;
use crate::sources::rss::parse_rss_atom;
use crate::validation::{validate_job, ValidationResult};
use crate::verify::verify_job_live;
use crate::{find_duplicate_index, jobs_data_url, merge_duplicate_job, run_pipeline};
use chrono::{FixedOffset, NaiveDate, TimeZone};
use std::collections::HashSet;
use std::io::{Read, Write};
use std::net::TcpListener;
use tokio::sync::Mutex;

static ENV_LOCK: Mutex<()> = Mutex::const_new(());

fn sample_profile() -> Profile {
    Profile {
        name: "Ishaan Bhimajiyani".into(),
        email: "ishaanbhimaji@gmail.com".into(),
        phone: String::new(),
        experience_years: 0.0,
        summary: "2026 ECE graduate focused on RTL design and verification using Verilog, Vivado, QuestaSim, and OpenLane.".into(),
        searches: vec![],
        core_skills: vec![
            "Verilog".into(),
            "SystemVerilog".into(),
            "Digital Electronics".into(),
            "Static Timing Analysis".into(),
            "Vivado".into(),
            "QuestaSim".into(),
            "OpenLane".into(),
            "APB".into(),
            "AMBA".into(),
            "FSM".into(),
            "Python".into(),
        ],
        ai_skills: vec![
            "RTL design".into(),
            "Functional verification".into(),
            "Physical design".into(),
            "FPGA".into(),
        ],
        good_titles: vec![
            "RTL Design Engineer".into(),
            "RTL Intern".into(),
            "Design Verification Engineer".into(),
            "Physical Design Engineer".into(),
            "FPGA Engineer".into(),
            "Graduate Engineer Trainee".into(),
            "Graduate Apprentice".into(),
        ],
        good_locations: vec![
            "Ahmedabad".into(),
            "Gujarat".into(),
            "Bengaluru".into(),
            "Bangalore".into(),
            "Hyderabad".into(),
            "Pune".into(),
            "Noida".into(),
            "Remote".into(),
            "India".into(),
        ],
        domain_bonus: vec![
            "semiconductor".into(),
            "asic".into(),
            "fpga".into(),
            "vlsi".into(),
            "eda".into(),
            "silicon".into(),
        ],
        target_companies: vec![
            "AMD".into(),
            "Qualcomm".into(),
            "Cadence".into(),
            "Synopsys".into(),
            "Tenstorrent".into(),
            "Astera Labs".into(),
            "MosChip".into(),
            "eInfochips".into(),
        ],
        exclude: vec![
            "sales executive".into(),
            "telecaller".into(),
            "web developer".into(),
        ],
        alert_feeds: vec![],
        rss_feeds: vec![],
        greenhouse_boards: vec![],
        lever_boards: vec![],
        ashby_boards: vec![],
        smartrecruiters_boards: vec![],
        workday_boards: vec![],
        career_pages: vec![],
        enable_public_apis: false,
        enable_ai_search: false,
        scoring: ScoringConfig::default(),
        ai: Default::default(),
        dashboard_min_score: 40,
        require_skill_match: true,
        keep_days: 15,
        max_ai_scores_per_run: 10,
        max_cover_letters_per_run: 4,
        min_score_for_cover_letter: 60,
        searches_per_run: 2,
        max_post_age_days: 15,
    }
}

#[test]
fn case_insensitive_matching_works() {
    assert!(has_word(
        "rtl design engineer using verilog and apb",
        "Verilog"
    ));
    assert!(has_word("VERILOG AND SYSTEMVERILOG", "systemverilog"));
    assert!(has_word(
        "Experience with Static Timing Analysis (STA)",
        "static timing analysis"
    ));
    assert!(has_word("Knowledge of RTL Design & FSM", "rtl design"));
    assert!(!has_word("JavaScript developer", "Verilog"));

    let p = sample_profile();
    let mut job = Job {
        title: "RTL DESIGN INTERN".into(),
        company: "amd".into(),
        location: "bengaluru".into(),
        summary: "digital electronics, verilog, questasim, amba apb, 0-1 years".into(),
        url: "https://example.com/job/1".into(),
        ..Default::default()
    };
    assert!(is_relevant(&p, &job));
    keyword_score(&p, &mut job);
    assert!(job.score >= 70, "expected Strong score, got {}", job.score);
    assert_eq!(job.match_tier, "Strong");
}

#[test]
fn graduate_role_without_verilog_is_not_dropped() {
    let p = sample_profile();
    let mut job = Job {
        title: "Graduate Engineer Trainee - Silicon Engineering".into(),
        company: "Qualcomm".into(),
        location: "Hyderabad, India".into(),
        summary: "Entry-level graduate opportunity for ECE freshers in semiconductor engineering."
            .into(),
        url: "https://qualcomm.wd5.myworkdayjobs.com/job/123".into(),
        ..Default::default()
    };
    assert!(is_relevant(&p, &job));
    keyword_score(&p, &mut job);
    assert!(
        job.score >= 45,
        "expected Possible/Strong score, got {}",
        job.score
    );
}

#[test]
fn senior_and_excluded_jobs_are_filtered_or_penalized() {
    let p = sample_profile();
    let senior = Job {
        title: "Staff ASIC Design Engineer".into(),
        company: "AMD".into(),
        location: "Bengaluru".into(),
        summary: "8+ years of RTL design experience in Verilog and SystemVerilog.".into(),
        url: "https://amd.com/jobs/999".into(),
        ..Default::default()
    };
    assert!(!is_relevant(&p, &senior));

    let sales = Job {
        title: "Sales Executive - Semiconductor".into(),
        company: "Distributor".into(),
        location: "Ahmedabad".into(),
        summary: "B2B sales executive for electronics".into(),
        url: "https://example.com/sales".into(),
        ..Default::default()
    };
    assert!(!is_relevant(&p, &sales));

    let python_backend = Job {
        title: "Python Backend Engineer".into(),
        company: "CloudCorp".into(),
        location: "Remote".into(),
        summary: "Build REST APIs in Python and Linux.".into(),
        url: "https://example.com/py".into(),
        ..Default::default()
    };
    assert!(!is_relevant(&p, &python_backend));

    let senior_sw = Job {
        title: "Software Engineer - 5 to 8 years - Wi-Fi".into(),
        company: "Cisco".into(),
        location: "Bangalore, India".into(),
        summary: "C/C++ and Python development.".into(),
        url: "https://cisco.wd5.myworkdayjobs.com/job/1".into(),
        ..Default::default()
    };
    assert!(!is_relevant(&p, &senior_sw));
}

#[test]
fn date_parsing_handles_all_common_formats() {
    let today = NaiveDate::from_ymd_opt(2026, 12, 10).unwrap();
    assert_eq!(post_age_days("30/10/2026", today), Some(41));
    assert_eq!(post_age_days("10/25/2026", today), Some(46));
    assert_eq!(post_age_days("4 Dec 2026", today), Some(6));
    assert_eq!(post_age_days("Dec 4, 2026", today), Some(6));
    assert_eq!(post_age_days("Posted on 08-12-2026", today), Some(2));
    assert_eq!(post_age_days("2026-12-08T10:30:00Z", today), Some(2));
    assert_eq!(post_age_days("3 days ago", today), Some(3));
    assert_eq!(post_age_days("a day ago", today), Some(1));
    assert_eq!(post_age_days("2w ago", today), Some(14));
    assert_eq!(post_age_days("just posted", today), Some(0));
    assert_eq!(post_age_days("30+ days ago", today), Some(30));
    assert_eq!(post_age_days("", today), None);
}

#[test]
fn duplicate_detection_normalizes_urls_and_avoids_unknown_collision() {
    let u1 =
        "https://boards.greenhouse.io/asteralabs/jobs/12345?utm_source=linkedin&gh_src=abc#apply";
    let u2 = "https://boards.greenhouse.io/asteralabs/jobs/12345/";
    assert_eq!(canonicalize_url(u1), canonicalize_url(u2));
    assert_eq!(job_id(u1), job_id(u2));

    // Different query job IDs must NOT collide
    let u3 = "https://boards.greenhouse.io/asteralabs/jobs?gh_jid=111";
    let u4 = "https://boards.greenhouse.io/asteralabs/jobs?gh_jid=222";
    assert_ne!(job_id(u3), job_id(u4));

    assert_eq!(
        dedup_title_company_key("RTL Design Engineer", "AMD India Pvt Ltd"),
        dedup_title_company_key("rtl  design engineer!", "AMD")
    );
    assert_eq!(
        dedup_title_company_key("RTL Design Engineer", "Unknown"),
        None
    );
}

#[test]
fn job_validation_rejects_junk_expired_and_foreign_roles() {
    let today = NaiveDate::from_ymd_opt(2026, 12, 10).unwrap();

    let mut junk = Job {
        title: "Careers".into(),
        url: "https://example.com/careers".into(),
        ..Default::default()
    };
    assert_eq!(
        validate_job(&mut junk, today, 14),
        ValidationResult::InvalidTitle
    );

    let mut search_page = Job {
        title: "RTL Engineer Jobs in Bengaluru".into(),
        url: "https://www.naukri.com/rtl-engineer-jobs-in-bengaluru".into(),
        ..Default::default()
    };
    assert_eq!(
        validate_job(&mut search_page, today, 14),
        ValidationResult::SearchOrGenericPage
    );

    let mut foreign = Job {
        title: "RTL Design Engineer".into(),
        company: "Tenstorrent".into(),
        location: "Austin, Texas, United States".into(),
        url: "https://boards.greenhouse.io/tenstorrent/jobs/55".into(),
        ..Default::default()
    };
    assert_eq!(
        validate_job(&mut foreign, today, 14),
        ValidationResult::NonIndiaLocation
    );

    let mut closed = Job {
        title: "FPGA Intern".into(),
        company: "Vicharak".into(),
        location: "Surat, Gujarat".into(),
        summary: "Sorry, this job is no longer accepting applications.".into(),
        url: "https://vicharak.in/jobs/1".into(),
        ..Default::default()
    };
    assert_eq!(
        validate_job(&mut closed, today, 14),
        ValidationResult::ExpiredListing
    );
    assert_eq!(closed.status, JobStatus::Expired);

    let mut unknown_date = build_job_base(
        JobCandidate {
            title: "RTL Design Intern".into(),
            company: "Tenstorrent".into(),
            location: "Bengaluru, India".into(),
            url: "https://boards.greenhouse.io/tenstorrent/jobs/77".into(),
            posted: String::new(), // should remain empty, never invented, and rejected by strict filter!
            summary: "Work on Verilog RTL and verification.".into(),
            status: JobStatus::Active,
            ..Default::default()
        },
        today,
    );
    assert_eq!(
        validate_job(&mut unknown_date, today, 15),
        ValidationResult::UnknownDate
    );
    assert_eq!(unknown_date.posted, "");

    let mut valid = build_job_base(
        JobCandidate {
            title: "RTL Design Intern".into(),
            company: "Tenstorrent".into(),
            location: "Bengaluru, India".into(),
            url: "https://boards.greenhouse.io/tenstorrent/jobs/78".into(),
            posted: "2026-12-08".into(),
            summary: "Work on Verilog RTL and verification.".into(),
            status: JobStatus::Active,
            authoritative: true,
            ..Default::default()
        },
        today,
    );
    assert_eq!(validate_job(&mut valid, today, 15), ValidationResult::Valid);
    assert_eq!(valid.posted, "2026-12-08");
    assert_eq!(valid.status, JobStatus::Active);
    assert_eq!(valid.date_status, DateStatus::VerifiedRecent);
}

#[test]
fn phone_scrub_and_url_security() {
    assert_eq!(
        scrub_phone("Regards,\nIshaan\n+91 9000012345\nme@x.com"),
        "Regards,\nIshaan\nme@x.com"
    );
    assert!(safe_http_url("https://jobs.example.com/role"));
    assert!(!safe_http_url("javascript:alert(1)"));
    assert!(is_allowed_alert_feed(
        "https://www.google.com/alerts/feeds/123/456"
    ));
    assert!(!is_allowed_alert_feed(
        "https://evil.example.com/alerts/feeds/123/456"
    ));
    assert_eq!(
        jobs_data_url("https://owner.github.io/job-finder")
            .unwrap()
            .as_str(),
        "https://owner.github.io/job-finder/jobs.json"
    );
}

#[test]
fn parses_rss_and_career_jsonld() {
    let rss = r#"
    <feed xmlns="http://www.w3.org/2005/Atom">
      <entry>
        <title>&lt;b&gt;RTL Design Engineer&lt;/b&gt; - eInfochips</title>
        <link href="https://www.google.com/url?rct=j&amp;url=https://careers.einfochips.com/job/rtl-1&amp;ct=ga"/>
        <published>2026-12-09T10:00:00Z</published>
        <content type="html">Hiring fresher ECE graduate in Ahmedabad for Verilog RTL design.</content>
      </entry>
    </feed>"#;
    let items = parse_rss_atom(rss, true);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].url, "https://careers.einfochips.com/job/rtl-1");
    assert_eq!(items[0].title, "RTL Design Engineer - eInfochips");

    let html = r#"
    <html><head>
    <script type="application/ld+json">
    {
      "@type": "JobPosting",
      "title": "Physical Design Trainee",
      "datePosted": "2026-12-08",
      "employmentType": "FULL_TIME",
      "hiringOrganization": { "name": "MosChip" },
      "jobLocation": { "address": { "addressLocality": "Hyderabad" } },
      "url": "https://moschip.com/careers/pd-trainee",
      "description": "<p>OpenLane, STA, floorplanning, CTS for ECE freshers.</p>"
    }
    </script></head></html>"#;
    let parsed = parse_career_html(html, "MosChip", "https://moschip.com/careers");
    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed[0].title, "Physical Design Trainee");
    assert_eq!(parsed[0].location, "Hyderabad");
}

#[test]
fn titles_clean_up_correctly() {
    assert_eq!(
        tidy_title("RTL Design Engineer job at MosChip - Instahyre", ""),
        ("RTL Design Engineer".into(), "MosChip".into())
    );
    assert_eq!(
        tidy_title("AMD hiring Graduate Engineer Trainee Job in Bengaluru", ""),
        ("Graduate Engineer Trainee".into(), "AMD".into())
    );
}

fn start_mock_http_server(routes: Vec<(&'static str, u16, &'static str, &'static str)>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let base = format!("http://{addr}");

    std::thread::spawn(move || {
        // Serve up to 20 requests for the test duration
        for _ in 0..20 {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let path = req
                .lines()
                .next()
                .and_then(|l| l.split_whitespace().nth(1))
                .unwrap_or("/");

            let (status, ctype, body) = routes
                .iter()
                .find(|(p, _, _, _)| path.starts_with(p))
                .map(|(_, s, ct, b)| (*s, *ct, *b))
                .unwrap_or((404, "text/plain", "not found"));

            let resp = format!(
                "HTTP/1.1 {status} OK\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });

    base
}

#[tokio::test]
async fn end_to_end_pipeline_works_without_groq_and_handles_source_failures() {
    let _guard = ENV_LOCK.lock().await;
    let mock_base = start_mock_http_server(vec![
        (
            "/gh/tenstorrent/jobs",
            200,
            "application/json",
            r#"{
                "jobs": [
                    {
                        "title": "RTL Design Engineer - Entry Level",
                        "absolute_url": "https://boards.greenhouse.io/tenstorrent/jobs/101?utm_source=test",
                        "location": {"name": "Bengaluru, India"},
                        "first_published": "2026-12-09T09:00:00Z",
                        "content": "<p>0-2 years experience in Verilog, SystemVerilog, and AMBA AXI/APB.</p>",
                        "departments": [{"name": "Silicon Engineering"}]
                    },
                    {
                        "title": "RTL Design Engineer",
                        "absolute_url": "https://boards.greenhouse.io/tenstorrent/jobs/102",
                        "location": {"name": "Austin, TX, United States"},
                        "first_published": "2026-12-09T09:00:00Z",
                        "content": "<p>US onsite role.</p>"
                    }
                ]
            }"#,
        ),
        (
            "/gh/brokenboard/jobs",
            503,
            "text/plain",
            "upstream unavailable",
        ),
        (
            "/lever/asteralabs",
            200,
            "application/json",
            r#"[
                {
                    "text": "Design Verification Intern",
                    "hostedUrl": "https://jobs.lever.co/asteralabs/dv-1",
                    "categories": {"location": "Bengaluru, India", "commitment": "Internship"},
                    "createdAt": 1796774400000,
                    "descriptionPlain": "Functional verification using SystemVerilog, QuestaSim, and Python."
                }
            ]"#,
        ),
        ("/ashby/vicharak", 429, "text/plain", "rate limit exceeded"),
    ]);

    std::env::set_var("GREENHOUSE_API_BASE", format!("{mock_base}/gh"));
    std::env::set_var("LEVER_API_BASE", format!("{mock_base}/lever"));
    std::env::set_var("ASHBY_API_BASE", format!("{mock_base}/ashby"));

    let mut p = sample_profile();
    p.greenhouse_boards = vec![
        GreenhouseBoard {
            company: "Tenstorrent".into(),
            board_token: "tenstorrent".into(),
        },
        GreenhouseBoard {
            company: "BrokenBoard".into(),
            board_token: "brokenboard".into(),
        },
    ];
    p.lever_boards = vec![LeverBoard {
        company: "Astera Labs".into(),
        site: "asteralabs".into(),
    }];
    p.ashby_boards = vec![AshbyBoard {
        company: "Vicharak".into(),
        board: "vicharak".into(),
    }];
    p.career_pages = vec![CareerPageSource {
        company: "BadHost".into(),
        url: "http://localhost/bad".into(), // safely skipped
    }];

    // Seed DB with an old closed Greenhouse job from Tenstorrent to verify authoritative expiry detection
    let mut prev_db = Db::default();
    prev_db.jobs.push(Job {
        id: job_id("https://boards.greenhouse.io/tenstorrent/jobs/999"),
        title: "Old FPGA Intern".into(),
        company: "Tenstorrent".into(),
        location: "Bengaluru".into(),
        url: "https://boards.greenhouse.io/tenstorrent/jobs/999".into(),
        source: "Greenhouse".into(),
        source_id: "greenhouse:tenstorrent".into(),
        summary: "Verilog FPGA".into(),
        status: JobStatus::Active,
        first_seen: "2026-12-05".into(),
        ..Default::default()
    });

    let http = reqwest::Client::builder()
        .https_only(false)
        .build()
        .unwrap();
    let ist = FixedOffset::east_opt(5 * 3600 + 1800).unwrap();
    let now_ist = ist.with_ymd_and_hms(2026, 12, 10, 10, 30, 0).unwrap();

    // Run pipeline with ai = None (Groq completely unavailable!)
    let result_db = run_pipeline(&http, &p, prev_db, None, now_ist).await;

    std::env::remove_var("GREENHOUSE_API_BASE");
    std::env::remove_var("LEVER_API_BASE");
    std::env::remove_var("ASHBY_API_BASE");

    assert!(!result_db.ai_enabled);
    assert_eq!(result_db.runs.len(), 1);
    let run = &result_db.runs[0];
    assert_eq!(
        run.new, 2,
        "Expected 2 new Indian jobs despite 503/429/no-AI"
    );

    // Old job 999 should be marked Expired because Tenstorrent board succeeded and no longer lists it,
    // and removed from the active dashboard dataset.
    assert!(
        !result_db.jobs.iter().any(|j| j.title == "Old FPGA Intern"),
        "closed/expired job must be removed from active jobs.json"
    );
    assert!(run.diagnostics.expired_listings_rejected >= 1);

    // New Tenstorrent job should be active, Strong match, normalized URL (utm stripped)
    let rtl_job = result_db
        .jobs
        .iter()
        .find(|j| j.title == "RTL Design Engineer - Entry Level")
        .expect("new RTL job stored");
    assert_eq!(
        rtl_job.url,
        "https://boards.greenhouse.io/tenstorrent/jobs/101"
    );
    assert_eq!(rtl_job.status, JobStatus::Active);
    assert_eq!(rtl_job.match_tier, "Strong");
    assert!(rtl_job.score >= 70);

    // Check per-source statistics captured failure states cleanly
    assert!(run
        .sources
        .iter()
        .any(|s| s.source.contains("BrokenBoard") && s.status == "unavailable"));
    assert!(run
        .sources
        .iter()
        .any(|s| s.source.contains("Vicharak") && s.status == "rate_limited"));
}

#[tokio::test]
async fn ai_quota_exhaustion_preserves_jobs_and_deterministic_scores() {
    let _guard = ENV_LOCK.lock().await;
    let mock_base = start_mock_http_server(vec![
        (
            "/gh/sifive/jobs",
            200,
            "application/json",
            r#"{
                "jobs": [
                    {
                        "title": "RTL Design Intern",
                        "absolute_url": "https://boards.greenhouse.io/sifive/jobs/501",
                        "location": {"name": "Bengaluru, India"},
                        "first_published": "2026-12-09T09:00:00Z",
                        "content": "<p>Verilog RTL design, Vivado, and Digital Electronics for ECE freshers.</p>"
                    }
                ]
            }"#,
        ),
        (
            "/ai/models",
            200,
            "application/json",
            r#"{"data":[{"id":"llama-3.3-70b-versatile"}]}"#,
        ),
        (
            "/ai/chat/completions",
            429,
            "application/json",
            r#"{"error":{"message":"Rate limit reached per day (TPD)"}}"#,
        ),
    ]);

    std::env::set_var("GREENHOUSE_API_BASE", format!("{mock_base}/gh"));
    std::env::set_var("AI_BASE_URL", format!("{mock_base}/ai"));
    std::env::set_var("AI_API_KEY", "test-dummy-key");
    std::env::set_var("AI_MODEL", "llama-3.3-70b-versatile");

    let mut p = sample_profile();
    p.greenhouse_boards = vec![GreenhouseBoard {
        company: "SiFive".into(),
        board_token: "sifive".into(),
    }];

    let http = reqwest::Client::builder()
        .https_only(false)
        .build()
        .unwrap();
    let ai = AiClient::from_env_and_profile(http.clone(), &p).await;
    assert!(ai.is_some());

    let ist = FixedOffset::east_opt(5 * 3600 + 1800).unwrap();
    let now_ist = ist.with_ymd_and_hms(2026, 12, 10, 10, 30, 0).unwrap();

    let db = run_pipeline(&http, &p, Db::default(), ai.as_ref(), now_ist).await;

    std::env::remove_var("GREENHOUSE_API_BASE");
    std::env::remove_var("AI_BASE_URL");
    std::env::remove_var("AI_API_KEY");
    std::env::remove_var("AI_MODEL");

    assert_eq!(db.jobs.len(), 1);
    let j = &db.jobs[0];
    assert_eq!(j.title, "RTL Design Intern");
    assert!(
        !j.ai,
        "ai flag should remain false when quota exhausted so next run retries"
    );
    assert!(
        j.score >= 70,
        "deterministic score should still be preserved: {}",
        j.score
    );
    assert_eq!(j.match_tier, "Strong");
}

#[test]
fn test_1_genuine_individual_rtl_vacancy() {
    let p = sample_profile();
    let today = NaiveDate::from_ymd_opt(2026, 12, 10).unwrap();
    let mut job = build_job_base(
        JobCandidate {
            title: "RTL Design Engineer".into(),
            company: "Astera Labs".into(),
            location: "Bengaluru, India".into(),
            employment_type: "Full-time".into(),
            url: "https://boards.greenhouse.io/asteralabs/jobs/88101".into(),
            apply_url: "https://boards.greenhouse.io/asteralabs/jobs/88101".into(),
            source: "Greenhouse".into(),
            posted: "2026-12-08".into(),
            summary: "Entry-level RTL design using Verilog, SystemVerilog, AMBA AXI, and synthesis for 0-2 years.".into(),
            status: JobStatus::Active,
            authoritative: true,
            ..Default::default()
        },
        today,
    );
    assert_eq!(validate_job(&mut job, today, 14), ValidationResult::Valid);
    assert_eq!(job.date_status, DateStatus::VerifiedRecent);
    assert_eq!(job.verification_status, VerificationStatus::VerifiedOpen);
    assert!(is_relevant(&p, &job));
    keyword_score(&p, &mut job);
    assert!(job.score >= 70, "expected Strong score, got {}", job.score);
}

#[test]
fn test_2_rejects_linkedin_post_20_rtl_openings() {
    let today = NaiveDate::from_ymd_opt(2026, 12, 10).unwrap();
    let mut post = build_job_base(
        JobCandidate {
            title: "RTL Design Intern Open Positions: 20".into(),
            company: "VLSI Updates".into(),
            location: "Bengaluru, India".into(),
            url: "https://www.linkedin.com/posts/vlsi-updates_rtl-intern-activity-12345".into(),
            source: "LinkedIn post".into(),
            summary: "Multiple RTL Design Intern openings across Bengaluru companies. Apply soon."
                .into(),
            status: JobStatus::Uncertain,
            ..Default::default()
        },
        today,
    );
    assert_eq!(
        validate_job(&mut post, today, 14),
        ValidationResult::NonJobPost
    );
}

#[test]
fn test_3_rejects_linkedin_1000_plus_vlsi_jobs() {
    let today = NaiveDate::from_ymd_opt(2026, 12, 10).unwrap();
    let mut collection_url = build_job_base(
        JobCandidate {
            title: "Vlsi Fresher Jobs in Greater Bengaluru Area (1,000+ Open Roles)".into(),
            company: "LinkedIn".into(),
            location: "Bengaluru, India".into(),
            url: "https://www.linkedin.com/jobs/vlsi-fresher-jobs-in-greater-bengaluru-area".into(),
            source: "LinkedIn".into(),
            summary: "Today's top 1,000+ Vlsi Fresher jobs in Greater Bengaluru Area.".into(),
            status: JobStatus::Uncertain,
            ..Default::default()
        },
        today,
    );
    assert_eq!(
        validate_job(&mut collection_url, today, 14),
        ValidationResult::SearchOrGenericPage
    );

    let mut post_variant = build_job_base(
        JobCandidate {
            title: "Vlsi Fresher Jobs in Greater Bengaluru Area (1,000+ Open Roles)".into(),
            company: "TechCommunity".into(),
            location: "Bengaluru, India".into(),
            url: "https://www.linkedin.com/posts/techcommunity_vlsi-1000-jobs-999".into(),
            source: "LinkedIn post".into(),
            summary: "1,000+ Open Roles in Bengaluru for freshers.".into(),
            status: JobStatus::Uncertain,
            ..Default::default()
        },
        today,
    );
    assert_eq!(
        validate_job(&mut post_variant, today, 14),
        ValidationResult::NonJobPost
    );
}

#[tokio::test]
async fn test_4_and_5_closed_vacancy_and_inaccessible_page_verification() {
    let mock_base = start_mock_http_server(vec![
        (
            "/jobs/closed-msg",
            200,
            "text/html",
            "<html><body><h1>RTL Design Engineer</h1><p>Applications are closed. This job is no longer available.</p></body></html>",
        ),
        ("/jobs/removed-404", 404, "text/plain", "Not Found"),
        (
            "/jobs/blocked-403",
            403,
            "text/html",
            "<html><body>Access Denied - automated request blocked</body></html>",
        ),
        (
            "/jobs/live-open",
            200,
            "text/html",
            r#"<html><head><script type="application/ld+json">{"@type":"JobPosting","title":"ASIC Design Engineer","datePosted":"2026-12-09","description":"Verilog RTL and ASIC design in Bengaluru."}</script></head><body><h1>ASIC Design Engineer</h1><p>Apply now for Verilog RTL design.</p></body></html>"#,
        ),
    ]);

    let http = reqwest::Client::builder()
        .https_only(false)
        .build()
        .unwrap();
    let today = NaiveDate::from_ymd_opt(2026, 12, 10).unwrap();
    let mut blocked_domains = HashSet::new();

    // 4a. Closed message on official page -> Expired / Closed
    let mut closed_msg = build_job_base(
        JobCandidate {
            title: "RTL Design Engineer".into(),
            company: "CGSemi".into(),
            location: "Sanand, Gujarat".into(),
            url: format!("{mock_base}/jobs/closed-msg"),
            summary: "RTL Design in Verilog.".into(),
            status: JobStatus::Uncertain,
            ..Default::default()
        },
        today,
    );
    verify_job_live(&http, &mut closed_msg, today, 14, &mut blocked_domains).await;
    assert_eq!(closed_msg.status, JobStatus::Expired);
    assert_eq!(closed_msg.verification_status, VerificationStatus::Closed);

    // 4b. HTTP 404 -> Expired / Closed
    let mut removed_404 = build_job_base(
        JobCandidate {
            title: "RTL Design Engineer".into(),
            company: "CGSemi".into(),
            location: "Sanand, Gujarat".into(),
            url: format!("{mock_base}/jobs/removed-404"),
            summary: "RTL Design in Verilog.".into(),
            status: JobStatus::Uncertain,
            ..Default::default()
        },
        today,
    );
    verify_job_live(&http, &mut removed_404, today, 14, &mut blocked_domains).await;
    assert_eq!(removed_404.status, JobStatus::Expired);
    assert_eq!(removed_404.verification_status, VerificationStatus::Closed);

    // 5. Inaccessible HTTP 403 -> NOT rejected, marked Unverified
    let mut blocked_403 = build_job_base(
        JobCandidate {
            title: "Design Verification Engineer".into(),
            company: "BlockedSemicon".into(),
            location: "Bengaluru, India".into(),
            url: format!("{mock_base}/jobs/blocked-403"),
            summary: "SystemVerilog UVM verification.".into(),
            status: JobStatus::Uncertain,
            ..Default::default()
        },
        today,
    );
    verify_job_live(&http, &mut blocked_403, today, 14, &mut blocked_domains).await;
    assert_eq!(blocked_403.status, JobStatus::Uncertain);
    assert_eq!(
        blocked_403.verification_status,
        VerificationStatus::Unverified
    );

    // Bonus: live 200 JobPosting page -> VerifiedOpen + extracted datePosted
    let mut blocked_fresh = HashSet::new();
    let mut live_open = build_job_base(
        JobCandidate {
            title: "ASIC Design Engineer".into(),
            company: "Vicharak".into(),
            location: "Surat, Gujarat".into(),
            url: format!("{mock_base}/jobs/live-open"),
            summary: "ASIC Design role.".into(),
            status: JobStatus::Uncertain,
            ..Default::default()
        },
        today,
    );
    verify_job_live(&http, &mut live_open, today, 14, &mut blocked_fresh).await;
    assert_eq!(live_open.status, JobStatus::Active);
    assert_eq!(
        live_open.verification_status,
        VerificationStatus::VerifiedOpen
    );
    assert_eq!(live_open.posted, "2026-12-09");
    assert_eq!(live_open.date_status, DateStatus::VerifiedRecent);
}

#[test]
fn test_6_and_7_strict_15_day_window_and_unknown_date_rejection() {
    let today = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();

    // Must not invent dates from "apply today" or "indexed on"
    assert_eq!(find_posted("Apply today for RTL Design role"), "");
    assert_eq!(find_posted("Indexed on 2026-12-14 by search engine"), "");
    assert_eq!(
        find_posted("Posted today for RTL Design role"),
        "Posted today"
    );

    // 1. Job posted today (0 days): accepted
    let mut posted_today = build_job_base(
        JobCandidate {
            title: "RTL Design Engineer".into(),
            company: "Tenstorrent".into(),
            location: "Bengaluru, India".into(),
            url: "https://boards.greenhouse.io/tenstorrent/jobs/300".into(),
            posted: "2026-12-14".into(),
            summary: "RTL design in Verilog and SystemVerilog.".into(),
            status: JobStatus::Active,
            authoritative: true,
            ..Default::default()
        },
        today,
    );
    assert_eq!(
        validate_job(&mut posted_today, today, 15),
        ValidationResult::Valid
    );
    assert_eq!(posted_today.date_status, DateStatus::VerifiedRecent);

    // 2. Job posted 7 days ago: accepted
    let mut posted_7d = build_job_base(
        JobCandidate {
            title: "Design Verification Engineer".into(),
            company: "Astera Labs".into(),
            location: "Bengaluru, India".into(),
            url: "https://boards.greenhouse.io/asteralabs/jobs/307".into(),
            posted: "7 days ago".into(),
            summary: "SystemVerilog UVM functional verification.".into(),
            status: JobStatus::Active,
            authoritative: true,
            ..Default::default()
        },
        today,
    );
    assert_eq!(
        validate_job(&mut posted_7d, today, 15),
        ValidationResult::Valid
    );
    assert_eq!(posted_7d.posted, "2026-12-07");

    // 3. Job posted exactly 15 days ago: accepted
    let mut posted_15d = build_job_base(
        JobCandidate {
            title: "Physical Design Engineer".into(),
            company: "Astera Labs".into(),
            location: "Bengaluru, India".into(),
            url: "https://boards.greenhouse.io/asteralabs/jobs/315".into(),
            posted: "2026-11-29".into(), // 15 days before 2026-12-14
            summary: "STA, floorplanning, and CTS.".into(),
            status: JobStatus::Active,
            authoritative: true,
            ..Default::default()
        },
        today,
    );
    assert_eq!(
        validate_job(&mut posted_15d, today, 15),
        ValidationResult::Valid
    );

    // 4. Job posted 16 days ago: rejected
    let mut posted_16d = build_job_base(
        JobCandidate {
            title: "SoC Design Engineer".into(),
            company: "Astera Labs".into(),
            location: "Bengaluru, India".into(),
            url: "https://boards.greenhouse.io/asteralabs/jobs/316".into(),
            posted: "2026-11-28".into(), // 16 days before 2026-12-14
            summary: "SoC RTL design in Verilog.".into(),
            status: JobStatus::Active,
            authoritative: true,
            ..Default::default()
        },
        today,
    );
    assert_eq!(
        validate_job(&mut posted_16d, today, 15),
        ValidationResult::TooOld
    );

    // 5. Job posted 30 days ago: rejected
    let mut posted_30d = build_job_base(
        JobCandidate {
            title: "Silicon Validation Engineer".into(),
            company: "Astera Labs".into(),
            location: "Bengaluru, India".into(),
            url: "https://boards.greenhouse.io/asteralabs/jobs/330".into(),
            posted: "30+ days ago".into(),
            summary: "Post-silicon validation and Verilog debug.".into(),
            status: JobStatus::Active,
            authoritative: true,
            ..Default::default()
        },
        today,
    );
    assert_eq!(
        validate_job(&mut posted_30d, today, 15),
        ValidationResult::TooOld
    );

    // 6. Unknown posting date: rejected even if authoritative/active
    let mut unknown_verified = build_job_base(
        JobCandidate {
            title: "FPGA Design Engineer".into(),
            company: "Vicharak".into(),
            location: "Surat, Gujarat".into(),
            url: "https://vicharak.in/careers/fpga-1".into(),
            posted: String::new(),
            summary: "FPGA design using Vivado and Verilog.".into(),
            status: JobStatus::Active,
            authoritative: true,
            ..Default::default()
        },
        today,
    );
    assert_eq!(
        validate_job(&mut unknown_verified, today, 15),
        ValidationResult::UnknownDate
    );
    assert_eq!(unknown_verified.date_status, DateStatus::DateUnknown);

    // 7. Search-index / Google Alert discovery date without actual posting date: rejected
    let alert_rss = r#"
    <feed xmlns="http://www.w3.org/2005/Atom">
      <entry>
        <title>RTL Design Engineer - MosChip</title>
        <link href="https://careers.moschip.com/jobs/rtl-99"/>
        <published>2026-12-14T08:00:00Z</published>
        <content type="html">Indexed on 2026-12-14. Verilog and SystemVerilog role in Hyderabad, India.</content>
      </entry>
    </feed>"#;
    let alert_items = parse_rss_atom(alert_rss, true);
    assert_eq!(alert_items.len(), 1);
    assert_eq!(alert_items[0].posted, "");
    let mut alert_job = build_job_base(alert_items[0].clone(), today);
    assert_eq!(
        validate_job(&mut alert_job, today, 15),
        ValidationResult::UnknownDate
    );

    let groq_indexed_only = r#"{
        "jobs": [{
            "classification": "individual_job_vacancy",
            "evidence": "Official career listing at MosChip Hyderabad",
            "title": "RTL Design Engineer",
            "company": "MosChip",
            "location": "Hyderabad, India",
            "url": "https://careers.moschip.com/jobs/rtl-99",
            "posted": "indexed 2026-12-14",
            "summary": "Verilog and SystemVerilog role."
        }]
    }"#;
    let groq_batch = parse_groq_search_json(groq_indexed_only).unwrap();
    assert_eq!(groq_batch.accepted[0].posted, "");
    let mut groq_job = build_job_base(groq_batch.accepted[0].clone(), today);
    assert_eq!(
        validate_job(&mut groq_job, today, 15),
        ValidationResult::UnknownDate
    );

    // 8. Expired job posted 2 days ago: rejected
    let mut expired_recent = build_job_base(
        JobCandidate {
            title: "ASIC Design Engineer".into(),
            company: "CGSemi".into(),
            location: "Sanand, Gujarat".into(),
            url: "https://www.cgsemi.com/careers/asic-2".into(),
            posted: "2 days ago".into(),
            summary: "Applications are closed. Position has been filled.".into(),
            status: JobStatus::Uncertain,
            ..Default::default()
        },
        today,
    );
    assert_eq!(
        validate_job(&mut expired_recent, today, 15),
        ValidationResult::ExpiredListing
    );

    // 9. Recent individual LinkedIn vacancy: accepted if otherwise valid
    let mut linkedin_individual = build_job_base(
        JobCandidate {
            title: "RTL Design Engineer".into(),
            company: "AMD".into(),
            location: "Bengaluru, India".into(),
            url: "https://www.linkedin.com/jobs/view/rtl-design-engineer-at-amd-4123456789".into(),
            source: "LinkedIn".into(),
            posted: "3 days ago".into(),
            summary: "0-2 years Verilog and SystemVerilog RTL design in Bengaluru.".into(),
            status: JobStatus::Uncertain,
            ..Default::default()
        },
        today,
    );
    assert_eq!(
        validate_job(&mut linkedin_individual, today, 15),
        ValidationResult::Valid
    );

    // 10. Recent generic LinkedIn hiring post: rejected
    let mut linkedin_generic = build_job_base(
        JobCandidate {
            title: "Hiring Freshers".into(),
            company: "TechRecruit".into(),
            location: "Bengaluru, India".into(),
            url: "https://www.linkedin.com/posts/techrecruit_hiring-freshers-today-777".into(),
            source: "LinkedIn post".into(),
            posted: "2026-12-14".into(),
            summary: "We are hiring across VLSI! Comment interested and drop your resume.".into(),
            status: JobStatus::Uncertain,
            ..Default::default()
        },
        today,
    );
    assert_eq!(
        validate_job(&mut linkedin_generic, today, 15),
        ValidationResult::NonJobPost
    );
}

#[test]
fn test_8_multi_platform_dedup_prefers_official_url_and_preserves_sources() {
    let today = NaiveDate::from_ymd_opt(2026, 12, 10).unwrap();
    let mut jobs = Vec::new();

    let linkedin = build_job_base(
        JobCandidate {
            title: "RTL Design Engineer".into(),
            company: "AMD".into(),
            location: "Bangalore, Karnataka, India".into(),
            url: "https://www.linkedin.com/jobs/view/rtl-design-engineer-at-amd-4123456789?trk=abc"
                .into(),
            source: "LinkedIn".into(),
            requisition_id: "R98765".into(),
            summary: "RTL design with Verilog and SystemVerilog in Bengaluru.".into(),
            status: JobStatus::Uncertain,
            ..Default::default()
        },
        today,
    );
    jobs.push(linkedin);

    let naukri = build_job_base(
        JobCandidate {
            title: "RTL Design Engineer".into(),
            company: "AMD India Pvt Ltd".into(),
            location: "Bengaluru".into(),
            url: "https://www.naukri.com/job-listings-rtl-design-engineer-amd-bengaluru-123456"
                .into(),
            source: "Naukri".into(),
            summary: "Verilog RTL design role at AMD Bengaluru.".into(),
            status: JobStatus::Uncertain,
            ..Default::default()
        },
        today,
    );
    let idx = find_duplicate_index(&jobs, &naukri).expect("Naukri matches LinkedIn");
    merge_duplicate_job(&mut jobs[idx], &naukri, "2026-12-10", false);

    let workday = build_job_base(
        JobCandidate {
            title: "RTL Design Engineer".into(),
            company: "AMD".into(),
            location: "Bengaluru, India".into(),
            url: "https://amd.wd1.myworkdayjobs.com/en-US/AMD/job/Bengaluru/RTL-Design-Engineer_R98765".into(),
            apply_url: "https://amd.wd1.myworkdayjobs.com/en-US/AMD/job/Bengaluru/RTL-Design-Engineer_R98765".into(),
            source: "Workday".into(),
            requisition_id: "R98765".into(),
            summary: "Official Workday requisition for RTL Design Engineer at AMD Bengaluru.".into(),
            status: JobStatus::Active,
            authoritative: true,
            ..Default::default()
        },
        today,
    );
    let idx2 = find_duplicate_index(&jobs, &workday).expect("Workday matches merged job");
    merge_duplicate_job(&mut jobs[idx2], &workday, "2026-12-10", false);

    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].source, "Workday");
    assert_eq!(
        jobs[0].apply_url,
        "https://amd.wd1.myworkdayjobs.com/en-US/AMD/job/Bengaluru/RTL-Design-Engineer_R98765"
    );
    assert!(jobs[0].secondary_sources.contains(&"LinkedIn".to_string()));
    assert!(jobs[0].secondary_sources.contains(&"Naukri".to_string()));
}

#[test]
fn test_9_rejects_generic_announcements_and_ai_non_vacancies() {
    let today = NaiveDate::from_ymd_opt(2026, 12, 10).unwrap();

    let mut generic_announcement = build_job_base(
        JobCandidate {
            title: "Hiring Freshers".into(),
            company: "SemiconRecruiters".into(),
            location: "Bengaluru, India".into(),
            url: "https://www.linkedin.com/posts/semicon_hiring-freshers-111".into(),
            source: "LinkedIn post".into(),
            summary:
                "We are hiring VLSI engineers! Comment \"interested\" and drop your resume below."
                    .into(),
            status: JobStatus::Uncertain,
            ..Default::default()
        },
        today,
    );
    assert_eq!(
        validate_job(&mut generic_announcement, today, 14),
        ValidationResult::NonJobPost
    );

    // AI search JSON extraction must drop non-individual classifications and insufficient evidence
    let raw_ai_json = r#"{
        "jobs": [
            {
                "classification": "job_collection_roundup",
                "evidence": "Lists 20 RTL internships",
                "title": "RTL Design Intern Open Positions: 20",
                "company": "LinkedIn",
                "location": "Bengaluru",
                "url": "https://www.linkedin.com/posts/foo_20-openings"
            },
            {
                "classification": "general_hiring_announcement",
                "evidence": "Comment interested",
                "title": "Hiring RTL Engineers",
                "company": "RecruitAgency",
                "location": "India",
                "url": "https://www.linkedin.com/posts/bar_hiring"
            },
            {
                "classification": "individual_job_vacancy",
                "evidence": "",
                "title": "RTL Engineer",
                "company": "AcmeChip",
                "location": "Bengaluru",
                "url": "https://acmechip.example/jobs/1"
            },
            {
                "classification": "individual_job_vacancy",
                "evidence": "Official Astera Labs Greenhouse requisition 88101 for RTL Design Engineer in Bengaluru",
                "title": "RTL Design Engineer",
                "company": "Astera Labs",
                "location": "Bengaluru, India",
                "url": "https://boards.greenhouse.io/asteralabs/jobs/88101",
                "apply_url": "https://boards.greenhouse.io/asteralabs/jobs/88101",
                "posted": "2026-12-09",
                "summary": "Verilog, SystemVerilog, and synthesis."
            }
        ]
    }"#;
    let batch = parse_groq_search_json(raw_ai_json).unwrap();
    assert_eq!(batch.raw_results, 4);
    assert_eq!(batch.non_job_rejected, 3);
    assert_eq!(batch.accepted.len(), 1);
    assert_eq!(batch.accepted[0].company, "Astera Labs");

    assert_eq!(
        parse_candidate_classification(
            r#"{"classification":"career_advice_discussion","evidence":"Blog post on Verilog tips"}"#
        ),
        Some((false, "Blog post on Verilog tips".into()))
    );
    assert_eq!(
        parse_candidate_classification(
            r#"{"classification":"individual_job_vacancy","evidence":"Specific requisition R12345 on AMD Workday careers portal"}"#
        ),
        Some((
            true,
            "Specific requisition R12345 on AMD Workday careers portal".into()
        ))
    );
}

#[test]
fn test_10_genuine_graduate_apprentice_vacancy() {
    let p = sample_profile();
    let today = NaiveDate::from_ymd_opt(2026, 12, 10).unwrap();
    let mut job = build_job_base(
        JobCandidate {
            title: "Graduate Apprentice - Electronics / Semiconductor".into(),
            company: "Bosch".into(),
            location: "Bengaluru, India".into(),
            url: "https://jobs.smartrecruiters.com/BoschGroup/743999123456".into(),
            apply_url: "https://jobs.smartrecruiters.com/BoschGroup/743999123456".into(),
            source: "SmartRecruiters".into(),
            posted: "2026-12-09".into(),
            summary: "1-year NATS graduate apprenticeship in semiconductor electronics, digital design, and hardware validation.".into(),
            status: JobStatus::Active,
            authoritative: true,
            ..Default::default()
        },
        today,
    );
    assert_eq!(validate_job(&mut job, today, 14), ValidationResult::Valid);
    assert_eq!(job.employment_type, "Apprenticeship");
    assert!(is_relevant(&p, &job));
    keyword_score(&p, &mut job);
    assert!(
        job.score >= 55,
        "expected solid score for apprentice, got {}",
        job.score
    );
}

#[tokio::test]
async fn test_11_pipeline_diagnostics_tracks_all_stages() {
    let _guard = ENV_LOCK.lock().await;
    let mock_base = start_mock_http_server(vec![
        (
            "/gh/tenstorrent/jobs",
            200,
            "application/json",
            r#"{
                "jobs": [
                    {
                        "title": "RTL Design Engineer",
                        "absolute_url": "https://boards.greenhouse.io/tenstorrent/jobs/201",
                        "location": {"name": "Bengaluru, India"},
                        "first_published": "2026-12-09T09:00:00Z",
                        "content": "<p>Verilog, SystemVerilog, AMBA AXI for freshers.</p>"
                    },
                    {
                        "title": "RTL Design Intern Open Positions: 20",
                        "absolute_url": "https://boards.greenhouse.io/tenstorrent/jobs/202",
                        "location": {"name": "Bengaluru, India"},
                        "first_published": "2026-12-09T09:00:00Z",
                        "content": "<p>Roundup of positions.</p>"
                    },
                    {
                        "title": "ASIC Design Engineer",
                        "absolute_url": "https://boards.greenhouse.io/tenstorrent/jobs/203",
                        "location": {"name": "Bengaluru, India"},
                        "first_published": "2026-12-09T09:00:00Z",
                        "content": "<p>This job posting has expired and applications are closed.</p>"
                    }
                ]
            }"#,
        ),
        (
            "/lever/tenstorrent",
            200,
            "application/json",
            r#"[
                {
                    "text": "RTL Design Engineer",
                    "hostedUrl": "https://jobs.lever.co/tenstorrent/dup-201",
                    "categories": {"location": "Bengaluru, India", "commitment": "Full-time"},
                    "createdAt": 1796774400000,
                    "descriptionPlain": "Verilog, SystemVerilog, AMBA AXI for freshers."
                }
            ]"#,
        ),
    ]);

    std::env::set_var("GREENHOUSE_API_BASE", format!("{mock_base}/gh"));
    std::env::set_var("LEVER_API_BASE", format!("{mock_base}/lever"));

    let mut p = sample_profile();
    p.greenhouse_boards = vec![GreenhouseBoard {
        company: "Tenstorrent".into(),
        board_token: "tenstorrent".into(),
    }];
    p.lever_boards = vec![LeverBoard {
        company: "Tenstorrent".into(),
        site: "tenstorrent".into(),
    }];

    let http = reqwest::Client::builder()
        .https_only(false)
        .build()
        .unwrap();
    let ist = FixedOffset::east_opt(5 * 3600 + 1800).unwrap();
    let now_ist = ist.with_ymd_and_hms(2026, 12, 10, 10, 30, 0).unwrap();

    let db = run_pipeline(&http, &p, Db::default(), None, now_ist).await;

    std::env::remove_var("GREENHOUSE_API_BASE");
    std::env::remove_var("LEVER_API_BASE");

    assert_eq!(db.jobs.len(), 1);
    let d = &db.runs[0].diagnostics;
    assert_eq!(d.search_results_retrieved, 4);
    assert_eq!(d.non_job_posts_rejected, 1);
    assert_eq!(d.expired_listings_rejected, 1);
    assert_eq!(d.duplicates_removed, 1);
    assert_eq!(d.vacancies_extracted, 2);
    assert_eq!(d.passed_freshness_filter, 2);
    assert_eq!(d.passed_expiry_validation, 2);
    assert_eq!(d.skill_matched_jobs, 2);
    assert_eq!(d.final_jobs_saved, 1);
}

#[tokio::test]
async fn test_12_existing_db_cleanup_purges_old_unknown_expired_and_non_jobs() {
    let _guard = ENV_LOCK.lock().await;
    let mock_base = start_mock_http_server(vec![(
        "/gh/tenstorrent/jobs",
        200,
        "application/json",
        r#"{
            "jobs": [
                {
                    "title": "RTL Design Engineer",
                    "absolute_url": "https://boards.greenhouse.io/tenstorrent/jobs/701",
                    "location": {"name": "Bengaluru, India"},
                    "first_published": "2026-12-10T09:00:00Z",
                    "content": "<p>Verilog, SystemVerilog, AMBA AXI for 0-2 years.</p>"
                }
            ]
        }"#,
    )]);

    std::env::set_var("GREENHOUSE_API_BASE", format!("{mock_base}/gh"));

    let mut p = sample_profile();
    p.greenhouse_boards = vec![GreenhouseBoard {
        company: "Tenstorrent".into(),
        board_token: "tenstorrent".into(),
    }];

    // Seed prev_db with records that MUST be purged: >15 days old, unknown date, and non-job roundup
    let mut prev_db = Db::default();
    prev_db.jobs.push(Job {
        id: job_id("https://example.com/old-16d"),
        title: "RTL Design Engineer".into(),
        company: "AMD".into(),
        location: "Bengaluru".into(),
        url: "https://example.com/old-16d".into(),
        source: "Workday".into(),
        posted: "2026-11-20".into(), // 24 days old (> 15)
        summary: "Verilog RTL design.".into(),
        status: JobStatus::Active,
        verification_status: VerificationStatus::VerifiedOpen,
        ..Default::default()
    });
    prev_db.jobs.push(Job {
        id: job_id("https://example.com/unknown-date"),
        title: "ASIC Verification Engineer".into(),
        company: "Qualcomm".into(),
        location: "Bengaluru".into(),
        url: "https://example.com/unknown-date".into(),
        source: "Company Career Page".into(),
        posted: String::new(),
        summary: "SystemVerilog UVM.".into(),
        status: JobStatus::Active,
        verification_status: VerificationStatus::VerifiedOpen,
        ..Default::default()
    });
    prev_db.jobs.push(Job {
        id: job_id("https://www.linkedin.com/posts/roundup-20"),
        title: "RTL Design Intern Open Positions: 20".into(),
        company: "VLSI Posts".into(),
        location: "Bengaluru".into(),
        url: "https://www.linkedin.com/posts/roundup-20".into(),
        source: "LinkedIn post".into(),
        posted: "2026-12-12".into(),
        summary: "20 open positions in Verilog.".into(),
        status: JobStatus::Uncertain,
        ..Default::default()
    });

    let http = reqwest::Client::builder()
        .https_only(false)
        .build()
        .unwrap();
    let ist = FixedOffset::east_opt(5 * 3600 + 1800).unwrap();
    let now_ist = ist.with_ymd_and_hms(2026, 12, 14, 14, 30, 0).unwrap();

    std::env::set_var("DISABLE_LIVE_VERIFY", "1");
    let db = run_pipeline(&http, &p, prev_db, None, now_ist).await;
    std::env::remove_var("DISABLE_LIVE_VERIFY");
    std::env::remove_var("GREENHOUSE_API_BASE");

    assert_eq!(db.jobs.len(), 1);
    assert_eq!(db.jobs[0].title, "RTL Design Engineer");
    assert_eq!(db.jobs[0].posted, "2026-12-10");
    assert_eq!(db.runs[0].diagnostics.final_jobs_saved, 1);
    assert!(db.runs[0].diagnostics.older_than_max_age_rejected >= 1);
    assert!(db.runs[0].diagnostics.unknown_date_rejected >= 1);
}
