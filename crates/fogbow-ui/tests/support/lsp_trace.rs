use serde_json::Value;

pub(crate) fn complete_records(contents: &[u8]) -> impl Iterator<Item = Value> + '_ {
    // A live trace can end mid-record, even in the middle of a UTF-8 character.
    contents
        .split_inclusive(|&byte| byte == b'\n')
        .filter(|line| line.ends_with(b"\n"))
        .map(|line| serde_json::from_slice(line).unwrap())
}
