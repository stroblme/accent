//! A notebook on its own paper: the blocks of a note's page that a sheet writes and Export as
//! PDF… typesets (DESIGN.md, Notebook), each cell as its HTML page shows it
//! ([`Notebook::to_html_file`]) but for what paper leaves out.

use super::output::{self, Attachment, Form, Output};
use super::{Kind, Notebook};
use crate::markdown::{self, Block, Node};
use pulldown_cmark::{CodeBlockKind, Event, Tag, TagEnd};

impl Notebook {
    /// The notebook as the blocks of a note's page, in its cells' order: a markdown cell's as a
    /// note's are, its formulas read after the operators the notebook declares and each
    /// `attachment:` picture it names, in place, the one it carries; a code cell's source as a
    /// code block in the notebook's language, then each output: markdown as a markdown cell's
    /// blocks, LaTeX that parses as a formula's, any other as a [`Node::Output`]. A raw cell,
    /// a code cell with neither source nor outputs and the execution counts are left out (user
    /// decisions 2026-12-07). Bytes and lines count in a block's own cell; an output's are none.
    pub fn page(&self) -> Vec<Block<'static>> {
        let declared = self.declarations();
        let mut page = Vec::new();
        for cell in &self.cells {
            match cell.kind {
                Kind::Markdown => {
                    let mut blocks = markdown::page(&cell.source);
                    markdown::declare(&mut blocks, &declared);
                    let attached =
                        |b: Block<'_>| attachments_in(b.into_static(), &cell.attachments);
                    page.extend(blocks.into_iter().map(attached));
                }
                Kind::Code => {
                    if !cell.source.trim().is_empty() {
                        page.push(code(&self.language, &cell.source));
                    }
                    for out in cell.outputs() {
                        page.extend(output_blocks(out, &declared));
                    }
                }
                Kind::Raw => {}
            }
        }
        page
    }
}

/// The blocks `out` shows as, its formulas read after `declared`: markdown's as a markdown cell's,
/// LaTeX's as the formula it is where it parses, anything else's one [`Node::Output`].
fn output_blocks(out: &Output, declared: &str) -> Vec<Block<'static>> {
    let form = match out {
        Output::Data { items, .. } => output::pick(items),
        _ => None,
    };
    let text = match form {
        Some(Form::Markdown(text)) => Some(text.to_string()),
        Some(Form::Latex(latex)) => {
            let (tex, display) = output::tex(latex);
            let fence = if display { "$$" } else { "$" };
            markdown::mathml(&format!("{declared}{tex}"), display)
                .map(|_| format!("{fence}{tex}{fence}"))
        }
        _ => None,
    };
    let Some(text) = text else {
        return vec![Block {
            bytes: 0..0,
            lines: 1..1,
            nodes: vec![Node::Output(Box::new(out.clone()))],
        }];
    };
    let mut blocks = markdown::page(&text);
    markdown::declare(&mut blocks, declared);
    blocks.into_iter().map(Block::into_static).collect()
}

/// `source` as a code block in `language`, its last line ended as pulldown-cmark ends it.
fn code(language: &str, source: &str) -> Block<'static> {
    let mut text = source.to_string();
    if !text.ends_with('\n') {
        text.push('\n');
    }
    let lines = text.lines().count() as u32;
    Block {
        bytes: 0..source.len(),
        lines: 1..1 + lines,
        nodes: vec![
            Node::Event(Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(
                language.to_string().into(),
            )))),
            Node::Event(Event::Text(text.into())),
            Node::Event(Event::End(TagEnd::CodeBlock)),
        ],
    }
}

/// `block` with each picture it names `attachment:` as the one `attachments` carries by that
/// name, an output of its own; one it does not carry stays, as a picture on the web does.
fn attachments_in(mut block: Block<'static>, attachments: &[Attachment]) -> Block<'static> {
    let mut nodes = Vec::with_capacity(block.nodes.len());
    let mut taken = std::mem::take(&mut block.nodes).into_iter();
    while let Some(node) = taken.next() {
        let named = match &node {
            Node::Event(Event::Start(Tag::Image { dest_url, .. })) => dest_url
                .strip_prefix("attachment:")
                .map(markdown::percent_decode),
            _ => None,
        };
        let carried = named.and_then(|name| attachments.iter().find(|a| a.name == name));
        let Some(attachment) = carried else {
            nodes.push(node);
            continue;
        };
        // Its alt text and its end go with it.
        for inner in taken.by_ref() {
            if matches!(inner, Node::Event(Event::End(TagEnd::Image))) {
                break;
            }
        }
        nodes.push(Node::Output(Box::new(Output::Data {
            count: None,
            items: attachment.items.clone(),
        })));
    }
    block.nodes = nodes;
    block
}

#[cfg(test)]
mod tests {
    use crate::markdown::Node;
    use crate::notebook::output::Output;
    use crate::notebook::read;
    use pulldown_cmark::{CodeBlockKind, Event, Tag};

    const ANALYSIS: &str = include_str!("../../tests/fixtures/notebook/analysis.ipynb");

    /// A markdown output is written as a markdown cell is; LaTeX that does not parse stays the
    /// output it is, its source shown.
    #[test]
    fn a_markdown_output_is_blocks_and_broken_latex_an_output() {
        let json = r#"{"cells": [{"cell_type": "code", "execution_count": 1, "metadata": {},
            "source": ["x"], "outputs": [
            {"output_type": "display_data", "metadata": {}, "data": {"text/markdown": "**bold**"}},
            {"output_type": "display_data", "metadata": {}, "data": {"text/latex": "$\frac{$"}}]}],
            "metadata": {}, "nbformat": 4, "nbformat_minor": 5}"#;
        let page = read("n.ipynb", json).unwrap().page();
        let nodes: Vec<&Node> = page.iter().flat_map(|b| &b.nodes).collect();
        assert!(
            nodes
                .iter()
                .any(|n| matches!(n, Node::Event(Event::Start(Tag::Strong))))
        );
        let outputs = nodes.iter().filter(|n| matches!(n, Node::Output(_)));
        assert_eq!(outputs.count(), 1, "{page:#?}");
    }

    #[test]
    fn a_notebook_on_paper_is_its_sources_and_outputs() {
        let nb = read("Notebooks/analysis.ipynb", ANALYSIS).unwrap();
        let page = nb.page();
        let nodes: Vec<&Node> = page.iter().flat_map(|b| &b.nodes).collect();
        let code = nodes.iter().filter(|n| {
            matches!(n, Node::Event(Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(l)))) if &**l == "python")
        });
        // Ten code cells with a source; the empty one and the raw `\newpage` are left out.
        assert_eq!(code.count(), 10);
        let text: String = nodes
            .iter()
            .filter_map(|n| match n {
                Node::Event(Event::Text(t)) => Some(t.to_string()),
                _ => None,
            })
            .collect();
        assert!(text.contains("import numpy as np\n"), "{text}");
        assert!(!text.contains("\\newpage"), "{text}");
        assert!(text.contains("Readout analysis"), "{text}");
        let outputs: Vec<&Output> = nodes
            .iter()
            .filter_map(|n| match n {
                Node::Output(out) => Some(&**out),
                _ => None,
            })
            .collect();
        // Every output of the ten cells but sympy's formula, and the markdown cell's picture in
        // its place.
        assert_eq!(outputs.len(), 10, "{outputs:?}");
        assert!(
            nodes
                .iter()
                .any(|n| matches!(n, Node::Math { tex, .. } if tex.contains("\\int x^{2}")))
        );
        assert!(
            outputs
                .iter()
                .any(|o| matches!(o, Output::Stream { stderr: true, .. }))
        );
        assert!(outputs.iter().any(|o| matches!(o, Output::Error { .. })));
        // The picture in the paragraph that names it, not a block of its own.
        let attached = page
            .iter()
            .filter(|b| b.nodes.len() > 1 && b.nodes.iter().any(|n| matches!(n, Node::Output(_))));
        assert_eq!(attached.count(), 1, "{page:#?}");
        assert!(
            !nodes
                .iter()
                .any(|n| matches!(n, Node::Event(Event::Start(Tag::Image { .. }))))
        );
    }
}
