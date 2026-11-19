# Saving files

Tempest keeps text as LF internally. The first newline in the opened file
selects its save format: CRLF if that newline is preceded by CR, otherwise LF.
A file with no newline uses LF. Lone CR characters remain text.

Every save serializes all newlines using that selected format. Mixed LF/CRLF
files therefore become uniform on save, including lines that were not edited.
For example, `a\r\nb\nc` saves as `a\r\nb\r\nc`; `a\nb\r\nc` saves as
`a\nb\nc`. Inserting or deleting text keeps the selected format. Reload adopts
the format of the newly read disk contents. M1 has no line-ending selector.

Save checks the disk modification time and offers Overwrite or Reload when
it differs from the last open/save. Overwrite bypasses that check. A save
writes a temporary file in the destination directory, preserves the original
permissions, syncs the temporary file, and renames it over the destination.
Opening through a symlink saves to its canonical target and preserves the
symlink. A failed staged write leaves the original file intact. Invalid UTF-8
files and read-only definition tabs cannot be saved.
