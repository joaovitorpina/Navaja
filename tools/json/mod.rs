//! JSON formatter: formats, minifies or validates pasted JSON in one pass,
//! keeping every string and number exactly as written (architecture §8).
//!
//! Live as spike S3.2 decided (docs/spikes.md, S3.2): the view runs it live
//! only in the editor's language band, up to 1 MiB (architecture §6,
//! `app/src/editor/size.ts`), where every mode takes 8 ms or less, and from
//! Run above it. The tool has no live limit of its own.

use navaja_core::{
    ActionMeta, Category, Choice, Control, Ctx, InputSpec, OptionSpec, OutputKind, OutputSpec,
    SPEC_VERSION, Tool, ToolError, ToolId, ToolMeta, TransformSpec, UiSpec, Value, typed,
};
use serde::Deserialize;
use serde_json::json;

mod format;

use format::Style;

pub(crate) const TOOL: JsonTool = JsonTool;

pub(crate) struct JsonTool;

#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Indent {
    #[default]
    TwoSpaces,
    FourSpaces,
    Tab,
}

impl Indent {
    fn unit(self) -> &'static str {
        match self {
            Self::TwoSpaces => "  ",
            Self::FourSpaces => "    ",
            Self::Tab => "\t",
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    input: String,
    #[serde(default)]
    indent: Indent,
}

impl Tool for JsonTool {
    fn meta(&self) -> ToolMeta {
        ToolMeta {
            spec_version: SPEC_VERSION,
            id: ToolId::from_static("json"),
            name: "JSON formatter".into(),
            description: "Formats, minifies and validates JSON, keeping every value exactly as \
                          written."
                .into(),
            category: Category::FORMATTERS,
            keywords: [
                "pretty",
                "prettify",
                "beautify",
                "indent",
                "minify",
                "compact",
                "validate",
                "validator",
                "lint",
            ]
            .map(String::from)
            .to_vec(),
            icon: include_str!("icon.svg").into(),
            capabilities: vec![],
            actions: vec![
                ActionMeta::new("format", "Format"),
                ActionMeta::new("minify", "Minify"),
                ActionMeta::new("validate", "Validate"),
            ],
            tray: false,
            ui: UiSpec::Transform(TransformSpec {
                modes: vec!["format".into(), "minify".into(), "validate".into()],
                input: InputSpec {
                    lang: Some("json".into()),
                    placeholder: Some("Paste JSON".into()),
                },
                options: vec![OptionSpec {
                    key: "indent".into(),
                    label: "Indent".into(),
                    control: Control::Choice {
                        choices: vec![
                            Choice::new("two_spaces", "2 spaces"),
                            Choice::new("four_spaces", "4 spaces"),
                            Choice::new("tab", "Tab"),
                        ],
                        default: "two_spaces".into(),
                    },
                    modes: vec!["format".into()],
                }],
                outputs: vec![
                    OutputSpec {
                        key: "output".into(),
                        label: "Result".into(),
                        format: OutputKind::Code {
                            lang: "json".into(),
                        },
                    },
                    OutputSpec {
                        key: "diagnostics".into(),
                        label: "Problems".into(),
                        format: OutputKind::Diagnostics,
                    },
                ],
                live: true,
            }),
        }
    }

    fn invoke(&self, action: &str, input: Value, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
        let input: Input = typed(input)?;
        ctx.check()?;
        let style = match action {
            "format" => Style::Pretty(input.indent.unit()),
            "minify" => Style::Minify,
            "validate" => Style::Validate,
            _ => unreachable!("the registry passes only declared actions"),
        };
        let outcome = format::process(&input.input, style, ctx)?;
        Ok(json!({
            "output": outcome.output,
            "diagnostics": outcome.diagnostics,
        }))
    }
}

#[cfg(test)]
mod tests;
