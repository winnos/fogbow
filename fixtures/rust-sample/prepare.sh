#!/bin/sh
set -eu
cd "$(dirname "$0")"

mkdir -p perf
temporary=$(mktemp perf/.large.rs.XXXXXX)
trap 'rm -f "$temporary"' EXIT
trap 'exit 1' HUP INT TERM

LC_ALL=C awk '
BEGIN {
    print "//! Generated Rust editor performance fixture."
    print "mod typing {"
    print "    pub fn input() {"
    print "        // rust-perf-input"
    print "    }"
    print "}"
    print ""
    for (i = 0; i < 1613; i++) {
        printf "/// A generic rendering module for sample %04d.\n", i
        printf "mod sample_%04d {\n", i
        print "    macro_rules! identity { ($value:expr) => { $value }; }"
        print "    #[derive(Clone, Copy)]"
        print "    pub enum Item<T> { Value(T), Empty }"
        print "    pub trait Render<T> {"
        print "        /// Return a value of the item type."
        print "        fn render(&self, value: T) -> T;"
        print "    }"
        print "    impl<T: Copy> Render<T> for Item<T> {"
        print "        fn render(&self, value: T) -> T {"
        print "            let transform = |item: T| identity!(item);"
        print "            match self {"
        print "                Self::Value(item) => transform(*item),"
        print "                Self::Empty => transform(value),"
        print "            }"
        print "        }"
        print "    }"
        print ""
        print "    #[cfg(test)]"
        print "    mod tests {"
        print "        use super::{Item, Render};"
        print ""
        print "        #[test]"
        print "        fn renders_the_value() {"
        print "            let item = Item::Value(9);"
        print "            assert_eq!(item.render(0), 9);"
        print "        }"
        print "    }"
        print "}"
        print ""
    }
}
' > "$temporary"

mv "$temporary" perf/large.rs
