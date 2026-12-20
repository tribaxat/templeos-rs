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

/// No model text is logged. Require a completed assistant snapshot matching
/// the deltas. Even a correct prefix followed by a failure is a failure.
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
    for line in reply.body.text()?.lines() {
        if line.is_empty() || line.starts_with(':') || line.starts_with("event:") {
            continue;
        }
        let data = line.strip_prefix("data:").ok_or(BAD)?.trim();
        if data == "[DONE]" && done {
            continue;
        }
        if done {
            return Err(BAD);
        }
        let event = json(data.as_bytes())?;
        let v = &event.0;
        match field(v, "type")? {
            "response.created" if id.is_empty() => {
                let r = v.get("response").ok_or(BAD)?;
                id.push_str(field(r, "id")?);
            }
            "response.output_text.delta" if !id.is_empty() => {
                answer.push_str(v.get("delta").and_then(Value::str).ok_or(BAD)?);
                if answer.len() > 128 {
                    return Err(BAD);
                }
            }
            "response.completed" if !id.is_empty() => {
                let r = v.get("response").ok_or(BAD)?;
                if field(r, "id")? != id
                    || field(r, "status")? != "completed"
                    || answer.trim() != "EVE_OK"
                {
                    return Err(BAD);
                }
                let Some(Value::Arr(out)) = r.get("output") else {
                    return Err(BAD);
                };
                for item in out {
                    match field(item, "type")? {
                        "reasoning" => continue,
                        "message" if !done && field(item, "role")? == "assistant" => {
                            let Some(Value::Arr(parts)) = item.get("content") else {
                                return Err(BAD);
                            };
                            let [part] = parts.as_slice() else {
                                return Err(BAD);
                            };
                            if field(part, "type")? != "output_text"
                                || field(part, "text")? != answer
                            {
                                return Err(BAD);
                            }
                            done = true;
                        }
                        _ => return Err(BAD),
                    }
                }
                if !done {
                    return Err(BAD);
                }
            }
            "response.in_progress"
            | "response.queued"
            | "response.output_item.added"
            | "response.output_item.done"
            | "response.content_part.added"
            | "response.content_part.done"
            | "response.output_text.done" => {}
            "error" | "response.failed" | "response.incomplete" => {
                return Err("Provider stopped the test reply");
            }
            _ => return Err("Unexpected streaming event"),
        }
    }
    if done { Ok(()) } else { Err(BAD) }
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
    fn no_early_or_mismatched_success() {
        assert!(accept(STREAM));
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
