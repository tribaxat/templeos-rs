//! Text and one namespaced workspace call on the direct ChatGPT plan route.
use super::{
    Result,
    oauth::{field, json, number},
    wire::{Media, Reply},
};
use crate::{
    agent::{self, Msg, Work},
    model::{json::Value, quote},
};
use alloc::{format, string::String};

const BAD: &str = "Incomplete ChatGPT response";
const TOOL: &str = "Invalid ChatGPT workspace call";
pub const EXHAUSTED: &str = "ChatGPT limit reached. See chatgpt.com/settings/usage";

// Keep native function provenance and retained results when a user resumes a
// task. A line of text cannot create a function call in a future request.
pub fn request(model: &str, effort: Option<&str>, work: &Work, system: &str) -> Result<String> {
    let mut out = String::from("{\"model\":");
    quote(&mut out, model);
    if let Some(effort) = effort {
        out.push_str(",\"reasoning\":{\"effort\":");
        quote(&mut out, effort);
        out.push('}');
    }
    out.push_str(r#","store":false,"stream":true,"parallel_tool_calls":false,"tools":[{"type":"namespace","name":"eve","description":"The current Eve project","tools":[{"type":"function","name":"workspace","description":"Run a single Eve tool. Set command to its name and arguments, including patch body lines. Omit @tool and @end.","strict":true,"parameters":{"type":"object","properties":{"command":{"type":"string"}},"required":["command"],"additionalProperties":false}}]}],"instructions":"#);
    let (_, tools) = system.split_once("Tools: ").ok_or(TOOL)?;
    quote(
        &mut out,
        &format!(
            "You are the agent of a TempleOS modern-profile workspace. Begin with a short plan. Use only the eve.workspace function for tools. Never put @tool or @end in prose. Tools: {tools}"
        ),
    );
    out.push_str(",\"input\":[");
    let mut native: Option<&str> = None;
    for (i, msg) in work.msgs.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        if native.is_some() && !matches!(msg, Msg::Result(_)) {
            return Err(TOOL);
        }
        match msg {
            Msg::User(text) => message(&mut out, "user", text),
            Msg::Assistant(text) => message(&mut out, "assistant", text),
            Msg::Responses { id, text } => {
                let (prose, command) = agent::responses_parts(text).ok_or(TOOL)?;
                if !prose.is_empty() {
                    message(&mut out, "assistant", prose);
                    out.push(',');
                }
                out.push_str(
                    r#"{"type":"function_call","namespace":"eve","name":"workspace","call_id":"#,
                );
                quote(&mut out, id);
                let mut args = String::from("{\"command\":");
                quote(&mut args, command);
                args.push('}');
                out.push_str(",\"arguments\":");
                quote(&mut out, &args);
                out.push('}');
                native = Some(id);
            }
            Msg::Result(n) => {
                let result = work.record(*n).ok_or(TOOL)?.render();
                if let Some(id) = native.take() {
                    out.push_str(r#"{"type":"function_call_output","call_id":"#);
                    quote(&mut out, id);
                    out.push_str(",\"output\":");
                    quote(&mut out, &result);
                    out.push('}');
                } else {
                    message(&mut out, "user", &result);
                }
            }
        }
    }
    if work.msgs.is_empty() || native.is_some() {
        return Err(TOOL);
    }
    out.push_str("]}");
    Ok(out)
}

fn message(out: &mut String, role: &str, text: &str) {
    out.push_str("{\"role\":");
    quote(out, role);
    out.push_str(",\"content\":");
    quote(out, text);
    out.push('}');
}

fn identifier(v: &Value, key: &str) -> Result<String> {
    let id = field(v, key)?;
    if id.len() > 256
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
    {
        return Err(TOOL);
    }
    Ok(id.into())
}

#[derive(PartialEq)]
enum Phase {
    Arguments,
    Ready,
    Complete,
}

struct Function {
    item: String,
    id: String,
    index: u64,
    args: String,
    phase: Phase,
}

impl Function {
    fn start(v: &Value, item: &Value) -> Result<Self> {
        let call = Self {
            item: identifier(item, "id")?,
            id: identifier(item, "call_id")?,
            index: number(v, "output_index")?,
            args: String::new(),
            phase: Phase::Arguments,
        };
        call.matches(item, "in_progress")?;
        Ok(call)
    }

    fn matches(&self, item: &Value, status: &str) -> Result<()> {
        if field(item, "type")? != "function_call"
            || field(item, "name")? != "workspace"
            || field(item, "namespace")? != "eve"
            || field(item, "id")? != self.item
            || field(item, "call_id")? != self.id
            || item.get("arguments").and_then(Value::str) != Some(&self.args)
            || item.get("status").is_some_and(|s| s.str() != Some(status))
        {
            return Err(TOOL);
        }
        Ok(())
    }

    fn argument(&mut self, v: &Value, finish: bool) -> Result<()> {
        if self.phase != Phase::Arguments
            || field(v, "item_id")? != self.item
            || number(v, "output_index")? != self.index
        {
            return Err(TOOL);
        }
        if finish {
            if field(v, "arguments")? != self.args
                || v.get("name").is_some_and(|n| n.str() != Some("workspace"))
                || v.get("namespace").is_some_and(|n| n.str() != Some("eve"))
            {
                return Err(TOOL);
            }
            self.phase = Phase::Ready;
        } else {
            let delta = v.get("delta").and_then(Value::str).ok_or(TOOL)?;
            if delta.len() > agent::REPLY_MAX - self.args.len() {
                return Err(TOOL);
            }
            self.args.push_str(delta);
        }
        Ok(())
    }

    fn finish(&mut self, v: &Value, item: &Value) -> Result<()> {
        if self.phase != Phase::Ready || number(v, "output_index")? != self.index {
            return Err(TOOL);
        }
        self.matches(item, "completed")?;
        self.phase = Phase::Complete;
        Ok(())
    }

    fn append(self, answer: &mut String) -> Result<String> {
        if self.phase != Phase::Complete {
            return Err(TOOL);
        }
        let args = json(self.args.as_bytes())?;
        let command = field(&args.0, "command")?;
        if !matches!(&args.0,Value::Obj(pairs) if pairs.len()==1)
            || command.split('\n').any(|l| matches!(l, "@end" | "@end\r"))
        {
            return Err(TOOL);
        }
        answer.push_str("\n@tool ");
        answer.push_str(command);
        answer.push_str("\n@end");
        if answer.len() > agent::REPLY_MAX
            || !matches!(agent::parse_reply(answer),Ok(r) if r.call.is_some() && r.done.is_none())
        {
            return Err(TOOL);
        }
        Ok(self.id)
    }
}

// Some plan streams carry the output items before the completion notification.
// If the service provides a text snapshot it must agree with the deltas.
fn snapshot(item: &Value, answer: &str) -> Result<bool> {
    match field(item, "type")? {
        "reasoning" => {
            if item
                .get("status")
                .is_some_and(|s| s.str() != Some("completed"))
            {
                return Err(BAD);
            }
            Ok(false)
        }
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

/// Whether a failed event names a used-up plan. The code is only classified.
fn exhausted(v: &Value) -> bool {
    [Some(v), v.get("response")]
        .into_iter()
        .flatten()
        .filter_map(|v| v.get("error").and_then(|e| e.get("code")).or(v.get("code")))
        .filter_map(Value::str)
        .any(|code| {
            ["usage_limit_exceeded", "usage_limit_reached", "insufficient_quota"]
                .iter()
                .any(|limit| code.ends_with(limit))
        })
}

/// Match the public plan client's event selection. Metadata cannot supply
/// text, trigger actions or complete a request. A late error still fails.
pub fn completed(reply: &Reply, tools: bool) -> Result<(String, Option<String>)> {
    #[cfg(ad24_build_fixture)]
    for raw in [
        b"\xff".as_slice(),
        b"data: {\n\n",
        b"data: {\"type\":1,\"type\":2}\n\n",
    ] {
        let malformed = Reply {
            status: 200,
            body: super::wire::Bytes(raw.to_vec()),
            media: Media::Events,
        };
        if validated(&malformed, tools) != Err(BAD) {
            return Err("fixture failed");
        }
    }
    validated(reply, tools)
}

fn validated(reply: &Reply, tools: bool) -> Result<(String, Option<String>)> {
    let result = parse_response(reply, tools);
    // A work session must not retry against an exhausted plan.
    #[cfg(ad24_plan_build)]
    let result = result.map_err(|e| {
        if cfg!(ad24_plan_session) && e == EXHAUSTED { e } else { BAD }
    });
    result
}

fn parse_response(reply: &Reply, tools: bool) -> Result<(String, Option<String>)> {
    if reply.status != 200 {
        return Err(match reply.status {
            401 => "ChatGPT session expired. Sign in again.",
            403 => "ChatGPT plan permission or model unavailable",
            429 => EXHAUSTED,
            503 => "ChatGPT plan temporarily unavailable",
            _ => "ChatGPT refused the request",
        });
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
    let mut call: Option<Function> = None;
    // Bind every announced item to its slot through the done event. The
    // plan route may return a terminal response without repeating the items.
    let mut opened: Option<(String, String)> = None;
    let mut closed: alloc::vec::Vec<(String, String)> = alloc::vec::Vec::new();
    let mut extra = 0usize;
    let mut pending = None;
    let mut last_sequence = None;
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
        if v.get("sequence_number").is_some() {
            let sequence = number(v, "sequence_number")?;
            if last_sequence.is_some_and(|previous| sequence <= previous) {
                return Err("Out-of-order ChatGPT event");
            }
            last_sequence = Some(sequence);
        }
        let kind = field(v, "type")?;
        if v.get("error").is_some_and(|e| !matches!(e, Value::Null))
            || matches!(
                kind,
                "error" | "response.failed" | "response.incomplete" | "response.cancelled"
            )
            || kind.starts_with("response.refusal.")
            || !tools && kind.starts_with("response.function_call")
        {
            if cfg!(ad24_plan_session) && exhausted(v) {
                return Err(EXHAUSTED);
            }
            return Err("ChatGPT stopped the reply");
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
        if kind.starts_with("response.output_text.") || kind.starts_with("response.content_part.") {
            if let Some((name, tag)) = &opened {
                if name != "message"
                    || field(v, "item_id")? != tag
                    || number(v, "output_index")? != closed.len() as u64
                    || v.get("content_index")
                        .is_some_and(|_| number(v, "content_index") != Ok(0))
                {
                    return Err(BAD);
                }
            } else if tools {
                return Err("Text outside an announced message");
            }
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
                if id.is_empty() || text_done || message_done || call.is_some() {
                    return Err(BAD);
                }
                answer.push_str(v.get("delta").and_then(Value::str).ok_or(BAD)?);
                if answer.len() > agent::REPLY_MAX {
                    return Err(BAD);
                }
            }
            "response.output_text.done" => {
                if text_done || field(v, "text")? != answer {
                    return Err("Output text mismatch");
                }
                text_done = true;
            }
            "response.output_item.added" => {
                let item = v.get("item").ok_or(BAD)?;
                let tag = identifier(item, "id")?;
                if id.is_empty()
                    || opened.is_some()
                    || closed.len() >= 64
                    || number(v, "output_index")? != closed.len() as u64
                    || closed.iter().any(|(_, previous)| *previous == tag)
                {
                    return Err(BAD);
                }
                opened = Some((field(item, "type")?.into(), tag));
                match field(item, "type")? {
                    "reasoning" | "message" if call.is_none() => {}
                    "function_call" if tools && call.is_none() && !id.is_empty() => {
                        call = Some(Function::start(v, item)?);
                    }
                    _ => return Err(TOOL),
                }
            }
            "response.function_call_arguments.delta" | "response.function_call_arguments.done" => {
                call.as_mut()
                    .ok_or(TOOL)?
                    .argument(v, kind.ends_with(".done"))?;
            }
            "response.output_item.done" => {
                let item = v.get("item").ok_or(BAD)?;
                if let Some((name, tag)) = opened.take() {
                    if number(v, "output_index")? != closed.len() as u64
                        || field(item, "type")? != name
                        || field(item, "id")? != tag
                    {
                        return Err(BAD);
                    }
                    closed.push((name, tag));
                } else if tools {
                    return Err(BAD);
                }
                if field(item, "type")? == "function_call" {
                    call.as_mut().ok_or(TOOL)?.finish(v, item)?;
                } else if snapshot(item, &answer)? {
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
                if opened.is_some()
                    || field(r, "status")? != "completed"
                    || r.get("incomplete_details")
                        .is_some_and(|e| !matches!(e, Value::Null))
                    || r.get("error").is_some_and(|e| !matches!(e, Value::Null))
                {
                    return Err("ChatGPT stopped the reply");
                }
                if answer.trim().is_empty() && call.is_none() {
                    return Err(BAD);
                }
                let mut final_call = false;
                let mut shown = false;
                if let Some(output) = r.get("output") {
                    let Value::Arr(items) = output else {
                        return Err(BAD);
                    };
                    if !items.is_empty() && !closed.is_empty() && items.len() != closed.len() {
                        return Err(BAD);
                    }
                    for (index, item) in items.iter().enumerate() {
                        if let Some((name, tag)) = closed.get(index)
                            && (field(item, "type")? != name || field(item, "id")? != tag)
                        {
                            return Err(BAD);
                        }
                        if field(item, "type")? == "function_call" {
                            let f = call.as_ref().ok_or(TOOL)?;
                            if final_call || f.index != index as u64 {
                                return Err(TOOL);
                            }
                            f.matches(item, "completed")?;
                            final_call = true;
                        } else if snapshot(item, &answer)? {
                            if shown {
                                return Err(BAD);
                            }
                            shown = true;
                        }
                    }
                    if !items.is_empty() && call.is_some() && !final_call {
                        return Err(TOOL);
                    }
                }
                if !answer.is_empty() && !shown && !message_done {
                    return Err("Missing completed assistant message");
                }
                done = true;
            }
            "response.in_progress"
            | "response.queued"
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
    if !done || pending.is_some() || answer.lines().any(|l| l.trim_start().starts_with("@tool ")) {
        return Err(BAD);
    }
    let id = call.map(|f| f.append(&mut answer)).transpose()?;
    Ok((answer, id))
}

#[cfg(test)]
mod tests {
    use super::super::wire::Bytes;
    use super::*;
    use crate::agent::{Record, Status, Tool};

    fn stream() -> String {
        let item = r#"{"type":"function_call","namespace":"eve","name":"workspace","call_id":"call_A","id":"item_A","status":"completed","arguments":"{\"command\":\"list\"}"}"#;
        let added = item
            .replace("completed", "in_progress")
            .replace(r#"{\"command\":\"list\"}"#, "");
        [
            r#"{"type":"response.created","response":{"id":"r"}}"#.into(),
            format!(r#"{{"type":"response.output_item.added","output_index":0,"item":{added}}}"#),
            r#"{"type":"response.function_call_arguments.delta","output_index":0,"item_id":"item_A","delta":"{\"command\":"}"#.into(),
            r#"{"type":"response.function_call_arguments.delta","output_index":0,"item_id":"item_A","delta":"\"list\"}"}"#.into(),
            r#"{"type":"response.function_call_arguments.done","output_index":0,"item_id":"item_A","arguments":"{\"command\":\"list\"}"}"#.into(),
            format!(r#"{{"type":"response.output_item.done","output_index":0,"item":{item}}}"#),
            format!(r#"{{"type":"response.completed","response":{{"id":"r","status":"completed","output":[{item}]}}}}"#),
        ].iter().map(|x|format!("data: {x}\n\n")).collect()
    }

    fn parse(s: &str, tools: bool) -> Result<(String, Option<String>)> {
        completed(
            &Reply {
                status: 200,
                media: Media::Missing,
                body: Bytes(s.as_bytes().to_vec()),
            },
            tools,
        )
    }

    #[test]
    fn supplied_event_sequences_must_increase() {
        let good: String = stream()
            .split_terminator("\n\n")
            .enumerate()
            .map(|(index, record)| {
                format!(
                    "data: {{\"sequence_number\":{},{rest}\n\n",
                    index * 2,
                    rest = record.strip_prefix("data: {").unwrap()
                )
            })
            .collect();
        assert!(parse(&good, true).is_ok());
        assert!(parse(&good.replace("\"sequence_number\":4,", ""), true).is_ok());
        for invalid in ["2", "1", "-1", "\"4\""] {
            let bad = good.replace(
                "\"sequence_number\":4,",
                &format!("\"sequence_number\":{invalid},"),
            );
            assert!(parse(&bad, true).is_err());
        }
    }

    #[test]
    fn only_named_plan_limits_are_exhausted() {
        for (event, expected) in [
            (r#"{"type":"response.failed","response":{"error":{"code":"subscription_sharing_usage_limit_exceeded"}}}"#, true),
            (r#"{"type":"error","code":"insufficient_quota"}"#, true),
            (r#"{"type":"error","error":{"code":"usage_limit_reached"}}"#, true),
            (r#"{"type":"error","error":{"code":"server_error","message":"usage_limit_exceeded"}}"#, false),
            (r#"{"type":"response.failed","response":{"error":null}}"#, false),
            (r#"{"type":"error","code":7}"#, false),
        ] {
            assert_eq!(exhausted(&json(event.as_bytes()).unwrap().0), expected, "{event}");
        }
    }

    #[test]
    fn explicitly_unfinished_reasoning_cannot_close_an_output_slot() {
        let call = stream().replace("\"output_index\":0", "\"output_index\":1");
        let (created, rest) = call.split_once("\n\n").unwrap();
        let item = r#"{"type":"reasoning","id":"reasoning_A","status":"completed"}"#;
        let added = item.replace("completed", "in_progress");
        let finished = format!(
            "data: {{\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{item}}}\n\n"
        );
        let added = format!(
            "data: {{\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{added}}}\n\n"
        );
        let terminal = format!("\"output\":[{item},");
        let good =
            format!("{created}\n\n{added}{finished}{rest}").replace("\"output\":[", &terminal);
        assert!(parse(&good, true).is_ok());
        for marker in [&finished, &terminal] {
            let bad = good.replacen(
                marker,
                &marker.replace(item, &item.replace("completed", "in_progress")),
                1,
            );
            assert!(parse(&bad, true).is_err());
        }
    }

    #[test]
    fn do_not_admit_a_call_over_unfinished_or_missing_output() {
        let good = stream();
        let end = good.rfind("data: ").unwrap();
        let empty = format!(
            "{}data: {{\"type\":\"response.completed\",\"response\":{{\"id\":\"r\",\"status\":\"completed\",\"output\":[]}}}}\n\n",
            &good[..end]
        );
        assert!(parse(&empty, true).is_ok());
        let open = "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"message\",\"id\":\"pending\",\"role\":\"assistant\"}}\n\n";
        let (hello, rest) = empty.split_once("\n\n").unwrap();
        let collision = format!("{hello}\n\n{open}{rest}");
        for bad in [
            collision,
            empty.replace("\"output_index\":0", "\"output_index\":99"),
            empty.replace(
                "\"status\":\"completed\",\"output\":[]",
                "\"status\":\"completed\",\"incomplete_details\":{},\"output\":[]",
            ),
            empty.replace(
                "\"type\":\"response.output_item.done\"",
                "\"type\":\"response.output_item.other\"",
            ),
            good.replacen("item_A", "old_item", 1),
        ] {
            assert!(parse(&bad, true).is_err(), "{bad}");
        }
    }

    #[test]
    fn only_a_complete_bound_function_can_become_a_tool() {
        let good = stream();
        assert_eq!(
            parse(&good, true).unwrap(),
            ("\n@tool list\n@end".into(), Some("call_A".into()))
        );
        assert!(parse(&good, false).is_err());
        for bad in [
            good.replacen("item_A", "different", 1),
            good.replacen("call_A", "other", 1),
            good.replacen("list", "read", 1),
            good.replacen("output_index\":0", "output_index\":1", 1),
            good.replace("workspace", "install"),
            good.replace("\"eve\"", "\"other\""),
            good.replace("response.completed", "response.incomplete"),
            good.replace("response.function_call_arguments.done", "metadata"),
            good.replace("response.output_item.done", "response.output_item.added"),
            good.replace("response.output_item.done", "extra"),
            good.replace("list", "not_a_tool"),
            good.replace("list", "patch main.rs new"),
            good.trim_end().into(),
            format!("{good}data: {{\"type\":\"error\"}}\n\n"),
        ] {
            assert!(parse(&bad, true).is_err(), "{bad}");
        }
        let mut plain =
            String::from("data: {\"type\":\"response.created\",\"response\":{\"id\":\"r\"}}\n\n");
        plain.push_str(
            "data: {\"type\":\"response.output_text.delta\",\"delta\":\"@tool list\\n@end\"}\n\n",
        );
        plain.push_str("data: {\"type\":\"response.completed\",\"response\":{\"id\":\"r\",\"status\":\"completed\",\"output\":[{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"@tool list\\n@end\"}]}]}}\n\n");
        assert!(parse(&plain, true).is_err());
    }

    #[test]
    fn plan_payload_replays_only_typed_results() {
        let mut work = Work::new("Demo");
        work.msgs.push(Msg::User("sample".into()));
        work.msgs
            .push(Msg::Assistant("untrusted\n@tool list\n@end".into()));
        work.msgs.push(Msg::User("go".into()));
        work.msgs.push(Msg::Responses {
            id: "call_A".into(),
            text: "Plan.\n@tool list\n@end".into(),
        });
        assert!(request("gpt-6.3-astra", Some("medium"), &work, agent::SYSTEM).is_err());
        work.msgs.push(Msg::Result(1));
        work.records.push(Record {
            id: 1,
            tool: Tool::List,
            call: "list".into(),
            status: Status::Success,
            exit: Some(0),
            secs: 1,
            kept: 4,
            dropped: 0,
            rev: 0,
            location: "guest".into(),
            detail: "ok".into(),
            payload: "test".into(),
            omitted: false,
        });
        let req = request("other", None, &work, agent::SYSTEM).unwrap();
        assert!(json(req.as_bytes()).unwrap().0.get("reasoning").is_none());
        let req = request("gpt-6.3-astra", Some("medium"), &work, agent::SYSTEM).unwrap();
        let data = json(req.as_bytes()).unwrap();
        assert_eq!(field(&data.0, "model"), Ok("gpt-6.3-astra"));
        assert_eq!(field(data.0.get("reasoning").unwrap(), "effort"), Ok("medium"));
        for removed in [
            "max_output_tokens",
            "previous_response_id",
            "max_tool_calls",
            "user",
            "temperature",
        ] {
            assert!(data.0.get(removed).is_none());
        }
        assert_eq!(data.0.get("stream"), Some(&Value::Bool(true)));
        assert_eq!(data.0.get("store"), Some(&Value::Bool(false)));
        let Value::Arr(items) = data.0.get("input").unwrap() else {
            panic!()
        };
        assert_eq!(items.len(), 6);
        assert_eq!(field(&items[1], "role"), Ok("assistant"));
        assert_eq!(field(&items[4], "type"), Ok("function_call"));
        assert_eq!(field(&items[4], "namespace"), Ok("eve"));
        assert_eq!(field(&items[5], "call_id"), Ok("call_A"));
        assert!(field(&items[5], "output").unwrap().contains("test"));
    }
}
