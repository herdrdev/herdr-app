// HERDR: built-in pure-Rust syntax highlighting for script editors, adapted from Base's showcase.
use std::{cell::RefCell, collections::HashMap, ops::Range, sync::LazyLock};

use gpui::{Context, HighlightStyle, SharedString, Window};
use gpui_base::input::{
    EditorState, FoldRange, HighlightStyleResolver, InputEdit, InputHighlighter, Rope, RopeExt,
};
use syntect::parsing::{ParseState, Scope, ScopeStack, SyntaxReference, SyntaxSet};

/// Loading the default syntax definitions deserializes a few megabytes, so share
/// one set across every highlighter instance.
static SYNTAX_SET: LazyLock<SyntaxSet> = LazyLock::new(SyntaxSet::load_defaults_newlines);

/// A small, WASM-compatible example adapter for Base's parser-independent
/// highlighting API. Syntect identifies scopes; the application-owned resolver
/// supplies all colors and font styles.
///
/// Parsing is incremental. Every line remembers the parser state it started in
/// and its highlights relative to the line start, so an edit reparses only from
/// the edited line until the state matches the one the old document had there.
pub(crate) struct SyntectHighlighter {
    language: SharedString,
    syntax: &'static SyntaxReference,
    /// One entry per line, in document order.
    lines: Vec<LineCache>,
    /// Byte length of the document `lines` was built from.
    text_len: usize,
    fold_ranges: Vec<FoldRange>,
    /// Scope ids are cheap to compare but expensive to stringify, so remember
    /// the semantic name each one maps to.
    semantic_names: HashMap<Scope, Option<&'static str>>,
    /// Lines parsed by the last update; tests use it to prove edits stay local.
    #[cfg(test)]
    last_parsed_lines: usize,
}

/// The parse state a line started in, plus the highlights it produced.
struct LineCache {
    /// Byte offset where the line starts in the document.
    start: usize,
    /// Parser state before this line.
    state: ParseState,
    /// Scope stack before this line.
    scopes: ScopeStack,
    /// Highlights for this line, relative to `start`.
    highlights: Vec<(Range<usize>, &'static str)>,
}

impl SyntectHighlighter {
    pub(crate) fn new(language: &str) -> Option<Self> {
        let syntax = find_syntax(language)?;

        Some(Self {
            language: language.to_owned().into(),
            syntax,
            lines: Vec::new(),
            text_len: 0,
            fold_ranges: Vec::new(),
            semantic_names: HashMap::new(),
            #[cfg(test)]
            last_parsed_lines: 0,
        })
    }

    /// The semantic name of the innermost scoped region in `scopes`, if any.
    fn highlight_name(&mut self, scopes: &ScopeStack) -> Option<&'static str> {
        scopes.scopes.iter().rev().find_map(|scope| {
            *self
                .semantic_names
                .entry(*scope)
                .or_insert_with(|| semantic_name(*scope, self.syntax.name == "Markdown"))
        })
    }

    /// Parse the whole document from scratch, caching every line.
    fn reparse(&mut self, text: &Rope) {
        #[cfg(test)]
        {
            self.last_parsed_lines = 0;
        }
        let line_count = text.lines_len();
        self.lines = Vec::with_capacity(line_count);
        let mut parser = ParseState::new(self.syntax);
        let mut scopes = ScopeStack::new();
        for row in 0..line_count {
            let line = self.parse_row(text, row, &mut parser, &mut scopes);
            self.lines.push(line);
        }
        self.text_len = text.len();
    }

    /// Reparse from the edited line until the cached state converges, then reuse
    /// the untouched lines after it.
    ///
    /// Returns false when the cache does not describe `edit`, so the caller
    /// falls back to a full reparse.
    fn apply_edit(&mut self, edit: InputEdit, text: &Rope) -> bool {
        let mut old = std::mem::take(&mut self.lines);
        let old_len = old.len();
        let new_len = text.lines_len();
        let first = edit.start_position.row;
        let old_last = edit.old_end_position.row;
        let new_last = edit.new_end_position.row;

        if first > old_last
            || first >= old_len
            || old_last >= old_len
            || new_last >= new_len
            || edit.start_byte > edit.old_end_byte
            || edit.old_end_byte > self.text_len
            || edit.new_end_byte > text.len()
            || text.point_to_offset(edit.start_position) != edit.start_byte
            || text.point_to_offset(edit.new_end_position) != edit.new_end_byte
        {
            return false;
        }

        let mut tail = old.split_off(first);
        let mut lines = old;
        lines.reserve(new_len.saturating_sub(lines.len()));

        // Everything above the edited line is untouched, so its state is still
        // the right place to start from.
        let mut parser = tail[0].state.clone();
        let mut scopes = tail[0].scopes.clone();
        let byte_delta = edit.new_end_byte as isize - edit.old_end_byte as isize;
        let row_delta = new_last as isize - old_last as isize;

        for row in first..new_len {
            lines.push(self.parse_row(text, row, &mut parser, &mut scopes));
            if row < new_last {
                // Still inside the lines the edit touched.
                continue;
            }

            // `parser` and `scopes` are the state before the next new line. The
            // same line in the old document sits at `next_old`.
            let Ok(next_old) = usize::try_from(row as isize + 1 - row_delta) else {
                return false;
            };
            if next_old > old_len {
                return false;
            }
            if next_old == old_len {
                // The new document ends exactly where the old cache ends.
                return self.store(lines, text);
            }
            let cached = &tail[next_old - first];
            if cached.state != parser || cached.scopes != scopes {
                continue;
            }
            if new_len - (row + 1) != old_len - next_old {
                return false;
            }
            let Some(boundary_start) = cached.start.checked_add_signed(byte_delta) else {
                return false;
            };
            if boundary_start != text.line_start_offset(row + 1) {
                return false;
            }
            for mut line in tail.split_off(next_old - first) {
                let Some(start) = line.start.checked_add_signed(byte_delta) else {
                    return false;
                };
                line.start = start;
                lines.push(line);
            }
            return self.store(lines, text);
        }

        self.store(lines, text)
    }

    /// Replace the cache with `lines`, rejecting it when it does not line up
    /// with `text` so the caller can reparse from scratch.
    fn store(&mut self, lines: Vec<LineCache>, text: &Rope) -> bool {
        let last_row = text.lines_len() - 1;
        let valid = lines.len() == text.lines_len()
            && lines
                .last()
                .is_some_and(|line| line.start == text.line_start_offset(last_row));
        self.lines = lines;
        self.text_len = text.len();
        valid
    }

    /// Parse one line of `text` into a cache entry, advancing `parser`.
    fn parse_row(
        &mut self,
        text: &Rope,
        row: usize,
        parser: &mut ParseState,
        scopes: &mut ScopeStack,
    ) -> LineCache {
        let start = text.line_start_offset(row);
        let mut end = text.line_end_offset(row);
        // `line_end_offset` leaves out the LF; syntect wants the line as written.
        if end < text.len() {
            end += 1;
        }

        let state = parser.clone();
        let line_scopes = scopes.clone();
        let mut highlights = Vec::new();
        if start < end {
            let line = text.slice(start..end);
            match line.as_str() {
                Some(line) => self.parse_line(line, parser, scopes, &mut highlights),
                None => self.parse_line(&line.to_string(), parser, scopes, &mut highlights),
            }
        }
        #[cfg(test)]
        {
            self.last_parsed_lines += 1;
        }
        LineCache {
            start,
            state,
            scopes: line_scopes,
            highlights,
        }
    }

    /// Parse `line` with syntect, appending highlights relative to its start.
    fn parse_line(
        &mut self,
        line: &str,
        parser: &mut ParseState,
        scopes: &mut ScopeStack,
        highlights: &mut Vec<(Range<usize>, &'static str)>,
    ) {
        let Ok(operations) = parser.parse_line(line, &SYNTAX_SET) else {
            return;
        };
        let mut cursor = 0;
        for (index, operation) in operations {
            if cursor < index && let Some(name) = self.highlight_name(scopes) {
                highlights.push((cursor..index, name));
            }
            let _ = scopes.apply(&operation);
            cursor = index;
        }
        if cursor < line.len() && let Some(name) = self.highlight_name(scopes) {
            highlights.push((cursor..line.len(), name));
        }
    }

    /// Reparse `text`, reusing the cache when `edit` describes how it changed.
    fn update_text(&mut self, edit: Option<InputEdit>, text: &Rope, folding: bool) {
        #[cfg(test)]
        {
            self.last_parsed_lines = 0;
        }
        let incremental = edit.is_some_and(|edit| self.apply_edit(edit, text));
        if !incremental {
            self.reparse(text);
        }
        self.fold_ranges = if folding {
            brace_fold_ranges(text.iter_lines().map(|line| line.chars()))
        } else {
            Vec::new()
        };
    }
}

fn find_syntax(language: &str) -> Option<&'static SyntaxReference> {
    SYNTAX_SET
        .find_syntax_by_token(language)
        .or_else(|| SYNTAX_SET.find_syntax_by_extension(language))
}

impl InputHighlighter for SyntectHighlighter {
    fn language(&self) -> SharedString {
        self.language.clone()
    }

    fn update(
        &mut self,
        edit: Option<InputEdit>,
        text: &Rope,
        folding: bool,
        _window: &mut Window,
        _cx: &mut Context<EditorState>,
    ) {
        self.update_text(edit, text, folding);
    }

    fn styles(
        &self,
        range: &Range<usize>,
        resolver: &dyn HighlightStyleResolver,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        // Only the line holding `range.start` and the lines after it can cover
        // bytes inside `range`.
        let first = self
            .lines
            .partition_point(|line| line.start <= range.start)
            .saturating_sub(1);
        let highlights = self.lines[first..]
            .iter()
            .take_while(|line| line.start < range.end)
            .flat_map(|line| {
                line.highlights.iter().map(move |(local, name)| {
                    (line.start + local.start..line.start + local.end, *name)
                })
            });
        resolve_styles(highlights, range, resolver)
    }

    fn fold_ranges(&self, _: &Rope) -> Vec<FoldRange> {
        self.fold_ranges.clone()
    }

    fn fold_ranges_for_edit(&self, _: Range<usize>, _: &Rope) -> Vec<FoldRange> {
        self.fold_ranges.clone()
    }
}

/// Above this many edits between two frames one full reparse costs less than an
/// incremental one for each: every edit also moves the lines after it.
const MOST_INCREMENTAL_EDITS: usize = 100;

/// Collects edits and parses when something asks for the result, once per frame. Undo and
/// typing with many cursors make an edit for each place.
pub(crate) struct LazyHighlighter {
    language: SharedString,
    parsed: RefCell<Parsed>,
    folds: RefCell<Folds>,
}

struct Parsed {
    highlighter: SyntectHighlighter,
    /// Edits not parsed yet, each with the text after it.
    pending: Vec<(Option<InputEdit>, Rope)>,
}

/// The brace folds, with the braces of every line kept: undo asks after each of its edits,
/// and reading the whole text each time would take seconds for thousands of them.
#[derive(Default)]
struct Folds {
    /// The text to read all lines from again.
    whole: Option<Rope>,
    /// The braces of each line, true for an opening one.
    lines: Vec<Vec<bool>>,
    changed: bool,
    ranges: Vec<FoldRange>,
}

impl Folds {
    fn edited(&mut self, edit: Option<InputEdit>, text: &Rope) {
        self.changed = true;
        if self.whole.is_some() || !edit.is_some_and(|edit| self.apply_edit(edit, text)) {
            self.whole = Some(text.clone());
        }
    }

    /// Reads the edited lines again. False when the lines kept do not match `edit`.
    fn apply_edit(&mut self, edit: InputEdit, text: &Rope) -> bool {
        let first = edit.start_position.row;
        let (old_last, new_last) = (edit.old_end_position.row, edit.new_end_position.row);
        if first > old_last
            || first > new_last
            || old_last >= self.lines.len()
            || new_last >= text.lines_len()
            || text.point_to_offset(edit.start_position) != edit.start_byte
            || text.point_to_offset(edit.new_end_position) != edit.new_end_byte
        {
            return false;
        }
        self.lines.splice(
            first..=old_last,
            (first..=new_last).map(|row| line_braces(text.slice_line(row).chars())),
        );
        self.lines.len() == text.lines_len()
    }

    fn ranges(&mut self) -> Vec<FoldRange> {
        if let Some(text) = self.whole.take() {
            let text = text.to_string();
            self.lines = text.split('\n').map(|line| line_braces(line.chars())).collect();
        }
        if std::mem::take(&mut self.changed) {
            self.ranges = match_braces(self.lines.iter().map(|line| line.iter().copied()));
        }
        self.ranges.clone()
    }
}

impl LazyHighlighter {
    pub(crate) fn new(language: &str) -> Option<Self> {
        Some(Self {
            language: language.to_owned().into(),
            parsed: RefCell::new(Parsed {
                highlighter: SyntectHighlighter::new(language)?,
                pending: Vec::new(),
            }),
            folds: RefCell::default(),
        })
    }

    fn edited(&mut self, edit: Option<InputEdit>, text: &Rope, folding: bool) {
        self.parsed.get_mut().edited(edit, text);
        if folding {
            self.folds.get_mut().edited(edit, text);
        } else {
            *self.folds.get_mut() = Folds::default();
        }
    }

    fn folds(&self) -> Vec<FoldRange> {
        self.folds.borrow_mut().ranges()
    }
}

impl Parsed {
    fn edited(&mut self, edit: Option<InputEdit>, text: &Rope) {
        // Without an edit everything is parsed again, whatever came before.
        let whole = edit.is_none()
            || self.pending.len() >= MOST_INCREMENTAL_EDITS
            || matches!(self.pending.as_slice(), [(None, _)]);
        if whole {
            self.pending.clear();
        }
        self.pending
            .push((edit.filter(|_| !whole), text.clone()));
    }

    fn highlighter(&mut self) -> &SyntectHighlighter {
        for (edit, text) in std::mem::take(&mut self.pending) {
            self.highlighter.update_text(edit, &text, false);
        }
        &self.highlighter
    }
}

impl InputHighlighter for LazyHighlighter {
    fn language(&self) -> SharedString {
        self.language.clone()
    }

    fn update(
        &mut self,
        edit: Option<InputEdit>,
        text: &Rope,
        folding: bool,
        _window: &mut Window,
        _cx: &mut Context<EditorState>,
    ) {
        self.edited(edit, text, folding);
    }

    fn styles(
        &self,
        range: &Range<usize>,
        resolver: &dyn HighlightStyleResolver,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        self.parsed
            .borrow_mut()
            .highlighter()
            .styles(range, resolver)
    }

    fn fold_ranges(&self, _: &Rope) -> Vec<FoldRange> {
        self.folds()
    }

    fn fold_ranges_for_edit(&self, _: Range<usize>, _: &Rope) -> Vec<FoldRange> {
        self.folds()
    }
}

/// Turn the highlights overlapping `range` into gap-free style runs.
///
/// `highlights` is ordered and non-overlapping, and [`SyntectHighlighter::styles`]
/// yields only the lines that overlap `range`, so this walks just that slice.
fn resolve_styles(
    highlights: impl IntoIterator<Item = (Range<usize>, &'static str)>,
    range: &Range<usize>,
    resolver: &dyn HighlightStyleResolver,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let mut runs = Vec::new();
    let mut cursor = range.start;

    for (highlight_range, name) in highlights {
        if highlight_range.start >= range.end {
            break;
        }

        let start = highlight_range.start.max(range.start);
        let end = highlight_range.end.min(range.end);
        if start >= end || end <= cursor {
            continue;
        }
        if cursor < start {
            runs.push((cursor..start, HighlightStyle::default()));
        }
        runs.push((start..end, resolver.style(name).unwrap_or_default()));
        cursor = end;
    }

    if cursor < range.end {
        runs.push((cursor..range.end, HighlightStyle::default()));
    }
    runs
}

fn semantic_name(scope: Scope, markdown: bool) -> Option<&'static str> {
    let scope = scope.build_string();
    // Other grammars, including reStructuredText, use the same markup prefixes.
    if markdown && let Some(name) = markup_name(&scope) {
        return Some(name);
    }
    let name = if scope.starts_with("comment") {
        "comment"
    } else if scope.starts_with("constant.character.escape") {
        "string.escape"
    } else if scope.starts_with("string") {
        "string"
    } else if scope.starts_with("constant.numeric") {
        "number"
    } else if scope.starts_with("constant.language.boolean") {
        "boolean"
    } else if scope.starts_with("keyword.operator") {
        "operator"
    } else if scope.starts_with("keyword") || scope.starts_with("storage") {
        "keyword"
    } else if scope.starts_with("entity.name.function") || scope.starts_with("support.function") {
        "function"
    } else if scope.starts_with("entity.name.type")
        || scope.starts_with("entity.name.class")
        || scope.starts_with("support.type")
    {
        "type"
    } else if scope.starts_with("variable") {
        "variable"
    } else if scope.starts_with("constant") {
        "constant"
    } else if scope.starts_with("punctuation") {
        "punctuation"
    } else {
        return None;
    };
    Some(name)
}

/// HERDR: Markdown's scopes, so a Markdown editor shows its structure. A marker
/// (`#`, `**`, a list bullet) takes its construct's name rather than
/// `punctuation`, the way VS Code colors it. Lists and links name only their
/// marker and URL: the list item's own text stays plain.
fn markup_name(scope: &str) -> Option<&'static str> {
    const NAMES: &[(&[&str], &str)] = &[
        (
            &["markup.heading", "punctuation.definition.heading"],
            "heading",
        ),
        (&["markup.bold", "punctuation.definition.bold"], "strong"),
        (
            &["markup.italic", "punctuation.definition.italic"],
            "emphasis",
        ),
        (&["markup.raw", "punctuation.definition.raw"], "code"),
        (
            &["markup.quote", "punctuation.definition.blockquote"],
            "quote",
        ),
        (
            &[
                "markup.list.numbered.bullet",
                "markup.list.unnumbered.bullet",
                "punctuation.definition.list_item",
            ],
            "list",
        ),
        (&["markup.underline.link"], "link"),
    ];
    NAMES
        .iter()
        .find(|(prefixes, _)| prefixes.iter().any(|prefix| scope.starts_with(prefix)))
        .map(|(_, name)| *name)
}

/// HERDR: a Markdown name a mod gave no color takes the color of a code name,
/// so a mod that themes `keyword`, `string` and `comment` themes Markdown too.
fn markup_fallback(root: &str) -> Option<&'static str> {
    Some(match root {
        "heading" | "strong" | "list" => "keyword",
        "code" => "string",
        "quote" => "comment",
        "link" => "function",
        _ => return None,
    })
}

/// Find brace folds in a document, given one character iterator per line.
///
/// Taking character iterators keeps this usable with both strings and rope
/// lines without flattening the document into one string.
fn brace_fold_ranges<I>(lines: impl Iterator<Item = I>) -> Vec<FoldRange>
where
    I: Iterator<Item = char>,
{
    match_braces(lines.map(line_braces))
}

/// The braces of one line outside strings and `//` comments, true for an opening one.
fn line_braces(line: impl Iterator<Item = char>) -> Vec<bool> {
    let mut braces = Vec::new();
    let mut chars = line.peekable();
    let mut quoted = false;
    let mut escaped = false;
    while let Some(character) = chars.next() {
        if !quoted && character == '/' && chars.peek() == Some(&'/') {
            break;
        }
        if character == '"' && !escaped {
            quoted = !quoted;
        } else if !quoted && matches!(character, '{' | '}') {
            braces.push(character == '{');
        }
        escaped = quoted && character == '\\' && !escaped;
        if character != '\\' {
            escaped = false;
        }
    }
    braces
}

/// Pairs the braces of all lines, over more than one line each.
fn match_braces(lines: impl Iterator<Item = impl IntoIterator<Item = bool>>) -> Vec<FoldRange> {
    let mut starts = Vec::new();
    let mut ranges = Vec::new();
    for (line_number, line) in lines.enumerate() {
        for opening in line {
            if opening {
                starts.push(line_number);
            } else if let Some(start_line) = starts.pop()
                && start_line < line_number
            {
                ranges.push(FoldRange::new(start_line, line_number));
            }
        }
    }
    ranges
}

/// HERDR: semantic overrides fall back to readable, dark-editor defaults.
#[derive(Default)]
pub(crate) struct SyntaxStyles(pub std::collections::HashMap<String, gpui::Hsla>);

impl HighlightStyleResolver for SyntaxStyles {
    fn style(&self, name: &str) -> Option<HighlightStyle> {
        let root = name.split('.').next()?;
        let fallback = markup_fallback(root);
        let color = self
            .0
            .get(name)
            .or_else(|| self.0.get(root))
            .or_else(|| fallback.and_then(|fallback| self.0.get(fallback)))
            .copied()
            .or_else(|| {
                let rgb = match fallback.unwrap_or(root) {
                    "comment" => 0x7f848e,
                    "string" => 0x98c379,
                    "number" => 0xd19a66,
                    "keyword" => 0xc678dd,
                    "boolean" | "constant" => 0xe5c07b,
                    "function" => 0x61afef,
                    "type" => 0xe5c07b,
                    "operator" => 0x56b6c2,
                    // Unclassified identifiers and punctuation follow the theme foreground.
                    _ => return None,
                };
                Some(gpui::rgb(rgb).into())
            });
        let font_weight = matches!(root, "heading" | "strong").then_some(gpui::FontWeight::BOLD);
        let font_style = (root == "emphasis").then_some(gpui::FontStyle::Italic);
        (color.is_some() || font_weight.is_some() || font_style.is_some()).then(|| HighlightStyle {
            color,
            font_weight,
            font_style,
            ..Default::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_base::input::{Point, RopeExt};

    #[test]
    fn resolved_styles_cover_the_requested_range_without_gaps() {
        let runs = resolve_styles(
            [(2..4, "keyword"), (6..8, "string")],
            &(0..10),
            &SyntaxStyles::default(),
        );
        let ranges: Vec<_> = runs.into_iter().map(|(range, _)| range).collect();
        assert_eq!(ranges, vec![0..2, 2..4, 4..6, 6..8, 8..10]);
    }

    #[test]
    fn semantic_overrides_and_nested_names_resolve() {
        let color = gpui::rgb(0xc678dd).into();
        let styles = SyntaxStyles(HashMap::from([("string".into(), color)]));
        assert_eq!(styles.style("string.escape").unwrap().color, Some(color));
        assert!(styles.style("keyword").is_some());
        assert!(find_syntax("rust").is_some());
        assert!(find_syntax("rs").is_some());
        assert!(find_syntax("unknown-language").is_none());
    }

    fn highlight_names<'a>(language: &str, text: &'a str) -> Vec<(&'a str, &'static str)> {
        let rope = Rope::from(text);
        let mut highlighter = SyntectHighlighter::new(language).unwrap();
        highlighter.update_text(None, &rope, false);
        document_highlights(&highlighter)
            .into_iter()
            .map(|(range, name)| (text[range].trim(), name))
            .filter(|(text, _)| !text.is_empty())
            .collect()
    }

    #[test]
    fn markdown_shows_its_structure() {
        let text =
            "# Title\n\n- item with `code` and **bold** and *it*\n\n> quote\n\n[x](http://x)\n";
        let names = highlight_names("markdown", text);
        assert_eq!(highlight_names("md", text), names);
        for expected in [
            ("#", "heading"),
            ("Title", "heading"),
            ("-", "list"),
            ("`", "code"),
            ("code", "code"),
            ("**", "strong"),
            ("bold", "strong"),
            ("it", "emphasis"),
            ("quote", "quote"),
            ("http://x", "link"),
        ] {
            assert!(names.contains(&expected), "{expected:?} not in {names:?}");
        }
        assert!(!names.iter().any(|(text, _)| text.contains("item with")));
    }

    #[test]
    fn restructuredtext_keeps_its_existing_syntax() {
        let names = highlight_names("rst", "**strong** and *emphasis* and ``literal``.\n");
        assert!(names.contains(&("**", "punctuation")), "{names:?}");
        assert!(
            !names
                .iter()
                .any(|(text, _)| matches!(*text, "strong" | "emphasis" | "literal")),
            "{names:?}"
        );
    }

    #[test]
    fn markdown_names_follow_code_colors_and_set_weight() {
        let keyword = gpui::rgb(0x112233).into();
        let heading = gpui::rgb(0x445566).into();
        let styles = SyntaxStyles(HashMap::from([("keyword".into(), keyword)]));
        let style = styles.style("heading").unwrap();
        assert_eq!(style.color, Some(keyword));
        assert_eq!(style.font_weight, Some(gpui::FontWeight::BOLD));
        assert_eq!(
            styles.style("emphasis").unwrap().font_style,
            Some(gpui::FontStyle::Italic)
        );
        assert!(styles.style("code").unwrap().color.is_some());

        let styles = SyntaxStyles(HashMap::from([
            ("keyword".into(), keyword),
            ("heading".into(), heading),
        ]));
        assert_eq!(styles.style("heading").unwrap().color, Some(heading));
    }

    /// Flatten the cached per-line highlights into document byte ranges.
    fn document_highlights(highlighter: &SyntectHighlighter) -> Vec<(Range<usize>, &'static str)> {
        highlighter
            .lines
            .iter()
            .flat_map(|line| {
                line.highlights.iter().map(move |(local, name)| {
                    (line.start + local.start..line.start + local.end, *name)
                })
            })
            .collect()
    }

    /// Prove an incrementally updated highlighter is indistinguishable from one
    /// that reparsed the whole document.
    fn assert_same_as_full_reparse(
        language: &str,
        rope: &Rope,
        highlighter: &SyntectHighlighter,
        context: &str,
    ) {
        let mut fresh = SyntectHighlighter::new(language).unwrap();
        fresh.update_text(None, rope, false);

        assert_eq!(
            document_highlights(highlighter),
            document_highlights(&fresh),
            "{context}: highlights differ"
        );
        assert_eq!(
            highlighter.lines.len(),
            fresh.lines.len(),
            "{context}: line count differs"
        );
        for (line, expected) in highlighter.lines.iter().zip(&fresh.lines) {
            assert_eq!(line.start, expected.start, "{context}: line start differs");
            assert_eq!(line.state, expected.state, "{context}: parse state differs");
            assert_eq!(
                line.scopes, expected.scopes,
                "{context}: scope stack differs"
            );
            assert_eq!(
                line.highlights, expected.highlights,
                "{context}: line highlights differ"
            );
        }

        let resolver = SyntaxStyles::default();
        let len = rope.len();
        for range in [0..len, 0..len / 2, len / 3..len, len.saturating_sub(9)..len] {
            assert_eq!(
                highlighter.styles(&range, &resolver),
                fresh.styles(&range, &resolver),
                "{context}: styles for {range:?} differ"
            );
        }
    }

    /// An edit addressed by (row, byte column) before applying it.
    #[derive(Debug, Clone, Copy)]
    struct LineEdit {
        start: (usize, usize),
        end: (usize, usize),
        text: &'static str,
    }

    /// Replace `start..end` in `rope` and describe the change as an edit.
    fn edit(rope: &mut Rope, start: usize, end: usize, replacement: &str) -> InputEdit {
        let start_position = rope.offset_to_point(start);
        let old_end_position = rope.offset_to_point(end);
        rope.replace(start..end, replacement);
        let new_end_byte = start + replacement.len();
        let new_end_position = rope.offset_to_point(new_end_byte);
        InputEdit {
            start_byte: start,
            old_end_byte: end,
            new_end_byte,
            start_position,
            old_end_position,
            new_end_position,
        }
    }

    /// Drive one edit through the incremental path.
    fn apply_edit(
        rope: &mut Rope,
        highlighter: &mut SyntectHighlighter,
        start: usize,
        end: usize,
        replacement: &str,
    ) {
        let edit = edit(rope, start, end, replacement);
        highlighter.update_text(Some(edit), rope, false);
    }

    /// Apply line-addressed edits one after another, checking each result
    /// against a fresh full reparse.
    fn apply_line_edits(language: &str, initial: &str, edits: &[LineEdit]) {
        let mut rope = Rope::from(initial);
        let mut highlighter = SyntectHighlighter::new(language).unwrap();
        highlighter.update_text(None, &rope, false);
        assert_same_as_full_reparse(language, &rope, &highlighter, "initial document");

        for (index, line_edit) in edits.iter().enumerate() {
            let start = rope.point_to_offset(Point::new(line_edit.start.0, line_edit.start.1));
            let end = rope.point_to_offset(Point::new(line_edit.end.0, line_edit.end.1));
            apply_edit(&mut rope, &mut highlighter, start, end, line_edit.text);
            assert_eq!(
                highlighter.text_len,
                rope.len(),
                "edit {index}: cached length"
            );
            assert_same_as_full_reparse(
                language,
                &rope,
                &highlighter,
                &format!("edit {index} {line_edit:?}"),
            );
        }
    }

    #[test]
    fn single_character_edits_match_a_full_reparse() {
        let text = "const answer = 42;\nfunction double(value) {\n    return value * 2;\n}\n";
        apply_line_edits(
            "javascript",
            text,
            &[
                LineEdit {
                    start: (0, 17),
                    end: (0, 17),
                    text: "3",
                },
                LineEdit {
                    start: (0, 17),
                    end: (0, 18),
                    text: "",
                },
                LineEdit {
                    start: (2, 10),
                    end: (2, 10),
                    text: "x",
                },
                LineEdit {
                    start: (2, 10),
                    end: (2, 11),
                    text: "",
                },
                LineEdit {
                    start: (4, 0),
                    end: (4, 1),
                    text: "",
                },
            ],
        );
    }

    #[test]
    fn newline_insertion_and_deletion_match_a_full_reparse() {
        let text = "const answer = 42;\nfunction double(value) {\n    return value * 2;\n}\n";
        apply_line_edits(
            "javascript",
            text,
            &[
                // Split line 1 at its end.
                LineEdit {
                    start: (1, 24),
                    end: (1, 24),
                    text: "\n",
                },
                // Join it back.
                LineEdit {
                    start: (1, 24),
                    end: (2, 0),
                    text: "",
                },
                // Join line 0 and line 1.
                LineEdit {
                    start: (0, 18),
                    end: (1, 0),
                    text: "",
                },
                // Split them again.
                LineEdit {
                    start: (0, 18),
                    end: (0, 18),
                    text: "\n",
                },
            ],
        );
    }

    #[test]
    fn multi_line_paste_and_deletion_match_a_full_reparse() {
        let text = "const answer = 42;\nfunction double(value) {\n    return value * 2;\n}\n";
        apply_line_edits(
            "javascript",
            text,
            &[
                LineEdit {
                    start: (1, 0),
                    end: (1, 0),
                    text: "/* pasted\n   block comment\n*/\n",
                },
                LineEdit {
                    start: (1, 0),
                    end: (4, 0),
                    text: "",
                },
                LineEdit {
                    start: (2, 0),
                    end: (3, 0),
                    text: "",
                },
            ],
        );
    }

    #[test]
    fn block_comment_propagation_converges_back_to_a_full_reparse() {
        let text = "const a = 1;\nconst b = 2;\nconst c = 3;\nconst d = 4;\nconst e = 5;\n";
        apply_line_edits(
            "javascript",
            text,
            &[
                // Comment out everything below the first line.
                LineEdit {
                    start: (0, 0),
                    end: (0, 0),
                    text: "/*",
                },
                // Close the comment before line 2, returning the rest to code.
                LineEdit {
                    start: (2, 0),
                    end: (2, 0),
                    text: "*/",
                },
                // The state has converged: this edit only parses its own line.
                LineEdit {
                    start: (4, 0),
                    end: (4, 0),
                    text: "x",
                },
                LineEdit {
                    start: (0, 0),
                    end: (0, 2),
                    text: "",
                },
                LineEdit {
                    start: (2, 0),
                    end: (2, 2),
                    text: "",
                },
            ],
        );
    }

    #[test]
    fn edits_at_the_document_edges_match_a_full_reparse() {
        apply_line_edits(
            "javascript",
            "const a = 1;\nconst b = 2;\n",
            &[
                // Line 0.
                LineEdit {
                    start: (0, 0),
                    end: (0, 0),
                    text: "/",
                },
                LineEdit {
                    start: (0, 0),
                    end: (0, 1),
                    text: "",
                },
                // EOF, on the empty line after the trailing newline.
                LineEdit {
                    start: (2, 0),
                    end: (2, 0),
                    text: "const c = 3;",
                },
                LineEdit {
                    start: (2, 12),
                    end: (2, 12),
                    text: "\n",
                },
            ],
        );

        apply_line_edits(
            "javascript",
            "const a = 1;",
            &[
                // No trailing newline in the initial document.
                LineEdit {
                    start: (0, 12),
                    end: (0, 12),
                    text: "\nconst b = 2;",
                },
                LineEdit {
                    start: (1, 11),
                    end: (1, 11),
                    text: "3",
                },
            ],
        );
    }

    #[test]
    fn edits_on_an_empty_document_match_a_full_reparse() {
        apply_line_edits(
            "javascript",
            "",
            &[
                LineEdit {
                    start: (0, 0),
                    end: (0, 0),
                    text: "const x = 1;",
                },
                LineEdit {
                    start: (0, 11),
                    end: (0, 11),
                    text: "0",
                },
                LineEdit {
                    start: (0, 0),
                    end: (0, 5),
                    text: "let",
                },
                LineEdit {
                    start: (0, 11),
                    end: (0, 11),
                    text: "\n",
                },
                LineEdit {
                    start: (0, 11),
                    end: (1, 0),
                    text: "",
                },
            ],
        );
    }

    #[test]
    fn crlf_documents_match_a_full_reparse() {
        apply_line_edits(
            "javascript",
            "const a = 1;\r\nconst b = 2;\r\n",
            &[
                LineEdit {
                    start: (0, 11),
                    end: (0, 11),
                    text: "0",
                },
                // Join the lines by deleting the CRLF (the `\r` stays on line 0).
                LineEdit {
                    start: (0, 13),
                    end: (1, 0),
                    text: "",
                },
                // Split them again with a CRLF.
                LineEdit {
                    start: (0, 13),
                    end: (0, 13),
                    text: "\r\n",
                },
            ],
        );
    }

    #[test]
    fn multi_byte_utf8_edits_match_a_full_reparse() {
        let line = "const name = \"héllo 世界\";";
        let text = format!("{line}\nconsole.log(name);\n");
        let quote = line.find('"').unwrap();
        let wide = line.find('世').unwrap();
        apply_line_edits(
            "javascript",
            &text,
            &[
                LineEdit {
                    start: (0, quote + 1),
                    end: (0, quote + 1),
                    text: "ü",
                },
                LineEdit {
                    start: (0, quote + 1),
                    end: (0, quote + 3),
                    text: "",
                },
                LineEdit {
                    start: (0, wide),
                    end: (0, wide + "世界".len()),
                    text: "world",
                },
                LineEdit {
                    start: (1, 0),
                    end: (1, 0),
                    text: "// ",
                },
            ],
        );
    }

    #[test]
    fn collected_edits_match_a_full_reparse() {
        // Few edits are parsed one by one, many at once, and None in between starts over.
        for (language, line) in [
            ("js", "const a = 1; // é\n"),
            ("markdown", "# a *b* `c`\n"),
        ] {
            for (count, none_at) in [(1, 0), (30, 0), (30, 12), (100, 0), (101, 0), (250, 249)] {
                let mut text = Rope::from(line.repeat(60).as_str());
                let mut lazy = LazyHighlighter::new(language).unwrap();
                lazy.edited(None, &text, true);
                lazy.parsed.get_mut().highlighter();
                let mut random = 7usize;
                for ix in 1..=count {
                    random = random.wrapping_mul(1_103_515_245).wrapping_add(12_345) % (1 << 31);
                    let start = text.line_start_offset(random % text.lines_len());
                    let end = (start + random % 3).min(text.len());
                    let insert = ["/*", "}", "`", "{\n", "", "x\ny"][random / 7 % 6];
                    let change = edit(&mut text, start, end, insert);
                    lazy.edited((ix != none_at).then_some(change), &text, true);
                    // Asked after every edit, as undo does, and only at the end.
                    if count == 30 {
                        let lines = text.iter_lines().map(|line| line.chars());
                        assert!(lazy.folds() == brace_fold_ranges(lines), "edit {ix}");
                    }
                }
                assert!(lazy.parsed.get_mut().pending.len() <= MOST_INCREMENTAL_EDITS);
                let mut fresh = SyntectHighlighter::new(language).unwrap();
                fresh.update_text(None, &text, true);
                assert_eq!(
                    document_highlights(lazy.parsed.get_mut().highlighter()),
                    document_highlights(&fresh),
                    "{language}, {count} edits"
                );
                assert!(lazy.folds() == fresh.fold_ranges);
            }
        }
    }

    #[test]
    fn a_none_edit_rebuilds_the_whole_cache() {
        let mut rope = Rope::from("const a = 1;\nconst b = 2;\n");
        let mut highlighter = SyntectHighlighter::new("javascript").unwrap();
        highlighter.update_text(None, &rope, false);

        apply_edit(&mut rope, &mut highlighter, 10, 11, "0");
        assert!(highlighter.last_parsed_lines <= 2);

        highlighter.update_text(None, &rope, false);
        assert_eq!(highlighter.last_parsed_lines, rope.lines_len());
        assert_same_as_full_reparse("javascript", &rope, &highlighter, "after a full reparse");
    }

    #[test]
    fn a_single_line_edit_reparses_only_nearby_lines() {
        let mut text = String::with_capacity(6_000 * 32);
        for index in 0..6_000 {
            text.push_str(&format!("let value{index} = compute({index});\n"));
        }
        let mut rope = Rope::from(text.as_str());
        let mut highlighter = SyntectHighlighter::new("javascript").unwrap();
        highlighter.update_text(None, &rope, false);

        let start = rope.point_to_offset(Point::new(3_000, 4));
        apply_edit(&mut rope, &mut highlighter, start, start, "x");
        assert!(highlighter.last_parsed_lines >= 1);
        assert!(
            highlighter.last_parsed_lines <= 2,
            "reparsed {} lines for a single-line edit",
            highlighter.last_parsed_lines
        );
        assert_same_as_full_reparse("javascript", &rope, &highlighter, "large document");

        let start = rope.point_to_offset(Point::new(0, 0));
        apply_edit(&mut rope, &mut highlighter, start, start, " ");
        assert!(
            highlighter.last_parsed_lines <= 2,
            "reparsed {} lines for an edit on the first line",
            highlighter.last_parsed_lines
        );
        assert_same_as_full_reparse("javascript", &rope, &highlighter, "large document, line 0");
    }

    fn fold_lines(highlighter: &SyntectHighlighter, rope: &Rope) -> Vec<(usize, usize)> {
        highlighter
            .fold_ranges(rope)
            .into_iter()
            .map(|range| (range.start_line, range.end_line))
            .collect()
    }

    #[test]
    fn folding_follows_the_rope_and_keeps_updating_incrementally() {
        let mut rope = Rope::from("function f() {\n  if (x) {\n    return 1;\n  }\n}\n");
        let mut highlighter = SyntectHighlighter::new("javascript").unwrap();
        highlighter.update_text(None, &rope, true);
        assert_eq!(fold_lines(&highlighter, &rope), vec![(1, 3), (0, 4)]);

        // An edit that does not change the braces still refreshes the folds.
        let start = rope.point_to_offset(Point::new(2, 4));
        let edit = edit(&mut rope, start, start, "x");
        highlighter.update_text(Some(edit), &rope, true);
        assert_eq!(fold_lines(&highlighter, &rope), vec![(1, 3), (0, 4)]);

        let mut folding_off = SyntectHighlighter::new("javascript").unwrap();
        folding_off.update_text(None, &rope, false);
        assert!(fold_lines(&folding_off, &rope).is_empty());
    }
}
