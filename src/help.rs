//! Offline manual. Prose comes from the published guides, structure from MODEL.
use crate::Cli;
use clap::{error::ErrorKind, CommandFactory};
use std::io::{self, Write};
use stuffbase::schema::{Kind, Shape};
use yapsb::domain::MODEL;

pub const TOPICS: &str = "Offline manual (无需工作区):
  yapsb help <COMMAND>             命令参数，例如 yapsb help import
  yapsb help model [TYPE[.FIELD]]  数据模型，例如 Writing、Record.creator
  yapsb help practices             建模最佳实践与示例
  yapsb help guide tags            用标签跨类型组织资料，避免人为集合
  yapsb help guide [NAME]          指南目录或全文，例如 yapsb help guide import";

const REFERENCE: &str = include_str!("../docs/model.md");
const PRACTICES: &str = include_str!("../docs/practices.md");
const GUIDES: &[(&str, &str)] = &[
    ("model", REFERENCE),
    ("practices", PRACTICES),
    ("tags", include_str!("../docs/tags.md")),
    ("import", include_str!("../docs/import.md")),
    ("blobs", include_str!("../docs/blobs.md")),
    ("sync", include_str!("../docs/sync.md")),
    ("post", include_str!("../docs/post.md")),
    ("content", include_str!("../docs/content.md")),
    ("identity", include_str!("../docs/identity.md")),
    ("upgrade", include_str!("../docs/upgrade.md")),
    ("migration", include_str!("../docs/migration.md")),
];

pub fn show(topic: Option<&str>, item: Option<&str>) -> anyhow::Result<()> {
    let mut cli = Cli::command();
    cli.build();
    let text = match (topic, item) {
        (None, None) => Some(cli.render_help().to_string()),
        (Some("model"), None) => Some(index()),
        (Some("model"), Some(key)) => lookup(key),
        (Some("practices"), None) => Some(PRACTICES.to_owned()),
        (Some("guide"), None) => {
            let mut list = String::from("离线指南 · yapsb help guide <NAME>\n\n");
            for (name, doc) in GUIDES {
                let title = doc
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .trim_start_matches("# ");
                list.push_str(&format!("  {name:12} {title}\n"));
            }
            Some(list)
        }
        (Some("guide"), Some(name)) => GUIDES
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, doc)| doc.to_string()),
        (Some(name), None) => cli
            .find_subcommand_mut(name)
            .map(|cmd| cmd.render_help().to_string()),
        _ => None,
    };
    let Some(text) = text else {
        let hint = match topic {
            Some("model") => "yapsb help model",
            Some("guide") => "yapsb help guide",
            _ => "yapsb help",
        };
        let key = [topic, item]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" ");
        cli.error(
            ErrorKind::InvalidValue,
            format!("unknown help topic '{key}'; try '{hint}'"),
        )
        .exit();
    };
    // A reader such as `head` can finish before the end of a long guide.
    match writeln!(io::stdout().lock(), "{}", text.trim_end()) {
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        result => Ok(result?),
    }
}

fn index() -> String {
    let mut text = String::from("# YapSB 领域模型索引\n");
    for (kind, label) in [
        (Kind::Entity, "实体（可独立建档）"),
        (Kind::Abstract, "抽象父类（由子类继承）"),
        (Kind::Value, "内联值（随所属对象保存）"),
    ] {
        text.push_str(&format!("\n{label}\n"));
        for def in MODEL.definitions.iter().filter(|d| d.kind == kind) {
            let fields = def.fields.iter().map(|f| f.name).collect::<Vec<_>>();
            text.push_str(&format!("  {:16} {}\n", def.name, fields.join("  ")));
        }
    }
    text.push_str(
        "\n上表只列本层字段。类型和字段名区分大小写。\n\n\
        含继承字段：yapsb help model Writing\n\
        单个字段：  yapsb help model Writing.creator\n\
        内联字段：  yapsb help model 'Base.sources[].original'\n\
        完整参考：  yapsb help guide model\n",
    );
    text
}

// One H2 per definition and one bullet per directly declared field. Tests check
// this convention against the compiled schema, including abstract and value types.
fn section(name: &str) -> Option<&'static str> {
    REFERENCE
        .split("\n## ")
        .skip(1)
        .find(|s| s.lines().next() == Some(name))
}

fn lookup(key: &str) -> Option<String> {
    let Some((root, field)) = key.split_once('.') else {
        let mut def = MODEL.get(key)?;
        let mut text = format!("## {}", section(def.name)?.trim_end());
        while let Some(parent) = def.fields.iter().find_map(|f| match f.shape {
            Shape::Parent(name) => MODEL.get(name),
            _ => None,
        }) {
            text.push_str(&format!("\n\n## {}", section(parent.name)?.trim_end()));
            def = parent;
        }
        return Some(text);
    };

    // Accept both the full data path and shorthand for inherited fields.
    // Never flatten a member of a collection onto the containing entity.
    let mut result = None;
    MODEL
        .walk_with_owner(root, |path, owner, f| {
            if path == field || (f.name == field && !path.contains("[]")) {
                let prefix = format!("- `{}` ", f.name);
                let line =
                    section(owner.name).and_then(|s| s.lines().find(|l| l.starts_with(&prefix)));
                result = line.map(|line| {
                    let mut text = format!("{}.{}\n{line}\n\n模型路径：{root}.{path}", owner.name, f.name);
                    if owner.name == "Source" {
                        text.push_str("\nv3 导入：sources 放在实体外层，与 data 并列。详见 yapsb help guide import。");
                    }
                    text
                });
            }
        })
        .ok()?;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reference_matches_every_definition_and_field() {
        let headings = REFERENCE
            .lines()
            .filter_map(|l| l.strip_prefix("## "))
            .collect::<Vec<_>>();
        assert_eq!(
            headings,
            MODEL.definitions.iter().map(|d| d.name).collect::<Vec<_>>()
        );
        for def in MODEL.definitions {
            let doc = section(def.name).unwrap();
            let fields = doc
                .lines()
                .filter_map(|l| l.strip_prefix("- `"))
                .collect::<Vec<_>>();
            assert_eq!(fields.len(), def.fields.len(), "{}", def.name);
            for (line, f) in fields.iter().zip(def.fields) {
                let (name, rest) = line.split_once("` `").unwrap();
                let (ty, meaning) = rest.split_once('`').unwrap();
                assert_eq!(name, f.name, "{}", def.name);
                // Domain wrappers are transparent in the compiled storage schema.
                let shape = ty
                    .replace("BlobId", "Token")
                    .replace("Markdown", "Text")
                    .replace("bool", "Bool");
                assert_eq!(shape, f.shape.to_string(), "{}.{name}", def.name);
                assert!(!meaning.trim().is_empty());
                assert!(lookup(&format!("{}.{name}", def.name))
                    .unwrap()
                    .contains(*line));
            }
        }
    }
}
