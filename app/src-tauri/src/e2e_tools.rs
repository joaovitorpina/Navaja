//! A tool for end-to-end builds only (`--features e2e`): it lets
//! `app/e2e/specs/raw-ipc.e2e.ts` send large text through the IPC and get it
//! back, byte for byte. Never in a release build.

use navaja_core::{
    ActionMeta, Category, Ctx, GeneratorSpec, OutputKind, OutputSpec, SPEC_VERSION, Tool,
    ToolError, ToolId, ToolMeta, UiSpec, Value, typed,
};
use serde::Deserialize;
use serde_json::json;

/// Returns `text` repeated `times` times (once by default) as its `text`
/// output, so one run can send a large input, or a small input can come back
/// large.
pub struct Echo;

/// Keeps the output within the IPC's 64 MiB input cap, as a real tool's
/// would be.
const MAX_OUTPUT_BYTES: usize = 64 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    #[serde(default)]
    text: String,
    #[serde(default = "one")]
    times: usize,
}

fn one() -> usize {
    1
}

impl Tool for Echo {
    fn meta(&self) -> ToolMeta {
        ToolMeta {
            spec_version: SPEC_VERSION,
            id: ToolId::from_static("e2e_echo"),
            name: "End-to-end echo".into(),
            description: "Returns its text, for the end-to-end tests only.".into(),
            category: Category::GENERATORS,
            keywords: vec![],
            icon: r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor"><path d="M4 12h16"/></svg>"#.into(),
            capabilities: vec![],
            actions: vec![ActionMeta::new("echo", "Echo")],
            tray: false,
            ui: UiSpec::Generator(GeneratorSpec {
                action: "echo".into(),
                options: vec![],
                outputs: vec![OutputSpec {
                    key: "text".into(),
                    label: "Text".into(),
                    format: OutputKind::Text,
                }],
                run_on_open: false,
            }),
        }
    }

    fn invoke(&self, _action: &str, input: Value, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
        let input: Input = typed(input)?;
        ctx.check()?;
        if input.text.len().saturating_mul(input.times) > MAX_OUTPUT_BYTES {
            return Err(ToolError::invalid_input("The output would be too large."));
        }
        Ok(json!({ "text": input.text.repeat(input.times) }))
    }
}
