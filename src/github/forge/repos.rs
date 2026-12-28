//! The repositories a signed-in person can clone, for the new project form.
use super::{
    gh::{Answer, block, rest},
    item::{one_line, text},
};
use serde_json::Value;

const PAGE: &str =
    "user/repos?sort=pushed&per_page=100&affiliation=owner,collaborator,organization_member";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Repo {
    /// `owner/name`.
    pub name: String,
    pub about: String,
    pub private: bool,
}

pub(crate) fn create(name: &str, public: bool) -> Answer<String> {
    use super::gh::{command, exchange, trouble};
    block(async {
        let mut cmd = command();
        cmd.args([
            "api",
            "--hostname",
            "github.com",
            "--method",
            "POST",
            "user/repos",
            "--input",
            "-",
        ]);
        let body = serde_json::json!({"name": name, "private": !public});
        let reply = exchange(
            cmd,
            Some(body.to_string()),
            std::time::Duration::from_secs(40),
        )
        .await?;
        if reply.code != Some(0) {
            return Err(trouble(reply.code, &reply.errors));
        }
        let repo: Value = serde_json::from_str(&reply.out)?;
        Ok(text(&repo, "/full_name"))
    })
}

fn read(page: &Value) -> Vec<Repo> {
    page.as_array()
        .into_iter()
        .flatten()
        .take(100)
        .map(|repo| Repo {
            name: one_line(&text(repo, "/full_name")),
            about: one_line(&text(repo, "/description")),
            private: repo.get("private").and_then(Value::as_bool) == Some(true),
        })
        .filter(|repo| repo.name.contains('/'))
        .collect()
}

/// The hundred repositories pushed to last.
/// # Errors
/// Says when `gh` is missing, signed out or offline.
pub fn repos() -> Answer<Vec<Repo>> {
    block(async { Ok(read(&rest(PAGE).await?)) })
}

/// Read names and short descriptions for local matching. Let gh follow GitHub's pagination links
/// before applying our output bound, independently of the picker page size.
pub(crate) fn inventory() -> Answer<std::collections::BTreeMap<String, String>> {
    use super::gh::{command, exchange, trouble};
    block(async {
        let mut cmd = command();
        cmd.args(["api", "--hostname", "github.com", "--paginate", "--jq",
            r#".[] | [.full_name, ((.description // "")[:300])] | @tsv"#, "user/repos?per_page=100&visibility=all&affiliation=owner,collaborator,organization_member"]);
        let reply = exchange(cmd, None, std::time::Duration::from_secs(40)).await?;
        if reply.code != Some(0) {
            return Err(trouble(reply.code, &reply.errors));
        }
        Ok(reply
            .out
            .lines()
            .filter(|s| s.contains('/'))
            .map(|line| {
                let (name, about) = line.split_once('\t').unwrap_or((line, ""));
                (name.to_owned(), about.to_owned())
            })
            .collect())
    })
}

pub(crate) fn canonical(origin: &str) -> Option<String> {
    let path = format!("repos/{origin}");
    let value = block(rest(&path)).ok()?;
    value.get("full_name")?.as_str().map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn rows_without_a_name_are_left_out() {
        let page = json!([
            {"full_name": "owner/tool", "description": "Two\nlines", "private": true},
            {"full_name": null},
        ]);
        let found = super::read(&page);
        assert_eq!(found.len(), 1);
        assert!(found.iter().all(|r| r.name == "owner/tool" && r.private));
        assert!(found.iter().all(|r| !r.about.contains('\n')));
    }
}
