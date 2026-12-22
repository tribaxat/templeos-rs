//! One text-only plan request. No tool or workspace and no API credential path.
use crate::{Result, wire::Reply};
use alloc::string::String;

pub const MODEL: &str = "gpt-6.3-astra";

pub fn request() -> String {
    // The plan route requires an input array and omits max_output_tokens.
    alloc::format!(
        r#"{{"model":"{MODEL}","reasoning":{{"effort":"medium"}},"stream":true,"store":false,"input":[{{"role":"user","content":"Reply with exactly EVE_OK and nothing else."}}]}}"#
    )
}

pub fn completed(reply: &Reply) -> Result<()> {
    let (text, id) = crate::response::completed(reply, false)?;
    if id.is_none() && text.trim() == "EVE_OK" {
        Ok(())
    } else {
        Err("Expected reply text missing")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::{Bytes, Media};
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
