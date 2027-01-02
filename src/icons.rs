//! Monochrome SVG chrome and block glyphs, embedded in the binary.
//!
//! GPUI 0.2 resolves `svg().path(...)` through the app's `AssetSource`, so
//! Quiet's approach (small 18×18 stroke icons tinted by `text_color`) works
//! without touching the filesystem at runtime.

use gpui::{AssetSource, Hsla, Result, SharedString, Styled, Svg, px, svg};
use std::borrow::Cow;

/// Geometry follows Quiet's window chrome: 18×18 grid, 1.5 round strokes.
const ICONS: &[(&str, &str)] = &[
    (
        "icons/minus.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><path d="M3.25 9H14.75" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/></svg>"#,
    ),
    (
        "icons/x.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><path d="M4 4L14 14M14 4L4 14" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/></svg>"#,
    ),
    (
        "icons/copy.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><path d="M2.5 6.75V13.25C2.5 14.35 3.4 15.25 4.5 15.25H11.25" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/><rect x="5.25" y="2.75" width="10" height="9.5" rx="1.5" stroke="currentColor" stroke-width="1.5"/></svg>"#,
    ),
    (
        "icons/expand.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><path d="M11.25 2.75H13.25C14.35 2.75 15.25 3.65 15.25 4.75V6.75M6.75 15.25H4.75C3.65 15.25 2.75 14.35 2.75 13.25V11.25M2.75 6.75V4.75C2.75 3.65 3.65 2.75 4.75 2.75H6.75M15.25 11.25V13.25C15.25 14.35 14.35 15.25 13.25 15.25H11.25" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>"#,
    ),
    (
        "icons/sidebar.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><rect x="1.75" y="2.75" width="14.5" height="12.5" rx="2" stroke="currentColor" stroke-width="1.5"/><path d="M6.5 2.75V15.25" stroke="currentColor" stroke-width="1.5"/></svg>"#,
    ),
    (
        "icons/chevron-left.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><path d="M11.25 3.75L5.75 9L11.25 14.25" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/></svg>"#,
    ),
    (
        "icons/chevron-right.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><path d="M6.75 3.75L12.25 9L6.75 14.25" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/></svg>"#,
    ),
    (
        "icons/plus.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><path d="M9 3.25V14.75M3.25 9H14.75" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/></svg>"#,
    ),
    (
        "icons/grip-vertical.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="currentColor"><circle cx="6.5" cy="5" r="1.15"/><circle cx="11.5" cy="5" r="1.15"/><circle cx="6.5" cy="9" r="1.15"/><circle cx="11.5" cy="9" r="1.15"/><circle cx="6.5" cy="13" r="1.15"/><circle cx="11.5" cy="13" r="1.15"/></svg>"#,
    ),
    (
        "icons/type.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><path d="M3.25 4.5V3.5H14.75V4.5M9 3.5V14.5M6.5 14.5H11.5" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>"#,
    ),
    (
        "icons/heading-1.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><path d="M2.75 4V14M8.25 4V14M2.75 9H8.25M12.25 7.25L13.75 6V14" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>"#,
    ),
    (
        "icons/heading-2.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><path d="M2.75 4V14M8.25 4V14M2.75 9H8.25M11.5 7.25C11.5 6.45 12.15 6 13 6C14 6 14.75 6.6 14.75 7.5C14.75 8.6 11.5 11.6 11.5 14H15" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/></svg>"#,
    ),
    (
        "icons/heading-3.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><path d="M2.5 4V14M8 4V14M2.5 9H8M11.25 6.5H14.25L12.5 9.25C13.85 8.9 15 9.7 15 11C15 12.5 13.9 13.5 12.3 13.5C11.7 13.5 11.2 13.35 10.9 13.1" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/></svg>"#,
    ),
    (
        "icons/list.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><circle cx="3.25" cy="5" r="0.9" fill="currentColor"/><circle cx="3.25" cy="9" r="0.9" fill="currentColor"/><circle cx="3.25" cy="13" r="0.9" fill="currentColor"/><path d="M6.5 5H15M6.5 9H15M6.5 13H15" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/></svg>"#,
    ),
    (
        "icons/list-ordered.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><path d="M2.5 4H3.75V7M2.5 7H4.25M2.5 9.5H4.25C2.25 10.25 2.25 12.75 4.5 12.25M2.5 14H4.5" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"/><path d="M7.5 5H15M7.5 9H15M7.5 13H15" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/></svg>"#,
    ),
    (
        "icons/todo.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><rect x="2.5" y="2.5" width="5" height="5" rx="1.2" stroke="currentColor" stroke-width="1.4"/><rect x="2.5" y="10.5" width="5" height="5" rx="1.2" stroke="currentColor" stroke-width="1.4"/><path d="M3.75 5L4.5 5.75L6.25 3.75M10.5 5H15.5M10.5 13H15.5" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/></svg>"#,
    ),
    (
        "icons/quote.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><path d="M3.25 4.5H8V9H5.75C5.75 10.7 6.45 11.5 8 11.75M10.25 4.5H15V9H12.75C12.75 10.7 13.45 11.5 15 11.75" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/></svg>"#,
    ),
    (
        "icons/code.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><path d="M6.25 5.25L2.75 9L6.25 12.75M11.75 5.25L15.25 9L11.75 12.75M10 3.75L8 14.25" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>"#,
    ),
    (
        "icons/divider.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><path d="M2.5 9H15.5" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/></svg>"#,
    ),
    (
        "icons/callout.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><rect x="2.5" y="2.5" width="13" height="13" rx="2.5" stroke="currentColor" stroke-width="1.4"/><path d="M9 5.75V9.75M9 12.25V12.4" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/></svg>"#,
    ),
    (
        "icons/doc.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><path d="M4.5 2.5H10L14 6.5V14.5C14 15.05 13.55 15.5 13 15.5H4.5C3.95 15.5 3.5 15.05 3.5 14.5V3.5C3.5 2.95 3.95 2.5 4.5 2.5Z" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"/><path d="M10 2.5V6.5H14" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"/></svg>"#,
    ),
    (
        "icons/table.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><rect x="2.5" y="3.5" width="13" height="11" rx="1.5" stroke="currentColor" stroke-width="1.4"/><path d="M2.5 7.5H15.5M2.5 11.5H15.5M7.5 3.5V14.5" stroke="currentColor" stroke-width="1.3"/></svg>"#,
    ),
    (
        "icons/image.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><rect x="2.5" y="3.5" width="13" height="11" rx="1.5" stroke="currentColor" stroke-width="1.4"/><circle cx="6.5" cy="7" r="1.1" fill="currentColor"/><path d="M3.5 13.25L7 9.5L9.5 12L11.75 10L14.5 13" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"/></svg>"#,
    ),
    (
        "icons/folder.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><path d="M2.25 5.25C2.25 4.15 3.15 3.25 4.25 3.25H6.9L8.6 5.25H13.75C14.85 5.25 15.75 6.15 15.75 7.25V12.75C15.75 13.85 14.85 14.75 13.75 14.75H4.25C3.15 14.75 2.25 13.85 2.25 12.75V5.25Z" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"/></svg>"#,
    ),
    (
        "icons/more-horizontal.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="currentColor"><circle cx="4.5" cy="9" r="1.3"/><circle cx="9" cy="9" r="1.3"/><circle cx="13.5" cy="9" r="1.3"/></svg>"#,
    ),
    (
        "icons/eye.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><path d="M9 11.75A2.75 2.75 0 1 0 9 6.25A2.75 2.75 0 1 0 9 11.75Z" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/><path d="M15.9557 7.88669C16.3481 8.57939 16.3481 9.42049 15.9557 10.1132C15.0087 11.7849 12.7944 14.4999 9 14.4999C5.2056 14.4999 2.9912 11.7849 2.0443 10.1132C1.6519 9.42049 1.6519 8.57939 2.0443 7.88669C2.9913 6.21499 5.2056 3.5 9 3.5C12.7944 3.5 15.0088 6.21499 15.9557 7.88669Z" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>"#,
    ),
    (
        "icons/export.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><path d="M15.16 6.25H11.75C11.198 6.25 10.75 5.802 10.75 5.25V1.852" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/><path d="M7 8.5L9.25 10.75L7 13" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/><path d="M5.75 16.25H13.188C14.281 16.25 15.172 15.3716 15.188 14.2778L15.25 6.6643C15.25 6.3989 15.145 6.1445 14.957 5.957L11.043 2.0427C10.855 1.8552 10.601 1.75 10.336 1.75H5.75C4.646 1.75 3.75 2.6455 3.75 3.75V7.75" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/><path d="M9 10.75H4C3.0335 10.75 2.25 11.5335 2.25 12.5C2.25 13.4665 3.0335 14.25 4 14.25" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>"#,
    ),
    (
        "icons/page-width.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><path d="M5 12.25L1.75 9L5 5.75M1.75 9H7.25M13 5.75L16.25 9L13 12.25M16.25 9H10.75" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>"#,
    ),
    (
        "icons/columns-2.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><rect x="2.5" y="3.5" width="13" height="11" rx="1.5" stroke="currentColor" stroke-width="1.4"/><path d="M9 3.5V14.5" stroke="currentColor" stroke-width="1.4"/></svg>"#,
    ),
    (
        "icons/caret-right.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><path d="M6.75 4.5L12.25 9L6.75 13.5" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>"#,
    ),
    (
        "icons/caret-down.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><path d="M4.5 6.75L9 12.25L13.5 6.75" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>"#,
    ),
    (
        "icons/lock.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><rect x="4" y="8" width="10" height="7" rx="1.8" stroke="currentColor" stroke-width="1.4"/><path d="M6.25 8V6.25C6.25 4.65 7.45 3.5 9 3.5C10.55 3.5 11.75 4.65 11.75 6.25V8" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/></svg>"#,
    ),
    (
        "icons/clock.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><circle cx="9" cy="9" r="6.25" stroke="currentColor" stroke-width="1.4"/><path d="M9 5.25V9L11.75 10.75" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/></svg>"#,
    ),
    (
        "icons/smile.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><circle cx="9" cy="9" r="6.25" stroke="currentColor" stroke-width="1.4"/><circle cx="6.75" cy="7.5" r="0.8" fill="currentColor"/><circle cx="11.25" cy="7.5" r="0.8" fill="currentColor"/><path d="M6.2 10.4C6.9 12.3 8 13.2 9 13.2C10 13.2 11.1 12.3 11.8 10.4" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/></svg>"#,
    ),
    (
        "icons/todo-check.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><polyline points="2.75 9.25 6.75 14.25 15.25 3.75" fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="1.5"/></svg>"#,
    ),
    (
        "icons/link.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><path d="M7.5 10.5L10.5 7.5M6.75 12.25L5.5 13.5C4.4 14.6 2.6 14.6 1.5 13.5C0.4 12.4 0.4 10.6 1.5 9.5L3.5 7.5M11.25 5.75L12.5 4.5C13.6 3.4 15.4 3.4 16.5 4.5C17.6 5.6 17.6 7.4 16.5 8.5L14.5 10.5" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/></svg>"#,
    ),
    (
        "icons/palette.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><path d="M9 2.75C5.55 2.75 2.75 5.55 2.75 9C2.75 12.45 5.55 15.25 9 15.25C9.7 15.25 10.25 14.7 10.25 14C10.25 13.65 10.12 13.35 9.9 13.1C9.7 12.88 9.6 12.62 9.6 12.32C9.6 11.65 10.12 11.15 10.8 11.15H12.15C13.85 11.15 15.25 9.75 15.25 8.15C15.25 5.15 12.45 2.75 9 2.75Z" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"/><circle cx="5.75" cy="9.9" r="0.9" fill="currentColor"/><circle cx="7.3" cy="6.9" r="0.9" fill="currentColor"/><circle cx="10.4" cy="6.4" r="0.9" fill="currentColor"/></svg>"#,
    ),
    (
        "icons/trash.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><path d="M3.25 5.25H14.75M7 5.25V3.9C7 3.55 7.3 3.25 7.65 3.25H10.35C10.7 3.25 11 3.55 11 3.9V5.25M4.75 5.25L5.45 14C5.5 14.6 6 15.05 6.6 15.05H11.4C12 15.05 12.5 14.6 12.55 14L13.25 5.25M7.5 8V12.1M10.5 8V12.1" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/></svg>"#,
    ),
    (
        "icons/swap.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><path d="M3.25 6.5H14.75M12.25 4L14.75 6.5L12.25 9M14.75 11.5H3.25M5.75 9L3.25 11.5L5.75 14" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/></svg>"#,
    ),
    (
        "icons/plus-square.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><rect x="2.75" y="2.75" width="12.5" height="12.5" rx="2.2" stroke="currentColor" stroke-width="1.4"/><path d="M9 5.9V12.1M5.9 9H12.1" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/></svg>"#,
    ),
    (
        "icons/fill.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><rect x="2.75" y="2.75" width="12.5" height="12.5" rx="2.2" stroke="currentColor" stroke-width="1.4"/><path d="M2.75 11.25H15.25V12.8C15.25 14.15 14.15 15.25 12.8 15.25H5.2C3.85 15.25 2.75 14.15 2.75 12.8V11.25Z" fill="currentColor"/></svg>"#,
    ),
    (
        "icons/toggle.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><rect x="2.75" y="3.5" width="12.5" height="11" rx="2.2" stroke="currentColor" stroke-width="1.4"/><path d="M7.25 6.75L10.25 9L7.25 11.25" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/></svg>"#,
    ),
    (
        "icons/file-plus.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><path d="M4.5 2.5H10L14 6.5V14.5C14 15.05 13.55 15.5 13 15.5H4.5C3.95 15.5 3.5 15.05 3.5 14.5V3.5C3.5 2.95 3.95 2.5 4.5 2.5Z" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"/><path d="M10 2.5V6.5H14" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"/><path d="M8.75 9.4V12.9M7.05 11.15H10.45" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/></svg>"#,
    ),
    (
        "icons/pencil.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><path d="M3.2 14.8L3.9 11.5L11.7 3.7C12.2 3.2 13 3.2 13.5 3.7L14.3 4.5C14.8 5 14.8 5.8 14.3 6.3L6.5 14.1L3.2 14.8Z" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"/><path d="M10.5 4.9L13.1 7.5" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/></svg>"#,
    ),
    (
        "icons/star.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><path d="M9 2.6L11 6.9L15.6 7.5L12.2 10.7L13.1 15.3L9 13L4.9 15.3L5.8 10.7L2.4 7.5L7 6.9L9 2.6Z" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"/></svg>"#,
    ),
    (
        "icons/pin.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><path d="M7.25 3.2H10.75L10.25 6.4C10.2 6.9 10.35 7.3 10.7 7.6L11.35 8.2C11.7 8.5 11.85 8.9 11.85 9.4V10.3H6.15V9.4C6.15 8.9 6.3 8.5 6.65 8.2L7.3 7.6C7.65 7.3 7.8 6.9 7.75 6.4L7.25 3.2Z" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"/><path d="M9 10.3V15.4" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/></svg>"#,
    ),
    (
        "icons/arrow-up.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><path d="M9 14.5V4M4.7 8.3L9 4L13.3 8.3" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>"#,
    ),
    (
        "icons/arrow-down.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><path d="M9 3.5V14M4.7 9.7L9 14L13.3 9.7" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>"#,
    ),
    (
        "icons/indent.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><path d="M3 4.5H15M3 13.5H15M8.4 9H15M3.4 6.8L5.6 9L3.4 11.2" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/></svg>"#,
    ),
    (
        "icons/outdent.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><path d="M3 4.5H15M3 13.5H15M9.6 9H15M5.9 6.8L3.7 9L5.9 11.2" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/></svg>"#,
    ),
    (
        "icons/settings.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><circle cx="9" cy="9" r="2.35" stroke="currentColor" stroke-width="1.4"/><path d="M9 2.8V4.5M9 13.5V15.2M2.8 9H4.5M13.5 9H15.2M4.6 4.6L5.8 5.8M12.2 12.2L13.4 13.4M13.4 4.6L12.2 5.8M5.8 12.2L4.6 13.4" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/></svg>"#,
    ),
    (
        "icons/search.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><circle cx="8" cy="8" r="4.5" stroke="currentColor" stroke-width="1.5"/><path d="M11.4 11.4L15.2 15.2" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/></svg>"#,
    ),
    (
        "icons/note.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><path d="M4.5 2.75H10.5L13.75 6V14.25C13.75 14.8 13.3 15.25 12.75 15.25H4.5C3.95 15.25 3.5 14.8 3.5 14.25V3.75C3.5 3.2 3.95 2.75 4.5 2.75Z" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"/><path d="M6.2 8.5H11.2M6.2 11.4H9.6" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/></svg>"#,
    ),
    (
        "icons/undo.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><path d="M4.8 7.2H11C13.1 7.2 14.7 8.8 14.7 10.8C14.7 12.8 13.1 14.4 11 14.4H7.4" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/><path d="M7.4 4.2L4.3 7.2L7.4 10.2" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/></svg>"#,
    ),
    (
        "icons/board.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><rect x="2.25" y="2.5" width="5" height="4" rx="1" stroke="currentColor" stroke-width="1.35"/><rect x="10.75" y="2.5" width="5" height="4" rx="1" stroke="currentColor" stroke-width="1.35"/><rect x="6.5" y="11.5" width="5" height="4" rx="1" stroke="currentColor" stroke-width="1.35"/><path d="M7.25 4.5H10.75M4.5 6.5L8 11.5M13.5 6.5L10 11.5" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/></svg>"#,
    ),
    (
        "icons/sort.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><path d="M6.25 14.25V3.75M3.5 6.5L6.25 3.75L9 6.5M11.75 3.75V14.25M9 11.5L11.75 14.25L14.5 11.5" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>"#,
    ),
    (
        "icons/check-square.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><rect x="2.75" y="2.75" width="12.5" height="12.5" rx="2.2" stroke="currentColor" stroke-width="1.4"/><path d="M5.75 9.25L8 11.5L12.25 6.75" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>"#,
    ),
    (
        "icons/terminal.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><rect x="2.25" y="3" width="13.5" height="12" rx="2" stroke="currentColor" stroke-width="1.4"/><path d="M5.75 7L8.25 9L5.75 11M9.75 11.25H12.25" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/></svg>"#,
    ),
    (
        "icons/outline.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><path d="M8 4.25H15.25M10.25 9H15.25M10.25 13.75H15.25" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/><path d="M2.75 4.25H3.75M5.5 9H6.5M5.5 13.75H6.5" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/><path d="M3.25 5.4V8.4H5.5M6.25 10.15V13H8.25" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" stroke-linejoin="round" opacity=".55"/></svg>"#,
    ),
    (
        "icons/square.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><path d="M3 6.5C3 4.57 4.57 3 6.5 3H11.5C13.43 3 15 4.57 15 6.5V11.5C15 13.43 13.43 15 11.5 15H6.5C4.57 15 3 13.43 3 11.5V6.5Z" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"/></svg>"#,
    ),
    (
        "icons/circle.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><circle cx="9" cy="9" r="6.1" stroke="currentColor" stroke-width="1.4"/></svg>"#,
    ),
    (
        "icons/diamond.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><path d="M9 2.5L15.5 9L9 15.5L2.5 9L9 2.5Z" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"/></svg>"#,
    ),
    (
        "icons/connect.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><circle cx="4" cy="9" r="1.9" stroke="currentColor" stroke-width="1.4"/><circle cx="14" cy="9" r="1.9" stroke="currentColor" stroke-width="1.4"/><path d="M6 9H12" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/></svg>"#,
    ),
    (
        "icons/bind.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><path d="M9.25 2.75H4.75C3.65 2.75 2.75 3.65 2.75 4.75V13.25C2.75 14.35 3.65 15.25 4.75 15.25H11.75C12.85 15.25 13.75 14.35 13.75 13.25V9.5" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"/><path d="M7.4 10.6L14.5 3.5M10.5 3.5H14.5V7.5" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/></svg>"#,
    ),
    (
        "icons/line-dashed.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><path d="M2.5 9H4.6M7 9H9.6M12 9H15.5" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/></svg>"#,
    ),
    (
        "icons/arrow-right.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><path d="M2.75 9H15.25M10.75 4.5L15.25 9L10.75 13.5" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>"#,
    ),
    (
        "icons/external-link.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><path d="M7.5 3H4.75C3.65 3 2.75 3.9 2.75 5V13.25C2.75 14.35 3.65 15.25 4.75 15.25H13C14.1 15.25 15 14.35 15 13.25V10.5" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/><path d="M10.25 2.75H15.25V7.75M15.25 2.75L8.5 9.5" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/></svg>"#,
    ),
    (
        "icons/zap.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><path d="M9.9 2.5L4.6 10.1H8.6L8.1 15.5L13.4 7.9H9.4L9.9 2.5Z" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"/></svg>"#,
    ),
    (
        "icons/keyboard.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><rect x="1.9" y="4.5" width="14.2" height="9" rx="1.8" stroke="currentColor" stroke-width="1.4"/><path d="M4.6 7.4H4.7M7.1 7.4H7.2M9.6 7.4H9.7M12.1 7.4H12.2M13.9 7.4H14M4.6 10.2H4.7M13.9 10.2H14M6.8 10.6H11.2" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/></svg>"#,
    ),
    (
        "icons/database.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><ellipse cx="9" cy="4.4" rx="6.1" ry="2.15" stroke="currentColor" stroke-width="1.4"/><path d="M2.9 4.4V13.6C2.9 14.8 5.6 15.75 9 15.75C12.4 15.75 15.1 14.8 15.1 13.6V4.4" stroke="currentColor" stroke-width="1.4"/><path d="M2.9 9C2.9 10.2 5.6 11.15 9 11.15C12.4 11.15 15.1 10.2 15.1 9" stroke="currentColor" stroke-width="1.4"/></svg>"#,
    ),
    (
        "icons/info.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18" fill="none"><circle cx="9" cy="9" r="6.25" stroke="currentColor" stroke-width="1.4"/><path d="M9 8.4V12.1" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/><circle cx="9" cy="6.1" r="0.85" fill="currentColor"/></svg>"#,
    ),
];

/// In-memory asset source for the app and the UI test harness alike.
pub(crate) struct QuireAssets;

impl AssetSource for QuireAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        Ok(ICONS
            .iter()
            .find(|(name, _)| *name == path)
            .map(|(_, svg)| Cow::Borrowed(svg.as_bytes())))
    }

    fn list(&self, prefix: &str) -> Result<Vec<SharedString>> {
        Ok(ICONS
            .iter()
            .filter(|(name, _)| name.starts_with(prefix))
            .map(|(name, _)| SharedString::from((*name).to_owned()))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caret_down_is_embedded_for_collapsible_sections() {
        assert!(
            QuireAssets
                .load("icons/caret-down.svg")
                .expect("the icon asset source is infallible")
                .is_some(),
            "the task heading's expanded state must paint a caret, not an empty SVG"
        );
    }
}

/// A monochrome glyph tinted with `color`, sized `size` on both axes.
pub(crate) fn icon(name: &str, size: f32, color: Hsla) -> Svg {
    svg()
        .path(SharedString::from(format!("icons/{name}.svg")))
        .w(px(size))
        .h(px(size))
        .flex_none()
        .text_color(color)
}

/// The type glyph shown in a block's hover handle (Quiet's `kind_icon`).
pub(crate) fn block_kind_icon(kind: quire_core::core::types::BlockKind, color: Hsla) -> Svg {
    icon(block_kind_icon_name(kind), 12., color)
}

/// Asset name of the glyph that stands for a block kind, shared by the hover
/// handle and the block menu's quick-type grid.
pub(crate) fn block_kind_icon_name(kind: quire_core::core::types::BlockKind) -> &'static str {
    use quire_core::core::types::BlockKind as K;
    match kind {
        K::Paragraph => "type",
        K::Heading1 => "heading-1",
        K::Heading2 => "heading-2",
        K::Heading3 => "heading-3",
        K::Bullet => "list",
        K::Numbered => "list-ordered",
        K::Todo => "todo",
        K::Quote => "quote",
        K::Code => "code",
        K::Divider => "divider",
        K::Callout => "callout",
        K::Page | K::Toc => "doc",
        K::Link | K::Embed => "link",
        K::Toggle => "toggle",
        K::Image => "image",
        K::File => "doc",
        K::Table | K::Database => "table",
        K::Columns | K::Column => "columns-2",
        K::Math => "code",
        K::TableCell | K::Synced => "type",
    }
}
