use serde::Serialize;

/// ComfyUI 单条 progress 消息里允许的最大 node 标识长度。
pub const MAX_NODE_CHARS: usize = 64;
/// 单条 WebSocket 文本帧上限；progress 消息远小于此值。
pub const MAX_PROGRESS_TEXT_BYTES: usize = 64 * 1024;

/// 一次真实、已匹配当前 prompt 的采样进度。
///
/// 该结构只由 ComfyUI 的 `progress` 事件构造，不参与任何百分比推算；
/// UI 仅在存在此结构时展示进度。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProgressUpdate {
    pub value: u64,
    pub max: u64,
    pub node: String,
}

impl ProgressUpdate {
    pub fn is_valid(&self) -> bool {
        self.max > 0 && self.value <= self.max && valid_node(&self.node)
    }
}

fn valid_node(node: &str) -> bool {
    !node.is_empty()
        && node.chars().count() <= MAX_NODE_CHARS
        && !node.chars().any(char::is_control)
}

/// 解析 ComfyUI 的文本帧，并且只接受 `prompt_id` 与本次提交完全一致的事件。
///
/// ComfyUI 0.42.0 的 `hijack_progress` 发送：
/// `{"type":"progress","data":{"value":n,"max":m,"prompt_id":"...","node":"..."}}`。
/// 非整数、非有限范围内的值、缺失字段、空/过长 node 以及其它 prompt 的事件
/// 一律返回 `None`，由调用方忽略。
pub fn parse_progress_message(text: &str, expected_prompt_id: &str) -> Option<ProgressUpdate> {
    if text.len() > MAX_PROGRESS_TEXT_BYTES || expected_prompt_id.is_empty() {
        return None;
    }
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    let object = value.as_object()?;
    if object.get("type")?.as_str()? != "progress" {
        return None;
    }
    let data = object.get("data")?.as_object()?;
    if data.get("prompt_id")?.as_str()? != expected_prompt_id {
        return None;
    }
    let value = data.get("value")?.as_u64()?;
    let max = data.get("max")?.as_u64()?;
    if max == 0 || value > max {
        return None;
    }
    let node = data.get("node")?.as_str()?;
    if !valid_node(node) {
        return None;
    }
    Some(ProgressUpdate {
        value,
        max,
        node: node.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const PROMPT_ID: &str = "0f0e0d0c0b0a09080706050403020100";

    fn message(prompt_id: &str, value: serde_json::Value, max: serde_json::Value, node: serde_json::Value) -> String {
        json!({
            "type": "progress",
            "data": {"value": value, "max": max, "prompt_id": prompt_id, "node": node}
        })
        .to_string()
    }

    #[test]
    fn accepts_matching_integer_progress() {
        let update = parse_progress_message(
            &message(PROMPT_ID, json!(7), json!(24), json!("KSampler-7")),
            PROMPT_ID,
        )
        .expect("matching progress should parse");
        assert_eq!(
            update,
            ProgressUpdate {
                value: 7,
                max: 24,
                node: "KSampler-7".to_string(),
            }
        );
        assert!(update.is_valid());
    }

    #[test]
    fn rejects_progress_for_another_prompt_or_event_type() {
        let other = parse_progress_message(
            &message("ffffffffffffffffffffffffffffffff", json!(1), json!(10), json!("4")),
            PROMPT_ID,
        );
        assert!(other.is_none());

        let executing = json!({
            "type": "executing",
            "data": {"node": "4", "prompt_id": PROMPT_ID}
        })
        .to_string();
        assert!(parse_progress_message(&executing, PROMPT_ID).is_none());
    }

    #[test]
    fn rejects_non_integer_or_out_of_range_values() {
        for (value, max) in [
            (json!(1.5), json!(10)),
            (json!(-1), json!(10)),
            (json!(11), json!(10)),
            (json!(1), json!(0)),
            (json!("3"), json!(10)),
            (json!(1), json!(null)),
        ] {
            assert!(
                parse_progress_message(&message(PROMPT_ID, value, max, json!("4")), PROMPT_ID)
                    .is_none(),
                "invalid progress must be ignored"
            );
        }
    }

    #[test]
    fn rejects_bad_node_and_malformed_json() {
        assert!(
            parse_progress_message(&message(PROMPT_ID, json!(1), json!(10), json!("")), PROMPT_ID)
                .is_none()
        );
        assert!(parse_progress_message(
            &message(PROMPT_ID, json!(1), json!(10), json!("x".repeat(MAX_NODE_CHARS + 1))),
            PROMPT_ID
        )
        .is_none());
        assert!(
            parse_progress_message(&message(PROMPT_ID, json!(1), json!(10), json!(4)), PROMPT_ID)
                .is_none()
        );
        assert!(parse_progress_message("not-json", PROMPT_ID).is_none());
        assert!(parse_progress_message("", PROMPT_ID).is_none());
    }
}
