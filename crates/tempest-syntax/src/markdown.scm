(atx_heading heading_content: (inline) @label)
(setext_heading heading_content: (paragraph) @label)

[
  (atx_h1_marker)
  (atx_h2_marker)
  (atx_h3_marker)
  (atx_h4_marker)
  (atx_h5_marker)
  (atx_h6_marker)
  (setext_h1_underline)
  (setext_h2_underline)
  (list_marker_plus)
  (list_marker_minus)
  (list_marker_star)
  (list_marker_dot)
  (list_marker_parenthesis)
  (block_quote_marker)
  (thematic_break)
] @punctuation.special

(fenced_code_block_delimiter) @punctuation.delimiter
(info_string) @type
[(code_fence_content) (indented_code_block) (link_title)] @string
(link_destination) @string.special
(backslash_escape) @escape
