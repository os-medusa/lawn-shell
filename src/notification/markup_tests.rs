// SPDX-License-Identifier: GPL-3.0-only
// Causal fixtures adapted from the pinned Lawn Compositor notification_card.rs
// and original Cutefish notification_card.cpp styledTextSpans subsets.
use super::*;

fn plain(projection: &BodyProjection) -> String {
    projection
        .spans
        .iter()
        .map(|span| span.text.as_str())
        .collect()
}

fn limits(input: usize, spans: usize, output: usize, lines: usize) -> ProjectionLimits {
    ProjectionLimits {
        input_bytes: input,
        spans,
        output_bytes: output,
        lines,
    }
}

fn default_projection(markup: &str) -> BodyProjection {
    project_body(markup, ProjectionLimits::default())
}

fn style(text: &str, bold: bool, italic: bool, underline: bool) -> BodySpan {
    BodySpan {
        text: text.into(),
        bold,
        italic,
        underline,
    }
}

#[test]
fn source_subset_nested_styles_hard_breaks_and_case() {
    let result =
        default_projection("<P><B>bold <i>both</i></B> plain<BR/>x<p><em>it</em><u>u</u></p>");
    assert!(!result.truncated);
    assert_eq!(
        result.spans,
        [
            style("bold ", true, false, false),
            style("both", true, true, false),
            style(" plain\nx\n", false, false, false),
            style("it", false, true, false),
            style("u", false, false, true),
        ]
    );
}

#[test]
fn nested_alias_counters_and_unmatched_closes_stay_bounded() {
    let result =
        default_projection("</b><b>x<strong>y</strong>z</b><i>i<em>e</em>m</i></u><b/>plain");
    assert_eq!(
        result.spans,
        [
            style("xyz", true, false, false),
            style("iem", false, true, false),
            style("plain", false, false, false),
        ]
    );
}

#[test]
fn named_and_numeric_entities_are_decoded_once() {
    let result = default_projection(
        "<b>&lt; &gt; &amp; &quot; &apos; &nbsp; &#65; &#x1F41F;</b>&lt;b&gt;&unknown;",
    );
    assert_eq!(
        result.spans,
        [
            style("< > & \" ' \u{a0} A 🐟", true, false, false),
            style("<b>&unknown;", false, false, false),
        ]
    );
}

#[test]
fn invalid_scalars_drop_and_malformed_entities_remain_literal() {
    let result =
        default_projection("a&#xD800;&#xDFFF;&#1114112;&#99999999;&#0;\0b&#xZZ;&#-1;&#; &noend");
    assert_eq!(plain(&result), "ab&#xZZ;&#-1;&#; &noend");
    assert!(!result.truncated);
    // Semicolon only within ten bytes of '&', as in the pinned source.
    assert_eq!(plain(&default_projection("&#1234567890;")), "&#1234567890;");
}

#[test]
fn anchors_and_unknown_tags_have_only_inert_child_text() {
    let result = default_projection(
        "<a href=\"file:///fixture?x=>\"><b>Open</b></a><img src='https://example.invalid/pixel'><script>literal</script><unknown onload='run'> child</unknown>",
    );
    assert_eq!(
        result.spans,
        [
            style("Open", true, false, false),
            style("literal child", false, false, false),
        ]
    );
    assert!(!result.truncated);
    assert!(!plain(&result).contains("file://"));
    assert!(!plain(&result).contains("https://"));
}

#[test]
fn incomplete_tag_is_literal_unless_input_budget_cut_it() {
    let whole = default_projection("hello <broken no end &amp;");
    assert_eq!(plain(&whole), "hello <broken no end &amp;");
    assert!(!whole.truncated);
    let cut = project_body(
        "hello <a href='untrusted'>visible</a>",
        limits(12, 8, 64, 4),
    );
    assert!(cut.truncated);
    assert_eq!(plain(&cut), "hello …");
}

#[test]
fn utf8_input_and_output_limits_keep_only_complete_scalars() {
    let input = project_body("abc🐟x", limits(5, 8, 64, 4));
    assert!(input.truncated);
    assert_eq!(plain(&input), "abc…");
    let output = project_body("abcéxy", limits(64, 8, 6, 4));
    assert!(output.truncated);
    assert_eq!(plain(&output), "abc…");
    assert!(plain(&output).len() <= 6);
    let low = project_body("🐟", limits(64, 8, 2, 4));
    assert!(low.truncated);
    assert!(plain(&low).is_empty());
}

#[test]
fn span_budget_is_bounded_and_truncation_marker_is_plain() {
    let result = project_body("<b>one</b><i>two</i><u>three</u>", limits(64, 2, 64, 4));
    assert!(result.truncated);
    assert_eq!(
        result.spans,
        [
            style("one", true, false, false),
            style("…", false, false, false)
        ]
    );
    let exact = project_body("<b>one</b>", limits(64, 1, 64, 4));
    assert!(!exact.truncated);
    assert_eq!(exact.spans, [style("one", true, false, false)]);
}

#[test]
fn explicit_lines_are_cut_before_shape_and_paragraph_initial_has_no_break() {
    let result = project_body("<p>row1<p>row2<br>row3\nrow4<br>row5", limits(64, 8, 64, 4));
    assert!(result.truncated);
    assert_eq!(plain(&result), "row1\nrow2\nrow3\nrow4…");
    assert_eq!(plain(&result).lines().count(), 4);
}

#[test]
fn zero_limits_and_hard_ceiling_do_not_create_unbounded_output() {
    for budget in [
        limits(0, 0, 0, 0),
        limits(4, 0, 10, 4),
        limits(4, 10, 0, 4),
        limits(4, 10, 10, 0),
    ] {
        let result = project_body("body", budget);
        assert!(result.truncated);
        assert!(result.spans.is_empty());
    }
    let text = "<b>x</b>y".repeat(20_000);
    let result = project_body(
        &text,
        limits(usize::MAX, usize::MAX, usize::MAX, usize::MAX),
    );
    assert!(result.truncated);
    assert!(result.spans.len() <= MAX_BODY_SPANS);
    assert!(plain(&result).len() <= MAX_BODY_OUTPUT_BYTES);
}

#[test]
fn adversarial_entity_and_tag_runs_remain_bounded_without_recursion() {
    let markup = "&".repeat(40_000) + &"<i>".repeat(6_000) + "tail";
    let result = project_body(&markup, ProjectionLimits::details());
    assert!(!result.truncated);
    assert_eq!(plain(&result).len(), 40_004);
    assert_eq!(result.spans.len(), 2);
    assert!(result.spans[1].italic);
}
