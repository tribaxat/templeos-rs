//! One text-only plan request. No tool or workspace and no API credential path.
use crate::{
    Result,
    oauth::{field, json},
    wire::{Media, Reply},
};
use alloc::string::String;
use klib::model::json::Value;

pub const MODEL: &str = "gpt-6.2-sol";

pub fn request() -> String {
    // The plan route requires an input array and omits max_output_tokens.
    alloc::format!(
        r#"{{"model":"{MODEL}","stream":true,"store":false,"input":[{{"role":"user","content":"Reply with exactly EVE_OK and nothing else."}}]}}"#
    )
}

const BAD: &str = "Incomplete test reply";

// Some plan streams carry the output items before the completion notification.
// If the service provides a text snapshot it must agree with the deltas.
fn snapshot(item: &Value, answer: &str) -> Result<bool> {
    match field(item, "type")? {
        "reasoning" => Ok(false),
        "message" if field(item, "role")? == "assistant" => {
            if item.get("status").is_some() && field(item, "status")? != "completed" {
                return Err(BAD);
            }
            let Some(Value::Arr(parts)) = item.get("content") else {
                return Err(BAD);
            };
            let [part] = parts.as_slice() else {
                return Err(BAD);
            };
            if field(part, "type")? != "output_text" || field(part, "text")? != answer {
                return Err("Assistant text mismatch");
            }
            Ok(true)
        }
        _ => Err("Unexpected non-text output"),
    }
}

/// Match the public plan client's event selection. Metadata cannot supply
/// text, trigger actions or complete a request. A late error still fails.
pub fn completed(reply: &Reply) -> Result<()> {
    if reply.status != 200 {
        return Err("Plan request refused");
    }
    // The direct plan route can omit Content-Type. In that case still
    // require a complete, internally consistent Responses event stream.
    if reply.media == Media::Other {
        return Err("Unexpected response media type");
    }
    let mut id = String::new();
    let mut answer = String::new();
    let mut done = false;
    let mut message_done = false;
    let mut text_done = false;
    let mut extra = 0usize;
    let mut pending = None;
    for line in reply.body.text()?.lines() {
        if line.starts_with(':')
            || line.starts_with("event:")
            || line.starts_with("id:")
            || line.starts_with("retry:")
        {
            continue;
        }
        if !line.is_empty() {
            let data = line.strip_prefix("data:").ok_or(BAD)?.trim();
            if pending.replace(data).is_some() {
                return Err("Merged event records");
            }
            continue;
        }
        let Some(data) = pending.take() else {
            continue;
        };
        if data == "[DONE]" && done {
            continue;
        }
        let event = json(data.as_bytes())?;
        let v = &event.0;
        let kind = field(v, "type")?;
        if v.get("error").is_some_and(|e| !matches!(e, Value::Null))
            || matches!(
                kind,
                "error" | "response.failed" | "response.incomplete" | "response.cancelled"
            )
            || kind.starts_with("response.refusal.")
            || kind.starts_with("response.function_call")
        {
            return Err("Provider stopped the test reply");
        }
        if done && kind.starts_with("response.") {
            return Err("Late response event");
        }
        if let Some(outer) = v.get("response_id")
            && !id.is_empty()
            && outer.str() != Some(&id)
        {
            return Err("Response ID mismatch");
        }
        match kind {
            "response.created" => {
                if !id.is_empty() || !answer.is_empty() {
                    return Err(BAD);
                }
                let r = v.get("response").ok_or(BAD)?;
                id.push_str(field(r, "id")?);
                if v.get("response_id").is_some() && field(v, "response_id")? != id {
                    return Err("Response ID mismatch");
                }
            }
            "response.output_text.delta" => {
                if id.is_empty() || text_done || message_done {
                    return Err(BAD);
                }
                answer.push_str(v.get("delta").and_then(Value::str).ok_or(BAD)?);
                if answer.len() > 128 {
                    return Err(BAD);
                }
            }
            "response.output_text.done" => {
                if text_done || field(v, "text")? != answer {
                    return Err("Output text mismatch");
                }
                text_done = true;
            }
            "response.output_item.done" => {
                if snapshot(v.get("item").ok_or(BAD)?, &answer)? {
                    if message_done {
                        return Err(BAD);
                    }
                    message_done = true;
                }
            }
            "response.completed" => {
                let r = v.get("response").ok_or(BAD)?;
                if id.is_empty() || field(r, "id")? != id {
                    return Err("Response ID mismatch");
                }
                if field(r, "status")? != "completed"
                    || r.get("error").is_some_and(|e| !matches!(e, Value::Null))
                {
                    return Err("Provider stopped the test reply");
                }
                if answer.trim() != "EVE_OK" {
                    return Err("Expected reply text missing");
                }
                let mut shown = false;
                if let Some(output) = r.get("output") {
                    let Value::Arr(items) = output else {
                        return Err(BAD);
                    };
                    for item in items {
                        if snapshot(item, &answer)? {
                            if shown {
                                return Err(BAD);
                            }
                            shown = true;
                        }
                    }
                }
                if !shown && !message_done {
                    return Err("Missing completed assistant message");
                }
                done = true;
            }
            "response.in_progress"
            | "response.queued"
            | "response.output_item.added"
            | "response.content_part.added"
            | "response.content_part.done" => {}
            _ => {
                extra += 1;
                if extra > 512 {
                    return Err(BAD);
                }
            }
        }
    }
    #[cfg(not(test))]
    crate::tos::debug(alloc::format!("Responses metadata events {extra}").as_bytes());
    if done && pending.is_none() {
        Ok(())
    } else {
        Err(BAD)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::Bytes;
    const STREAM: &str = concat!(
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"r\"}}\n\n",
        "data: {\"type\":\"response.output_text.delta\",\"delta\":\"EVE_OK\"}\n\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"r\",\"status\":\"completed\",",
        "\"output\":[{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"EVE_OK\"}]}]}}\n\n"
    );
    fn accept(s: &str) -> bool {
        completed(&Reply {
            status: 200,
            body: Bytes(s.as_bytes().to_vec()),
            media: Media::Events,
        })
        .is_ok()
    }
    #[test]
    fn missing_media_type_still_requires_the_whole_stream() {
        let mut reply = Reply {
            status: 200,
            body: Bytes(STREAM.as_bytes().to_vec()),
            media: Media::Missing,
        };
        assert!(completed(&reply).is_ok());
        reply.media = Media::Other;
        assert!(completed(&reply).is_err());
        reply.media = Media::Missing;
        for bad in [
            "",
            "{}",
            "<html>error</html>",
            "data: [DONE]",
            "data: {\"type\":\"response.failed\"}",
        ] {
            reply.body = Bytes(bad.as_bytes().to_vec());
            assert!(completed(&reply).is_err());
        }
    }
    #[test]
    fn metadata_cannot_complete_or_change_a_turn() {
        let with_extra = STREAM.replace(
            "data:",
            "data: {\"type\":\"rate_limits.updated\",\"text\":\"ignored\"}\n\ndata:",
        );
        assert!(accept(&with_extra));
        assert!(!accept(
            &with_extra.replace("response.completed", "rate_limits.updated")
        ));
        assert!(!accept(
            &with_extra.replace("response.output_text.delta", "rate_limits.updated")
        ));
        assert!(!accept(
            &with_extra.replace("rate_limits.updated", "response.refusal.delta")
        ));
        assert!(!accept(&with_extra.replace("rate_limits.updated", "error")));
        let before = STREAM
            .split("data: {\"type\":\"response.completed\"")
            .next()
            .unwrap();
        let item = r#"{"type":"response.output_item.done","item":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"EVE_OK"}]}}"#;
        let end = r#"{"type":"response.completed","response":{"id":"r","status":"completed","output":[]}}"#;
        let separate = format!("{before}data: {item}\n\ndata: {end}\n\n");
        assert!(accept(&separate));
        assert!(!accept(&format!("{before}data: {end}\n\n")));
        assert!(!accept(&separate.replace("\"id\":\"r\",", "")));
        assert!(!accept(separate.split_once("\n\n").unwrap().1));
        assert!(!accept(
            &separate.replace("\"delta\":", "\"response_id\":\"other\",\"delta\":")
        ));
        assert!(!accept(&separate.replace(
            "\"output\":[]",
            "\"output\":[{\"type\":\"function_call\"}]"
        )));
        assert!(!accept(&separate.replace(
            "\"role\":\"assistant\"",
            "\"role\":\"assistant\",\"status\":\"incomplete\""
        )));
        assert!(!accept(
            &separate.replace("\"text\":\"EVE_OK\"", "\"text\":\"other\"")
        ));
    }

    #[test]
    fn no_early_or_mismatched_success() {
        assert!(accept(STREAM));
        assert!(accept(&STREAM.replace('\n', "\r\n")));
        assert!(!accept(STREAM.trim_end()));
        assert!(!accept(&STREAM.replace("\n\n", "\n")));
        assert!(!accept(
            &STREAM.replace("response.completed", "response.failed")
        ));
        assert!(!accept(&STREAM.replacen("\"r\"", "\"other\"", 1)));
        assert!(!accept(&STREAM.replacen("EVE_OK", "changed", 1)));
        assert!(!accept(
            &STREAM.split("response.completed").next().unwrap()[..]
        ));
        assert!(!accept(&format!(
            "{STREAM}data: {{\"type\":\"response.incomplete\"}}\n\n"
        )));
        assert!(!accept(&STREAM.replace("output_text\"", "refusal\"")));
        let body = request();
        for forbidden in [
            "max_output_tokens",
            "tools",
            "previous_response_id",
            "system",
        ] {
            assert!(!body.contains(forbidden));
        }
    }
}
