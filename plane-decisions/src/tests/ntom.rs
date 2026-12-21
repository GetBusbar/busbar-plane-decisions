//! Comprehensive N-to-M cross-translation tests across all 4 decision dialects
//! (`jev`, `nanojev`, `openai-decisions`, `gemini-decisions`):
//! - Zero-overhead native relay fast paths
//! - Full request/response round-trip across all 9 cross-dialect pairs for predicate, choice, score
//! - Fail-closed refusals on genuinely untranslatable dialect features
//! - Upstream error translation across all 4 error envelopes into all 3 caller envelopes
//! - Exact probability, confidence, decimal complement, and billing class fidelity

use busbar_plugin_sdk::json::Value;

use crate::dialect::{
    self, answer, error_body, read_answer, read_error, write_request, DIALECT_GEMINI, DIALECT_JEV,
    DIALECT_NANOJEV, DIALECT_OPENAI,
};
use crate::ir::decision::{self, Output};
use crate::reading::{FarEndReading, Source};

fn parse_json(bytes: &[u8]) -> Value {
    busbar_plugin_sdk::json::parse(bytes)
        .unwrap_or_else(|e| panic!("invalid JSON ({e}): {}", String::from_utf8_lossy(bytes)))
}

fn translate_req(
    ingress: u32,
    target: u32,
    body: &[u8],
    model: &str,
) -> Result<Vec<u8>, &'static str> {
    let mut out = Vec::new();
    let res = write_request(ingress, target, body, false, model, &mut out)
        .expect("cross-dialect pair must translate, not relay");
    res?;
    Ok(out)
}

fn translate_resp(
    ingress: u32,
    far: u32,
    req_body: &[u8],
    reply: &[u8],
    fallback_model: &str,
) -> Result<Vec<u8>, &'static str> {
    let mut out = Vec::new();
    read_answer(ingress, far, req_body, reply, fallback_model, &mut out)?;
    Ok(out)
}

const JEV_PREDICATE: &[u8] = br#"{"model":"m-target","state":"Charged twice for subscription.","questions":{"billing":{"type":"noul","instructions":"Is this message about billing?"}}}"#;
const JEV_CHOICE: &[u8] = br#"{"model":"m-target","state":"Charged twice for subscription.","questions":{"tone":{"type":"choice","instructions":"What is the tone?","criteria":{"angry":"Hostile message","calm":"Polite message","excited":"Eager message"}}}}"#;
const JEV_SCORE: &[u8] = br#"{"model":"m-target","state":"Checkout is down.","questions":{"urgency":{"type":"score","instructions":"How urgent is this?","criteria":["Can wait","This week","Today"]}}}"#;

const NANOJEV_PREDICATE: &[u8] = br#"{"model":"m-target","states":[{"id":"s1","state":"Charged twice for subscription.","questions":{"billing":{"type":"boolean","instructions":"Is this message about billing?"}}}]}"#;
const NANOJEV_CHOICE: &[u8] = br#"{"model":"m-target","states":[{"id":"s1","state":"Charged twice for subscription.","questions":{"tone":{"type":"choice","instructions":"What is the tone?","criteria":{"angry":"Hostile message","calm":"Polite message"}}}}]}"#;
const NANOJEV_SCORE: &[u8] = br#"{"model":"m-target","states":[{"id":"s1","state":"Checkout is down.","questions":{"urgency":{"type":"score","instructions":"How urgent is this?","criteria":["Can wait","Today"]}}}]}"#;

const OPENAI_PREDICATE: &[u8] = br#"{"model":"m-target","input":"The package arrived broken.","questions":[{"type":"predicate","name":"damaged","instructions":"Does the customer report damage?"}]}"#;
const OPENAI_CHOICE: &[u8] = br#"{"model":"m-target","input":"Charged twice this month.","questions":[{"type":"choice","name":"route","instructions":"Which team?","choices":[{"value":"billing","description":"Charges and refunds"},{"value":"support"}]}]}"#;
const OPENAI_SCORE: &[u8] = br#"{"model":"m-target","input":"Checkout is down.","questions":[{"type":"score","name":"urgency","instructions":"How urgent?","levels":[{"label":"low"},{"label":"high","description":"Blocked"}]}]}"#;

#[test]
fn native_relay_fast_path_returns_none_and_does_not_buffer() {
    let mut out = Vec::new();
    for (ingress, target, body) in [
        (DIALECT_JEV, DIALECT_JEV, JEV_PREDICATE),
        (DIALECT_NANOJEV, DIALECT_NANOJEV, NANOJEV_PREDICATE),
        (DIALECT_GEMINI, DIALECT_OPENAI, OPENAI_PREDICATE),
        (DIALECT_OPENAI, DIALECT_OPENAI, OPENAI_PREDICATE),
    ] {
        assert!(
            write_request(ingress, target, body, false, "m-native", &mut out).is_none(),
            "pair ({ingress}, {target}) must take native relay fast path"
        );
        assert!(!answer(ingress, target).rendered);
    }
}

#[test]
fn jev_ingress_cross_translates_to_all_three_foreign_backends() {
    // 1. jev -> nanojev (predicate, choice, score)
    let up = translate_req(DIALECT_JEV, DIALECT_NANOJEV, JEV_PREDICATE, "m-nanojev").unwrap();
    let v = parse_json(&up);
    assert_eq!(v["states"][0]["id"].as_str(), Some("s000"));
    assert_eq!(
        v["states"][0]["questions"]["q000"]["type"].as_str(),
        Some("boolean")
    );
    let down = translate_resp(
        DIALECT_JEV,
        DIALECT_NANOJEV,
        JEV_PREDICATE,
        br#"{"execution":{"states":1,"questions":1},"states":[{"id":"s000","answers":{"q000":{"type":"boolean","probabilities":{"false":0.02,"true":0.98},"p_true":0.98,"value":true}}}]}"#,
        "m-nanojev",
    )
    .unwrap();
    let d = parse_json(&down);
    assert_eq!(d["model"].as_str(), Some("m-nanojev"));
    assert_eq!(d["answers"]["billing"]["type"].as_str(), Some("noul"));
    assert_eq!(d["answers"]["billing"]["noul"].as_f64(), Some(0.98));
    assert_eq!(d["usage"]["input_tokens"].as_u64(), Some(0));

    let up = translate_req(DIALECT_JEV, DIALECT_NANOJEV, JEV_CHOICE, "m-nanojev").unwrap();
    let v = parse_json(&up);
    assert_eq!(
        v["states"][0]["questions"]["q000"]["type"].as_str(),
        Some("choice")
    );
    let down = translate_resp(
        DIALECT_JEV,
        DIALECT_NANOJEV,
        JEV_CHOICE,
        br#"{"execution":{"states":1,"questions":1},"states":[{"id":"s000","answers":{"q000":{"type":"choice","probabilities":{"c000":0.15,"c001":0.8,"c002":0.05},"choice":"c001","value":"c001"}}}]}"#,
        "m-nanojev",
    )
    .unwrap();
    let d = parse_json(&down);
    assert_eq!(d["answers"]["tone"]["choice"].as_str(), Some("calm"));
    assert_eq!(d["answers"]["tone"]["confidence"].as_f64(), Some(0.8));
    assert_eq!(
        d["answers"]["tone"]["probabilities"]["calm"].as_f64(),
        Some(0.8)
    );
    assert_eq!(
        d["answers"]["tone"]["probabilities"]["angry"].as_f64(),
        Some(0.15)
    );

    let up = translate_req(DIALECT_JEV, DIALECT_NANOJEV, JEV_SCORE, "m-nanojev").unwrap();
    let v = parse_json(&up);
    assert_eq!(
        v["states"][0]["questions"]["q000"]["type"].as_str(),
        Some("score")
    );
    let down = translate_resp(
        DIALECT_JEV,
        DIALECT_NANOJEV,
        JEV_SCORE,
        br#"{"execution":{"states":1,"questions":1},"states":[{"id":"s000","answers":{"q000":{"type":"score","probabilities":{"0":0.1,"1":0.1,"2":0.8},"score":1.7,"level":2,"value":1.7}}}]}"#,
        "m-nanojev",
    )
    .unwrap();
    let d = parse_json(&down);
    assert_eq!(d["answers"]["urgency"]["score"].as_f64(), Some(1.7));
    assert_eq!(d["answers"]["urgency"]["confidence"].as_f64(), Some(0.8));
    assert_eq!(
        d["answers"]["urgency"]["legend"]["2"].as_str(),
        Some("Today")
    );

    // 2. jev -> openai-decisions (predicate, choice, score)
    let up = translate_req(DIALECT_JEV, DIALECT_OPENAI, JEV_PREDICATE, "gpt-decisions").unwrap();
    let v = parse_json(&up);
    assert_eq!(v["model"].as_str(), Some("gpt-decisions"));
    assert_eq!(v["questions"][0]["name"].as_str(), Some("billing"));
    assert_eq!(v["questions"][0]["type"].as_str(), Some("predicate"));
    let down = translate_resp(
        DIALECT_JEV,
        DIALECT_OPENAI,
        JEV_PREDICATE,
        br#"{"model":"gpt-decisions","answers":[{"name":"billing","type":"predicate","probability":0.97}],"usage":{"input_tokens":110,"output_tokens":4,"total_tokens":114}}"#,
        "gpt-decisions",
    )
    .unwrap();
    let d = parse_json(&down);
    assert_eq!(d["model"].as_str(), Some("gpt-decisions"));
    assert_eq!(d["answers"]["billing"]["noul"].as_f64(), Some(0.97));
    assert_eq!(d["usage"]["input_tokens"].as_u64(), Some(110));
    assert_eq!(d["usage"]["output_tokens"].as_u64(), Some(4));

    let up = translate_req(DIALECT_JEV, DIALECT_OPENAI, JEV_CHOICE, "gpt-decisions").unwrap();
    let v = parse_json(&up);
    assert_eq!(
        v["questions"][0]["choices"][1]["value"].as_str(),
        Some("calm")
    );
    let down = translate_resp(
        DIALECT_JEV,
        DIALECT_OPENAI,
        JEV_CHOICE,
        br#"{"model":"gpt-decisions","answers":[{"name":"tone","type":"choice","choice":"calm","confidence":0.72,"probabilities":[{"value":"angry","probability":0.15},{"value":"calm","probability":0.8},{"value":"excited","probability":0.05}]}],"usage":{"input_tokens":120,"output_tokens":5}}"#,
        "gpt-decisions",
    )
    .unwrap();
    let d = parse_json(&down);
    assert_eq!(d["answers"]["tone"]["choice"].as_str(), Some("calm"));
    assert_eq!(d["answers"]["tone"]["confidence"].as_f64(), Some(0.72));
    assert_eq!(
        d["answers"]["tone"]["probabilities"]["excited"].as_f64(),
        Some(0.05)
    );

    let up = translate_req(DIALECT_JEV, DIALECT_OPENAI, JEV_SCORE, "gpt-decisions").unwrap();
    let v = parse_json(&up);
    assert_eq!(
        v["questions"][0]["levels"][2]["label"].as_str(),
        Some("Today")
    );
    let down = translate_resp(
        DIALECT_JEV,
        DIALECT_OPENAI,
        JEV_SCORE,
        br#"{"model":"gpt-decisions","answers":[{"name":"urgency","type":"score","score":1.7,"confidence":0.8,"probabilities":[{"value":0,"label":"Can wait","probability":0.1},{"value":1,"label":"This week","probability":0.1},{"value":2,"label":"Today","probability":0.8}]}],"usage":{"input_tokens":120,"output_tokens":5}}"#,
        "gpt-decisions",
    )
    .unwrap();
    let d = parse_json(&down);
    assert_eq!(d["answers"]["urgency"]["score"].as_f64(), Some(1.7));
    assert_eq!(
        d["answers"]["urgency"]["legend"]["0"].as_str(),
        Some("Can wait")
    );

    // 3. jev -> gemini-decisions (predicate, choice, score)
    let up = translate_req(
        DIALECT_JEV,
        DIALECT_GEMINI,
        JEV_PREDICATE,
        "gemini-decision-1",
    )
    .unwrap();
    let v = parse_json(&up);
    assert_eq!(v["model"].as_str(), Some("gemini-decision-1"));
    assert_eq!(v["input"][0]["type"].as_str(), Some("text"));
    assert_eq!(v["questions"]["q000"]["type"].as_str(), Some("noul"));
    let down = translate_resp(
        DIALECT_JEV,
        DIALECT_GEMINI,
        JEV_PREDICATE,
        br#"{"answers":{"q000":{"type":"noul","noul":0.95,"confidence":0.95}},"usage":{"total_input_tokens":90,"total_output_tokens":0,"total_tokens":90}}"#,
        "gemini-decision-1",
    )
    .unwrap();
    let d = parse_json(&down);
    assert_eq!(d["model"].as_str(), Some("gemini-decision-1"));
    assert_eq!(d["answers"]["billing"]["noul"].as_f64(), Some(0.95));
    assert_eq!(d["usage"]["input_tokens"].as_u64(), Some(90));
    assert_eq!(d["usage"]["output_tokens"].as_u64(), Some(0));

    let _up = translate_req(DIALECT_JEV, DIALECT_GEMINI, JEV_CHOICE, "gemini-decision-1").unwrap();
    let down = translate_resp(
        DIALECT_JEV,
        DIALECT_GEMINI,
        JEV_CHOICE,
        br#"{"answers":{"q000":{"type":"choice","choice":"c001","confidence":0.8,"probabilities":{"c000":0.15,"c001":0.8,"c002":0.05}}},"usage":{"total_input_tokens":90,"total_output_tokens":0,"total_tokens":90}}"#,
        "gemini-decision-1",
    )
    .unwrap();
    let d = parse_json(&down);
    assert_eq!(d["answers"]["tone"]["choice"].as_str(), Some("calm"));
    assert_eq!(
        d["answers"]["tone"]["probabilities"]["calm"].as_f64(),
        Some(0.8)
    );

    let _up = translate_req(DIALECT_JEV, DIALECT_GEMINI, JEV_SCORE, "gemini-decision-1").unwrap();
    let down = translate_resp(
        DIALECT_JEV,
        DIALECT_GEMINI,
        JEV_SCORE,
        br#"{"answers":{"q000":{"type":"score","score":1.7,"confidence":0.8,"legend":{"0":"Can wait","1":"This week","2":"Today"},"probabilities":{"0":0.1,"1":0.1,"2":0.8}}},"usage":{"total_input_tokens":90,"total_output_tokens":0,"total_tokens":90}}"#,
        "gemini-decision-1",
    )
    .unwrap();
    let d = parse_json(&down);
    assert_eq!(d["answers"]["urgency"]["score"].as_f64(), Some(1.7));
    assert_eq!(
        d["answers"]["urgency"]["legend"]["1"].as_str(),
        Some("This week")
    );
}

#[test]
fn nanojev_ingress_cross_translates_to_all_three_foreign_backends() {
    // 1. nanojev -> jev (predicate, choice, score)
    let up = translate_req(
        DIALECT_NANOJEV,
        DIALECT_JEV,
        NANOJEV_PREDICATE,
        "jev-latest",
    )
    .unwrap();
    let v = parse_json(&up);
    assert_eq!(v["model"].as_str(), Some("jev-latest"));
    assert_eq!(v["questions"]["q000"]["type"].as_str(), Some("noul"));
    let down = translate_resp(
        DIALECT_NANOJEV,
        DIALECT_JEV,
        NANOJEV_PREDICATE,
        br#"{"model":"jev-latest","answers":{"q000":{"type":"noul","noul":0.98}},"usage":{"input_tokens":120,"output_tokens":12}}"#,
        "jev-latest",
    )
    .unwrap();
    let d = parse_json(&down);
    assert_eq!(d["execution"]["states"].as_u64(), Some(1));
    assert_eq!(d["execution"]["questions"].as_u64(), Some(1));
    assert_eq!(d["states"][0]["id"].as_str(), Some("s1"));
    assert_eq!(
        d["states"][0]["answers"]["billing"]["type"].as_str(),
        Some("boolean")
    );
    assert_eq!(
        d["states"][0]["answers"]["billing"]["p_true"].as_f64(),
        Some(0.98)
    );
    assert_eq!(
        d["states"][0]["answers"]["billing"]["probabilities"]["false"].as_f64(),
        Some(0.02)
    );
    assert_eq!(
        d["states"][0]["answers"]["billing"]["value"].as_bool(),
        Some(true)
    );

    let _up = translate_req(DIALECT_NANOJEV, DIALECT_JEV, NANOJEV_CHOICE, "jev-latest").unwrap();
    let down = translate_resp(
        DIALECT_NANOJEV,
        DIALECT_JEV,
        NANOJEV_CHOICE,
        br#"{"model":"jev-latest","answers":{"q000":{"type":"choice","choice":"c001","confidence":0.7,"probabilities":{"c000":0.2,"c001":0.8}}},"usage":{"input_tokens":120,"output_tokens":12}}"#,
        "jev-latest",
    )
    .unwrap();
    let d = parse_json(&down);
    assert_eq!(
        d["states"][0]["answers"]["tone"]["choice"].as_str(),
        Some("calm")
    );
    assert_eq!(
        d["states"][0]["answers"]["tone"]["value"].as_str(),
        Some("calm")
    );
    assert_eq!(
        d["states"][0]["answers"]["tone"]["probabilities"]["angry"].as_f64(),
        Some(0.2)
    );

    let _up = translate_req(DIALECT_NANOJEV, DIALECT_JEV, NANOJEV_SCORE, "jev-latest").unwrap();
    let down = translate_resp(
        DIALECT_NANOJEV,
        DIALECT_JEV,
        NANOJEV_SCORE,
        br#"{"model":"jev-latest","answers":{"q000":{"type":"score","score":0.7,"confidence":0.6,"legend":{"0":"Can wait","1":"Today"},"probabilities":{"0":0.3,"1":0.7}}},"usage":{"input_tokens":120,"output_tokens":12}}"#,
        "jev-latest",
    )
    .unwrap();
    let d = parse_json(&down);
    assert_eq!(
        d["states"][0]["answers"]["urgency"]["score"].as_f64(),
        Some(0.7)
    );
    assert_eq!(
        d["states"][0]["answers"]["urgency"]["level"].as_u64(),
        Some(1)
    );
    assert_eq!(
        d["states"][0]["answers"]["urgency"]["value"].as_f64(),
        Some(0.7)
    );

    // 2. nanojev -> openai-decisions (predicate, choice, score)
    let up = translate_req(
        DIALECT_NANOJEV,
        DIALECT_OPENAI,
        NANOJEV_PREDICATE,
        "gpt-decisions",
    )
    .unwrap();
    let v = parse_json(&up);
    assert_eq!(v["questions"][0]["type"].as_str(), Some("predicate"));
    let down = translate_resp(
        DIALECT_NANOJEV,
        DIALECT_OPENAI,
        NANOJEV_PREDICATE,
        br#"{"model":"gpt-decisions","answers":[{"name":"billing","type":"predicate","probability":0.25}],"usage":{"input_tokens":100,"output_tokens":0}}"#,
        "gpt-decisions",
    )
    .unwrap();
    let d = parse_json(&down);
    assert_eq!(
        d["states"][0]["answers"]["billing"]["probabilities"]["false"].as_f64(),
        Some(0.75)
    );
    assert_eq!(
        d["states"][0]["answers"]["billing"]["value"].as_bool(),
        Some(false)
    );

    let _up = translate_req(
        DIALECT_NANOJEV,
        DIALECT_OPENAI,
        NANOJEV_CHOICE,
        "gpt-decisions",
    )
    .unwrap();
    let down = translate_resp(
        DIALECT_NANOJEV,
        DIALECT_OPENAI,
        NANOJEV_CHOICE,
        br#"{"model":"gpt-decisions","answers":[{"name":"tone","type":"choice","choice":"calm","confidence":0.8,"probabilities":[{"value":"angry","probability":0.2},{"value":"calm","probability":0.8}]}]}"#,
        "gpt-decisions",
    )
    .unwrap();
    let d = parse_json(&down);
    assert_eq!(
        d["states"][0]["answers"]["tone"]["choice"].as_str(),
        Some("calm")
    );

    let _up = translate_req(
        DIALECT_NANOJEV,
        DIALECT_OPENAI,
        NANOJEV_SCORE,
        "gpt-decisions",
    )
    .unwrap();
    let down = translate_resp(
        DIALECT_NANOJEV,
        DIALECT_OPENAI,
        NANOJEV_SCORE,
        br#"{"model":"gpt-decisions","answers":[{"name":"urgency","type":"score","score":0.7,"confidence":0.7,"probabilities":[{"value":0,"label":"Can wait","probability":0.3},{"value":1,"label":"Today","probability":0.7}]}]}"#,
        "gpt-decisions",
    )
    .unwrap();
    let d = parse_json(&down);
    assert_eq!(
        d["states"][0]["answers"]["urgency"]["level"].as_u64(),
        Some(1)
    );

    // 3. nanojev -> gemini-decisions (predicate, choice, score)
    let up = translate_req(
        DIALECT_NANOJEV,
        DIALECT_GEMINI,
        NANOJEV_PREDICATE,
        "gemini-decision-1",
    )
    .unwrap();
    let v = parse_json(&up);
    assert_eq!(v["model"].as_str(), Some("gemini-decision-1"));
    let down = translate_resp(
        DIALECT_NANOJEV,
        DIALECT_GEMINI,
        NANOJEV_PREDICATE,
        br#"{"answers":{"q000":{"type":"noul","noul":0.9,"confidence":0.9}},"usage":{"total_input_tokens":80,"total_output_tokens":0,"total_tokens":80}}"#,
        "gemini-decision-1",
    )
    .unwrap();
    let d = parse_json(&down);
    assert_eq!(
        d["states"][0]["answers"]["billing"]["probabilities"]["false"].as_f64(),
        Some(0.1)
    );
    assert_eq!(
        d["states"][0]["answers"]["billing"]["p_true"].as_f64(),
        Some(0.9)
    );

    let _up = translate_req(
        DIALECT_NANOJEV,
        DIALECT_GEMINI,
        NANOJEV_CHOICE,
        "gemini-decision-1",
    )
    .unwrap();
    let down = translate_resp(
        DIALECT_NANOJEV,
        DIALECT_GEMINI,
        NANOJEV_CHOICE,
        br#"{"answers":{"q000":{"type":"choice","choice":"c001","confidence":0.8,"probabilities":{"c000":0.2,"c001":0.8}}}}"#,
        "gemini-decision-1",
    )
    .unwrap();
    let d = parse_json(&down);
    assert_eq!(
        d["states"][0]["answers"]["tone"]["choice"].as_str(),
        Some("calm")
    );

    let _up = translate_req(
        DIALECT_NANOJEV,
        DIALECT_GEMINI,
        NANOJEV_SCORE,
        "gemini-decision-1",
    )
    .unwrap();
    let down = translate_resp(
        DIALECT_NANOJEV,
        DIALECT_GEMINI,
        NANOJEV_SCORE,
        br#"{"answers":{"q000":{"type":"score","score":0.7,"confidence":0.7,"legend":{"0":"Can wait","1":"Today"},"probabilities":{"0":0.3,"1":0.7}}}}"#,
        "gemini-decision-1",
    )
    .unwrap();
    let d = parse_json(&down);
    assert_eq!(
        d["states"][0]["answers"]["urgency"]["score"].as_f64(),
        Some(0.7)
    );
    assert_eq!(
        d["states"][0]["answers"]["urgency"]["level"].as_u64(),
        Some(1)
    );
}

#[test]
fn openai_ingress_cross_translates_to_jev_and_nanojev_preserving_typed_choices() {
    // 1. openai-decisions -> jev (predicate, choice, score)
    let up = translate_req(DIALECT_GEMINI, DIALECT_JEV, OPENAI_PREDICATE, "jev-latest").unwrap();
    let v = parse_json(&up);
    assert_eq!(v["model"].as_str(), Some("jev-latest"));
    assert_eq!(v["questions"]["q000"]["type"].as_str(), Some("noul"));
    let down = translate_resp(
        DIALECT_GEMINI,
        DIALECT_JEV,
        OPENAI_PREDICATE,
        br#"{"model":"jev-latest","answers":{"q000":{"type":"noul","noul":0.96}},"usage":{"input_tokens":120,"output_tokens":12}}"#,
        "jev-latest",
    )
    .unwrap();
    let d = parse_json(&down);
    assert_eq!(d["model"].as_str(), Some("jev-latest"));
    assert_eq!(d["answers"][0]["name"].as_str(), Some("damaged"));
    assert_eq!(d["answers"][0]["probability"].as_f64(), Some(0.96));
    assert_eq!(d["usage"]["input_tokens"].as_u64(), Some(120));
    assert_eq!(d["usage"]["output_tokens"].as_u64(), Some(12));
    assert_eq!(d["usage"]["total_tokens"].as_u64(), Some(132));
    assert_eq!(
        d["usage"]["input_tokens_details"]["cached_tokens"].as_u64(),
        Some(0)
    );
    assert_eq!(
        d["usage"]["output_tokens_details"]["reasoning_tokens"].as_u64(),
        Some(0)
    );

    let _up = translate_req(DIALECT_GEMINI, DIALECT_JEV, OPENAI_CHOICE, "jev-latest").unwrap();
    let down = translate_resp(
        DIALECT_GEMINI,
        DIALECT_JEV,
        OPENAI_CHOICE,
        br#"{"model":"jev-latest","answers":{"q000":{"type":"choice","choice":"c000","confidence":0.75,"probabilities":{"c000":0.9,"c001":0.1}}},"usage":{"input_tokens":120,"output_tokens":12}}"#,
        "jev-latest",
    )
    .unwrap();
    let d = parse_json(&down);
    assert_eq!(d["answers"][0]["choice"].as_str(), Some("billing"));
    assert_eq!(d["answers"][0]["confidence"].as_f64(), Some(0.75));
    assert_eq!(
        d["answers"][0]["probabilities"][0]["value"].as_str(),
        Some("billing")
    );
    assert_eq!(
        d["answers"][0]["probabilities"][1]["value"].as_str(),
        Some("support")
    );

    let _up = translate_req(DIALECT_GEMINI, DIALECT_JEV, OPENAI_SCORE, "jev-latest").unwrap();
    let down = translate_resp(
        DIALECT_GEMINI,
        DIALECT_JEV,
        OPENAI_SCORE,
        br#"{"model":"jev-latest","answers":{"q000":{"type":"score","score":0.8,"confidence":0.6,"legend":{"0":"low","1":"high"},"probabilities":{"0":0.2,"1":0.8}}},"usage":{"input_tokens":120,"output_tokens":12}}"#,
        "jev-latest",
    )
    .unwrap();
    let d = parse_json(&down);
    assert_eq!(d["answers"][0]["score"].as_f64(), Some(0.8));
    assert_eq!(d["answers"][0]["confidence"].as_f64(), Some(0.6));
    assert_eq!(
        d["answers"][0]["probabilities"][1]["label"].as_str(),
        Some("high")
    );

    // 2. openai-decisions -> nanojev (predicate, choice with typed boolean + string, score)
    let typed = br#"{"model":"m-nanojev","input":"Evidence","questions":[{"name":"repeat","type":"choice","instructions":"Select","choices":[{"value":true},{"value":"true","description":"literal"}]},{"type":"predicate","instructions":"Check"}]}"#;
    let up = translate_req(DIALECT_GEMINI, DIALECT_NANOJEV, typed, "m-nanojev").unwrap();
    let v = parse_json(&up);
    assert_eq!(
        v["states"][0]["questions"]["q000"]["type"].as_str(),
        Some("choice")
    );
    assert_eq!(
        v["states"][0]["questions"]["q001"]["type"].as_str(),
        Some("boolean")
    );
    let down = translate_resp(
        DIALECT_GEMINI,
        DIALECT_NANOJEV,
        typed,
        br#"{"execution":{"states":1,"questions":2},"states":[{"id":"s000","answers":{"q000":{"type":"choice","probabilities":{"c000":0.85,"c001":0.15},"choice":"c000","value":"c000"},"q001":{"type":"boolean","probabilities":{"false":0.3,"true":0.7},"p_true":0.7,"value":true}}}]}"#,
        "m-nanojev",
    )
    .unwrap();
    let d = parse_json(&down);
    assert_eq!(d["model"].as_str(), Some("m-nanojev"));
    assert_eq!(d["answers"][0]["choice"].as_bool(), Some(true));
    assert_eq!(d["answers"][0]["confidence"].as_f64(), Some(0.85));
    assert_eq!(
        d["answers"][0]["probabilities"][0]["value"].as_bool(),
        Some(true)
    );
    assert_eq!(
        d["answers"][0]["probabilities"][1]["value"].as_str(),
        Some("true")
    );
    assert!(d["answers"][1]["name"].is_null());
    assert_eq!(d["answers"][1]["probability"].as_f64(), Some(0.7));
    assert_eq!(d["usage"]["input_tokens"].as_u64(), Some(0));
    assert_eq!(d["usage"]["output_tokens"].as_u64(), Some(0));
    assert_eq!(d["usage"]["total_tokens"].as_u64(), Some(0));
    assert_eq!(
        d["usage"]["input_tokens_details"]["cached_tokens"].as_u64(),
        Some(0)
    );
    assert_eq!(
        d["usage"]["output_tokens_details"]["reasoning_tokens"].as_u64(),
        Some(0)
    );

    let _up = translate_req(DIALECT_GEMINI, DIALECT_NANOJEV, OPENAI_SCORE, "m-nanojev").unwrap();
    let down = translate_resp(
        DIALECT_GEMINI,
        DIALECT_NANOJEV,
        OPENAI_SCORE,
        br#"{"execution":{"states":1,"questions":1},"states":[{"id":"s000","answers":{"q000":{"type":"score","probabilities":{"0":0.2,"1":0.8},"score":0.8,"level":1,"value":0.8}}}]}"#,
        "m-nanojev",
    )
    .unwrap();
    let d = parse_json(&down);
    assert_eq!(d["answers"][0]["score"].as_f64(), Some(0.8));
    assert_eq!(d["answers"][0]["confidence"].as_f64(), Some(0.8));
}

#[test]
fn structured_jev_state_and_predicate_criteria_round_trip_cleanly() {
    let body = br#"{"model":"m","state":{"subject":"Double charge","amount":42},"questions":{"spam":{"type":"noul","instructions":"Is this spam?","criteria":{"true":"Unsolicited ad","false":"Real customer"}}}}"#;
    let judged = |state: &Value, criteria: &Value, target: &str| {
        assert_eq!(state["subject"].as_str(), Some("Double charge"), "{target}");
        assert_eq!(state["amount"].as_u64(), Some(42), "{target}");
        assert_eq!(
            criteria["true"].as_str(),
            Some("Unsolicited ad"),
            "{target}"
        );
        assert_eq!(
            criteria["false"].as_str(),
            Some("Real customer"),
            "{target}"
        );
    };
    // A document a target carries as JSON text inside one of its strings.
    let inner = |text: &Value| parse_json(text.as_str().expect("JSON text").as_bytes());

    let up = translate_req(DIALECT_JEV, DIALECT_NANOJEV, body, "m-nanojev").unwrap();
    let v = parse_json(&up);
    let state = &v["states"][0];
    let question = &state["questions"]["q000"];
    assert_eq!(question["instructions"].as_str(), Some("Is this spam?"));
    judged(&state["state"], &question["criteria"], "nanojev");

    let up = translate_req(DIALECT_JEV, DIALECT_OPENAI, body, "gpt-decisions").unwrap();
    let v = parse_json(&up);
    let asked = inner(&v["questions"][0]["instructions"]);
    assert_eq!(asked["instructions"].as_str(), Some("Is this spam?"));
    judged(&inner(&v["input"]), &asked["criteria"], "openai-decisions");

    let up = translate_req(DIALECT_JEV, DIALECT_GEMINI, body, "gemini-decision-1").unwrap();
    let v = parse_json(&up);
    let question = &v["questions"]["q000"];
    assert_eq!(question["instructions"].as_str(), Some("Is this spam?"));
    assert_eq!(
        question["criteria"]["true_description"].as_str(),
        Some("Unsolicited ad")
    );
    assert_eq!(
        question["criteria"]["false_description"].as_str(),
        Some("Real customer")
    );
    let state = inner(&v["input"][0]["text"]);
    assert_eq!(state["subject"].as_str(), Some("Double charge"));
    assert_eq!(state["amount"].as_u64(), Some(42));
}

#[test]
fn untranslatable_features_fail_closed_before_egress() {
    let mut out = Vec::new();
    // 1. Jev multipart binary attachments cannot cross-translate.
    for target in [DIALECT_NANOJEV, DIALECT_OPENAI, DIALECT_GEMINI] {
        let res = write_request(
            DIALECT_JEV,
            target,
            JEV_PREDICATE,
            true,
            "gemini-decision-1",
            &mut out,
        );
        assert_eq!(
            res,
            Some(Err(
                "multipart attachments cannot be translated to another dialect"
            )),
            "target {target}"
        );
    }
    // 2. Jev JSON image assets fail closed on cross-translation.
    let jev_assets = br#"{"model":"m","state":"photo","questions":{"q":{"type":"noul","instructions":"Is it red?"}},"assets":{"photo":{"type":"image","format":"png","data_base64":"AA=="}}}"#;
    for target in [DIALECT_NANOJEV, DIALECT_OPENAI, DIALECT_GEMINI] {
        assert!(
            translate_req(DIALECT_JEV, target, jev_assets, "gemini-decision-1").is_err(),
            "assets must fail closed for target {target}"
        );
    }
    // 3. Jev box questions fail closed on all non-Jev targets.
    let jev_box = br#"{"model":"m","state":"photo","questions":{"rect":{"type":"box","instructions":"Find box"}}}"#;
    for target in [DIALECT_NANOJEV, DIALECT_OPENAI, DIALECT_GEMINI] {
        assert!(
            translate_req(DIALECT_JEV, target, jev_box, "gemini-decision-1").is_err(),
            "box must fail closed for target {target}"
        );
    }
    // 4. Jev 1-option choice / 1-level score fail closed on targets requiring >= 2.
    let jev_one_choice = br#"{"model":"m","state":"hi","questions":{"q":{"type":"choice","instructions":"Pick","criteria":{"only":"one"}}}}"#;
    let jev_one_score = br#"{"model":"m","state":"hi","questions":{"q":{"type":"score","instructions":"Rate","criteria":["only"]}}}"#;
    for body in [jev_one_choice.as_slice(), jev_one_score.as_slice()] {
        for target in [DIALECT_NANOJEV, DIALECT_OPENAI, DIALECT_GEMINI] {
            assert!(translate_req(DIALECT_JEV, target, body, "gemini-decision-1").is_err());
        }
    }
    // 5. NanoJev multi-state batch fails closed on all single-state backends.
    let multi_state = br#"{"model":"m","states":[{"id":"s1","state":"a","questions":{"q":{"type":"boolean","instructions":"x"}}},{"id":"s2","state":"b","questions":{"q":{"type":"boolean","instructions":"y"}}}]}"#;
    for target in [DIALECT_JEV, DIALECT_OPENAI, DIALECT_GEMINI] {
        assert!(
            translate_req(DIALECT_NANOJEV, target, multi_state, "gemini-decision-1").is_err(),
            "multi-state must fail closed for target {target}"
        );
    }
    // 6. OpenAI image / audio / video inputs fail closed on Jev and NanoJev.
    let openai_img = br#"{"model":"m","input":[{"type":"message","role":"user","content":[{"type":"input_image","image_url":"data:image/png;base64,AA=="}]}],"questions":[{"type":"predicate","instructions":"Check"}]}"#;
    let openai_audio = br#"{"model":"m","input":"hi","audio":["data:audio/wav;base64,AA=="],"questions":[{"type":"predicate","instructions":"Check"}]}"#;
    let openai_video = br#"{"model":"m","input":"hi","videos":["data:video/mp4;base64,AA=="],"questions":[{"type":"predicate","instructions":"Check"}]}"#;
    for body in [
        openai_img.as_slice(),
        openai_audio.as_slice(),
        openai_video.as_slice(),
    ] {
        for target in [DIALECT_JEV, DIALECT_NANOJEV] {
            assert!(translate_req(DIALECT_GEMINI, target, body, "m-target").is_err());
        }
    }
    // 7. OpenAI refusal answer fails closed (never fabricates probability).
    assert!(translate_resp(
        DIALECT_JEV,
        DIALECT_OPENAI,
        JEV_PREDICATE,
        br#"{"model":"gpt-decisions","answers":[{"name":"billing","type":"refusal"}]}"#,
        "gpt-decisions",
    )
    .is_err());
    // 8. Jev empty state or blank instructions fail closed when targeting NanoJev.
    let jev_empty_state =
        br#"{"model":"m","state":"","questions":{"q":{"type":"noul","instructions":"Check"}}}"#;
    let jev_blank_inst =
        br#"{"model":"m","state":"hi","questions":{"q":{"type":"noul","instructions":"   "}}}"#;
    assert!(translate_req(DIALECT_JEV, DIALECT_NANOJEV, jev_empty_state, "m").is_err());
    assert!(translate_req(DIALECT_JEV, DIALECT_NANOJEV, jev_blank_inst, "m").is_err());
    // 9. Wrong upstream model for Gemini fails closed from Jev and NanoJev too.
    assert!(translate_req(DIALECT_JEV, DIALECT_GEMINI, JEV_PREDICATE, "gemini-2.5-pro").is_err());
    assert!(translate_req(
        DIALECT_NANOJEV,
        DIALECT_GEMINI,
        NANOJEV_PREDICATE,
        "gemini-2.5-pro"
    )
    .is_err());
}

#[test]
fn upstream_errors_translate_across_all_four_envelopes() {
    let cases: &[(u32, &[u8], Option<&str>, &str)] = &[
        (
            DIALECT_GEMINI,
            br#"{"error":{"code":"safety","message":"blocked by safety"}}"#,
            Some("safety"),
            "blocked by safety",
        ),
        (
            DIALECT_OPENAI,
            br#"{"error":{"type":"invalid_request_error","code":"invalid_value","message":"bad model","param":"model"}}"#,
            Some("invalid_value"),
            "bad model",
        ),
        (
            DIALECT_JEV,
            br#"{"detail":"Model is unavailable."}"#,
            None,
            "Model is unavailable.",
        ),
        (
            DIALECT_JEV,
            br#"{"detail":{"error_type":"api_usage_error","message":"bad input"}}"#,
            Some("api_usage_error"),
            "bad input",
        ),
        (
            DIALECT_JEV,
            br#"{"detail":{"code":"bad_param"}}"#,
            None,
            r#"{"code":"bad_param"}"#,
        ),
        (
            DIALECT_JEV,
            br#"{"detail":[{"loc":["body"],"msg":"field required","type":"missing"}]}"#,
            None,
            "field required",
        ),
        (
            DIALECT_NANOJEV,
            br#"{"error":"limit exceeded"}"#,
            None,
            "limit exceeded",
        ),
    ];
    for &(far, reply, expected_code, expected_msg) in cases {
        let (code, msg) = read_error(far, reply).expect("valid provider error");
        assert_eq!(code.as_deref(), expected_code);
        assert_eq!(msg.as_ref(), expected_msg);
        for ingress in [DIALECT_JEV, DIALECT_NANOJEV, DIALECT_GEMINI] {
            let mut rendered = Vec::new();
            error_body(ingress, 400, code.as_deref(), &msg, &mut |p| {
                rendered.extend_from_slice(p)
            });
            let v = parse_json(&rendered);
            match ingress {
                DIALECT_JEV => assert_eq!(v["detail"]["message"].as_str(), Some(expected_msg)),
                DIALECT_NANOJEV => assert_eq!(v["error"].as_str(), Some(expected_msg)),
                _ => {
                    assert_eq!(v["error"]["message"].as_str(), Some(expected_msg));
                    assert_eq!(v["error"]["code"].as_str(), expected_code);
                }
            }
        }
    }
}

#[test]
fn decimal_complement_is_exact_for_standard_probabilities() {
    for (p, expected) in [
        ("0", "1"),
        ("0.0", "1"),
        ("1", "0"),
        ("1.0", "0"),
        ("0.5", "0.5"),
        ("0.98", "0.02"),
        ("0.97", "0.03"),
        ("0.001", "0.999"),
        ("0.123456", "0.876544"),
        ("0.80", "0.2"),
    ] {
        let mut buf = Vec::new();
        let mut out = Output::new(&mut buf, 64);
        decision::complement_probability(p.as_bytes(), &mut out).unwrap();
        out.finish().unwrap();
        assert_eq!(String::from_utf8(buf).unwrap(), expected, "1 - {p}");
    }
}

#[test]
fn billing_uses_exact_upstream_dialect_classes_regardless_of_ingress() {
    // Jev ingress -> Gemini backend bills Gemini's input_tokens only (no decision, no request fee).
    let mut reading = FarEndReading::for_dialect(dialect::DIALECT_GEMINI);
    reading.piece(br#"{"answers":{"q000":{"type":"noul","noul":0.9,"confidence":0.9}},"usage":{"total_input_tokens":152,"total_output_tokens":0,"total_tokens":152}}"#);
    let counts = reading.counts(Some(200)).unwrap();
    assert_eq!(counts[0], None);
    assert_eq!(counts[1].unwrap().amount, 152);
    assert_eq!(counts[2].unwrap().amount, 0);
    assert_eq!(counts[3], None);

    // OpenAI ingress -> NanoJev backend bills NanoJev's decision + request fee (no tokens).
    let mut reading = FarEndReading::for_dialect(dialect::DIALECT_NANOJEV);
    reading.piece(
        br#"{"execution":{"states":1,"questions":1},"states":[{"id":"s000","answers":{}}]}"#,
    );
    let counts = reading.counts(Some(200)).unwrap();
    assert_eq!(counts[0].unwrap().amount, 1);
    assert_eq!(counts[0].unwrap().source, Source::Reported);
    assert_eq!(counts[1], None);
    assert_eq!(counts[2], None);
    assert_eq!(counts[3].unwrap().amount, 1);

    // OpenAI ingress -> Jev backend bills Jev's tokens + request fee (no unread gap).
    let mut reading = FarEndReading::for_dialect(dialect::DIALECT_JEV);
    reading.piece(
        br#"{"model":"jev-latest","answers":{},"usage":{"input_tokens":120,"output_tokens":12}}"#,
    );
    let counts = reading.counts(Some(200)).unwrap();
    assert_eq!(counts[0], None);
    assert_eq!(counts[1].unwrap().amount, 120);
    assert_eq!(counts[2].unwrap().amount, 12);
    assert_eq!(counts[3].unwrap().amount, 1);
}

#[test]
fn write_request_with_skips_redundant_document_validation_and_latches_for_failover() {
    use crate::counts::{get, VALIDITY_WALKS};
    use crate::dialect::write_request_with;

    let mut out = Vec::new();
    let mut already_validated = true;
    let walks_before = get(&VALIDITY_WALKS);
    let res = write_request_with(
        (DIALECT_GEMINI, DIALECT_GEMINI),
        OPENAI_PREDICATE,
        false,
        &mut already_validated,
        "gemini-decision-1",
        &mut out,
    )
    .expect("gemini cross-translation");
    assert!(res.is_ok());
    assert_eq!(
        get(&VALIDITY_WALKS) - walks_before,
        0,
        "already-validated bounded request must not re-run decision::document"
    );

    let mut validated = false;
    let walks_before = get(&VALIDITY_WALKS);
    out.clear();
    write_request_with(
        (DIALECT_JEV, DIALECT_NANOJEV),
        JEV_PREDICATE,
        false,
        &mut validated,
        "m-nanojev",
        &mut out,
    )
    .expect("jev -> nanojev")
    .unwrap();
    assert!(validated);
    assert_eq!(get(&VALIDITY_WALKS) - walks_before, 1);

    // Failover to a second foreign backend reuses the latched validation.
    out.clear();
    write_request_with(
        (DIALECT_JEV, DIALECT_OPENAI),
        JEV_PREDICATE,
        false,
        &mut validated,
        "m-openai",
        &mut out,
    )
    .expect("jev -> openai")
    .unwrap();
    assert_eq!(
        get(&VALIDITY_WALKS) - walks_before,
        1,
        "failover cross-translation must reuse latched document validation"
    );
}

#[test]
fn choice_response_translation_handles_inline_and_spilled_option_counts() {
    for count in [16usize, 20] {
        let criteria: Vec<String> = (0..count)
            .map(|i| format!(r#""c{i:02}":"option {i}""#))
            .collect();
        let req = format!(
            r#"{{"model":"m","state":"s","questions":{{"pick":{{"type":"choice","instructions":"i","criteria":{{{}}}}}}}}}"#,
            criteria.join(",")
        );
        // Use an escaped spelling for c00 and reverse the remaining probabilities to exercise lookup.
        let mut probs = Vec::with_capacity(count);
        for i in (0..count).rev() {
            let value = if i == 0 {
                r#"\u006300"#.to_string()
            } else {
                format!("c{i:02}")
            };
            let p = if i == 0 { "1" } else { "0" };
            probs.push(format!(r#"{{"value":"{value}","probability":{p}}}"#));
        }
        let reply = format!(
            r#"{{"model":"m-openai","answers":[{{"name":"pick","type":"choice","choice":"\u006300","confidence":1,"probabilities":[{}]}}],"usage":{{"input_tokens":5,"output_tokens":1,"total_tokens":6}}}}"#,
            probs.join(",")
        );
        let translated = translate_resp(
            DIALECT_JEV,
            DIALECT_OPENAI,
            req.as_bytes(),
            reply.as_bytes(),
            "m-openai",
        )
        .unwrap_or_else(|e| panic!("count={count} failed: {e}"));
        let v = parse_json(&translated);
        assert_eq!(v["answers"]["pick"]["choice"].as_str(), Some("c00"));
    }
}

const THREE_WAY: &[u8] = br#"{"model":"m-target","input":"x","questions":[{"type":"choice","instructions":"Pick","choices":[{"value":"a"},{"value":"b"},{"value":"c"}]},{"type":"score","instructions":"Rate","levels":[{"label":"low"},{"label":"mid"},{"label":"high"}]}]}"#;

/// TypeSafe says its probabilities "sum to approximately 1": three equal options display-rounded
/// to 0.33 are an answer, not a fault. A distribution that lost real mass still is one.
#[test]
fn a_display_rounded_jev_distribution_is_translated() {
    let reply = |p: &str, score: &str| {
        format!(
            r#"{{"model":"jev-latest","answers":{{"q000":{{"type":"choice","choice":"c000","confidence":{p},"probabilities":{{"c000":{p},"c001":{p},"c002":{p}}}}},"q001":{{"type":"score","score":{score},"confidence":{p},"legend":{{"0":"low","1":"mid","2":"high"}},"probabilities":{{"0":{p},"1":{p},"2":{p}}}}}}},"usage":{{"input_tokens":1,"output_tokens":1}}}}"#
        )
    };
    let down = |reply: &str| {
        translate_resp(
            DIALECT_GEMINI,
            DIALECT_JEV,
            THREE_WAY,
            reply.as_bytes(),
            "jev-latest",
        )
    };
    let d = parse_json(&down(&reply("0.33", "1.0")).unwrap());
    assert_eq!(d["answers"][0]["choice"].as_str(), Some("a"));
    assert_eq!(
        d["answers"][1]["probabilities"][2]["probability"].as_f64(),
        Some(0.33)
    );
    assert_eq!(
        down(&reply("0.3", "0.9")),
        Err("unnormalized provider probabilities")
    );
}

/// Gemini's own output count reaches the caller whose schema requires the member; the caller
/// whose schema lets it be absent is not told a count Gemini's billing rule contradicts.
#[test]
fn a_nonzero_gemini_output_count_is_never_reported_as_zero() {
    let reply = br#"{"answers":{"q000":{"type":"noul","noul":0.95,"confidence":0.95}},"usage":{"total_input_tokens":90,"total_output_tokens":7,"total_tokens":97}}"#;
    let to = |ingress: u32, request: &[u8]| {
        parse_json(
            &translate_resp(ingress, DIALECT_GEMINI, request, reply, "gemini-decision-1").unwrap(),
        )
    };
    let jev = to(DIALECT_JEV, JEV_PREDICATE);
    assert_eq!(jev["usage"]["input_tokens"].as_u64(), Some(90));
    assert_eq!(jev["usage"]["output_tokens"].as_u64(), Some(7));
    let openai = to(DIALECT_GEMINI, OPENAI_PREDICATE);
    assert_eq!(openai["usage"]["input_tokens"].as_u64(), Some(90));
    assert!(openai["usage"].get("output_tokens").is_none());
    assert!(openai["usage"].get("total_tokens").is_none());
}

/// OpenAI's `instructions` and `label` have no minimum length. A target that carries an empty one
/// gets it; a target that cannot says the field is empty, not that it is no string.
#[test]
fn an_empty_openai_string_is_carried_or_refused_as_empty() {
    let label = br#"{"model":"m","input":"x","questions":[{"type":"score","instructions":"Rate","levels":[{"label":"","description":"cosmetic"},{"label":"high"}]}]}"#;
    for (target, model) in [
        (DIALECT_JEV, "jev-latest"),
        (DIALECT_NANOJEV, "m-nanojev"),
        (DIALECT_GEMINI, "gemini-decision-1"),
    ] {
        let up = translate_req(DIALECT_GEMINI, target, label, model)
            .unwrap_or_else(|why| panic!("{model}: {why}"));
        let text = String::from_utf8(up).unwrap();
        let level = r#""{\"label\":\"\",\"description\":\"cosmetic\"}""#;
        assert!(text.contains(level), "{model}: {text}");
    }
    let instructions =
        br#"{"model":"m","input":"x","questions":[{"type":"predicate","instructions":""}]}"#;
    let up = translate_req(DIALECT_GEMINI, DIALECT_JEV, instructions, "jev-latest").unwrap();
    let v = parse_json(&up);
    assert_eq!(v["questions"]["q000"]["instructions"].as_str(), Some(""));
    assert_eq!(
        translate_req(
            DIALECT_GEMINI,
            DIALECT_GEMINI,
            instructions,
            "gemini-decision-1"
        ),
        Err("decision field must not be empty")
    );
    let name = br#"{"model":"","input":"x","questions":[{"type":"predicate","instructions":"i"}]}"#;
    assert_eq!(
        translate_req(DIALECT_GEMINI, DIALECT_JEV, name, "jev-latest"),
        Err("decision field must not be empty")
    );
}

/// A provider value that is no string never stands for a string option, whatever its middle
/// bytes spell.
#[test]
fn an_unquoted_probability_value_names_no_string_option() {
    let request = br#"{"model":"m","state":"s","questions":{"pick":{"type":"choice","instructions":"i","criteria":{"2":"two","ul":"ul"}}}}"#;
    let reply = |two: &str, ul: &str| {
        format!(
            r#"{{"model":"gpt","answers":[{{"name":"pick","type":"choice","choice":"2","confidence":0.8,"probabilities":[{{"value":{two},"probability":0.8}},{{"value":{ul},"probability":0.2}}]}}]}}"#
        )
    };
    let read = |reply: String| {
        translate_resp(
            DIALECT_JEV,
            DIALECT_OPENAI,
            request,
            reply.as_bytes(),
            "gpt",
        )
    };
    assert!(read(reply(r#""2""#, r#""ul""#)).is_ok());
    for (two, ul) in [("123", r#""ul""#), (r#""2""#, "null")] {
        assert_eq!(read(reply(two, ul)), Err("unknown provider choice"));
    }
}

#[test]
fn valid_openai_defaults_nulls_and_text_instruction_arrays_translate_cleanly() {
    let body = br#"{"model":"m","prompt_cache_key":null,"prompt_cache_options":null,"safety_identifier":null,"input":[{"type":"message","role":"user","content":[{"type":"input_text","text":"hello","prompt_cache_breakpoint":null},{"type":"input_image","image_url":"data:image/png;base64,AA==","detail":"auto","prompt_cache_breakpoint":null}]}],"questions":[{"type":"predicate","instructions":[{"type":"input_text","text":"First line"},{"type":"input_text","text":"Second line"}]}]}"#;
    let up = translate_req(DIALECT_GEMINI, DIALECT_GEMINI, body, "gemini-decision-1").unwrap();
    let v = parse_json(&up);
    assert_eq!(
        v["questions"]["q000"]["instructions"].as_str(),
        Some("First line\nSecond line")
    );

    let text_only = br#"{"model":"m","prompt_cache_key":null,"input":[{"type":"message","role":"user","content":[{"type":"input_text","text":"hello","prompt_cache_breakpoint":null}]}],"questions":[{"type":"predicate","instructions":[{"type":"input_text","text":"Check"}]}]}"#;
    for (target, model) in [(DIALECT_JEV, "jev-latest"), (DIALECT_NANOJEV, "m-nanojev")] {
        let up = translate_req(DIALECT_GEMINI, target, text_only, model).unwrap();
        let v = parse_json(&up);
        let inst = if target == DIALECT_JEV {
            v["questions"]["q000"]["instructions"].as_str()
        } else {
            v["states"][0]["questions"]["q000"]["instructions"].as_str()
        };
        assert_eq!(inst, Some("Check"), "{model}");
    }

    // Non-null cache controls, non-auto detail, and non-text instruction parts still fail closed.
    for rejected in [
        br#"{"model":"m","prompt_cache_key":"k","input":"x","questions":[{"type":"predicate","instructions":"i"}]}"#.as_slice(),
        br#"{"model":"m","input":[{"role":"user","content":[{"type":"input_text","text":"x","prompt_cache_breakpoint":{"mode":"explicit"}}]}],"questions":[{"type":"predicate","instructions":"i"}]}"#,
        br#"{"model":"m","input":[{"role":"user","content":[{"type":"input_image","image_url":"data:image/png;base64,AA==","detail":"high"}]}],"questions":[{"type":"predicate","instructions":"i"}]}"#,
        br#"{"model":"m","input":"x","questions":[{"type":"predicate","instructions":[{"type":"input_image","image_url":"data:image/png;base64,AA=="}]}]}"#,
    ] {
        assert!(
            translate_req(DIALECT_GEMINI, DIALECT_GEMINI, rejected, "gemini-decision-1").is_err(),
            "{}",
            String::from_utf8_lossy(rejected)
        );
    }
}
