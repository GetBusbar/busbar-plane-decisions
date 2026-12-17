// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! The model listing's body, written into a fixed block through the plane sink.

use super::*;
use busbar_plugin_sdk::plane::tag;
use busbar_plugin_sdk::records::{Fixed, Records, record_size};

/// A fixed block as a plane sink.
struct Block<'a>(Fixed<'a>);

impl<'a> Sink for Block<'a> {
    type W = Fixed<'a>;
    fn w(&mut self) -> &mut Fixed<'a> {
        &mut self.0
    }
}

fn assert_body(settings: &[u8], names: &[&str], expected: &[u8]) {
    let catalog = crate::cold::catalog(settings);
    let size = record_size(expected.len()).unwrap();
    let mut bytes = vec![0; size];
    let mut short = Block(Fixed::new(&mut bytes[..size - 1]));
    assert!(write_body(&mut short, &catalog, names.iter().copied(), &mut Vec::new()).is_err());
    assert!(short.0.is_empty());

    let mut out = Block(Fixed::new(&mut bytes));
    write_body(&mut out, &catalog, names.iter().copied(), &mut Vec::new()).unwrap();
    let mut records = Records::new(out.0.as_bytes());
    let record = records.next().unwrap().unwrap();
    assert_eq!(record.tag, tag::BODY);
    assert_eq!(record.body, expected);
    assert!(records.next().is_none());
}

#[test]
fn a_model_is_its_name_description_and_release_date() {
    let settings =
        br#"{"catalog":{"m":{"description":"A \"model\".","release_date":"2026-09-15"}}}"#;
    assert_body(
        settings,
        &["m"],
        br#"{"models":[{"name":"m","description":"A \"model\".","release_date":"2026-09-15"}]}"#,
    );
}

#[test]
fn a_model_with_no_entry_is_listed_with_empty_strings() {
    assert_body(
        b"{}",
        &["m", "n"],
        br#"{"models":[{"name":"m","description":"","release_date":""},{"name":"n","description":"","release_date":""}]}"#,
    );
    assert_body(b"", &[], br#"{"models":[]}"#);
}

#[test]
fn repeated_grants_use_the_last_entry_and_canonical_string_spelling() {
    let settings = br#"{"catalog":{"m\"":{},"\u006d\"":{"description":"old","description":"\u0041\/\u000A","release_date":false}}}"#;
    assert_body(
        settings,
        &["m\"", "z", "m\""],
        br#"{"models":[{"name":"m\"","description":"A/\n","release_date":""},{"name":"z","description":"","release_date":""},{"name":"m\"","description":"A/\n","release_date":""}]}"#,
    );
}
