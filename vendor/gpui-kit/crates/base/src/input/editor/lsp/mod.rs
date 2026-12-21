use anyhow::Result;
use gpui::{App, Context, Hsla, SharedString, Task, Window};
use ropey::Rope;
use std::rc::Rc;

use crate::input::{EditorMode, InputBaseState, RopeExt};

mod code_actions;
mod completions;
mod definitions;
mod document_colors;
mod hover;
mod overlay;
mod semantic_tokens;

pub use code_actions::*;
pub use completions::*;
pub use definitions::*;
pub use document_colors::*;
pub use hover::*;
pub use overlay::*;
pub use semantic_tokens::*;

/// Host hook to show a document when following an LSP location
/// (Go to Definition), modeled after the `window/showDocument` request.
///
/// https://microsoft.github.io/language-server-protocol/specifications/lsp/3.17/specification/#window_showDocument
///
/// Called before the built-in behavior. Return `true` if the host has shown
/// the document (e.g. opened a docs window for a virtual/external URI);
/// return `false` to fall through to the default handling (`external` URIs
/// open in the browser, anything else jumps within the current document).
pub type ShowDocumentHandler =
    Rc<dyn Fn(&lsp_types::ShowDocumentParams, &mut Window, &mut App) -> bool>;

/// LSP ServerCapabilities
///
/// https://microsoft.github.io/language-server-protocol/specifications/lsp/3.17/specification/#serverCapabilities
pub struct Lsp {
    /// The completion provider.
    pub completion_provider: Option<Rc<dyn CompletionProvider>>,
    /// The code action providers.
    pub code_action_providers: Vec<Rc<dyn CodeActionProvider>>,
    /// The hover provider.
    pub hover_provider: Option<Rc<dyn HoverProvider>>,
    /// The definition provider.
    pub definition_provider: Option<Rc<dyn DefinitionProvider>>,
    /// The document color provider.
    pub document_color_provider: Option<Rc<dyn DocumentColorProvider>>,
    /// The range semantic tokens provider.
    pub semantic_tokens_provider: Option<Rc<dyn DocumentRangeSemanticTokensProvider>>,
    /// Optional host hook to show documents for Go to Definition locations,
    /// following the `window/showDocument` request (see [`ShowDocumentHandler`]).
    ///
    /// https://microsoft.github.io/language-server-protocol/specifications/lsp/3.17/specification/#window_showDocument
    pub show_document: Option<ShowDocumentHandler>,

    /// Display options for the completion popover.
    pub completion_menu: CompletionMenuOptions,

    /// Decides which bytes of each completion label the menu paints.
    ///
    /// Defaults to [`highlight_prefix`]. Replace it to paint a contiguous
    /// match, a character-by-character match, or ranges the host computed.
    completion_highlighter: Rc<CompletionHighlighter>,

    pub(crate) document_colors: Vec<(lsp_types::Range, Hsla)>,
    /// Cached semantic tokens as absolute position ranges + theme token-type
    /// names. Color is resolved from the name at paint time so theme switches
    /// take effect without a refetch.
    pub(crate) semantic_tokens: Vec<(lsp_types::Range, SharedString)>,
    pub(crate) _hover_task: Task<Result<()>>,
    pub(crate) _definition_task: Task<Result<()>>,
    pub(crate) _document_color_task: Task<()>,
    pub(crate) _semantic_tokens_task: Task<()>,
}

impl Default for Lsp {
    fn default() -> Self {
        Self {
            completion_provider: None,
            code_action_providers: vec![],
            hover_provider: None,
            definition_provider: None,
            document_color_provider: None,
            completion_menu: CompletionMenuOptions::default(),
            completion_highlighter: Rc::new(highlight_prefix),
            semantic_tokens_provider: None,
            show_document: None,
            document_colors: vec![],
            semantic_tokens: vec![],
            _hover_task: Task::ready(Ok(())),
            _definition_task: Task::ready(Ok(())),
            _document_color_task: Task::ready(()),
            _semantic_tokens_task: Task::ready(()),
        }
    }
}

impl Lsp {
    /// Set the completion label highlighter when constructing the LSP configuration.
    pub fn with_completion_highlighter(mut self, highlighter: Rc<CompletionHighlighter>) -> Self {
        self.set_completion_highlighter(highlighter);
        self
    }

    /// Return the completion label highlighter.
    pub fn completion_highlighter(&self) -> &Rc<CompletionHighlighter> {
        &self.completion_highlighter
    }

    /// Replace the completion label highlighter.
    ///
    /// Notify the editor after updating its LSP configuration to repaint an open menu.
    pub fn set_completion_highlighter(&mut self, highlighter: Rc<CompletionHighlighter>) {
        self.completion_highlighter = highlighter;
    }

    /// Update the LSP when the text changes.
    pub(crate) fn update(
        &mut self,
        text: &Rope,
        window: &mut Window,
        cx: &mut Context<InputBaseState<EditorMode>>,
    ) {
        self.update_document_colors(text, window, cx);
        self.update_semantic_tokens(text, window, cx);
    }

    /// Replace the cached semantic tokens, for a host that pushes them rather
    /// than installing a provider.
    pub fn set_semantic_tokens(&mut self, mut tokens: Vec<(lsp_types::Range, SharedString)>) {
        // HERDR: painting binary-searches this list by start position.
        tokens.sort_by_key(|(range, _)| range.start);
        self.semantic_tokens = tokens;
    }

    /// Reset all LSP states.
    pub(crate) fn reset(&mut self) {
        self.document_colors.clear();
        self.semantic_tokens.clear();
        self._hover_task = Task::ready(Ok(()));
        self._definition_task = Task::ready(Ok(()));
        self._document_color_task = Task::ready(());
        self._semantic_tokens_task = Task::ready(());
    }
}

/// LSP forbids a batch of text edits whose ranges overlap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OverlappingEdits;

impl std::fmt::Display for OverlappingEdits {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the edits overlap")
    }
}

impl std::error::Error for OverlappingEdits {}

pub(super) fn merge_non_overlapping_edits(
    mut edits: Vec<(std::ops::Range<usize>, String)>,
) -> Result<Vec<(std::ops::Range<usize>, String)>, OverlappingEdits> {
    // HERDR: stable sort by (start, !is_empty) so inserts at one position keep
    // LSP array order and sit before any replace starting there, regardless of
    // input order, while overlapping non-empty ranges are still rejected.
    edits.sort_by_key(|(range, _)| (range.start, !range.is_empty()));
    if edits.windows(2).any(|pair| pair[0].0.end > pair[1].0.start) {
        return Err(OverlappingEdits);
    }
    // HERDR: edits at one position become one, their texts in LSP's order,
    // so no edit relies on how the batch orders equal starts.
    let mut merged: Vec<(std::ops::Range<usize>, String)> = Vec::with_capacity(edits.len());
    for (range, text) in edits {
        match merged.last_mut() {
            Some((last, last_text)) if last.start == range.start => {
                last.end = last.end.max(range.end);
                last_text.push_str(&text);
            }
            _ => merged.push((range, text)),
        }
    }
    Ok(merged)
}

fn adjust_offset_for_edits(
    offset: usize,
    shift_insert_at_offset: bool,
    edits: &[(std::ops::Range<usize>, String)],
) -> usize {
    edits
        .iter()
        .fold(offset as isize, |pos, (range, text)| {
            let before = if shift_insert_at_offset {
                range.end <= offset
            } else {
                range.end < offset || (range.end == offset && !range.is_empty())
            };
            if before {
                pos + text.len() as isize - range.len() as isize
            } else if range.start < offset {
                pos + (range.start + text.len()) as isize - offset as isize
            } else {
                pos
            }
        })
        .max(0) as usize
}

impl InputBaseState<EditorMode> {
    /// Apply [`lsp_types::TextEdit`]s as one undo step.
    ///
    /// Every range is read against the document before any of the edits, as
    /// LSP defines them, and the caret/selection stays on the text it was on.
    /// Changes nothing if the ranges overlap, which LSP forbids.
    pub fn apply_lsp_edits(
        &mut self,
        text_edits: &[lsp_types::TextEdit],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), OverlappingEdits> {
        if text_edits.is_empty() || !self.is_editable() {
            return Ok(());
        }
        let edits: Vec<(std::ops::Range<usize>, String)> = text_edits
            .iter()
            .map(|edit| {
                let start = self.text.position_to_offset(&edit.range.start);
                let end = self.text.position_to_offset(&edit.range.end);
                (start.min(end)..start.max(end), edit.new_text.clone())
            })
            .collect();
        let merged = merge_non_overlapping_edits(edits)?;
        let adjusted_selections: Vec<(std::ops::Range<usize>, bool)> = self
            .selection_ranges()
            .into_iter()
            .map(|(range, reversed)| {
                if range.is_empty() {
                    let pos = adjust_offset_for_edits(range.start, true, &merged);
                    (pos..pos, false)
                } else {
                    let start = adjust_offset_for_edits(range.start, true, &merged);
                    let end = adjust_offset_for_edits(range.end, false, &merged);
                    (start.min(end)..start.max(end), reversed)
                }
            })
            .collect();
        self.replace_text_in_ranges_with_selections(&merged, &adjusted_selections, window, cx);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_lsp_builder() {
        let highlighter: Rc<CompletionHighlighter> = Rc::new(highlight_contains);
        let mut lsp = Lsp::default().with_completion_highlighter(highlighter.clone());
        assert!(Rc::ptr_eq(lsp.completion_highlighter(), &highlighter));

        let replacement: Rc<CompletionHighlighter> = Rc::new(highlight_characters);
        lsp.set_completion_highlighter(replacement.clone());
        assert!(Rc::ptr_eq(lsp.completion_highlighter(), &replacement));
    }

    #[test]
    fn merge_non_overlapping_edits_handles_insert_after_replace_at_same_start() {
        let merged = merge_non_overlapping_edits(vec![
            (0..5, "B".into()),
            (0..0, "A".into()),
        ])
        .expect("insert at replace start is valid in LSP");
        assert_eq!(merged, vec![(0..5, "AB".into())]);

        let overlap = merge_non_overlapping_edits(vec![(0..3, "A".into()), (0..5, "B".into())]);
        assert_eq!(overlap, Err(OverlappingEdits));
    }
}
