use super::*;
use crate::input::EditorMode;
use std::ops::Range;

use lsp_types::{CompletionItem, Hover};

#[derive(Clone, Debug, Default)]
pub struct CompletionMenuState {
    pub open: bool,
    pub trigger_start_offset: Option<usize>,
    pub query: String,
    pub items: Vec<CompletionItem>,
    /// HERDR: LSP's `isIncomplete`. A complete answer already holds every item
    /// for a longer word, so typing on narrows it instead of asking again.
    pub is_incomplete: bool,
    revision: u64,
}

/// HERDR: how an accepted completion treats the rest of the word after the caret.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompletionInsert {
    /// Leave it: LSP's `insert` range, Enter in IntelliJ.
    Insert,
    /// Overwrite it: LSP's `replace` range, Tab in IntelliJ.
    Replace,
}

impl CompletionMenuState {
    /// Bumped whenever the content changes.
    ///
    /// A renderer that mirrors this menu compares revisions to decide whether
    /// to rebuild, so it never has to compare the item list itself.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub(super) fn bump(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }
}

#[derive(Clone, Debug, Default)]
pub struct CodeActionMenuState {
    pub open: bool,
    pub items: Vec<CodeActionItem>,
    revision: u64,
}

impl CodeActionMenuState {
    /// Bumped whenever the content changes. See [`CompletionMenuState::revision`].
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub(super) fn bump(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }
}

#[derive(Clone, Debug)]
pub struct HoverPopoverState {
    pub symbol_range: Range<usize>,
    pub hover: Hover,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct ContextMenuContent {
    pub(crate) completion: CompletionMenuState,
    pub(crate) code_action: CodeActionMenuState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputOverlayKind {
    Completion,
    CodeAction,
}

impl InputBaseState<EditorMode> {
    pub fn present_completion_items(
        &mut self,
        trigger_start_offset: usize,
        query: impl Into<String>,
        items: Vec<CompletionItem>,
        cx: &mut Context<Self>,
    ) {
        self.extras
            .context_menu_content
            .completion
            .trigger_start_offset = Some(trigger_start_offset);
        self.extras.context_menu_content.completion.query = query.into();
        self.extras.context_menu_content.completion.items = items;
        self.extras.context_menu_content.completion.open =
            !self.extras.context_menu_content.completion.items.is_empty();
        self.extras.context_menu_content.completion.bump();
        cx.notify();
    }

    pub fn present_code_actions(&mut self, items: Vec<CodeActionItem>, cx: &mut Context<Self>) {
        self.extras.context_menu_content.code_action.items = items;
        self.extras.context_menu_content.code_action.open = !self
            .extras
            .context_menu_content
            .code_action
            .items
            .is_empty();
        self.extras.context_menu_content.code_action.bump();
        cx.notify();
    }

    pub fn present_hover(
        &mut self,
        symbol_range: Range<usize>,
        hover: Hover,
        cx: &mut Context<Self>,
    ) {
        self.extras.hover_popover = Some(HoverPopoverState {
            symbol_range,
            hover,
        });
        cx.notify();
    }

    pub fn present_diagnostic(
        &mut self,
        diagnostic: crate::input::DiagnosticEntry,
        cx: &mut Context<Self>,
    ) {
        self.diagnostic_popover = Some(Rc::new(diagnostic));
        cx.notify();
    }

    pub fn clear_diagnostic_popover(&mut self, cx: &mut Context<Self>) {
        if self.diagnostic_popover.take().is_some() {
            cx.notify();
        }
    }

    pub fn route_overlay_action(
        &mut self,
        action: Box<dyn gpui::Action>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.handle_action_for_context_menu(action, window, cx)
    }

    pub fn set_overlay_action_handler(
        &mut self,
        handler: impl Fn(
            InputOverlayKind,
            Box<dyn gpui::Action>,
            &mut Window,
            &mut Context<InputBaseState<EditorMode>>,
        ) -> bool
        + 'static,
    ) {
        self.overlay_action_handler = Some(Rc::new(handler));
    }

    pub fn has_overlay_action_handler(&self) -> bool {
        self.overlay_action_handler.is_some()
    }

    pub fn dismiss_completion_overlay(&mut self, cx: &mut Context<Self>) {
        if self.extras.context_menu_content.completion.open {
            self.extras.context_menu_content.completion.open = false;
            cx.notify();
        }
    }

    pub fn dismiss_code_action_overlay(&mut self, cx: &mut Context<Self>) {
        if self.extras.context_menu_content.code_action.open {
            self.extras.context_menu_content.code_action.open = false;
            cx.notify();
        }
    }

    /// Insert `item` over the word at the caret, or over the item's own range,
    /// together with any non-overlapping `additional_text_edits` as one undo step.
    pub fn insert_completion(
        &mut self,
        item: &CompletionItem,
        how: CompletionInsert,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_editable() {
            return;
        }
        let cursor = self.cursor();
        let offsets = |state: &Self, range: &lsp_types::Range| {
            let start = state.text.position_to_offset(&range.start);
            let end = state.text.position_to_offset(&range.end);
            start.min(end)..start.max(end)
        };
        let typed_after_offset = |state: &Self, end: usize| -> usize {
            if end < cursor
                && state
                    .text
                    .slice(end..cursor)
                    .chars()
                    .all(is_word_char)
            {
                cursor - end
            } else {
                0
            }
        };
        let (range, new_text, typed_after) = match &item.text_edit {
            Some(lsp_types::CompletionTextEdit::Edit(edit)) => {
                let mut range = offsets(self, &edit.range);
                let typed = typed_after_offset(self, range.end);
                range.end += typed;
                (range, edit.new_text.clone(), typed)
            }
            Some(lsp_types::CompletionTextEdit::InsertAndReplace(edit)) => {
                let insert = offsets(self, &edit.insert);
                let replace = offsets(self, &edit.replace);
                let typed = typed_after_offset(self, insert.end);
                // HERDR: keys typed after the server answered extend `insert` to the
                // caret and shift `replace.end` forward over the same word suffix.
                let range = match how {
                    CompletionInsert::Insert => insert.start..(insert.end + typed),
                    CompletionInsert::Replace => {
                        let end = self
                            .text
                            .clip_offset((replace.end + typed).min(self.text.len()), sum_tree::Bias::Right);
                        replace.start..end.max(replace.start)
                    }
                };
                (range, edit.new_text.clone(), typed)
            }
            None => {
                let word = self.completion_word_range();
                let range = match how {
                    CompletionInsert::Insert => word.start..cursor,
                    CompletionInsert::Replace => word,
                };
                let text = item.insert_text.as_ref().unwrap_or(&item.label);
                (range, text.clone(), 0)
            }
        };

        // HERDR: apply `additional_text_edits` in the same pre-edit batch as the
        // completion so edits after the caret stay accurate and Ctrl+Z undoes both.
        let main_start = range.start;
        let main_len = new_text.len();
        let mut combined = vec![(range.clone(), new_text.clone())];
        let mut additional_delta_before: isize = 0;
        let has_additional = item
            .additional_text_edits
            .as_ref()
            .is_some_and(|edits| !edits.is_empty());
        if let Some(additional) = item.additional_text_edits.as_ref().filter(|e| !e.is_empty()) {
            let cursor_line = self.text.offset_to_position(cursor).line;
            let orig_cursor = cursor.saturating_sub(typed_after);
            for edit in additional {
                let mut edit_range = offsets(self, &edit.range);
                if typed_after > 0
                    && edit.range.start.line == cursor_line
                    && edit_range.start >= orig_cursor
                {
                    let len = self.text.len();
                    edit_range = (edit_range.start + typed_after).min(len)
                        ..(edit_range.end + typed_after).min(len);
                }
                let precedes_main = edit_range.end < main_start
                    || (edit_range.end == main_start && !(range.is_empty() && edit_range.is_empty()));
                if precedes_main {
                    additional_delta_before +=
                        edit.new_text.len() as isize - edit_range.len() as isize;
                }
                combined.push((edit_range, edit.new_text.clone()));
            }
        }

        let (batch, caret) = if has_additional {
            match merge_non_overlapping_edits(combined) {
                Ok(merged) => {
                    let caret = (main_start as isize + additional_delta_before)
                        .max(0) as usize
                        + main_len;
                    (merged, caret)
                }
                Err(_) => (vec![(range, new_text)], main_start + main_len),
            }
        } else {
            (combined, main_start + main_len)
        };

        self.completion_inserting = true;
        self.replace_text_in_ranges_with_selections(&batch, &[(caret..caret, false)], window, cx);
        self.completion_inserting = false;
        self.focus(window, cx);
    }

    #[doc(hidden)]
    pub fn completion_menu_state(&self) -> &CompletionMenuState {
        &self.extras.context_menu_content.completion
    }

    #[doc(hidden)]
    pub fn code_action_menu_state(&self) -> &CodeActionMenuState {
        &self.extras.context_menu_content.code_action
    }

    pub fn hover_popover(&self) -> Option<&HoverPopoverState> {
        self.extras.hover_popover.as_ref()
    }

    pub fn dismiss_lsp_overlays(&mut self, cx: &mut Context<Self>) {
        self.hide_context_menu(cx);
        self.clear_hover_state(cx);
    }
}
