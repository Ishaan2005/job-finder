use crate::ai::AiClient;
use crate::models::{
    AshbyBoard, CareerPageSource, Db, GreenhouseBoard, Job, JobCandidate, JobStatus, LeverBoard,
    Profile, ScoringConfig,
};
use crate::normalize::{
    build_job_base, canonicalize_url, dedup_title_company_key, has_word, is_allowed_alert_feed,
    job_id, post_age_days, safe_http_url, scrub_phone, tidy_title,
};
use crate::scoring::{is_relevant, keyword_score};
use crate::sources::career_html::parse_career_html;
use crate::sources::rss::parse_rss_atom;
use crate::validation::{validate_job, ValidationResult};
use crate::{jobs_data_url, run_pipeline};
use chrono::{FixedOffset, NaiveDate, TimeZone};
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
        keep_days: 14,
        max_ai_scores_per_run: 10,
        max_cover_letters_per_run: 4,
        min_score_for_cover_letter: 60,
        searches_per_run: 2,
        max_post_age_days: 14,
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

    let mut valid = build_job_base(
        JobCandidate {
            title: "RTL Design Intern".into(),
            company: "Tenstorrent".into(),
            location: "Bengaluru, India".into(),
            url: "https://boards.greenhouse.io/tenstorrent/jobs/77".into(),
            posted: String::new(), // should remain empty, never invented!
            summary: "Work on Verilog RTL and verification.".into(),
            status: JobStatus::Active,
            ..Default::default()
        },
        today,
    );
    assert_eq!(validate_job(&mut valid, today, 14), ValidationResult::Valid);
    assert_eq!(valid.posted, "");
    assert_eq!(valid.status, JobStatus::Active);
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

    // Old job 999 should be marked Expired because Tenstorrent board succeeded and no longer lists it
    let old_job = result_db
        .jobs
        .iter()
        .find(|j| j.title == "Old FPGA Intern")
        .expect("old job retained within keep_days");
    assert_eq!(old_job.status, JobStatus::Expired);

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
