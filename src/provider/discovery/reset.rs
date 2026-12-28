use super::{Client, Duration, invalid, string, timeout};
use crate::{Profile, Result, Store, check};
use serde_json::{Value, json};
use std::time::{SystemTime, UNIX_EPOCH};

impl Store {
    pub(super) fn reset_profile(&self, name: &str, command: &str) -> Result<Profile> {
        self.configured()?
            .into_iter()
            .find(|p| p.name == name && p.command == command && p.can_reset())
            .ok_or_else(|| invalid("Choose an account with its own provider login"))
    }

    /// Check a live Codex credit, or redeem the exact credit just reviewed.
    /// # Errors
    /// Rejects unbound accounts, expired confirmations and unavailable providers.
    pub fn reset_credit(&self, name: &str, confirmation: Option<&str>) -> Result<Value> {
        let profile = self.reset_profile(name, "codex")?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        runtime.block_on(async {
            timeout(Duration::from_secs(25), async {
                let mut client = Client::start(&profile).await?;
                let result = client.reset(&profile, confirmation).await;
                client.close().await;
                result
            })
            .await
            .map_err(|_| invalid("Could not confirm reset status. Check usage before retrying."))?
        })
    }
}

fn eligible(item: &Value, now: u64) -> bool {
    matches!(
        item.get("status").and_then(Value::as_str),
        Some("available")
    ) && matches!(
        item.get("resetType").and_then(Value::as_str),
        Some("codexRateLimits")
    ) && item
        .get("id")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty() && s.len() <= 512 && !s.chars().any(char::is_control))
        && item
            .get("expiresAt")
            .is_some_and(|x| x.is_null() || x.as_u64().is_some_and(|v| v > now))
}

struct Identity<'a> {
    account: &'a Value,
    user_id: Option<&'a Value>,
    label: String,
}

fn identity(response: &Value) -> Result<Identity<'_>> {
    let account = response
        .get("account")
        .ok_or_else(|| invalid("Missing account"))?;
    check(
        string(account, "type")? == "chatgpt",
        "Sign in with ChatGPT first",
    )?;
    let email = string(account, "email")?;
    check(
        email.contains('@') && email.len() <= 160 && !email.chars().any(char::is_control),
        "Invalid account",
    )?;
    let workspace = account
        .get("workspaceName")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && s.len() <= 96 && !s.chars().any(char::is_control));
    Ok(Identity {
        account,
        user_id: response.get("userId"),
        label: workspace.map_or_else(|| email.into(), |w| format!("{email} · {w}")),
    })
}

enum Reset {
    Reply(Value),
    Consume(Value),
}

impl Client {
    async fn reset(&mut self, p: &Profile, confirmation: Option<&str>) -> Result<Value> {
        let response = self
            .request(2, "account/read", json!({"refreshToken":false}))
            .await?;
        let account = identity(&response)?;
        let limits = self
            .request(3, "account/rateLimits/read", json!({}))
            .await?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| invalid("Check system time"))?
            .as_secs();
        let params = match prepare(p, &account, &limits, confirmation, now)? {
            Reset::Reply(reply) => return Ok(reply),
            Reset::Consume(params) => params,
        };
        let response = self
            .request(4, "account/rateLimitResetCredit/consume", params)
            .await
            .map_err(|_| invalid("Could not confirm reset status. Check usage before retrying."))?;
        let outcome = string(&response, "outcome")?;
        check(
            matches!(
                outcome,
                "reset" | "alreadyRedeemed" | "noCredit" | "nothingToReset"
            ),
            "Check reset status in Codex",
        )?;
        Ok(json!({"outcome":outcome}))
    }
}

fn prepare(
    p: &Profile,
    who: &Identity<'_>,
    limits: &Value,
    confirmation: Option<&str>,
    now: u64,
) -> Result<Reset> {
    let Some(summary) = limits
        .get("rateLimitResetCredits")
        .filter(|s| s.is_object())
    else {
        return Ok(Reset::Reply(json!({"outcome":"unavailable"})));
    };
    let count = summary
        .get("availableCount")
        .and_then(Value::as_u64)
        .ok_or_else(|| invalid("Missing reset count"))?;
    if count == 0 {
        return Ok(Reset::Reply(json!({"outcome":"noCredit"})));
    }
    let credit = next_credit(summary, now)?;
    let data = json!([
        "Codex",
        who.account,
        who.user_id,
        limits.get("accountId"),
        count,
        credit
    ]);
    let (review, stamp) = offer(p, &data, confirmation, now);
    let Some(proof) = confirmation else {
        return Ok(Reset::Reply(json!({
            "outcome":"review", "provider":"Codex", "review":review, "account":who.label,
            "available":count, "expires":credit.get("expiresAt")
        })));
    };
    check(
        proof == review && now >= stamp && now.saturating_sub(stamp) <= 120,
        "Reset offer changed. Review again.",
    )?;
    // With only a count, Codex chooses the credit. Retries of this confirmation
    // must reuse the key, while a later review can authorize another reset.
    let params = if credit.is_null() {
        let key = blake3::hash(json!(["codex-reset-review", review]).to_string().as_bytes());
        json!({"idempotencyKey":key.to_hex().as_str()})
    } else {
        let id = string(credit, "id")?;
        let key = blake3::hash(json!(["tasto-codex-reset", id]).to_string().as_bytes());
        json!({"creditId":id, "idempotencyKey":key.to_hex().as_str()})
    };
    Ok(Reset::Consume(params))
}

fn next_credit(summary: &Value, now: u64) -> Result<&Value> {
    // Only explicit null means the count is known without individual details.
    let credits = summary
        .get("credits")
        .ok_or_else(|| invalid("Missing reset credit details"))?;
    if credits.is_null() {
        return Ok(credits);
    }
    credits
        .as_array()
        .and_then(|rows| {
            rows.iter()
                .take(128)
                .filter(|c| eligible(c, now))
                .min_by_key(|c| {
                    c.get("expiresAt")
                        .and_then(Value::as_u64)
                        .unwrap_or(u64::MAX)
                })
        })
        .ok_or_else(|| invalid("No individually verifiable reset credit"))
}

pub(super) fn offer(
    p: &Profile,
    offer_data: &Value,
    confirmation: Option<&str>,
    now: u64,
) -> (String, u64) {
    let stamp = confirmation
        .and_then(|s| s.split_once('.'))
        .and_then(|(v, _)| v.parse::<u64>().ok())
        .unwrap_or(now);
    let hash = blake3::hash(json!([stamp, p, offer_data]).to_string().as_bytes());
    let review = format!("{stamp}.{}", hash.to_hex());

    (review, stamp)
}

#[cfg(test)]
mod tests;
