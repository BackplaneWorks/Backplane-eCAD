use super::*;
use core::prelude::v1::test;

#[test]
fn keys_and_names_reach_the_tool() {
    assert_eq!(while_spreading("e"), Some(Command::SpreadDistance(None)));
    assert_eq!(while_spreading("]"), Some(Command::SpreadDistance(Some(true))));
    assert_eq!(while_spreading("["), Some(Command::SpreadDistance(Some(false))));
    assert_eq!(while_spreading("r"), None);
}
