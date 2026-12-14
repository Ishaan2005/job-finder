use crate::models::{Job, Profile};
use crate::normalize::{has_word, parse_experience_range};

pub fn all_profile_skills(p: &Profile) -> Vec<String> {
    let mut skills = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for s in p.core_skills.iter().chain(p.ai_skills.iter()) {
        let trimmed = s.trim();
        let key = trimmed.to_lowercase();
        if !trimmed.is_empty() && seen.insert(key) {
            skills.push(trimmed.to_string());
        }
    }
    skills
}

pub fn matches_exclusion(p: &Profile, job: &Job) -> bool {
    let text = format!("{} {}", job.title, job.summary);
    p.exclude.iter().any(|x| {
        let cleaned = x.trim().trim_end_matches(',');
        !cleaned.is_empty() && has_word(&text, cleaned)
    })
}

pub fn is_target_company(p: &Profile, company: &str, text: &str) -> bool {
    p.target_companies.iter().any(|c| {
        let c = c.trim();
        !c.is_empty() && (has_word(company, c) || has_word(text, c))
    })
}

/// Determines whether a job is relevant enough to keep for an Indian ECE graduate seeking VLSI/RTL/ASIC/FPGA roles.
/// Intentionally does NOT reject graduate/semiconductor roles solely because a short description omits "Verilog".
pub fn is_relevant(p: &Profile, job: &Job) -> bool {
    if matches_exclusion(p, job) {
        return false;
    }

    let combined = format!(
        "{} {} {} {}",
        job.title,
        job.summary,
        job.company,
        job.required_skills.join(" ")
    );

    // Filter out clearly senior roles (4+ years or Senior/Staff/Principal titles) for a fresher profile
    if p.experience_years <= 2.0 {
        let max_acceptable_min = if p.experience_years <= 1.0 { 4.0 } else { 6.0 };
        if let Some((min_yrs, _max_yrs)) = parse_experience_range(&combined) {
            if min_yrs >= max_acceptable_min {
                return false;
            }
        }
        let title_l = job.title.to_lowercase();
        let senior_titles = [
            "principal",
            "staff",
            "director",
            "vp",
            "vice president",
            "distinguished",
            "fellow",
            "senior",
            "sr",
            "manager",
            "architect",
            "tech lead",
            "team lead",
        ];
        if senior_titles
            .iter()
            .any(|senior| has_word(&title_l, senior))
            && !title_l.contains("intern")
            && !title_l.contains("trainee")
        {
            return false;
        }
    }

    if !p.require_skill_match {
        return true;
    }

    // Require domain-specific hardware/VLSI skills (not generic Python/Git/Linux alone) for relevance
    let generic_tooling = [
        "python", "git", "github", "linux", "perl", "tcl", "c", "c++",
    ];
    let skills = all_profile_skills(p);
    let skill_hit = skills
        .iter()
        .filter(|s| !generic_tooling.contains(&s.to_lowercase().as_str()))
        .any(|s| has_word(&combined, s));
    if skill_hit {
        return true;
    }

    let title_hit = p.good_titles.iter().any(|t| has_word(&job.title, t));
    if title_hit {
        // If it's a generic "Graduate Engineer Trainee" / "Trainee" / "Apprentice", ensure it's ECE/semiconductor/hardware/domain relevant or from a target company
        let generic_graduate = [
            "graduate trainee",
            "graduate engineer trainee",
            "graduate apprentice",
            "engineer trainee",
            "trainee",
            "get",
        ]
        .iter()
        .any(|g| has_word(&job.title, g));
        if !generic_graduate {
            return true;
        }
    }

    let vlsi_markers = [
        "rtl",
        "asic",
        "fpga",
        "vlsi",
        "semiconductor",
        "silicon",
        "soc",
        "silicon validation",
        "physical design",
        "design verification",
        "digital design",
        "verification engineer",
        "verilog",
        "systemverilog",
        "eda",
        "microelectronics",
        "hardware engineer",
        "electronics",
        "ece",
        "embedded",
    ];
    let domain_hit = vlsi_markers.iter().any(|m| has_word(&combined, m))
        || p.domain_bonus.iter().any(|d| has_word(&combined, d));
    let company_hit = is_target_company(p, &job.company, &combined);

    if domain_hit {
        return true;
    }
    if company_hit {
        // Keep hardware/graduate/intern roles at target semiconductor companies even if description is brief,
        // while avoiding pure IT/web/cloud software roles at multi-domain firms like Cisco/Bosch.
        let non_hardware_title = [
            "software engineer",
            "backend",
            "frontend",
            "full stack",
            "fullstack",
            "cloud",
            "devops",
            "service desk",
            "hr",
            "sales",
            "finance",
            "accountant",
        ]
        .iter()
        .any(|n| has_word(&job.title, n));
        let engineering_role = [
            "hardware",
            "silicon",
            "design",
            "verification",
            "validation",
            "intern",
            "trainee",
            "apprentice",
            "graduate",
            "asic",
            "rtl",
            "fpga",
            "vlsi",
            "physical",
        ]
        .iter()
        .any(|k| has_word(&job.title, k));
        if engineering_role && !non_hardware_title {
            return true;
        }
    }

    false
}

pub fn match_tier_for_score(p: &Profile, score: i64) -> String {
    if score >= p.scoring.strong_threshold {
        "Strong".into()
    } else if score >= p.scoring.possible_threshold {
        "Possible".into()
    } else {
        "Weak".into()
    }
}

pub fn keyword_score(p: &Profile, job: &mut Job) {
    let w = &p.scoring;
    let combined = format!(
        "{} {} {} {}",
        job.title,
        job.summary,
        job.company,
        job.required_skills.join(" ")
    );
    let title_l = job.title.to_lowercase();
    let loc_l = job.location.to_lowercase();

    // 1. Role / title relevance (default 30)
    let mut role_score: f64 = 0.0;
    let core_vlsi_titles = [
        "rtl design",
        "rtl engineer",
        "rtl intern",
        "asic design",
        "asic verification",
        "asic engineer",
        "asic intern",
        "design verification",
        "verification engineer",
        "dv engineer",
        "dv intern",
        "physical design",
        "pd engineer",
        "pd intern",
        "fpga",
        "fpga verification",
        "digital design",
        "soc design",
        "silicon validation",
        "semiconductor design",
        "vlsi",
        "semiconductor",
    ];
    let graduate_titles = [
        "graduate engineer trainee",
        "graduate trainee",
        "graduate apprentice",
        "engineer trainee",
        "intern",
        "apprentice",
        "trainee",
        "fresher",
        "junior",
        "entry level",
    ];

    let exact_good_title = p.good_titles.iter().any(|t| has_word(&title_l, t));
    let core_title_hit = core_vlsi_titles.iter().any(|t| has_word(&title_l, t));
    let grad_title_hit = graduate_titles.iter().any(|t| has_word(&title_l, t));

    if core_title_hit && grad_title_hit {
        role_score = w.role_weight as f64;
    } else if core_title_hit || exact_good_title {
        role_score = w.role_weight as f64 * 0.87;
    } else if grad_title_hit {
        role_score = w.role_weight as f64 * 0.65;
    } else if core_vlsi_titles.iter().any(|t| has_word(&combined, t)) {
        role_score = w.role_weight as f64 * 0.50;
    } else if ["hardware", "silicon", "embedded", "soc", "validation"]
        .iter()
        .any(|t| has_word(&title_l, t))
    {
        role_score = w.role_weight as f64 * 0.45;
    }

    // 2. Technical skill match (default 30)
    let all_skills = all_profile_skills(p);
    let matched: Vec<String> = all_skills
        .iter()
        .filter(|s| has_word(&combined, s))
        .cloned()
        .collect();
    let skill_ratio = match matched.len() {
        0 => 0.0,
        1 => 0.35,
        2 => 0.55,
        3 => 0.72,
        4 => 0.85,
        5 => 0.93,
        _ => 1.0,
    };
    let skill_score = w.skill_weight as f64 * skill_ratio;

    // 3. Experience suitability (default 15)
    let exp_score: f64 = if let Some((min_yrs, max_yrs)) = parse_experience_range(&combined) {
        if max_yrs <= p.experience_years + 2.0 || min_yrs <= 1.0 {
            w.experience_weight as f64
        } else if min_yrs <= 2.5 {
            w.experience_weight as f64 * 0.65
        } else if min_yrs <= 4.0 {
            -(w.experience_weight as f64 * 0.35)
        } else {
            -(w.experience_weight as f64)
        }
    } else if grad_title_hit
        || job.employment_type == "Internship"
        || job.employment_type == "Apprenticeship"
    {
        w.experience_weight as f64
    } else {
        w.experience_weight as f64 * 0.45
    };

    // 4. Location suitability (default 15)
    let preferred_hubs = [
        "ahmedabad",
        "gandhinagar",
        "gujarat",
        "bengaluru",
        "bangalore",
        "hyderabad",
        "pune",
        "noida",
        "remote",
    ];
    let secondary_india = [
        "india", "gurugram", "gurgaon", "delhi", "ncr", "chennai", "mumbai", "vadodara", "surat",
        "sanand", "dholera",
    ];
    let loc_score: f64 = if preferred_hubs
        .iter()
        .any(|l| has_word(&loc_l, l) || has_word(&combined, l))
        || p.good_locations
            .iter()
            .filter(|l| !l.eq_ignore_ascii_case("india"))
            .any(|l| has_word(&loc_l, l) || has_word(&combined, l))
    {
        w.location_weight as f64
    } else if secondary_india
        .iter()
        .any(|l| has_word(&loc_l, l) || has_word(&combined, l))
    {
        w.location_weight as f64 * 0.75
    } else if loc_l.is_empty() {
        w.location_weight as f64 * 0.35
    } else {
        0.0
    };

    // 5. Semiconductor / company domain relevance (default 10)
    let company_hit = is_target_company(p, &job.company, &combined);
    let domain_hit = p.domain_bonus.iter().any(|d| has_word(&combined, d));
    let domain_score: f64 = if company_hit && domain_hit {
        w.domain_weight as f64
    } else if company_hit || domain_hit {
        w.domain_weight as f64 * 0.80
    } else {
        0.0
    };

    let penalty: f64 = if matches_exclusion(p, job) { 50.0 } else { 0.0 };
    let total =
        (role_score + skill_score + exp_score + loc_score + domain_score - penalty).round() as i64;

    job.score = total.clamp(0, 100);
    job.match_tier = match_tier_for_score(p, job.score);

    // Store matched skills found in listing without overwriting richer source skills
    let mut req = job.required_skills.clone();
    for m in &matched {
        if !req.iter().any(|r| r.eq_ignore_ascii_case(m)) {
            req.push(m.clone());
        }
    }
    req.truncate(12);
    job.required_skills = req;

    let mut reasons = Vec::new();
    if !matched.is_empty() {
        reasons.push(format!(
            "Skills: {}",
            matched
                .iter()
                .take(5)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        ));
    } else if core_title_hit || grad_title_hit {
        reasons.push("Relevant entry-level VLSI/ECE role title".into());
    }
    if company_hit {
        reasons.push(format!("Target semiconductor company ({})", job.company));
    }
    if !job.location.is_empty() {
        reasons.push(format!("Location: {}", job.location));
    }
    if !job.experience.is_empty() {
        reasons.push(format!("Exp: {}", job.experience));
    }
    job.reason = if reasons.is_empty() {
        "Limited details in listing; check original job page".into()
    } else {
        reasons.join(" · ")
    };

    let key_skills = [
        "Verilog",
        "SystemVerilog",
        "RTL Design",
        "Digital Design",
        "Static Timing Analysis",
        "UVM",
        "Vivado",
        "QuestaSim",
        "OpenLane",
        "APB",
        "AMBA",
        "FPGA",
        "Python",
    ];
    job.missing = key_skills
        .iter()
        .filter(|s| {
            p.core_skills
                .iter()
                .chain(p.ai_skills.iter())
                .any(|ps| ps.eq_ignore_ascii_case(s))
                && !matched.iter().any(|m| m.eq_ignore_ascii_case(s))
        })
        .take(4)
        .map(|s| (*s).to_string())
        .collect();
}
