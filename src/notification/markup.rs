// SPDX-License-Identifier: GPL-3.0-only
// Historical source notice (Lawn Compositor SOURCE-NOTICES.txt):
// Copyright 2026 Reion Wong <reionwong@gmail.com>
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file. Original terms: LICENSES/Cutefish-BSD-3-Clause.txt.

//! Bounded, visual-only notification body projection.
//! Adapted from Lawn Compositor 3b2dad0c87e13a240acd3f4da1e8bd651538a321:
//! src/shell/notification/{notification_card,centre_card_content}.rs and
//! Cutefish notification_card.cpp styledTextSpans. Not an HTML engine.
//! There is no href/link/action/image/path field, network, filesystem, handler
//! or renderer here. Decoded text is never reparsed. Never replace the stored
//! raw body with this visual projection.

pub const MAX_BODY_INPUT_BYTES: usize = 64 * 1024;
pub const MAX_BODY_SPANS: usize = 2048;
pub const MAX_BODY_OUTPUT_BYTES: usize = 128 * 1024;
pub const BODY_PREVIEW_LINES: usize = 4;
pub const BODY_DETAIL_LINES: usize = 1000;
const TRUNCATION: &str = "…";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BodySpan {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BodyProjection {
    pub spans: Vec<BodySpan>,
    pub truncated: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProjectionLimits {
    pub input_bytes: usize,
    pub spans: usize,
    pub output_bytes: usize,
    pub lines: usize,
}

impl Default for ProjectionLimits {
    fn default() -> Self {
        Self {
            input_bytes: MAX_BODY_INPUT_BYTES,
            spans: MAX_BODY_SPANS,
            output_bytes: MAX_BODY_OUTPUT_BYTES,
            lines: BODY_PREVIEW_LINES,
        }
    }
}
impl ProjectionLimits {
    pub fn details() -> Self {
        Self {
            lines: BODY_DETAIL_LINES,
            ..Self::default()
        }
    }
    fn bounded(self) -> Self {
        Self {
            input_bytes: self.input_bytes.min(MAX_BODY_INPUT_BYTES),
            spans: self.spans.min(MAX_BODY_SPANS),
            output_bytes: self.output_bytes.min(MAX_BODY_OUTPUT_BYTES),
            lines: self.lines.min(BODY_DETAIL_LINES),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Style {
    bold: bool,
    italic: bool,
    underline: bool,
}
impl Style {
    fn matches(self, span: &BodySpan) -> bool {
        span.bold == self.bold && span.italic == self.italic && span.underline == self.underline
    }
    fn span(self, text: String) -> BodySpan {
        BodySpan {
            text,
            bold: self.bold,
            italic: self.italic,
            underline: self.underline,
        }
    }
}

#[derive(Default)]
struct Counters {
    bold: usize,
    italic: usize,
    underline: usize,
}
impl Counters {
    fn style(&self) -> Style {
        Style {
            bold: self.bold > 0,
            italic: self.italic > 0,
            underline: self.underline > 0,
        }
    }
    fn adjust(&mut self, name: &str, closing: bool, self_closing: bool) {
        // A self-closing style tag does not extend style to following text.
        if self_closing && !closing {
            return;
        }
        let counter = if name.eq_ignore_ascii_case("b") || name.eq_ignore_ascii_case("strong") {
            &mut self.bold
        } else if name.eq_ignore_ascii_case("i") || name.eq_ignore_ascii_case("em") {
            &mut self.italic
        } else if name.eq_ignore_ascii_case("u") {
            &mut self.underline
        } else {
            return;
        };
        if closing {
            *counter = counter.saturating_sub(1);
        } else {
            *counter = counter.saturating_add(1);
        }
    }
}

fn prefix_boundary(text: &str, max: usize) -> usize {
    text.floor_char_boundary(max.min(text.len()))
}

struct Output {
    spans: Vec<BodySpan>,
    bytes: usize,
    breaks: usize,
    limits: ProjectionLimits,
}
impl Output {
    fn new(limits: ProjectionLimits) -> Self {
        Self {
            spans: Vec::new(),
            bytes: 0,
            breaks: 0,
            limits,
        }
    }
    fn push(&mut self, c: char, style: Style) -> bool {
        // Embedded NUL is not a rendered character. Numeric invalid scalars
        // are discarded before reaching this function.
        if c == '\0' {
            return true;
        }
        if self.limits.lines == 0 || c == '\n' && self.breaks >= self.limits.lines.saturating_sub(1)
        {
            return false;
        }
        let size = c.len_utf8();
        if size > self.limits.output_bytes.saturating_sub(self.bytes) {
            return false;
        }
        if let Some(last) = self.spans.last_mut().filter(|span| style.matches(span)) {
            last.text.push(c);
        } else {
            if self.spans.len() >= self.limits.spans {
                return false;
            }
            self.spans.push(style.span(c.to_string()));
        }
        self.bytes += size;
        self.breaks += usize::from(c == '\n');
        true
    }
    fn literal(&mut self, text: &str, style: Style) -> bool {
        text.chars().all(|c| self.push(c, style))
    }
    fn finish(mut self, truncated: bool) -> BodyProjection {
        // Preserve an inert plain ellipsis if the limits admit it. Unlike
        // pre-reserving one span, exact-fit small non-truncated bodies retain
        // their whole budget. Drop only trailing content to make room.
        if truncated
            && self.limits.lines > 0
            && self.limits.spans > 0
            && self.limits.output_bytes >= TRUNCATION.len()
        {
            let target = self.limits.output_bytes - TRUNCATION.len();
            while self.bytes > target {
                let Some(last) = self.spans.last_mut() else {
                    break;
                };
                let keep = prefix_boundary(
                    &last.text,
                    last.text.len().saturating_sub(self.bytes - target),
                );
                self.bytes -= last.text.len() - keep;
                last.text.truncate(keep);
                if last.text.is_empty() {
                    self.spans.pop();
                }
            }
            let plain = Style::default();
            if let Some(last) = self.spans.last_mut().filter(|span| plain.matches(span)) {
                last.text.push_str(TRUNCATION);
            } else {
                if self.spans.len() == self.limits.spans {
                    self.spans.pop();
                }
                self.spans.push(plain.span(TRUNCATION.into()));
            }
        }
        BodyProjection {
            spans: self.spans,
            truncated,
        }
    }
}

/// Find a closing angle outside quotes so a '>' in an inert attribute does
/// not expose the remaining href/src text or create a fake separate tag.
fn tag_end(rest: &str) -> Option<usize> {
    let mut quote = None;
    for (i, &byte) in rest.as_bytes().iter().enumerate().skip(1) {
        match quote {
            Some(q) if q == byte => quote = None,
            Some(_) => (),
            None if matches!(byte, b'\'' | b'"') => quote = Some(byte),
            None if byte == b'>' => return Some(i),
            None => (),
        }
    }
    None
}

enum Entity {
    Character(char),
    Drop,
    Unknown,
}
fn decode_entity(entity: &str) -> Entity {
    let named = match entity {
        "lt" => Some('<'),
        "gt" => Some('>'),
        "amp" => Some('&'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        "nbsp" => Some('\u{a0}'),
        _ => None,
    };
    if let Some(c) = named {
        return Entity::Character(c);
    }
    let Some(number) = entity.strip_prefix('#') else {
        return Entity::Unknown;
    };
    let (digits, radix) = number
        .strip_prefix(['x', 'X'])
        .map_or((number, 10), |hex| (hex, 16));
    if digits.is_empty()
        || !digits.bytes().all(|b| {
            if radix == 16 {
                b.is_ascii_hexdigit()
            } else {
                b.is_ascii_digit()
            }
        })
    {
        return Entity::Unknown;
    }
    // Conversion may neither wrap through u32 nor accept surrogate code
    // points. Invalid well-formed numeric entities are dropped, not converted
    // into a replacement token, executable byte sequence or NUL.
    match u32::from_str_radix(digits, radix)
        .ok()
        .and_then(char::from_u32)
    {
        Some(c) if c != '\0' => Entity::Character(c),
        _ => Entity::Drop,
    }
}

/// Convert bounded markup to display-only styled spans. All tags and
/// attributes are inert; only the pinned style and newline subset affects
/// presentation. Unknown tags are discarded while their following text is
/// retained. A complete-input unmatched '<' preserves the source's literal
/// suffix; a cut input never shows a partial tag or attribute at its boundary.
pub fn project_body(markup: &str, limits: ProjectionLimits) -> BodyProjection {
    let limits = limits.bounded();
    let end = prefix_boundary(markup, limits.input_bytes);
    let input_truncated = end < markup.len();
    let mut rest = &markup[..end];
    let mut output = Output::new(limits);
    let mut counters = Counters::default();
    while let Some(c) = rest.chars().next() {
        if c == '<' {
            let Some(end) = tag_end(rest) else {
                if input_truncated {
                    return output.finish(true);
                }
                let complete = output.literal(rest, counters.style());
                return output.finish(!complete);
            };
            let mut tag = &rest[1..end];
            rest = &rest[end + 1..];
            let closing = tag.starts_with('/');
            if closing {
                tag = &tag[1..];
            }
            let name = tag
                .split(|c: char| c.is_ascii_whitespace() || c == '/')
                .next()
                .unwrap_or_default();
            let self_closing = tag.trim_end().ends_with('/');
            if name.eq_ignore_ascii_case("br")
                || name.eq_ignore_ascii_case("p") && !closing && output.bytes != 0
            {
                if !output.push('\n', counters.style()) {
                    return output.finish(true);
                }
            } else {
                counters.adjust(name, closing, self_closing);
            }
            continue;
        }
        // Source accepts a semicolon only within ten bytes of '&'. This fixed
        // prefix scan makes hostile repeated unterminated entities linear.
        if c == '&'
            && let Some(end) = rest.as_bytes().iter().take(11).position(|b| *b == b';')
        {
            match decode_entity(&rest[1..end]) {
                Entity::Character(c) => {
                    if !output.push(c, counters.style()) {
                        return output.finish(true);
                    }
                    rest = &rest[end + 1..];
                    continue;
                }
                Entity::Drop => {
                    rest = &rest[end + 1..];
                    continue;
                }
                Entity::Unknown => (),
            }
        }
        if !output.push(c, counters.style()) {
            return output.finish(true);
        }
        rest = &rest[c.len_utf8()..];
    }
    output.finish(input_truncated)
}

#[cfg(test)]
#[path = "markup_tests.rs"]
mod tests;
