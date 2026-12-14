use serde::{Deserialize, Serialize};

pub const MAX_FEED_BYTES: usize = 1_048_576;
pub const MAX_API_RESPONSE_BYTES: usize = 4_194_304;
pub const MAX_HTML_BYTES: usize = 2_097_152;
pub const MAX_DB_BYTES: usize = 12_582_912;
pub const MAX_ALERT_FEEDS: usize = 15;

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct GreenhouseBoard {
    pub company: String,
    pub board_token: String,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct LeverBoard {
    pub company: String,
    pub site: String,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct AshbyBoard {
    pub company: String,
    pub board: String,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct SmartRecruitersBoard {
    pub company: String,
    pub identifier: String,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct WorkdayBoard {
    pub company: String,
    pub host: String,
    pub tenant: String,
    pub site: String,
    #[serde(default)]
    pub queries: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct CareerPageSource {
    pub company: String,
    pub url: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ScoringConfig {
    #[serde(default = "default_role_weight")]
    pub role_weight: i64,
    #[serde(default = "default_skill_weight")]
    pub skill_weight: i64,
    #[serde(default = "default_experience_weight")]
    pub experience_weight: i64,
    #[serde(default = "default_location_weight")]
    pub location_weight: i64,
    #[serde(default = "default_domain_weight")]
    pub domain_weight: i64,
    #[serde(default = "default_strong_threshold")]
    pub strong_threshold: i64,
    #[serde(default = "default_possible_threshold")]
    pub possible_threshold: i64,
}

impl Default for ScoringConfig {
    fn default() -> Self {
        Self {
            role_weight: default_role_weight(),
            skill_weight: default_skill_weight(),
            experience_weight: default_experience_weight(),
            location_weight: default_location_weight(),
            domain_weight: default_domain_weight(),
            strong_threshold: default_strong_threshold(),
            possible_threshold: default_possible_threshold(),
        }
    }
}

fn default_role_weight() -> i64 {
    30
}
fn default_skill_weight() -> i64 {
    30
}
fn default_experience_weight() -> i64 {
    15
}
fn default_location_weight() -> i64 {
    15
}
fn default_domain_weight() -> i64 {
    10
}
fn default_strong_threshold() -> i64 {
    70
}
fn default_possible_threshold() -> i64 {
    45
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct AiConfig {
    #[serde(default)]
    pub provider_base_url: String,
    #[serde(default)]
    pub search_models: Vec<String>,
    #[serde(default)]
    pub text_models: Vec<String>,
    #[serde(default = "default_true")]
    pub enable_search: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Profile {
    pub name: String,
    pub email: String,
    /// Optional. Left empty so no phone number appears in public cover letters.
    #[serde(default)]
    pub phone: String,
    pub experience_years: f32,
    pub summary: String,
    #[serde(default)]
    pub searches: Vec<String>,
    #[serde(default)]
    pub core_skills: Vec<String>,
    #[serde(default)]
    pub ai_skills: Vec<String>,
    #[serde(default)]
    pub good_titles: Vec<String>,
    #[serde(default)]
    pub good_locations: Vec<String>,
    #[serde(default)]
    pub domain_bonus: Vec<String>,
    #[serde(default)]
    pub target_companies: Vec<String>,
    #[serde(default)]
    pub exclude: Vec<String>,
    /// Google Alerts RSS feeds set to "Deliver to: RSS feed"
    #[serde(default)]
    pub alert_feeds: Vec<String>,
    /// Additional public HTTPS RSS/Atom job feeds
    #[serde(default)]
    pub rss_feeds: Vec<String>,
    #[serde(default)]
    pub greenhouse_boards: Vec<GreenhouseBoard>,
    #[serde(default)]
    pub lever_boards: Vec<LeverBoard>,
    #[serde(default)]
    pub ashby_boards: Vec<AshbyBoard>,
    #[serde(default)]
    pub smartrecruiters_boards: Vec<SmartRecruitersBoard>,
    #[serde(default)]
    pub workday_boards: Vec<WorkdayBoard>,
    #[serde(default)]
    pub career_pages: Vec<CareerPageSource>,
    #[serde(default = "default_true")]
    pub enable_public_apis: bool,
    #[serde(default = "default_true")]
    pub enable_ai_search: bool,
    #[serde(default)]
    pub scoring: ScoringConfig,
    #[serde(default)]
    pub ai: AiConfig,
    /// Starting value of the dashboard's Min score slider
    #[serde(default = "default_min_score")]
    pub dashboard_min_score: i64,
    /// Require relevance signal (skill match, target title, or semiconductor company)
    #[serde(default = "default_true")]
    pub require_skill_match: bool,
    #[serde(default = "default_keep_days")]
    pub keep_days: i64,
    #[serde(default = "default_max_ai_scores")]
    pub max_ai_scores_per_run: usize,
    #[serde(default = "default_max_cover_letters")]
    pub max_cover_letters_per_run: usize,
    #[serde(default = "default_min_cover_score")]
    pub min_score_for_cover_letter: i64,
    #[serde(default = "default_searches_per_run")]
    pub searches_per_run: usize,
    /// Drop jobs posted more than this many days ago
    #[serde(default = "default_max_post_age")]
    pub max_post_age_days: i64,
}

fn default_true() -> bool {
    true
}
fn default_min_score() -> i64 {
    40
}
fn default_max_post_age() -> i64 {
    15
}
fn default_keep_days() -> i64 {
    15
}
fn default_searches_per_run() -> usize {
    4
}
fn default_max_ai_scores() -> usize {
    25
}
fn default_max_cover_letters() -> usize {
    8
}
fn default_min_cover_score() -> i64 {
    60
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum JobStatus {
    Active,
    #[default]
    Uncertain,
    Expired,
}

impl JobStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            JobStatus::Active => "active",
            JobStatus::Uncertain => "uncertain",
            JobStatus::Expired => "expired",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum VerificationStatus {
    VerifiedOpen,
    #[default]
    Unverified,
    Closed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DateStatus {
    VerifiedRecent,
    Older,
    #[default]
    DateUnknown,
    Unverified,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Job {
    pub id: String,
    pub title: String,
    pub company: String,
    pub location: String,
    #[serde(default)]
    pub employment_type: String,
    #[serde(default)]
    pub experience: String,
    #[serde(default)]
    pub role_category: String,
    pub url: String,
    #[serde(default)]
    pub apply_url: String,
    pub source: String,
    #[serde(default)]
    pub secondary_sources: Vec<String>,
    #[serde(default)]
    pub source_id: String,
    #[serde(default)]
    pub requisition_id: String,
    #[serde(default)]
    pub posted: String,
    #[serde(default)]
    pub date_status: DateStatus,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub ai_summary: String,
    #[serde(default)]
    pub required_skills: Vec<String>,
    #[serde(default)]
    pub salary: String,
    #[serde(default)]
    pub score: i64,
    #[serde(default)]
    pub match_tier: String,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub missing: Vec<String>,
    #[serde(default)]
    pub ai: bool,
    #[serde(default)]
    pub status: JobStatus,
    #[serde(default)]
    pub verification_status: VerificationStatus,
    #[serde(default)]
    pub verification_note: String,
    #[serde(default)]
    pub evidence: String,
    #[serde(default)]
    pub first_seen: String,
    #[serde(default)]
    pub last_seen: String,
    #[serde(default)]
    pub recruiter_email: String,
    #[serde(default)]
    pub cover_subject: String,
    #[serde(default)]
    pub cover_letter: String,
}

#[derive(Debug, Clone, Default)]
pub struct JobCandidate {
    pub title: String,
    pub company: String,
    pub location: String,
    pub employment_type: String,
    pub experience: String,
    pub url: String,
    pub apply_url: String,
    pub source: String,
    pub source_id: String,
    pub requisition_id: String,
    pub posted: String,
    pub salary: String,
    pub email: String,
    pub summary: String,
    pub evidence: String,
    pub status: JobStatus,
    pub authoritative: bool,
    pub skills: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PipelineDiagnostics {
    #[serde(default)]
    pub search_results_retrieved: usize,
    #[serde(default)]
    pub vacancies_extracted: usize,
    #[serde(default)]
    pub unknown_date_rejected: usize,
    #[serde(default)]
    pub older_than_max_age_rejected: usize,
    #[serde(default)]
    pub expired_listings_rejected: usize,
    #[serde(default)]
    pub non_job_posts_rejected: usize,
    #[serde(default)]
    pub invalid_listings_rejected: usize,
    #[serde(default)]
    pub duplicates_removed: usize,
    #[serde(default)]
    pub passed_freshness_filter: usize,
    #[serde(default)]
    pub passed_expiry_validation: usize,
    #[serde(default)]
    pub skill_matched_jobs: usize,
    #[serde(default)]
    pub final_jobs_saved: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SourceRunStats {
    pub source: String,
    pub kind: String,
    pub status: String,
    #[serde(default)]
    pub fetched: usize,
    #[serde(default)]
    pub non_job_rejected: usize,
    #[serde(default)]
    pub unknown_date_rejected: usize,
    #[serde(default)]
    pub too_old_rejected: usize,
    #[serde(default)]
    pub validated: usize,
    #[serde(default)]
    pub relevant: usize,
    #[serde(default)]
    pub new_jobs: usize,
    #[serde(default)]
    pub already_known: usize,
    #[serde(default)]
    pub expired: usize,
    #[serde(default)]
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct RunLog {
    pub at: String,
    pub found: usize,
    pub new: usize,
    pub total: usize,
    #[serde(default)]
    pub zero_reason: String,
    #[serde(default)]
    pub diagnostics: PipelineDiagnostics,
    #[serde(default)]
    pub sources: Vec<SourceRunStats>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Db {
    #[serde(default)]
    pub updated_at: String,
    #[serde(default)]
    pub next_runs_ist: Vec<String>,
    #[serde(default)]
    pub ai_enabled: bool,
    #[serde(default)]
    pub ai_provider: String,
    #[serde(default)]
    pub max_post_age_days: i64,
    #[serde(default)]
    pub dashboard_min_score: i64,
    #[serde(default)]
    pub strong_threshold: i64,
    #[serde(default)]
    pub possible_threshold: i64,
    #[serde(default)]
    pub jobs: Vec<Job>,
    #[serde(default)]
    pub runs: Vec<RunLog>,
}
