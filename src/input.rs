//! GPUI 0.2.2 EntityInputHandler integration, based on its Apache-2.0 input example.
//! Unlike the single-line example, all geometry here comes from wrapped text.
use gpui::{prelude::*, *};
use quire_core::core::{
    highlight::{self, Kind as HighlightKind},
    types::{Lang, Mark, MarkKind},
};
use quire_gpui::buffer::{Buffer, to_utf16};
use quire_gpui::ui_scale::px;
use std::{cell::RefCell, ops::Range, rc::Rc};
use unicode_segmentation::UnicodeSegmentation;

actions!(
    input,
    [
        Backspace,
        Delete,
        WordBackspace,
        WordDelete,
        Left,
        Right,
        WordLeft,
        WordRight,
        Up,
        Down,
        SelectWordLeft,
        SelectWordRight,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        SelectHome,
        SelectEnd,
        SelectAll,
        Home,
        End,
        Paste,
        Cut,
        Copy,
        Enter,
        Escape,
        IndentList,
        OutdentList,
        ToggleBold,
        ToggleItalic,
        ToggleStrike,
        ToggleInlineCode,
        RemoveBlock,
        DuplicateBlock,
        MoveBlockUp,
        MoveBlockDown,
        DocumentStart,
        DocumentEnd,
        ToggleMath,
        OpenLink
    ]
);

#[derive(Clone)]
pub enum InputEvent {
    Edited {
        text: String,
        boundary: bool,
    },
    Split(usize),
    Merge,
    Navigate(i32),
    NavigateHorizontal(i32),
    Focused,
    Blurred,
    Indent,
    Outdent,
    ToggleMark(MarkKind),
    /// The mark shortcut arrived while the selection spans blocks: apply the
    /// mark to every selected slice as one undo step.
    ToggleDocumentMark(MarkKind),
    OpenLink,
    RemoveBlock,
    DuplicateBlock,
    MoveBlock(i32),
    NavigateDocument(bool),
    DismissSlash,
    ActivateLink(String),
    /// A pointer press or drag just changed the block's selection. The
    /// workspace owns the document-wide selection: `start` is the press that
    /// anchors it, `dragging=false` is the release, and `shift` lets a
    /// shift-click extend whatever anchor the workspace already holds.
    PointerSelection {
        anchor: usize,
        focus: usize,
        dragging: bool,
        start: bool,
        shift: bool,
    },
    /// Shift+Up/Down at a block edge: start or extend a cross-block selection.
    SelectNavigate(i32),
    /// Shift+Left/Right at a block edge.
    SelectNavigateHorizontal(i32),
    /// Shift+Up/Down while a cross-block selection already exists.
    ExtendSelection(i32),
    /// Shift+Left/Right while the selection spans blocks.
    ExtendSelectionHorizontal(i32),
    /// Shift+Home/End while the selection spans blocks.
    ExtendSelectionLine(bool),
    /// A plain arrow pressed while a cross-block selection exists: collapse
    /// the selection to its start (-1) or end (+1) and move on from there.
    CollapseSelection(i32),
    /// An IME commit or paste arrived while the selection spans blocks: the
    /// workspace replaces the whole range as one undo step.
    ReplaceDocumentSelection(String),
    /// The focused block is one slice of a cross-block selection; the action
    /// has to run over the whole range in the workspace.
    DeleteDocumentSelection,
    CopyDocumentSelection,
    CutDocumentSelection,
    SplitDocumentSelection,
    ClearDocumentSelection,
    /// The clipboard holds a Markdown block structure: the workspace inserts
    /// it as blocks instead of pasting the raw text into one field.
    PasteDocument(String),
    /// The clipboard holds an image and no text.
    PasteImage,
    /// Ctrl+A in a document block: the workspace selects the whole page body
    /// instead of one block's text.
    SelectDocumentAll,
}

pub struct TextInput {
    pub buffer: Buffer,
    pub marks: Vec<Mark>,
    pub placeholder: Option<String>,
    pub focus: FocusHandle,
    layout: Option<TextLayout>,
    bounds: Option<Bounds<Pixels>>,
    selecting: bool,
    vertical_goal_x: Option<Pixels>,
    pub font_size: f32,
    /// The line box height, in points, when it is not the default multiple
    /// of the font size. Quiet sets an absolute line height per size (the
    /// body 15/22, a first heading 21/27), so a ratio cannot carry it: the
    /// heading's line box is a third tighter than its body text's.
    /// `0` keeps the default ratio.
    pub line_height: f32,
    pub font_weight: FontWeight,
    pub text_color: Option<Hsla>,
    pub code_lang: Lang,
    pub code_colors: [Hsla; 5],
    /// Multi-line editing (code blocks): Enter inserts a newline and Tab
    /// indents instead of splitting the block.
    pub multiline: bool,
    /// The block participates in a selection that spans more than one block.
    /// It still paints its own slice of the selection, but the workspace owns
    /// the gesture: local copy/cut/delete/typing must not act on one slice and
    /// leave the others behind.
    pub document_selection: bool,
    /// This input edits a block of the open page (not the title, find bar,
    /// settings fields, database cells, ...).
    pub document_input: bool,
}
impl EventEmitter<InputEvent> for TextInput {}
impl Focusable for TextInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TextInput {
    pub fn new(
        text: String,
        marks: Vec<Mark>,
        font_size: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        cx.on_focus_out(&focus, window, |this, _, _, cx| {
            // Abandon uncommitted composition on blur; never save a pinyin preview.
            this.buffer.cancel();
            this.selecting = false;
            this.vertical_goal_x = None;
            cx.emit(InputEvent::Blurred);
            cx.notify();
        })
        .detach();
        Self {
            buffer: Buffer::new(text),
            marks,
            placeholder: None,
            focus,
            layout: None,
            bounds: None,
            selecting: false,
            vertical_goal_x: None,
            font_size,
            line_height: 0.,
            font_weight: FontWeight::NORMAL,
            text_color: None,
            code_lang: Lang::Plain,
            code_colors: [
                rgb(0xad7fb8).into(),
                rgb(0x9b9a97).into(),
                rgb(0x6ba584).into(),
                rgb(0xe28d50).into(),
                rgb(0x5b9bc4).into(),
            ],
            multiline: false,
            document_selection: false,
            document_input: false,
        }
    }
    /// The line box height in points: the one the caller set, or the
    /// default multiple of the font size.
    pub fn line_height(&self) -> f32 {
        if self.line_height > 0. {
            self.line_height
        } else {
            self.font_size * 1.55
        }
    }
    pub fn reset(&mut self, text: String, marks: Vec<Mark>, caret: usize, cx: &mut Context<Self>) {
        self.buffer = Buffer::new(text);
        self.marks = marks;
        self.buffer.move_to(caret);
        self.layout = None;
        self.vertical_goal_x = None;
        cx.notify();
    }
    /// Whether a shaped layout is cached (the heavy per-block state).
    pub fn has_layout_cache(&self) -> bool {
        self.layout.is_some()
    }
    /// Drop the cached shape result and geometry. Called when the input
    /// leaves the viewport: the next paint re-shapes it, which is cheap next
    /// to pinning every block's layout for the life of the session.
    pub fn release_layout_cache(&mut self) {
        self.layout = None;
        self.bounds = None;
    }
    pub fn insert_newline(&mut self, cx: &mut Context<Self>) {
        if self.buffer.composing() {
            return;
        }
        self.buffer.replace(None, "\n");
        self.changed(true, cx);
    }
    fn changed(&mut self, boundary: bool, cx: &mut Context<Self>) {
        self.vertical_goal_x = None;
        if !self.buffer.composing() {
            cx.emit(InputEvent::Edited {
                text: self.buffer.text.clone(),
                boundary,
            });
        }
        cx.notify();
    }
    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        if self.buffer.composing() {
            return;
        }
        if self.document_selection {
            cx.emit(InputEvent::DeleteDocumentSelection);
            return;
        }
        if self.buffer.selection.is_empty() && self.buffer.caret() == 0 {
            cx.emit(InputEvent::Merge);
            return;
        }
        if self.buffer.selection.is_empty() {
            self.buffer.select_to(self.buffer.previous());
        }
        self.replace_text_in_range(None, "", window, cx);
    }
    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        if self.buffer.composing() {
            return;
        }
        if self.document_selection {
            cx.emit(InputEvent::DeleteDocumentSelection);
            return;
        }
        if self.buffer.selection.is_empty() {
            self.buffer.select_to(self.buffer.next());
        }
        self.replace_text_in_range(None, "", window, cx);
    }
    fn word_backspace(&mut self, _: &WordBackspace, window: &mut Window, cx: &mut Context<Self>) {
        if self.buffer.composing() {
            return;
        }
        if self.document_selection {
            cx.emit(InputEvent::DeleteDocumentSelection);
            return;
        }
        if self.buffer.selection.is_empty() && self.buffer.caret() == 0 {
            cx.emit(InputEvent::Merge);
            return;
        }
        if self.buffer.selection.is_empty() {
            self.buffer.select_to(self.buffer.previous_word());
        }
        self.replace_text_in_range(None, "", window, cx);
    }
    fn word_delete(&mut self, _: &WordDelete, window: &mut Window, cx: &mut Context<Self>) {
        if self.buffer.composing() {
            return;
        }
        if self.document_selection {
            cx.emit(InputEvent::DeleteDocumentSelection);
            return;
        }
        if self.buffer.selection.is_empty() {
            let target = self.buffer.next_word();
            if target == self.buffer.caret() && target < self.buffer.text.len() {
                self.buffer.select_to(self.buffer.next());
            } else {
                self.buffer.select_to(target);
            }
        }
        self.replace_text_in_range(None, "", window, cx);
    }
    fn left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        if self.buffer.composing() {
            return;
        }
        if self.document_selection {
            self.vertical_goal_x = None;
            cx.emit(InputEvent::CollapseSelection(-1));
            return;
        }
        if self.buffer.selection.is_empty() && self.buffer.caret() == 0 {
            self.vertical_goal_x = None;
            cx.emit(InputEvent::NavigateHorizontal(-1));
            return;
        }
        let p = if self.buffer.selection.is_empty() {
            self.buffer.previous()
        } else {
            self.buffer.selection.start
        };
        self.vertical_goal_x = None;
        self.buffer.move_to(p);
        cx.notify();
    }
    fn right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        if self.buffer.composing() {
            return;
        }
        if self.document_selection {
            self.vertical_goal_x = None;
            cx.emit(InputEvent::CollapseSelection(1));
            return;
        }
        if self.buffer.selection.is_empty() && self.buffer.caret() == self.buffer.text.len() {
            self.vertical_goal_x = None;
            cx.emit(InputEvent::NavigateHorizontal(1));
            return;
        }
        let p = if self.buffer.selection.is_empty() {
            self.buffer.next()
        } else {
            self.buffer.selection.end
        };
        self.vertical_goal_x = None;
        self.buffer.move_to(p);
        cx.notify();
    }
    fn word_horizontal(&mut self, right: bool, select: bool, cx: &mut Context<Self>) {
        if self.buffer.composing() {
            return;
        }
        if self.document_selection {
            self.vertical_goal_x = None;
            if select {
                cx.emit(InputEvent::ExtendSelectionHorizontal(if right {
                    1
                } else {
                    -1
                }));
            } else {
                cx.emit(InputEvent::CollapseSelection(if right { 1 } else { -1 }));
            }
            return;
        }
        let target = if right {
            self.buffer.next_word()
        } else {
            self.buffer.previous_word()
        };
        self.vertical_goal_x = None;
        if select {
            self.buffer.select_to(target);
        } else {
            self.buffer.move_to(target);
        }
        cx.notify();
    }
    fn word_left(&mut self, _: &WordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.word_horizontal(false, false, cx);
    }
    fn word_right(&mut self, _: &WordRight, _: &mut Window, cx: &mut Context<Self>) {
        self.word_horizontal(true, false, cx);
    }
    fn select_word_left(&mut self, _: &SelectWordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.word_horizontal(false, true, cx);
    }
    fn select_word_right(&mut self, _: &SelectWordRight, _: &mut Window, cx: &mut Context<Self>) {
        self.word_horizontal(true, true, cx);
    }
    fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        if !self.buffer.composing() {
            self.vertical_goal_x = None;
            if self.document_selection {
                cx.emit(InputEvent::ExtendSelectionHorizontal(-1));
                return;
            }
            // The moving end of a selection can be at the block edge even when
            // the anchor is not: Shift+Right into the end, then Shift+Left
            // again, has to continue into the previous block rather than
            // silently stop on the first grapheme.
            let at_start = self.buffer.caret() == 0
                && (self.buffer.selection.is_empty() || self.buffer.reversed);
            if at_start {
                cx.emit(InputEvent::SelectNavigateHorizontal(-1));
                return;
            }
            self.buffer.select_to(self.buffer.previous());
            cx.notify();
        }
    }
    fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        if !self.buffer.composing() {
            self.vertical_goal_x = None;
            if self.document_selection {
                cx.emit(InputEvent::ExtendSelectionHorizontal(1));
                return;
            }
            let at_end = self.buffer.caret() == self.buffer.text.len()
                && (self.buffer.selection.is_empty() || !self.buffer.reversed);
            if at_end {
                cx.emit(InputEvent::SelectNavigateHorizontal(1));
                return;
            }
            self.buffer.select_to(self.buffer.next());
            cx.notify();
        }
    }
    fn vertical(&mut self, direction: i32, select: bool, cx: &mut Context<Self>) {
        if self.buffer.composing() {
            return;
        }
        if self.document_selection {
            self.vertical_goal_x = None;
            if select {
                cx.emit(InputEvent::ExtendSelection(direction));
            } else {
                cx.emit(InputEvent::CollapseSelection(direction));
            }
            return;
        }
        let Some(layout) = &self.layout else {
            return;
        };
        let pos = layout.position(self.buffer.caret());
        let goal_x = *self.vertical_goal_x.get_or_insert(pos.x);
        let target = point(goal_x, pos.y + layout.line_height * direction as f32);
        if target.y < px(0.) || target.y >= layout.height() {
            self.vertical_goal_x = None;
            if select {
                cx.emit(InputEvent::SelectNavigate(direction));
            } else {
                cx.emit(InputEvent::Navigate(direction));
            }
            return;
        }
        let byte = layout.index(target).min(self.buffer.text.len());
        if select {
            self.buffer.select_to(byte);
        } else {
            self.buffer.move_to(byte);
        }
        cx.notify();
    }
    /// The byte a vertical caret move would land on inside this block, or
    /// `None` when the move leaves the block. The workspace uses it to extend
    /// a cross-block selection through a head block's wrapped rows.
    pub fn vertical_target(&mut self, direction: i32) -> Option<usize> {
        let layout = self.layout.as_ref()?;
        let pos = layout.position(self.buffer.caret());
        let goal_x = *self.vertical_goal_x.get_or_insert(pos.x);
        let target = point(goal_x, pos.y + layout.line_height * direction as f32);
        if target.y < px(0.) || target.y >= layout.height() {
            return None;
        }
        Some(layout.index(target).min(self.buffer.text.len()))
    }
    /// The painted text bounds, for the workspace's row-padding hit tests.
    pub fn bounds(&self) -> Option<Bounds<Pixels>> {
        self.bounds
    }
    /// The byte a window point lands on inside this block, for the workspace's
    /// document-wide pointer selection.
    pub fn index_at(&self, position: Point<Pixels>) -> Option<usize> {
        let layout = self.layout.as_ref()?;
        let bounds = self.bounds?;
        Some(
            layout
                .index(position - bounds.origin)
                .min(self.buffer.text.len()),
        )
    }
    fn up(&mut self, _: &Up, _: &mut Window, cx: &mut Context<Self>) {
        self.vertical(-1, false, cx);
    }
    fn down(&mut self, _: &Down, _: &mut Window, cx: &mut Context<Self>) {
        self.vertical(1, false, cx);
    }
    fn select_up(&mut self, _: &SelectUp, _: &mut Window, cx: &mut Context<Self>) {
        self.vertical(-1, true, cx);
    }
    fn select_down(&mut self, _: &SelectDown, _: &mut Window, cx: &mut Context<Self>) {
        self.vertical(1, true, cx);
    }
    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        if !self.buffer.composing() {
            self.vertical_goal_x = None;
            // Old Quire's Ctrl+A selected the block's own text. Keep that
            // when editing one block, but let a cross-block selection grow to
            // the whole page body instead of collapsing into one slice.
            if self.document_selection {
                cx.emit(InputEvent::SelectDocumentAll);
                return;
            }
            self.buffer.move_to(0);
            self.buffer.select_to(self.buffer.text.len());
            cx.notify();
        }
    }
    fn home(&mut self, _: &Home, _: &mut Window, cx: &mut Context<Self>) {
        if !self.buffer.composing() {
            self.vertical_goal_x = None;
            if self.document_selection {
                cx.emit(InputEvent::CollapseSelection(-1));
                return;
            }
            if let Some(layout) = &self.layout {
                self.buffer
                    .move_to(layout.line_boundary(self.buffer.caret(), false));
            } else {
                self.buffer.move_to(0);
            }
            cx.notify();
        }
    }
    fn end(&mut self, _: &End, _: &mut Window, cx: &mut Context<Self>) {
        if !self.buffer.composing() {
            self.vertical_goal_x = None;
            if self.document_selection {
                cx.emit(InputEvent::CollapseSelection(1));
                return;
            }
            if let Some(layout) = &self.layout {
                self.buffer
                    .move_to(layout.line_boundary(self.buffer.caret(), true));
            } else {
                self.buffer.move_to(self.buffer.text.len());
            }
            cx.notify();
        }
    }
    fn select_home(&mut self, _: &SelectHome, _: &mut Window, cx: &mut Context<Self>) {
        if !self.buffer.composing() {
            self.vertical_goal_x = None;
            if self.document_selection {
                cx.emit(InputEvent::ExtendSelectionLine(false));
                return;
            }
            if let Some(layout) = &self.layout {
                self.buffer
                    .select_to(layout.line_boundary(self.buffer.caret(), false));
            } else {
                self.buffer.select_to(0);
            }
            cx.notify();
        }
    }
    fn select_end(&mut self, _: &SelectEnd, _: &mut Window, cx: &mut Context<Self>) {
        if !self.buffer.composing() {
            self.vertical_goal_x = None;
            if self.document_selection {
                cx.emit(InputEvent::ExtendSelectionLine(true));
                return;
            }
            if let Some(layout) = &self.layout {
                self.buffer
                    .select_to(layout.line_boundary(self.buffer.caret(), true));
            } else {
                self.buffer.select_to(self.buffer.text.len());
            }
            cx.notify();
        }
    }
    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if self.buffer.composing() {
            return;
        }
        let Some(clipboard) = cx.read_from_clipboard() else {
            return;
        };
        if let Some(text) = clipboard.text() {
            let text = text.replace("\r\n", "\n").replace('\r', "\n");
            if self.document_selection {
                cx.emit(InputEvent::ReplaceDocumentSelection(text));
                return;
            }
            if self.document_input
                && quire_core::services::import_service::parse_if_block_structure(&text).is_some()
            {
                // A Markdown block structure is not text for this one field:
                // the workspace lands it as a block forest. GPUI's action
                // dispatch stops propagation by default, so a root
                // `capture_key_down` never sees a bound Ctrl+V; the paste
                // action has to hand the decision up itself. Title, find and
                // settings fields are not document blocks: they still paste
                // the raw text locally.
                cx.emit(InputEvent::PasteDocument(text));
                return;
            }
            self.buffer.replace(None, &text);
            self.changed(true, cx);
            let _ = window;
            return;
        }
        if self.document_input
            && clipboard
                .entries()
                .iter()
                .any(|entry| matches!(entry, gpui::ClipboardEntry::Image(_)))
        {
            cx.emit(InputEvent::PasteImage);
        }
    }
    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if self.document_selection {
            cx.emit(InputEvent::CopyDocumentSelection);
            return;
        }
        if !self.buffer.selection.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.buffer.text[self.buffer.selection.clone()].into(),
            ));
        }
    }
    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if self.buffer.composing() {
            return;
        }
        if self.document_selection {
            cx.emit(InputEvent::CutDocumentSelection);
            return;
        }
        self.copy(&Copy, window, cx);
        if !self.buffer.selection.is_empty() {
            self.buffer.replace(None, "");
            self.changed(true, cx);
        }
    }
    fn enter(&mut self, _: &Enter, _: &mut Window, cx: &mut Context<Self>) {
        if self.buffer.composing() {
            return;
        }
        if self.document_selection {
            cx.emit(InputEvent::SplitDocumentSelection);
            return;
        }
        if !self.buffer.selection.is_empty() {
            self.buffer.replace(None, "");
            self.changed(true, cx);
        }
        cx.emit(InputEvent::Split(self.buffer.caret()));
    }
    fn escape(&mut self, _: &Escape, _: &mut Window, cx: &mut Context<Self>) {
        let composing = self.buffer.composing();
        self.buffer.cancel();
        if !composing && self.document_selection {
            cx.emit(InputEvent::ClearDocumentSelection);
        } else if !composing {
            cx.emit(InputEvent::DismissSlash);
        }
        cx.notify();
    }
    fn indent_list(&mut self, _: &IndentList, _: &mut Window, cx: &mut Context<Self>) {
        if self.buffer.composing() {
            return;
        }
        if self.multiline {
            // A code block has no list to indent: Tab writes the two spaces a
            // nested line needs, through the ordinary typing path.
            self.buffer.replace(None, "  ");
            self.changed(true, cx);
            return;
        }
        cx.emit(InputEvent::Indent);
    }
    fn outdent_list(&mut self, _: &OutdentList, _: &mut Window, cx: &mut Context<Self>) {
        if self.buffer.composing() {
            return;
        }
        if self.multiline && self.buffer.selection.is_empty() {
            // Remove up to two spaces immediately before the caret, never
            // reaching past the start of the current line.
            let caret = self.buffer.caret();
            let line_start = self.buffer.text[..caret].rfind('\n').map_or(0, |i| i + 1);
            let mut start = caret;
            let mut removed = 0;
            while start > line_start
                && removed < 2
                && self.buffer.text.as_bytes()[start - 1] == b' '
            {
                start -= 1;
                removed += 1;
            }
            if removed > 0 {
                self.buffer.selection = start..caret;
                self.buffer.reversed = false;
                self.buffer.replace(None, "");
                self.changed(true, cx);
            }
            return;
        }
        cx.emit(InputEvent::Outdent);
    }
    fn toggle_mark(&mut self, kind: MarkKind, cx: &mut Context<Self>) {
        if self.buffer.composing() {
            return;
        }
        if self.document_selection {
            cx.emit(InputEvent::ToggleDocumentMark(kind));
            return;
        }
        if self.buffer.selection.is_empty() {
            return;
        }
        cx.emit(InputEvent::ToggleMark(kind));
    }
    fn toggle_bold(&mut self, _: &ToggleBold, _: &mut Window, cx: &mut Context<Self>) {
        self.toggle_mark(MarkKind::Bold, cx);
    }
    fn toggle_italic(&mut self, _: &ToggleItalic, _: &mut Window, cx: &mut Context<Self>) {
        self.toggle_mark(MarkKind::Italic, cx);
    }
    fn toggle_strike(&mut self, _: &ToggleStrike, _: &mut Window, cx: &mut Context<Self>) {
        self.toggle_mark(MarkKind::Strike, cx);
    }
    fn toggle_inline_code(&mut self, _: &ToggleInlineCode, _: &mut Window, cx: &mut Context<Self>) {
        self.toggle_mark(MarkKind::Code, cx);
    }
    fn toggle_math(&mut self, _: &ToggleMath, _: &mut Window, cx: &mut Context<Self>) {
        self.toggle_mark(MarkKind::Math, cx);
    }
    fn open_link(&mut self, _: &OpenLink, _: &mut Window, cx: &mut Context<Self>) {
        if !self.buffer.composing() {
            cx.emit(InputEvent::OpenLink);
        }
    }
    fn remove_block(&mut self, _: &RemoveBlock, _: &mut Window, cx: &mut Context<Self>) {
        if !self.buffer.composing() {
            cx.emit(InputEvent::RemoveBlock);
        }
    }
    fn duplicate_block(&mut self, _: &DuplicateBlock, _: &mut Window, cx: &mut Context<Self>) {
        if !self.buffer.composing() {
            cx.emit(InputEvent::DuplicateBlock);
        }
    }
    fn move_block_up(&mut self, _: &MoveBlockUp, _: &mut Window, cx: &mut Context<Self>) {
        if !self.buffer.composing() {
            cx.emit(InputEvent::MoveBlock(-1));
        }
    }
    fn move_block_down(&mut self, _: &MoveBlockDown, _: &mut Window, cx: &mut Context<Self>) {
        if !self.buffer.composing() {
            cx.emit(InputEvent::MoveBlock(1));
        }
    }
    fn document_start(&mut self, _: &DocumentStart, _: &mut Window, cx: &mut Context<Self>) {
        if !self.buffer.composing() {
            self.vertical_goal_x = None;
            cx.emit(InputEvent::NavigateDocument(false));
        }
    }
    fn document_end(&mut self, _: &DocumentEnd, _: &mut Window, cx: &mut Context<Self>) {
        if !self.buffer.composing() {
            self.vertical_goal_x = None;
            cx.emit(InputEvent::NavigateDocument(true));
        }
    }
    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.buffer.cancel();
        self.vertical_goal_x = None;
        window.focus(&self.focus);
        if let (Some(layout), Some(bounds)) = (&self.layout, self.bounds) {
            let byte = layout
                .index(event.position - bounds.origin)
                .min(self.buffer.text.len());
            if event.modifiers.control
                && let Some(link) = self.marks.iter().find(|mark| {
                    matches!(mark.kind, MarkKind::Link | MarkKind::Mention)
                        && mark.start <= byte
                        && byte < mark.end
                })
            {
                cx.emit(InputEvent::ActivateLink(link.url.clone()));
                cx.notify();
                return;
            }
            self.selecting = true;
            if event.click_count >= 3 {
                // A triple click takes the whole block, the same way a double
                // click takes the word it lands on.
                self.buffer.selection = 0..self.buffer.text.len();
                self.buffer.reversed = false;
            } else if event.click_count == 2 {
                let range = self.buffer.word_range_at(byte);
                self.buffer.selection = range;
                self.buffer.reversed = false;
            } else if event.modifiers.shift {
                self.buffer.select_to(byte);
            } else {
                self.buffer.move_to(byte);
            }
            let anchor = if self.buffer.reversed {
                self.buffer.selection.end
            } else {
                self.buffer.selection.start
            };
            cx.emit(InputEvent::PointerSelection {
                anchor,
                focus: self.buffer.caret(),
                dragging: true,
                start: true,
                shift: event.modifiers.shift,
            });
        }
        cx.emit(InputEvent::Focused);
        cx.notify();
    }
    fn mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selecting {
            return;
        }
        self.selecting = false;
        let anchor = if self.buffer.reversed {
            self.buffer.selection.end
        } else {
            self.buffer.selection.start
        };
        cx.emit(InputEvent::PointerSelection {
            anchor,
            focus: self.buffer.caret(),
            dragging: false,
            start: false,
            shift: false,
        });
        cx.notify();
    }
    fn mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.selecting
            && let (Some(layout), Some(bounds)) = (&self.layout, self.bounds)
        {
            let byte = layout
                .index(event.position - bounds.origin)
                .min(self.buffer.text.len());
            self.buffer.select_to(byte);
            let anchor = if self.buffer.reversed {
                self.buffer.selection.end
            } else {
                self.buffer.selection.start
            };
            cx.emit(InputEvent::PointerSelection {
                anchor,
                focus: self.buffer.caret(),
                dragging: true,
                start: false,
                shift: false,
            });
            cx.notify();
        }
    }
}

impl EntityInputHandler for TextInput {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.buffer.utf8_range(&range);
        *actual = Some(self.buffer.utf16_range(&range));
        Some(self.buffer.text[range].into())
    }
    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.buffer.utf16_range(&self.buffer.selection),
            reversed: self.buffer.reversed,
        })
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.buffer.marked().map(|r| self.buffer.utf16_range(&r))
    }
    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if self.buffer.composing() {
            self.buffer.unmark();
            self.changed(true, cx);
        }
    }
    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A committed IME composition replaces the whole cross-block range.
        // Ordinary keyboard text never reaches here while that range exists:
        // the workspace's key-down listener catches the character first.
        if self.document_selection {
            cx.emit(InputEvent::ReplaceDocumentSelection(text.to_owned()));
            return;
        }
        let composition = self.buffer.composing();
        self.buffer.replace(range, text);
        self.changed(composition, cx);
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.buffer.mark(range, text, selected);
        cx.notify();
    }
    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let layout = self.layout.as_ref()?;
        let range = self.buffer.utf8_range(&range);
        let start = layout.position(range.start);
        let end = layout.position(range.end);
        // Use the actual text element origin, not the enclosing input's padded bounds.
        let origin = self.bounds?.origin + start;
        let width = if start.y == end.y {
            (end.x - start.x).max(px(1.))
        } else {
            px(1.)
        };
        Some(Bounds::new(origin, size(width, layout.line_height)))
    }
    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let index = self
            .layout
            .as_ref()?
            .index(point - self.bounds?.origin)
            .min(self.buffer.text.len());
        Some(to_utf16(&self.buffer.text, index))
    }
}

#[derive(Clone)]
struct TextLayout {
    // (absolute UTF-8 start, y, shaped physical paragraph)
    lines: Vec<(usize, Pixels, WrappedLine)>,
    line_height: Pixels,
    width: Pixels,
}
impl TextLayout {
    fn line_boundary(&self, byte: usize, to_end: bool) -> usize {
        for (start, _, line) in &self.lines {
            if byte <= start.saturating_add(line.len()) {
                let local_byte = byte.saturating_sub(*start);
                let wrapped_row = line
                    .wrap_boundaries()
                    .iter()
                    .filter(|boundary| {
                        line.unwrapped_layout.runs[boundary.run_ix].glyphs[boundary.glyph_ix].index
                            <= local_byte
                    })
                    .count();
                let x = if to_end { self.width } else { px(0.) };
                let local = line
                    .closest_index_for_position(
                        point(x, self.line_height * wrapped_row as f32),
                        self.line_height,
                    )
                    .unwrap_or_else(|index| index);
                return *start + local;
            }
        }
        self.lines
            .last()
            .map_or(0, |(start, _, line)| start + line.len())
    }

    fn shape(
        text: SharedString,
        marks: &[Mark],
        marked: Option<Range<usize>>,
        width: Pixels,
        font_size: Pixels,
        line_height: Pixels,
        font_weight: FontWeight,
        dim: bool,
        text_color: Option<Hsla>,
        code_lang: Lang,
        code_colors: [Hsla; 5],
        window: &Window,
    ) -> Self {
        let style = window.text_style();
        let mut font = style.font();
        font.weight = font_weight;
        let run = TextRun {
            len: text.len(),
            font,
            color: if dim {
                text_color.unwrap_or(style.color).opacity(0.56)
            } else {
                text_color.unwrap_or(style.color)
            },
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let syntax_ranges = if code_lang == Lang::Plain {
            Vec::new()
        } else {
            let layers = (1..=5)
                .map(|kind| {
                    highlight::layer(
                        text.as_ref(),
                        code_lang,
                        1.0e9,
                        1.0,
                        HighlightKind::from_int(kind),
                    )
                })
                .map(|layer| layer.chars().collect::<Vec<_>>())
                .collect::<Vec<_>>();
            let mut ranges = Vec::new();
            let mut byte = 0;
            let mut active: Option<(usize, usize)> = None;
            for (index, ch) in text.chars().enumerate() {
                let kind = if ch.is_whitespace() {
                    None
                } else {
                    layers.iter().position(|layer| {
                        layer
                            .get(index)
                            .is_some_and(|painted| *painted != '\u{00a0}')
                    })
                };
                if kind != active.map(|(_, active_kind)| active_kind) {
                    if let Some((start, active_kind)) = active.take() {
                        ranges.push((start, byte, active_kind));
                    }
                    active = kind.map(|kind| (byte, kind));
                }
                byte += ch.len_utf8();
            }
            if let Some((start, kind)) = active {
                ranges.push((start, byte, kind));
            }
            ranges
        };
        let mut boundaries = vec![0, text.len()];
        for mark in marks {
            if mark.start < mark.end && mark.end <= text.len() {
                boundaries.extend([mark.start, mark.end]);
            }
        }
        for (start, end, _) in &syntax_ranges {
            boundaries.extend([*start, *end]);
        }
        if let Some(mark) = &marked {
            boundaries.extend([mark.start, mark.end]);
        }
        boundaries.sort_unstable();
        boundaries.dedup();
        let mut runs = boundaries
            .windows(2)
            .filter_map(|span| {
                let (start, end) = (span[0], span[1]);
                if start == end {
                    return None;
                }
                let mut styled = run.clone();
                styled.len = end - start;
                if let Some((_, _, kind)) = syntax_ranges
                    .iter()
                    .find(|(from, to, _)| *from <= start && *to >= end)
                {
                    styled.color = code_colors[*kind];
                }
                for mark in marks
                    .iter()
                    .filter(|mark| mark.start <= start && mark.end >= end)
                {
                    match mark.kind {
                        MarkKind::Bold => styled.font.weight = FontWeight::BOLD,
                        MarkKind::Italic => styled.font.style = FontStyle::Italic,
                        MarkKind::Strike => {
                            styled.strikethrough = Some(StrikethroughStyle {
                                thickness: px(1.),
                                color: Some(style.color),
                            });
                        }
                        MarkKind::Code => {
                            styled.font.family = "Cascadia Code".into();
                            styled.background_color = Some(rgba(0x88888824).into());
                        }
                        MarkKind::Link | MarkKind::Mention | MarkKind::Date => {
                            styled.underline = Some(UnderlineStyle {
                                thickness: px(1.),
                                color: Some(style.color),
                                wavy: false,
                            });
                        }
                        MarkKind::Math => styled.font.style = FontStyle::Italic,
                    }
                }
                if marked
                    .as_ref()
                    .is_some_and(|m| m.start <= start && m.end >= end)
                {
                    styled.underline = Some(UnderlineStyle {
                        thickness: px(1.),
                        color: Some(style.color),
                        wavy: true,
                    });
                }
                Some(styled)
            })
            .collect::<Vec<_>>();
        if runs.is_empty() {
            runs.push(run);
        }
        let shaped = window
            .text_system()
            .shape_text(text, font_size, &runs, Some(width.max(px(1.))), None)
            .expect("valid platform text layout");
        let mut byte = 0;
        let mut y = px(0.);
        let lines = shaped
            .into_iter()
            .map(|line| {
                let start = byte;
                let top = y;
                byte += line.len() + 1;
                y += line.size(line_height).height;
                (start, top, line)
            })
            .collect();
        Self {
            lines,
            line_height,
            width,
        }
    }
    fn height(&self) -> Pixels {
        self.lines.last().map_or(self.line_height, |(_, y, l)| {
            *y + l.size(self.line_height).height
        })
    }
    fn position(&self, byte: usize) -> Point<Pixels> {
        for (start, y, line) in &self.lines {
            if byte <= start + line.len() {
                let local_byte = byte.saturating_sub(*start);
                // GPUI's `position_for_index` reports a soft-wrap boundary as
                // the *end* of the previous row (x = full width, y = previous
                // row). That byte is really the first grapheme of the next row:
                // drawing the caret or the selection quad there puts both at
                // the wrong end of the line, which is why the first character
                // of a wrapped row looked unselected.
                for (row, boundary) in line.wrap_boundaries().iter().enumerate() {
                    let glyph =
                        &line.unwrapped_layout.runs[boundary.run_ix].glyphs[boundary.glyph_ix];
                    if glyph.index == local_byte && local_byte > 0 {
                        return point(px(0.), *y + self.line_height * (row as f32 + 1.));
                    }
                }
                let p = line
                    .position_for_index(local_byte, self.line_height)
                    .unwrap_or_default();
                return point(p.x, *y + p.y);
            }
        }
        point(px(0.), self.height() - self.line_height)
    }
    fn index(&self, position: Point<Pixels>) -> usize {
        for (start, y, line) in &self.lines {
            if position.y < *y + line.size(self.line_height).height {
                let local = point(position.x.max(px(0.)), (position.y - *y).max(px(0.)));
                return *start
                    + line
                        .closest_index_for_position(local, self.line_height)
                        .unwrap_or_else(|i| i);
            }
        }
        self.lines.last().map_or(0, |(s, _, l)| s + l.len())
    }
}

struct TextElement {
    input: Entity<TextInput>,
}
impl IntoElement for TextElement {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}
impl Element for TextElement {
    type RequestLayoutState = Rc<RefCell<Option<TextLayout>>>;
    type PrepaintState = TextLayout;
    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }
    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let input = self.input.read(cx);
        let dim = input.buffer.text.is_empty() && input.placeholder.is_some();
        let text: SharedString = input
            .placeholder
            .as_ref()
            .filter(|_| dim)
            .cloned()
            .unwrap_or_else(|| input.buffer.text.clone())
            .into();
        let marks = input.marks.clone();
        let marked = input.buffer.marked();
        let font_size = px(input.font_size);
        let line_height = px(input.line_height());
        let font_weight = input.font_weight;
        let text_color = input.text_color;
        let code_lang = input.code_lang;
        let code_colors = input.code_colors;
        let state = Rc::new(RefCell::new(None));
        let measured = state.clone();
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        let id = window.request_measured_layout(style, move |known, available, window, _| {
            let width = known.width.unwrap_or_else(|| match available.width {
                AvailableSpace::Definite(w) => w,
                _ => px(760.),
            });
            let layout = TextLayout::shape(
                text.clone(),
                &marks,
                marked.clone(),
                width,
                font_size,
                line_height,
                font_weight,
                dim,
                text_color,
                code_lang,
                code_colors,
                window,
            );
            let size = size(width, layout.height());
            *measured.borrow_mut() = Some(layout);
            size
        });
        (id, state)
    }
    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> TextLayout {
        let input = self.input.read(cx);
        state
            .borrow_mut()
            .take()
            .filter(|l| l.width == bounds.size.width)
            .unwrap_or_else(|| {
                let dim = input.buffer.text.is_empty() && input.placeholder.is_some();
                let text = input
                    .placeholder
                    .as_ref()
                    .filter(|_| dim)
                    .cloned()
                    .unwrap_or_else(|| input.buffer.text.clone());
                TextLayout::shape(
                    text.into(),
                    &input.marks,
                    input.buffer.marked(),
                    bounds.size.width,
                    px(input.font_size),
                    px(input.line_height()),
                    input.font_weight,
                    dim,
                    input.text_color,
                    input.code_lang,
                    input.code_colors,
                    window,
                )
            })
    }
    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        layout: &mut TextLayout,
        window: &mut Window,
        cx: &mut App,
    ) {
        let input = self.input.read(cx);
        let focus = input.focus.clone();
        let buffer = input.buffer.clone();
        window.handle_input(
            &focus,
            ElementInputHandler::new(bounds, self.input.clone()),
            cx,
        );
        if focus.is_focused(window) || input.document_selection {
            // Per-grapheme quads follow the same shaping result as the glyphs.
            // A block in a cross-block selection is usually not the focused
            // one, so its slice has to paint without focus too.
            for (i, grapheme) in buffer.text.grapheme_indices(true) {
                if i >= buffer.selection.end || i + grapheme.len() <= buffer.selection.start {
                    continue;
                }
                let p = layout.position(i);
                let q = layout.position(i + grapheme.len());
                let width = if q.y == p.y {
                    (q.x - p.x).max(px(2.))
                } else {
                    (layout.width - p.x).max(px(2.))
                };
                window.paint_quad(fill(
                    Bounds::new(bounds.origin + p, size(width, layout.line_height)),
                    rgba(0x4c8bf550),
                ));
            }
        }
        for (_, y, line) in &layout.lines {
            if let Err(error) = line.paint(
                bounds.origin + point(px(0.), *y),
                layout.line_height,
                TextAlign::Left,
                None,
                window,
                cx,
            ) {
                eprintln!("text paint: {error}");
            }
        }
        if buffer.text.is_empty() && focus.is_focused(window) {
            // Placeholder uses ordinary GPUI text elsewhere; empty layout still has caret geometry.
        }
        if focus.is_focused(window) && buffer.selection.is_empty() {
            window.paint_quad(fill(
                Bounds::new(
                    bounds.origin + layout.position(buffer.caret()),
                    size(px(1.5), layout.line_height),
                ),
                rgb(0x4c8bf5),
            ));
        }
        self.input.update(cx, |input, _| {
            input.layout = Some(layout.clone());
            input.bounds = Some(bounds);
        });
    }
}

impl Render for TextInput {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .w_full()
            .min_h(px(self.line_height()))
            .key_context("QuireInput")
            .track_focus(&self.focus)
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::word_backspace))
            .on_action(cx.listener(Self::word_delete))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::word_left))
            .on_action(cx.listener(Self::word_right))
            .on_action(cx.listener(Self::up))
            .on_action(cx.listener(Self::down))
            .on_action(cx.listener(Self::select_word_left))
            .on_action(cx.listener(Self::select_word_right))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_up))
            .on_action(cx.listener(Self::select_down))
            .on_action(cx.listener(Self::select_home))
            .on_action(cx.listener(Self::select_end))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::enter))
            .on_action(cx.listener(Self::escape))
            .on_action(cx.listener(Self::indent_list))
            .on_action(cx.listener(Self::outdent_list))
            .on_action(cx.listener(Self::toggle_bold))
            .on_action(cx.listener(Self::toggle_italic))
            .on_action(cx.listener(Self::toggle_strike))
            .on_action(cx.listener(Self::toggle_inline_code))
            .on_action(cx.listener(Self::toggle_math))
            .on_action(cx.listener(Self::open_link))
            .on_action(cx.listener(Self::remove_block))
            .on_action(cx.listener(Self::duplicate_block))
            .on_action(cx.listener(Self::move_block_up))
            .on_action(cx.listener(Self::move_block_down))
            .on_action(cx.listener(Self::document_start))
            .on_action(cx.listener(Self::document_end))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::mouse_up))
            .child(TextElement { input: cx.entity() })
    }
}

pub fn bind_keys(cx: &mut App) {
    let context = Some("QuireInput");
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, context),
        KeyBinding::new("delete", Delete, context),
        KeyBinding::new("ctrl-backspace", WordBackspace, context),
        KeyBinding::new("ctrl-delete", WordDelete, context),
        KeyBinding::new("left", Left, context),
        KeyBinding::new("right", Right, context),
        KeyBinding::new("ctrl-left", WordLeft, context),
        KeyBinding::new("ctrl-right", WordRight, context),
        KeyBinding::new("up", Up, context),
        KeyBinding::new("down", Down, context),
        KeyBinding::new("shift-left", SelectLeft, context),
        KeyBinding::new("shift-right", SelectRight, context),
        KeyBinding::new("ctrl-shift-left", SelectWordLeft, context),
        KeyBinding::new("ctrl-shift-right", SelectWordRight, context),
        KeyBinding::new("shift-up", SelectUp, context),
        KeyBinding::new("shift-down", SelectDown, context),
        KeyBinding::new("shift-home", SelectHome, context),
        KeyBinding::new("shift-end", SelectEnd, context),
        KeyBinding::new("ctrl-a", SelectAll, context),
        KeyBinding::new("ctrl-v", Paste, context),
        KeyBinding::new("ctrl-c", Copy, context),
        KeyBinding::new("ctrl-x", Cut, context),
        KeyBinding::new("home", Home, context),
        KeyBinding::new("end", End, context),
        KeyBinding::new("enter", Enter, context),
        KeyBinding::new("escape", Escape, context),
        KeyBinding::new("tab", IndentList, context),
        KeyBinding::new("shift-tab", OutdentList, context),
        KeyBinding::new("ctrl-b", ToggleBold, context),
        KeyBinding::new("ctrl-i", ToggleItalic, context),
        KeyBinding::new("ctrl-shift-x", ToggleStrike, context),
        KeyBinding::new("ctrl-e", ToggleInlineCode, context),
        KeyBinding::new("ctrl-m", ToggleMath, context),
        KeyBinding::new("ctrl-l", OpenLink, context),
        KeyBinding::new("ctrl-d", DuplicateBlock, context),
        KeyBinding::new("ctrl-shift-backspace", RemoveBlock, context),
        KeyBinding::new("ctrl-shift-up", MoveBlockUp, context),
        KeyBinding::new("ctrl-shift-down", MoveBlockDown, context),
        KeyBinding::new("ctrl-home", DocumentStart, context),
        KeyBinding::new("ctrl-end", DocumentEnd, context),
    ]);
}

#[cfg(test)]
mod input_tests {
    use super::{InputEvent, TextInput, bind_keys};
    use gpui::{
        AppContext, Context, Entity, IntoElement, Modifiers, MouseButton, MouseDownEvent,
        ParentElement, Pixels, Render, Styled, TestAppContext, Window, div, point, px,
    };
    use quire_core::core::types::Mark;
    use std::{cell::RefCell, rc::Rc};

    struct InputHarness {
        input: Entity<TextInput>,
        width: Pixels,
    }

    impl Render for InputHarness {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().w(self.width).child(self.input.clone())
        }
    }

    #[gpui::test]
    fn mark_link_math_shortcuts_dispatch_from_the_quire_input_context(cx: &mut TestAppContext) {
        cx.update(bind_keys);
        let events = Rc::new(RefCell::new(Vec::<InputEvent>::new()));
        let (root, cx) = cx.add_window_view(|window, cx| {
            let input =
                cx.new(|cx| TextInput::new("sel".into(), Vec::<Mark>::new(), 14., window, cx));
            let recorded = events.clone();
            cx.subscribe_in(&input, window, move |_, _, event, _, _| {
                recorded.borrow_mut().push(event.clone());
            })
            .detach();
            InputHarness {
                input,
                width: px(120.),
            }
        });
        let input = cx.update(|_, app| root.read(app).input.clone());
        let focus = cx.update(|_, app| input.read(app).focus.clone());
        cx.update(|window, _| window.focus(&focus));
        cx.update(|_, app| {
            input.update(app, |input, _| {
                input.buffer.move_to(0);
                input.buffer.select_to("sel".len());
            })
        });

        cx.simulate_keystrokes("ctrl-m");
        cx.simulate_keystrokes("ctrl-l");
        let labels = cx.update(|_, _| {
            let events = events.borrow();
            events
                .iter()
                .filter_map(|event| match event {
                    InputEvent::ToggleMark(kind) => Some(format!("{kind:?}")),
                    InputEvent::OpenLink => Some("OpenLink".to_string()),
                    _ => None,
                })
                .collect::<Vec<_>>()
        });
        assert_eq!(
            labels,
            vec!["Math", "OpenLink"],
            "ctrl-m and ctrl-l should reach the input as mark toggle and link request"
        );
    }

    #[gpui::test]
    fn multi_line_inputs_indent_with_tab_and_keep_single_line_events(cx: &mut TestAppContext) {
        cx.update(bind_keys);
        let events = Rc::new(RefCell::new(Vec::<InputEvent>::new()));
        let (root, cx) = cx.add_window_view(|window, cx| {
            let input =
                cx.new(|cx| TextInput::new("ab".into(), Vec::<Mark>::new(), 14., window, cx));
            let recorded = events.clone();
            cx.subscribe_in(&input, window, move |_, _, event, _, _| {
                recorded.borrow_mut().push(event.clone());
            })
            .detach();
            InputHarness {
                input,
                width: px(120.),
            }
        });
        let input = cx.update(|_, app| root.read(app).input.clone());
        let focus = cx.update(|_, app| input.read(app).focus.clone());
        cx.update(|window, _| window.focus(&focus));

        // A single-line input still hands Tab to the workspace list indent.
        cx.simulate_keystrokes("tab");
        let (text, indent_events) = cx.update(|_, app| {
            let events = events.borrow();
            (
                input.read(app).buffer.text.clone(),
                events
                    .iter()
                    .filter(|event| matches!(event, InputEvent::Indent | InputEvent::Outdent))
                    .count(),
            )
        });
        assert_eq!(text, "ab");
        assert_eq!(indent_events, 1, "single-line Tab must stay a list indent");

        // A multi-line (code) input writes and unwrites its own two spaces.
        cx.update(|_, app| {
            input.update(app, |input, cx| {
                input.multiline = true;
                input.reset("ab".into(), Vec::new(), "ab".len(), cx);
            })
        });
        cx.simulate_keystrokes("tab");
        let (text, caret) = cx.update(|_, app| {
            let input = input.read(app);
            (input.buffer.text.clone(), input.buffer.caret())
        });
        assert_eq!(text, "ab  ");
        assert_eq!(caret, "ab  ".len());

        cx.simulate_keystrokes("shift-tab");
        let (text, caret) = cx.update(|_, app| {
            let input = input.read(app);
            (input.buffer.text.clone(), input.buffer.caret())
        });
        assert_eq!(text, "ab");
        assert_eq!(caret, "ab".len());

        // Shift+Tab with nothing to remove keeps the text and stays local.
        cx.simulate_keystrokes("shift-tab");
        let (text, outdents) = cx.update(|_, app| {
            let events = events.borrow();
            (
                input.read(app).buffer.text.clone(),
                events
                    .iter()
                    .filter(|event| matches!(event, InputEvent::Outdent))
                    .count(),
            )
        });
        assert_eq!(text, "ab");
        assert_eq!(outdents, 0, "code outdent without spaces must not escape");
    }

    #[gpui::test]
    fn double_and_triple_clicks_select_word_and_block(cx: &mut TestAppContext) {
        cx.update(bind_keys);
        let (root, cx) = cx.add_window_view(|window, cx| InputHarness {
            input: cx
                .new(|cx| TextInput::new("one two".into(), Vec::<Mark>::new(), 14., window, cx)),
            width: px(300.),
        });
        let input = cx.update(|_, app| root.read(app).input.clone());
        cx.run_until_parked();

        let origin = cx.update(|_, app| {
            input
                .read(app)
                .bounds
                .expect("painted input carries bounds")
                .origin
        });
        let click = |count: usize| MouseDownEvent {
            button: MouseButton::Left,
            position: origin + point(px(2.), px(2.)),
            modifiers: Modifiers::default(),
            click_count: count,
            first_mouse: false,
        };
        cx.update(|window, app| {
            input.update(app, |input, cx| input.mouse_down(&click(2), window, cx));
        });
        let selection = cx.update(|_, app| input.read(app).buffer.selection.clone());
        assert_eq!(selection, 0.."one".len(), "double click takes the word");

        cx.update(|window, app| {
            input.update(app, |input, cx| input.mouse_down(&click(3), window, cx));
        });
        let selection = cx.update(|_, app| input.read(app).buffer.selection.clone());
        assert_eq!(
            selection,
            0.."one two".len(),
            "triple click takes the block"
        );
    }

    #[gpui::test]
    fn wrapped_rows_put_their_first_grapheme_on_their_own_row(cx: &mut TestAppContext) {
        cx.update(bind_keys);
        let long = "alpha bravo charlie delta echo foxtrot golf hotel india juliet kilo lima";
        let (root, cx) = cx.add_window_view(|window, cx| InputHarness {
            input: cx.new(|cx| TextInput::new(long.into(), Vec::<Mark>::new(), 14., window, cx)),
            width: px(120.),
        });
        let input = cx.update(|_, app| root.read(app).input.clone());
        cx.run_until_parked();
        let (boundaries, positions) = cx.update(|_, app| {
            let input = input.read(app);
            let layout = input.layout.as_ref().expect("wrapped layout");
            let line = &layout.lines[0].2;
            let boundaries = line
                .wrap_boundaries()
                .iter()
                .map(|boundary| {
                    let glyph =
                        &line.unwrapped_layout.runs[boundary.run_ix].glyphs[boundary.glyph_ix];
                    glyph.index
                })
                .collect::<Vec<_>>();
            let positions = boundaries
                .iter()
                .map(|boundary| layout.position(*boundary))
                .collect::<Vec<_>>();
            (boundaries, positions)
        });
        assert!(
            boundaries.len() >= 2,
            "the narrow harness must wrap into at least three rows: {boundaries:?}"
        );
        for (row, (boundary, position)) in boundaries.iter().zip(&positions).enumerate() {
            let expected_y = px(14. * 1.55) * (row as f32 + 1.);
            assert!(
                (position.y - expected_y).abs() < px(1.),
                "boundary {boundary} belongs at the start of row {} (y={expected_y:?}), but positions at {position:?}",
                row + 1
            );
            assert!(
                position.x <= px(1.),
                "boundary {boundary} is the first grapheme of row {}, so its caret must sit at x=0: {position:?}",
                row + 1
            );
        }
    }

    #[gpui::test]
    fn dragging_down_a_wrapped_block_selects_every_row(cx: &mut TestAppContext) {
        let long = "alpha bravo charlie delta echo foxtrot golf hotel india juliet kilo lima";
        let (root, cx) = cx.add_window_view(|window, cx| InputHarness {
            input: cx.new(|cx| TextInput::new(long.into(), Vec::<Mark>::new(), 14., window, cx)),
            width: px(120.),
        });
        let input = cx.update(|_, app| root.read(app).input.clone());
        cx.run_until_parked();
        let (origin, height) = cx.update(|_, app| {
            let input = input.read(app);
            let layout = input.layout.as_ref().expect("wrapped layout");
            (
                input.bounds.expect("painted input carries bounds").origin,
                layout.height(),
            )
        });
        cx.simulate_mouse_down(
            origin + point(px(2.), px(2.)),
            MouseButton::Left,
            Modifiers::none(),
        );
        cx.simulate_mouse_move(
            origin + point(px(118.), height - px(2.)),
            Some(MouseButton::Left),
            Modifiers::none(),
        );
        cx.simulate_mouse_up(
            origin + point(px(118.), height - px(2.)),
            MouseButton::Left,
            Modifiers::none(),
        );
        let selection = cx.update(|_, app| input.read(app).buffer.selection.clone());
        assert_eq!(
            selection,
            0..long.len(),
            "a drag from the first row to the last has to cover the whole block, not stop at an early row"
        );
    }

    #[gpui::test]
    fn word_shortcuts_dispatch_move_select_and_delete_actions(cx: &mut TestAppContext) {
        cx.update(bind_keys);
        let (root, cx) = cx.add_window_view(|window, cx| InputHarness {
            input: cx
                .new(|cx| TextInput::new("one two".into(), Vec::<Mark>::new(), 14., window, cx)),
            width: px(48.),
        });
        let input = cx.update(|_, app| root.read(app).input.clone());
        let focus = cx.update(|_, app| input.read(app).focus.clone());
        cx.update(|window, _| window.focus(&focus));

        cx.simulate_keystrokes("ctrl-right");
        let caret = cx.update(|_, app| input.read(app).buffer.caret());
        assert_eq!(caret, "one ".len());

        cx.simulate_keystrokes("ctrl-shift-left");
        let selection = cx.update(|_, app| input.read(app).buffer.selection.clone());
        assert_eq!(selection, 0.."one ".len());

        cx.simulate_keystrokes("ctrl-right ctrl-delete");
        let text = cx.update(|_, app| input.read(app).buffer.text.clone());
        assert_eq!(text, "one ");

        cx.update(|_, app| {
            input.update(app, |input, cx| {
                input.reset("one two".into(), Vec::new(), "one two".len(), cx)
            })
        });
        cx.simulate_keystrokes("ctrl-backspace");
        let text = cx.update(|_, app| input.read(app).buffer.text.clone());
        assert_eq!(text, "one ");

        cx.update(|_, app| {
            input.update(app, |input, cx| {
                input.reset("one\ntwo".into(), Vec::new(), "one\ntwo".len(), cx)
            })
        });
        cx.simulate_keystrokes("home");
        let caret = cx.update(|_, app| input.read(app).buffer.caret());
        assert_eq!(caret, "one\n".len());
        cx.simulate_keystrokes("end");
        let caret = cx.update(|_, app| input.read(app).buffer.caret());
        assert_eq!(caret, "one\ntwo".len());
        cx.simulate_keystrokes("shift-home");
        let selection = cx.update(|_, app| input.read(app).buffer.selection.clone());
        assert_eq!(selection, "one\n".len().."one\ntwo".len());

        let wrapped = "alpha bravo charlie delta echo";
        cx.update(|_, app| {
            input.update(app, |input, cx| {
                input.reset(wrapped.into(), Vec::new(), wrapped.len(), cx)
            })
        });
        cx.run_until_parked();
        let expected_home = cx.update(|_, app| {
            let input = input.read(app);
            let layout = input
                .layout
                .as_ref()
                .expect("wrapped input should be laid out");
            assert!(
                layout
                    .lines
                    .iter()
                    .any(|(_, _, line)| !line.wrap_boundaries().is_empty()),
                "test width {:?} should wrap the input text",
                layout.width,
            );
            layout.line_boundary(input.buffer.caret(), false)
        });
        assert!(
            expected_home > 0,
            "caret should begin on a wrapped continuation row"
        );
        cx.simulate_keystrokes("home");
        let caret = cx.update(|_, app| input.read(app).buffer.caret());
        assert_eq!(caret, expected_home);
        cx.simulate_keystrokes("shift-end");
        let selection = cx.update(|_, app| input.read(app).buffer.selection.clone());
        assert_eq!(selection, expected_home..wrapped.len());

        let vertical = "abcdefghij\nx\nabcdefghij";
        cx.update(|_, app| {
            root.update(app, |root, _| root.width = px(300.));
            input.update(app, |input, cx| {
                input.reset(vertical.into(), Vec::new(), "abcdefgh".len(), cx)
            });
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("down down");
        let caret = cx.update(|_, app| input.read(app).buffer.caret());
        assert!(
            caret >= "abcdefghij\nx\n".len() + 7,
            "vertical navigation should retain its original horizontal goal after a short line; caret={caret}"
        );
        cx.update(|_, app| {
            input.update(app, |input, cx| {
                input.reset(vertical.into(), Vec::new(), "abcdefgh".len(), cx)
            })
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("shift-down shift-down");
        let selection = cx.update(|_, app| input.read(app).buffer.selection.clone());
        assert_eq!(selection.start, "abcdefgh".len());
        assert!(
            selection.end >= "abcdefghij\nx\n".len() + 7,
            "Shift+Down should retain its original horizontal goal after a short line; selection={selection:?}"
        );
    }
}
