//! How much the models are used. Each provider reports it in its own shape, so
//! one function reads them all. The numbers are "at least": an answer that ends
//! early, for example after a "stop", reports nothing.

use serde_json::Value;
use std::sync::Mutex;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Use {
    pub calls: u64,
    pub input: u64,
    pub output: u64,
}

static SINCE: Mutex<Use> = Mutex::new(Use {
    calls: 0,
    input: 0,
    output: 0,
});

/// The use since the last time that this was asked.
pub fn take() -> Use {
    std::mem::take(&mut *SINCE.lock().unwrap_or_else(|e| e.into_inner()))
}

/// One call to a model. It counts when it ends, whatever the reason.
#[derive(Debug, Default)]
pub struct Call(Use);

impl Call {
    /// Read one event. A report can come in parts, or again with larger numbers,
    /// so the largest one of each kind counts.
    pub fn read(&mut self, event: &Value) {
        let places = [
            &event["usage"],
            &event["message"]["usage"],
            &event["response"]["usage"],
            &event["event"]["usage"],
            &event["event"]["message"]["usage"],
            &event["usageMetadata"],
        ];
        let sum = |usage: &Value, names: &[&str]| -> u64 {
            names.iter().filter_map(|n| usage[*n].as_u64()).sum()
        };
        for usage in places.into_iter().filter(|u| u.is_object()) {
            let input = sum(
                usage,
                &[
                    "input_tokens",
                    "cache_creation_input_tokens",
                    "cache_read_input_tokens",
                    "prompt_tokens",
                    "promptTokenCount",
                ],
            );
            let output = sum(
                usage,
                &["output_tokens", "completion_tokens", "candidatesTokenCount"],
            );
            self.0.input = self.0.input.max(input);
            self.0.output = self.0.output.max(output);
        }
    }
}

impl Drop for Call {
    fn drop(&mut self) {
        let mut all = SINCE.lock().unwrap_or_else(|e| e.into_inner());
        all.calls += 1;
        all.input += self.0.input;
        all.output += self.0.output;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_shape_of_a_report_is_read() {
        for (events, input, output) in [
            (
                vec![
                    r#"{"type":"message_start","message":{"usage":{"input_tokens":3,"cache_read_input_tokens":90,"output_tokens":1}}}"#,
                    r#"{"type":"message_delta","usage":{"output_tokens":12}}"#,
                ],
                93,
                12,
            ),
            (
                vec![
                    r#"{"type":"stream_event","event":{"type":"message_delta","usage":{"input_tokens":2,"cache_creation_input_tokens":891,"output_tokens":4}}}"#,
                ],
                893,
                4,
            ),
            (
                vec![
                    r#"{"choices":[],"usage":{"prompt_tokens":50,"completion_tokens":2}}"#,
                    r#"{"choices":[],"usage":{"prompt_tokens":50,"completion_tokens":7}}"#,
                ],
                50,
                7,
            ),
            (
                vec![
                    r#"{"type":"response.completed","response":{"usage":{"input_tokens":8,"output_tokens":5}}}"#,
                ],
                8,
                5,
            ),
            (
                vec![r#"{"usageMetadata":{"promptTokenCount":20,"candidatesTokenCount":6}}"#],
                20,
                6,
            ),
            (
                vec![r#"{"choices":[{"delta":{"content":"hi"}}],"usage":null}"#],
                0,
                0,
            ),
        ] {
            let mut call = Call::default();
            for event in &events {
                call.read(&serde_json::from_str(event).unwrap());
            }
            assert_eq!((call.0.input, call.0.output), (input, output), "{events:?}");
        }
    }
}
