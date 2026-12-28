use super::*;

fn profile() -> Profile {
    Profile {
        name: "Work".into(),
        command: "codex".into(),
        args: Vec::new(),
        home: Some("/work".into()),
        usage_file: None,
        usage_account: None,
    }
}

fn account(id: &str) -> Value {
    json!({"userId":id, "account":{
        "type":"chatgpt", "email":"one@example.org", "workspaceName":"Team"
    }})
}

fn limits(id: &str, count: u64, credits: &Value) -> Value {
    json!({"accountId":id, "rateLimitResetCredits":{"availableCount":count, "credits":credits}})
}

fn review(data: &Value, now: u64) -> Result<String> {
    let response = account("private-user");
    let Reset::Reply(reply) = prepare(&profile(), &identity(&response)?, data, None, now)? else {
        return Err(invalid("Review attempted to consume a credit"));
    };
    assert_eq!(string(&reply, "outcome")?, "review");
    assert_eq!(string(&reply, "provider")?, "Codex");
    assert_eq!(string(&reply, "account")?, "one@example.org · Team");
    assert!(!reply.to_string().contains("private"));
    Ok(string(&reply, "review")?.into())
}

fn confirm(data: &Value, proof: &str, now: u64) -> Result<Value> {
    let response = account("private-user");
    match prepare(&profile(), &identity(&response)?, data, Some(proof), now)? {
        Reset::Consume(params) => Ok(params),
        Reset::Reply(_) => Err(invalid("Expected a redemption request")),
    }
}

#[test]
fn count_only_lets_codex_select_once_per_review() -> Result<()> {
    let data = limits("private-team", 2, &Value::Null);
    let proof = review(&data, 200)?;
    let params = confirm(&data, &proof, 201)?;
    assert!(params.get("creditId").is_none());
    assert_eq!(string(&params, "idempotencyKey")?.len(), 64);
    assert_eq!(params, confirm(&data, &proof, 320)?);
    assert_ne!(params, confirm(&data, &review(&data, 202)?, 203)?);
    assert!(confirm(&data, &proof, 199).is_err());
    assert!(confirm(&data, &proof, 321).is_err());
    assert!(confirm(&data, "invalid", 202).is_err());
    Ok(())
}

#[test]
fn count_only_review_is_bound_to_the_profile_user_workspace_and_count() -> Result<()> {
    let data = limits("private-team", 2, &Value::Null);
    let proof = review(&data, 200)?;
    let check_offer = |profile: &Profile, user: &str, limits: &Value| {
        let response = account(user);
        prepare(profile, &identity(&response)?, limits, Some(&proof), 201)
    };
    let mut other = profile();
    other.home = Some("/other".into());
    assert!(check_offer(&other, "private-user", &data).is_err());
    assert!(check_offer(&profile(), "other", &data).is_err());
    assert!(confirm(&limits("other", 2, &Value::Null), &proof, 201).is_err());
    assert!(confirm(&limits("private-team", 1, &Value::Null), &proof, 201).is_err());
    Ok(())
}

#[test]
fn specific_credit_keeps_its_key_across_reviews_and_never_degrades_to_count_only() -> Result<()> {
    let credits = json!([
        {"status":"available","resetType":"codexRateLimits","id":"later","expiresAt":null},
        {"status":"available","resetType":"codexRateLimits","id":"private-first","expiresAt":300}
    ]);
    let data = limits("private-team", 2, &credits);
    let proof = review(&data, 200)?;
    let params = confirm(&data, &proof, 201)?;
    assert_eq!(string(&params, "creditId")?, "private-first");
    assert_eq!(params, confirm(&data, &review(&data, 202)?, 203)?);
    assert!(confirm(&data, &proof, 300).is_err());
    let count_only = limits("private-team", 2, &Value::Null);
    assert!(confirm(&count_only, &proof, 201).is_err());
    assert!(confirm(&data, &review(&count_only, 200)?, 201).is_err());
    Ok(())
}

#[test]
fn missing_malformed_and_ineligible_credits_cannot_authorize_server_selection() {
    for summary in [
        json!({}),
        json!({"credits":{}}),
        json!({"credits":[]}),
        json!({"credits":[{"id":"a","status":"available","resetType":"codexRateLimits"}]}),
        json!({"credits":[{"id":"a","status":"available","resetType":"unknown","expiresAt":null}]}),
        json!({"credits":[{"id":"a","status":"redeemed","resetType":"codexRateLimits","expiresAt":null}]}),
        json!({"credits":[{"id":"a","status":"available","resetType":"codexRateLimits","expiresAt":200}]}),
    ] {
        assert!(next_credit(&summary, 200).is_err());
    }
}
