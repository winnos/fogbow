# Saving files

Tempest keeps text as LF internally. The first newline in the opened file
selects its save format: CRLF if that newline is preceded by CR, otherwise LF.
A file with no newline uses LF. Lone CR characters remain text.

Every save serializes all newlines using that selected format. Mixed LF/CRLF
files therefore become uniform on save, including lines that were not edited.
For example, `a\r\nb\nc` saves as `a\r\nb\r\nc`; `a\nb\r\nc` saves as
`a\nb\nc`. Inserting or deleting text keeps the selected format. Reload adopts
the format of the newly read disk contents. There is no line-ending selector.

When the file was opened with matching `.editorconfig` rules, saving applies
`trim_trailing_whitespace` and `insert_final_newline` to the buffer before
serialization. `trim_trailing_whitespace = true` removes trailing whitespace
from each line, including the unterminated last line; `false` leaves it alone.
`insert_final_newline = true` appends one newline if nonempty text lacks one;
existing terminal newlines remain. It leaves an empty buffer empty (also when
whitespace trimming makes it empty). `false` removes terminal newlines.
Absent or invalid properties leave the respective text unchanged.

Cleanup is one transaction and one undo step, separate from preceding edits.
Undo restores the buffer before cleanup; the bytes already saved on disk stay
as saved until the next save. Read-only, invalid-UTF-8 and large-file documents
skip cleanup. Without applicable rules, saving adds no whitespace or newline
changes beyond the line-ending normalization described above. EditorConfig
`end_of_line`, `charset` and `max_line_length` are ignored: the selected save
format and the existing UTF-8 policy still apply. The rules are resolved when
opening a tab, including in untrusted folders; close and reopen it to pick up
changes to `.editorconfig`.

Save checks the disk modification time and offers Overwrite or Reload when
it differs from the last open/save. Overwrite bypasses that check. A save
writes a temporary file in the destination directory, preserves the original
permissions, syncs the temporary file, and renames it over the destination.
Opening through a symlink saves to its canonical target and preserves the
symlink. A failed staged write leaves the original file intact. Invalid UTF-8
files and read-only definition tabs cannot be saved.
