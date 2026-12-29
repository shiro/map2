//! Sends the calls into Python that src/python_calls.rs guards through its wrappers.

use std::fs;

const WRAPPERS: &str = "src/python_calls.rs";

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={WRAPPERS}");
    let source = fs::read_to_string(WRAPPERS).expect(WRAPPERS);
    let (_, list) = source.split_once("guarded! {").expect("the list of wrappers");
    for line in list.lines() {
        let Some((name, _)) = line.trim().strip_prefix("fn ").and_then(|rest| rest.split_once('(')) else { continue };
        // calls of `name` go to `__wrap_name`, those of `__real_name` to Python; only for the extension module: the
        // unit tests have no wrappers
        println!("cargo:rustc-cdylib-link-arg=-Wl,--wrap={name}");
    }
}
