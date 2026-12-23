//! `tsc` over the application's own `tsconfig.json`.

use std::path::{Path, PathBuf};
use std::process::Command;

use super::{CompileError, Compiled, Missing, Unavailable, run_tool, same_file};
use crate::app::{App, SourceFile, uses};
use crate::commands::tools::find_on_path;

pub(super) fn compile(app: &App<'_>, sources: &[SourceFile]) -> Result<Compiled, Unavailable> {
    let node = find_on_path("node").ok_or(Unavailable("`node` is not on PATH".into()))?;
    let tsc = app
        .dir
        .ancestors()
        .map(|d| d.join("node_modules/typescript/bin/tsc"))
        .find(|p| p.is_file())
        .ok_or_else(|| {
            Unavailable(format!(
                "TypeScript is not installed in `{}` (run `npm install`, with `typescript` among its devDependencies)",
                app.dir.display()
            ))
        })?;
    let config = app
        .source_dir
        .ancestors()
        .take_while(|d| d.starts_with(&app.dir))
        .map(|d| d.join("tsconfig.json"))
        .find(|p| p.is_file())
        .ok_or_else(|| Unavailable(format!("no tsconfig.json in `{}`", app.dir.display())))?;
    let mut command = Command::new(node);
    command
        .arg(tsc)
        .arg("-p")
        .arg(&config)
        .args(["--noEmit", "--pretty", "false", "--listFiles"])
        .current_dir(&app.dir);
    let (stdout, _) = run_tool(&mut command, "tsc")?;
    let (errors, listed) = parse(&stdout, &app.dir);
    let relevant = app.handlers.parts.iter().flat_map(|p| uses(sources, p));
    let mut unseen: Vec<PathBuf> = relevant
        .filter(|s| {
            !listed
                .iter()
                .any(|l| names_equal(l, &s.path) && same_file(l, &s.path))
        })
        .map(|s| s.path.clone())
        .collect();
    unseen.sort();
    unseen.dedup();
    Ok(Compiled {
        tool: "tsc".into(),
        errors,
        unseen,
    })
}

/// A cheap test before the file system is asked.
fn names_equal(a: &Path, b: &Path) -> bool {
    a.file_name() == b.file_name()
}

/// The errors of `tsc --pretty false`, and the files of `--listFiles`. The lines after an error
/// that are indented belong to it.
fn parse(text: &str, dir: &Path) -> (Vec<CompileError>, Vec<PathBuf>) {
    let mut errors: Vec<CompileError> = Vec::new();
    let mut files = Vec::new();
    for line in text.lines() {
        if let (true, Some(last)) = (line.starts_with(' '), errors.last_mut()) {
            last.message.push('\n');
            last.message.push_str(line);
        } else if let Some(e) = error_line(line, dir) {
            errors.push(e);
        } else if !line.trim().is_empty() {
            files.push(PathBuf::from(line));
        }
    }
    for e in &mut errors {
        e.missing = missing(&e.message);
    }
    (errors, files)
}

/// `src/service.ts(12,3): error TS2741: Property ..`, or `error TS18003: ..` without a file.
fn error_line(line: &str, dir: &Path) -> Option<CompileError> {
    let (at, rest) = match line.strip_prefix("error ") {
        Some(rest) => ("", rest),
        None => line.split_once(": error ")?,
    };
    let (code, message) = rest.split_once(": ")?;
    let mut error = CompileError {
        code: code.to_string(),
        message: message.to_string(),
        ..CompileError::default()
    };
    if let Some((file, position)) = at.strip_suffix(')').and_then(|a| a.rsplit_once('(')) {
        let (line, col) = position.split_once(',')?;
        error.file = Some(crate::app::join(dir, &file.replace('\\', "/")));
        error.line = line.parse().ok()?;
        error.col = col.parse().ok()?;
    }
    Some(error)
}

/// Reads the two sentences `tsc` has for missing members, wherever they are nested.
fn missing(message: &str) -> Option<Missing> {
    message
        .lines()
        .find_map(|l| one_property(l).or_else(|| several(l)))
}

/// `Property 'room' is missing in type '{ .. }' but required in type 'BookingsFactLoaders'.`
fn one_property(line: &str) -> Option<Missing> {
    let (_, rest) = line.split_once("Property '")?;
    let (name, rest) = rest.split_once("' is missing in type ")?;
    let (_, required) = rest.rsplit_once("but required in type '")?;
    Some(Missing {
        type_name: bare_type(required),
        members: vec![name.to_string()],
        more: 0,
    })
}

/// `Type '{}' is missing the following properties from type 'BookingsService': a, b, and 3 more.`
fn several(line: &str) -> Option<Missing> {
    let (_, rest) = line.split_once("missing the following properties from type '")?;
    let (ty, names) = rest.split_once("': ")?;
    let mut out = Missing {
        type_name: bare_type(ty),
        ..Missing::default()
    };
    for name in names.trim_end_matches('.').split(", ") {
        match name
            .strip_prefix("and ")
            .and_then(|n| n.strip_suffix(" more"))
        {
            Some(n) => out.more = n.parse().ok()?,
            None => out.members.push(name.to_string()),
        }
    }
    Some(out)
}

/// `BookingsService<RequestContext>'.` as `BookingsService`.
fn bare_type(text: &str) -> String {
    let end = text.find(['<', '\'']).unwrap_or(text.len());
    text.get(..end).unwrap_or(text).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_members_are_read_from_every_wording() {
        let text = "src/a.ts(4,7): error TS2741: Property 'getBooking' is missing in type '{ a(): void; }' but required in type 'BookingsService<RequestContext>'.
src/main.ts(9,5): error TS2345: Argument of type '{}' is not assignable to parameter of type 'BookingsHooks'.
  Type '{ facts: {}; }' is not assignable to type 'BookingsHooks'.
    Type '{}' is missing the following properties from type 'BookingsFactLoaders': room, booking
src/b.ts(1,14): error TS2740: Type '{}' is missing the following properties from type 'BookingsService<RequestContext>': a, b, c, d, and 3 more.
C:/work/app/src/a.ts
C:/work/app/src/main.ts
";
        let (errors, files) = parse(text, Path::new("app"));
        assert_eq!(files.len(), 2);
        let found: Vec<&Missing> = errors.iter().filter_map(|e| e.missing.as_ref()).collect();
        assert_eq!(found[0].type_name, "BookingsService");
        assert_eq!(found[0].members, ["getBooking"]);
        assert_eq!(found[1].type_name, "BookingsFactLoaders");
        assert_eq!(found[1].members, ["room", "booking"]);
        assert_eq!((found[2].members.len(), found[2].more), (4, 3));
        assert_eq!((errors[1].line, errors[1].col), (9, 5));
        assert!(
            errors[0]
                .file
                .as_ref()
                .is_some_and(|f| f.ends_with("app/src/a.ts"))
        );
    }

    #[test]
    fn another_error_stays_the_compilers() {
        let (errors, _) = parse(
            "src/a.ts(2,3): error TS2322: Type 'string' is not assignable to type 'number'.\nerror TS18003: No inputs were found in config file 'x'.\n",
            Path::new("app"),
        );
        assert_eq!(errors[0].code, "TS2322");
        assert_eq!(errors[0].missing, None);
        assert_eq!(errors[1].file, None);
    }
}
