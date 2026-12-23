//! The runtime sources: real Swift files, embedded and written to `Sources/<module>/Runtime`.

use std::collections::BTreeSet;

use veld_codegen::{FileSet, GenDiagnostic};

use crate::util::{HEADER, add_file};

macro_rules! runtime {
    ($($name:literal),+ $(,)?) => {
        /// Every runtime file with its text, sorted by name.
        pub const FILES: &[(&str, &str)] = &[
            $(($name, include_str!(concat!("../runtime/", $name)))),+
        ];
    };
}

runtime!(
    "Boxed.swift",
    "Catalogs.swift",
    "ClientCore.swift",
    "ClientOptions.swift",
    "Json.swift",
    "JsonText.swift",
    "Locked.swift",
    "Page.swift",
    "Pattern.swift",
    "Policies.swift",
    "RuleWalk.swift",
    "Rules.swift",
    "StateMachine.swift",
    "URLSessionTransport.swift",
    "VeldDecimal.swift",
    "VeldError.swift",
    "VeldInstant.swift",
    "VeldSchema.swift",
    "VeldStream.swift",
    "VeldTransport.swift",
    "VeldValue.swift",
    "WsChannel.swift",
);

/// Writes the runtime below `dir`.
///
/// # Errors
/// When a path is taken.
pub fn emit(files: &mut FileSet, dir: &str) -> Result<(), Vec<GenDiagnostic>> {
    for (name, text) in FILES {
        add_file(
            files,
            &format!("{dir}/Runtime/{name}"),
            format!("{HEADER}\n\n{text}"),
        )?;
    }
    Ok(())
}

/// Every name in the runtime that could be a type: an alias of the contract must not hide one.
/// Comments do not count.
#[must_use]
pub fn type_names() -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for (_, text) in FILES {
        for line in text.lines().filter(|l| !l.trim_start().starts_with("//")) {
            let words = line.split(|c: char| !c.is_ascii_alphanumeric() && c != '_');
            out.extend(
                words
                    .filter(|w| w.starts_with(|c: char| c.is_ascii_uppercase()))
                    .map(str::to_string),
            );
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_runtime_file_is_embedded() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/runtime");
        let mut on_disk: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        on_disk.sort();
        let embedded: Vec<&str> = FILES.iter().map(|(n, _)| *n).collect();
        assert_eq!(on_disk, embedded);
    }

    #[test]
    fn the_names_of_the_runtime_are_known() {
        let names = type_names();
        assert!(names.contains("VeldError") && names.contains("Locked"));
    }
}
