//! The JSON written in docs/JOBS.md is what the crate reads and writes.

use gear_addon_live::job::{Record, Request};
use gear_addon_live::wire::{ToApp, ToProgram};
use gear_addon_live::Value;
use serde::{de::DeserializeOwned, Serialize};

/// Reads a value and writes it again: a field the crate does not know, or calls otherwise, is lost.
fn same<T: DeserializeOwned + Serialize>(v: &Value) -> Result<(), String> {
    let read: T = serde_json::from_value(v.clone()).map_err(|e| e.to_string())?;
    let written = serde_json::to_value(read).map_err(|e| e.to_string())?;
    match written == *v {
        true => Ok(()),
        false => Err(format!("{written}")),
    }
}

#[test]
fn the_json_of_the_jobs_page_is_the_crate_s() {
    let page = include_str!("../../../docs/JOBS.md").replace("\r\n", "\n");
    let blocks: Vec<&str> = page.split("```json\n").skip(1).map(|b| b.split("```").next().unwrap()).collect();
    let (mut messages, mut values) = (0, 0);
    for block in blocks {
        if block.starts_with("{\"m\"") {
            for line in block.lines() {
                let v: Value = serde_json::from_str(line).unwrap();
                let (a, b) = (same::<ToProgram>(&v), same::<ToApp>(&v));
                assert!(a.is_ok() || b.is_ok(), "{line}\n{a:?}\n{b:?}");
                messages += 1;
            }
        } else {
            let v: Value = serde_json::from_str(block).unwrap();
            if v.get("record").is_some() {
                same::<Record>(&v).unwrap();
            } else if v.get("gear-job").is_none() {
                same::<Request>(&v).unwrap();
            }
            values += 1;
        }
    }
    assert_eq!((messages, values), (12, 3));
}
