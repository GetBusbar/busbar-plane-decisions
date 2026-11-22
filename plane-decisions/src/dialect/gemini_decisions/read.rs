//! The `gemini-decisions` answer reader: Gemini's native Decisions answer, judged against the
//! decision IR it answers, rendered as the plane's decision answer to the caller.

use crate::doc;
use crate::ir::decision::{
    self, fields, id, id_text, member, string, token, Kind, Output, Request, Result,
};

pub(crate) fn normalize(
    request: &Request<'_>,
    model: &str,
    reply: &[u8],
    bytes: &mut Vec<u8>,
) -> Result<()> {
    decision::document(reply, decision::REPLY_LIMIT)?;
    if doc::member(reply, "error").is_some_and(|value| value != b"null") {
        return Err("provider returned an error in a success response");
    }
    if let Some(modalities) =
        doc::member(reply, "usage").and_then(|usage| doc::member(usage, "input_tokens_by_modality"))
    {
        for (at, modality) in doc::Elems::new(modalities)
            .ok_or("invalid provider modality usage")?
            .enumerate()
        {
            if at == 16 {
                return Err("provider modality usage exceeds metadata bound");
            }
            fields(modality, &["modality", "tokens"])?;
            let name = member(modality, "modality")?;
            string(name, true)?;
            if name.len() > 128 || token(member(modality, "tokens")?).is_none() {
                return Err("invalid provider modality usage");
            }
        }
    }
    let answers = member(reply, "answers")?;
    if doc::distinct_keys(answers) != Some(request.question_count()) {
        return Err("provider answer count mismatch");
    }
    let mut out = Output::new(bytes, decision::REPLY_LIMIT);
    out.raw(b"{\"model\":");
    out.string(model);
    out.raw(b",\"answers\":[");
    for (at, question) in request.questions().enumerate() {
        let question = question?;
        if at != 0 {
            out.raw(b",");
        }
        let answer = member(answers, id_text(&id(b'q', at)))?;
        out.raw(b"{");
        if let Some(name) = question.name {
            out.raw(b"\"name\":");
            out.raw(name);
            out.raw(b",");
        }
        match &question.kind {
            Kind::Predicate => {
                if !doc::names(doc::member(answer, "type"), "noul") {
                    return Err("provider answer type mismatch");
                }
                let value = member(answer, "noul")?;
                if !(0.01..=0.99).contains(&probability(value)?) {
                    return Err("invalid noul probability");
                }
                probability(member(answer, "confidence")?)?;
                out.raw(b"\"type\":\"predicate\",\"probability\":");
                out.raw(value);
            }
            Kind::Choice(options) | Kind::Score(options) => {
                let score = matches!(&question.kind, Kind::Score(_));
                let expected = if score { "score" } else { "choice" };
                if !doc::names(doc::member(answer, "type"), expected) {
                    return Err("provider answer type mismatch");
                }
                let confidence = member(answer, "confidence")?;
                probability(confidence)?;
                let probabilities = member(answer, "probabilities")?;
                if doc::distinct_keys(probabilities) != Some(options.len()) {
                    return Err("provider option count mismatch");
                }
                out.raw(b"\"type\":");
                out.string(expected);
                if score {
                    let value = member(answer, "score")?;
                    let number = sonic_rs::from_slice::<f64>(value).map_err(|_| "invalid score")?;
                    if !number.is_finite() || !(0.0..=(options.len() - 1) as f64).contains(&number)
                    {
                        return Err("score outside rubric");
                    }
                    let legend = member(answer, "legend")?;
                    if doc::distinct_keys(legend) != Some(options.len()) {
                        return Err("provider legend mismatch");
                    }
                    for index in 0..options.len() {
                        let digits = [b'0' + index as u8];
                        string(
                            member(legend, core::str::from_utf8(&digits).unwrap_or(""))?,
                            true,
                        )?;
                    }
                    out.raw(b",\"score\":");
                    out.raw(value);
                } else {
                    let chosen = member(answer, "choice")?;
                    let mut picked = None;
                    for (index, option) in options.iter().enumerate() {
                        if doc::names(Some(chosen), id_text(&id(b'c', index))) {
                            picked = Some(option?.value);
                            break;
                        }
                    }
                    out.raw(b",\"choice\":");
                    out.raw(picked.ok_or("unknown provider choice")?);
                }
                out.raw(b",\"confidence\":");
                out.raw(confidence);
                out.raw(b",\"probabilities\":[");
                for (index, option) in options.iter().enumerate() {
                    let option = option?;
                    if index != 0 {
                        out.raw(b",");
                    }
                    let digits = [b'0' + index as u8];
                    let choice_id = id(b'c', index);
                    let key = if score {
                        core::str::from_utf8(&digits).unwrap_or("")
                    } else {
                        id_text(&choice_id)
                    };
                    let value = member(probabilities, key)?;
                    probability(value)?;
                    out.raw(b"{\"value\":");
                    if score {
                        out.raw(&digits);
                        out.raw(b",\"label\":");
                    }
                    out.raw(option.value);
                    out.raw(b",\"probability\":");
                    out.raw(value);
                    out.raw(b"}");
                }
                out.raw(b"]");
            }
        }
        out.raw(b"}");
    }
    out.raw(b"]");
    if let Some(usage) = doc::member(reply, "usage") {
        let input = doc::member(usage, "total_input_tokens").and_then(token);
        let output = doc::member(usage, "total_output_tokens").and_then(token);
        out.raw(b",\"usage\":{");
        let mut first = true;
        for (native, public) in [
            ("total_input_tokens", "input_tokens"),
            ("total_output_tokens", "output_tokens"),
            ("total_tokens", "total_tokens"),
        ] {
            if let Some(value) = doc::member(usage, native).filter(|value| token(value).is_some()) {
                if public == "output_tokens" && token(value) != Some(0) {
                    continue;
                }
                if public == "total_tokens" && (output != Some(0) || token(value) != input) {
                    continue;
                }
                if !first {
                    out.raw(b",");
                }
                first = false;
                out.string(public);
                out.raw(b":");
                out.raw(value);
            }
        }
        out.raw(b"}");
    }
    out.raw(b"}");
    out.finish()
}

fn probability(raw: &[u8]) -> Result<f64> {
    sonic_rs::from_slice::<f64>(raw)
        .ok()
        .filter(|value| value.is_finite() && (0.0..=1.0).contains(value))
        .ok_or("invalid provider probability")
}
