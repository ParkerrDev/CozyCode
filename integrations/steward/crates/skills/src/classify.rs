//! Which shelf a skill is guessed onto, from its marketplace listing, where
//! it is installed, its frontmatter, or the words in its description.
//!
//! A skill nothing places lands in `unsorted` rather than in whichever shelf
//! was the residual. Specific shelves outrank general ones, and `agents`
//! scores last and lowest because nearly every description mentions skills
//! or models.

use crate::model::Taxonomy;

/// The built-in shelves, `unsorted` last because it is where a skill waits.
pub const CATEGORIES: [&str; 15] = [
    "agents",
    "code",
    "workflow",
    "web",
    "design",
    "media",
    "data",
    "infra",
    "ops",
    "security",
    "automation",
    "content",
    "business",
    "system",
    "unsorted",
];

/// A marketplace category, as Claude Code's plugin catalog writes it, and the
/// shelf it means.
const OFFICIAL: [(&str, &str); 13] = [
    ("development", "code"),
    ("productivity", "workflow"),
    ("database", "data"),
    ("monitoring", "ops"),
    ("security", "security"),
    ("deployment", "infra"),
    ("design", "design"),
    ("automation", "automation"),
    ("learning", "content"),
    ("location", "system"),
    ("testing", "code"),
    ("migration", "infra"),
    ("math", "content"),
];

/// Each shelf, the weight of one hit, and the words that hit. The order is
/// the tie-break.
const RULES: [(&str, u32, &[&str]); 14] = [
    (
        "system",
        4,
        &[
            "hyprland",
            "omarchy",
            "waybar",
            "window manager",
            "desktop",
            "arch linux",
            "systemd",
            "shell config",
            "dotfiles",
            "keybinding",
            "wayland",
            "coredump",
            "crash",
            "segfault",
            "kernel",
            "embedded",
            "firmware",
            "game engine",
            "godot",
        ],
    ),
    (
        "media",
        4,
        &[
            "video",
            "audio",
            "image gen",
            "animation",
            "animate",
            "3d",
            "three.js",
            "webgl",
            "shader",
            "render",
            "ffmpeg",
            "music",
            "photo",
            "motion graphics",
            "gltf",
        ],
    ),
    (
        "design",
        4,
        &[
            "design system",
            "ui design",
            "ux",
            "figma",
            "typography",
            "accessibility",
            "visual hierarchy",
            "brand",
            "color palette",
            "landing page",
            "wireframe",
        ],
    ),
    (
        "security",
        4,
        &[
            "vulnerabilit",
            "owasp",
            "penetration",
            "exploit",
            "cve",
            "xss",
            "csrf",
            "authentication",
            "authorization",
            "compliance",
            "secrets",
            "audit",
        ],
    ),
    (
        "ops",
        4,
        &[
            "monitoring",
            "observability",
            "logs",
            "tracing",
            "metrics",
            "incident",
            "alerting",
            "uptime",
            "sentry",
            "grafana",
            "prometheus",
        ],
    ),
    (
        "automation",
        4,
        &[
            "n8n",
            "zapier",
            "make.com",
            "workflow automation",
            "scraping",
            "scrape",
            "cron",
            "webhook",
            "browser automation",
            "playwright",
            "puppeteer",
            "rpa",
        ],
    ),
    (
        "data",
        4,
        &[
            "database",
            "postgres",
            "mysql",
            "sqlite",
            "migration",
            "sql",
            "orm",
            "prisma",
            "vector store",
            "embedding",
            "warehouse",
            "etl",
            "analytics",
            "bigquery",
        ],
    ),
    (
        "infra",
        4,
        &[
            "docker",
            "kubernetes",
            "terraform",
            "deploy",
            "ci/cd",
            "pipeline",
            "aws",
            "gcp",
            "azure",
            "container",
            "helm",
            "nginx",
            "serverless",
            "infrastructure",
        ],
    ),
    (
        "business",
        4,
        &[
            "payment",
            "stripe",
            "invoice",
            "billing",
            "crm",
            "erp",
            "commerce",
            "legal",
            "contract",
            "finance",
            "accounting",
            "tax",
        ],
    ),
    (
        "content",
        3,
        &[
            "seo",
            "marketing",
            "copywriting",
            "blog",
            "newsletter",
            "documentation",
            "latex",
            "obsidian",
            "note-taking",
            "knowledge base",
            "research",
            "citation",
        ],
    ),
    (
        "web",
        3,
        &[
            "react",
            "next.js",
            "nextjs",
            "vue",
            "svelte",
            "tailwind",
            "frontend",
            "app router",
            "server component",
            "css",
            "html",
            "browser",
            "mobile app",
        ],
    ),
    (
        "code",
        3,
        &[
            "refactor",
            "test-driven",
            "unit test",
            "debug",
            "lint",
            "type safety",
            "code review",
            "performance",
            "profiling",
            "lsp",
            "api design",
            "rest api",
        ],
    ),
    (
        "workflow",
        3,
        &[
            "git ",
            "pull request",
            "commit",
            "changelog",
            "release",
            "issue",
            "planning",
            "specification",
            "roadmap",
            "branch",
        ],
    ),
    (
        "agents",
        2,
        &[
            "skill",
            "mcp",
            "prompt",
            "agent",
            "llm",
            "claude",
            "context window",
            "eval",
            "subagent",
            "tool use",
        ],
    ),
];

/// Words that mean a shelf's own word is used in another sense: `api design`
/// is not design.
const NEGATIVE: [(&str, &[&str]); 1] = [(
    "design",
    &[
        "api design",
        "schema design",
        "database design",
        "system design",
        "api-design",
        "designing or reviewing rest",
    ],
)];

const TAGS: [(&str, &[&str]); 13] = [
    ("nextjs", &["next.js", "nextjs", "app router"]),
    ("react", &["react"]),
    ("seo", &["seo"]),
    ("video", &["video"]),
    ("animations", &["animation", "animate", "motion"]),
    ("ui", &["ui ", "user interface", "design system"]),
    ("3d", &["three.js", "webgl", "3d"]),
    ("docker", &["docker", "container"]),
    ("n8n", &["n8n"]),
    ("postgres", &["postgres"]),
    ("tdd", &["test-driven", "tdd"]),
    ("latex", &["latex"]),
    ("mcp", &["mcp"]),
];

/// What a skill is known by when it is classified.
pub struct Facts<'a> {
    pub name: &'a str,
    pub description: &'a str,
    pub path: &'a str,
    /// The marketplace category of a plugin of the same name.
    pub official: Option<&'a str>,
    /// `metadata.agent-skills.category`, the author's own choice.
    pub authored: Option<&'a str>,
}

fn taxonomy(category: &str, confidence: &str, classifier: &str, tags: Vec<String>) -> Taxonomy {
    Taxonomy {
        category: category.to_owned(),
        confidence: confidence.to_owned(),
        classifier: classifier.to_owned(),
        tags,
    }
}

/// The shelf for a skill.
#[must_use]
pub fn classify(facts: &Facts<'_>) -> Taxonomy {
    let hay = format!("{} {}", facts.name, facts.description).to_lowercase();
    let tags = tags(&hay);
    if let Some(category) = facts.authored.filter(|wanted| CATEGORIES.contains(wanted)) {
        return taxonomy(category, "authored", "frontmatter", tags);
    }
    if let Some((_, ours)) = facts
        .official
        .and_then(|official| OFFICIAL.iter().find(|(theirs, _)| *theirs == official))
    {
        return taxonomy(ours, "high", "marketplace", tags);
    }
    if facts.path.contains("/.system/") || facts.path.ends_with("/.system") {
        return taxonomy("agents", "medium", "path", tags);
    }
    let base = facts.path.rsplit('/').next().unwrap_or("");
    if base.starts_with("n8n-") {
        return taxonomy("automation", "medium", "path", tags);
    }
    let mut ranked: Vec<(u32, usize, &str)> = Vec::new();
    for (order, (category, weight, needles)) in RULES.iter().enumerate() {
        let negated = NEGATIVE
            .iter()
            .any(|(shelf, words)| shelf == category && words.iter().any(|word| hay.contains(word)));
        let hits = needles
            .iter()
            .filter(|needle| hay.contains(**needle))
            .count();
        if negated || hits == 0 {
            continue;
        }
        let hits = u32::try_from(hits).unwrap_or(u32::MAX);
        ranked.push((hits.saturating_mul(*weight), order, category));
    }
    ranked.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    let Some(&(top, _, category)) = ranked.first() else {
        return taxonomy("unsorted", "unclassified", "none", tags);
    };
    let runner = ranked.get(1).map_or(0, |entry| entry.0);
    let confidence = if top >= 10 && top.saturating_sub(runner) >= 4 {
        "high"
    } else if top >= 6 {
        "medium"
    } else {
        "low"
    };
    taxonomy(category, confidence, "keywords", tags)
}

fn tags(hay: &str) -> Vec<String> {
    let mut out: Vec<String> = TAGS
        .iter()
        .filter(|(_, needles)| needles.iter().any(|needle| hay.contains(needle)))
        .map(|(tag, _)| (*tag).to_owned())
        .collect();
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts<'a>(name: &'a str, description: &'a str) -> Facts<'a> {
        Facts {
            name,
            description,
            path: "/x",
            official: None,
            authored: None,
        }
    }

    #[test]
    fn words_place_a_skill_and_api_design_is_not_design() {
        let tax = classify(&facts(
            "crash",
            "Diagnose a segfault from a coredump on Arch Linux",
        ));
        assert_eq!(tax.category, "system");
        assert_eq!(tax.confidence, "high");
        let tax = classify(&facts("api", "API design for a REST API, figma never"));
        assert_ne!(tax.category, "design");
        assert_eq!(classify(&facts("x", "nothing here")).category, "unsorted");
    }

    #[test]
    fn the_author_and_the_marketplace_win_over_words() {
        let mut both = facts("x", "docker");
        both.official = Some("design");
        assert_eq!(classify(&both).classifier, "marketplace");
        both.authored = Some("media");
        assert_eq!(classify(&both).category, "media");
        assert_eq!(classify(&both).tags, vec!["docker".to_owned()]);
    }
}
