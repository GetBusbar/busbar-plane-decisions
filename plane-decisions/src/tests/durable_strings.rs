//! THE DURABLE-STRING PIN.

use crate::driven::tail;

#[test]
fn the_crate_is_the_renamed_one() {
    assert_eq!(env!("CARGO_PKG_NAME"), "busbar-plane-decisions");
}

#[test]
fn the_meter_class_stays_the_durable_string() {
    assert_eq!(tail::CLASS_DECISION, "decision");
    assert_eq!(
        tail::BILLABLE_CLASSES[tail::CLASS_DECISION_INDEX as usize].0,
        "decision"
    );
}

#[test]
fn the_class_indexes_name_their_classes() {
    let at = |i: u32| tail::BILLABLE_CLASSES[i as usize].0;
    assert_eq!(at(tail::CLASS_FEE_INDEX), "request");
    assert_eq!(at(tail::CLASS_INPUT_TOKENS_INDEX), "input_tokens");
    assert_eq!(at(tail::CLASS_OUTPUT_TOKENS_INDEX), "output_tokens");
}
