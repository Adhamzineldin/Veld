//! The runtime: real Kotlin files, embedded, with the parts a contract does not need left out.

use veld_codegen::{FileSet, GenDiagnostic, gate_regions};
use veld_ir::Feature;

use crate::names::HEADER;
use crate::tree::{Tree, path};

/// The package the embedded files declare; the runtime of the target replaces it.
const SOURCE_PACKAGE: &str = "dev.veld.runtime";
/// Stands for the default of `ClientOptions.validate`.
const VALIDATE: &str = "VELD_VALIDATE";

macro_rules! runtime_files {
    ($($name:literal: $when:expr),* $(,)?) => {
        /// The name of every runtime file, when it is needed, and its source.
        const FILES: &[(&str, fn(&Parts) -> bool, &str)] = &[
            $(($name, $when, include_str!(concat!("../runtime/", $name, ".kt")))),*
        ];
    };
}

runtime_files!(
    "Client": |_| true,
    "ClientCore": |_| true,
    "Codecs": |_| true,
    "Errors": |_| true,
    "Json": |_| true,
    "Messages": |p| p.messages,
    "OkHttpTransport": |p| p.okhttp,
    "Reconnect": |p| p.sse || p.ws,
    "Rules": |p| p.rules,
    "Schema": |_| true,
    "Sse": |p| p.sse,
    "Transport": |_| true,
    "Values": |_| true,
    "WebSocket": |p| p.ws,
    "Wire": |_| true,
);

/// What the services use of the runtime.
#[derive(Debug, Clone, Copy)]
pub struct Parts {
    pub rules: bool,
    pub messages: bool,
    pub sse: bool,
    pub ws: bool,
    pub version: bool,
    pub okhttp: bool,
}

impl Parts {
    #[must_use]
    pub fn of(tree: &Tree<'_>, okhttp: bool) -> Self {
        let features = tree.ir.features_used(&tree.services);
        Self {
            rules: tree.rules,
            messages: tree.messages,
            sse: features.contains(&Feature::StreamingSse),
            ws: features.contains(&Feature::StreamingWs),
            version: tree.endpoints().any(|ep| ep.rules.version.is_some()),
            okhttp,
        }
    }

    fn enabled(&self, region: &str) -> bool {
        match region {
            "rules" => self.rules,
            "no_rules" => !self.rules,
            "sse" => self.sse,
            "ws" => self.ws,
            "no_ws" => !self.ws,
            "ws_rules" => self.ws && self.rules,
            "version" => self.version,
            "okhttp" => self.okhttp,
            "no_okhttp" => !self.okhttp,
            _ => false,
        }
    }
}

/// Adds the runtime of `tree` to `files`.
pub fn emit(
    files: &mut FileSet,
    tree: &Tree<'_>,
    parts: &Parts,
    validate: bool,
) -> Result<(), Vec<GenDiagnostic>> {
    let package = tree.runtime();
    let internal = |text: String| vec![GenDiagnostic::new("E0899", text)];
    for (name, wanted, source) in FILES {
        if !wanted(parts) {
            continue;
        }
        // A checkout may have CRLF endings; the output never does.
        let source = source.replace("\r\n", "\n");
        let text = gate_regions(&source, &|region| parts.enabled(region))
            .map_err(|e| internal(format!("runtime file {name}: {e}")))?;
        let text = text
            .replacen(SOURCE_PACKAGE, &package, 1)
            .replace(VALIDATE, if validate { "true" } else { "false" });
        files
            .add(path(&package, name), format!("{HEADER}\n\n{text}"))
            .map_err(|e| internal(e.to_string()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: Parts = Parts {
        rules: true,
        messages: true,
        sse: true,
        ws: true,
        version: true,
        okhttp: true,
    };

    #[test]
    fn every_region_of_the_runtime_has_a_known_name() {
        let known = [
            "rules",
            "no_rules",
            "sse",
            "ws",
            "no_ws",
            "ws_rules",
            "version",
            "okhttp",
            "no_okhttp",
        ];
        for (name, _, source) in FILES {
            for region in source
                .lines()
                .filter_map(|l| l.trim().strip_prefix("// #if "))
            {
                assert!(known.contains(&region), "{name}: {region}");
            }
            assert!(gate_regions(source, &|r| ALL.enabled(r)).is_ok(), "{name}");
        }
    }

    #[test]
    fn the_runtime_imports_the_platform_only() {
        for (name, _, source) in FILES {
            for import in source.lines().filter_map(|l| l.strip_prefix("import ")) {
                let allowed = import.starts_with("java.")
                    || import.starts_with("kotlin.")
                    || import.starts_with("javax.net.ssl.")
                    || (*name == "OkHttpTransport" && import.starts_with("okhttp3."));
                assert!(
                    allowed && !import.starts_with("java.net.http"),
                    "{name}: {import}"
                );
            }
        }
    }
}
