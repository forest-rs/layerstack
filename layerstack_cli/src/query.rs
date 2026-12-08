// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Read-only queries return named records so human and JSON reports use the same evidence.

use super::{is_help, json_string, stage::QueryError};
use std::{
    ffi::OsString,
    io::{self, Write},
};

pub(super) struct Arguments {
    pub positional: Vec<String>,
    pub options: Vec<(String, String)>,
    pub switches: Vec<String>,
}

impl Arguments {
    pub(super) fn option(&self, flag: &str) -> Result<Option<&str>, QueryError> {
        let mut values = self.options.iter().filter(|(name, _)| name == flag);
        let value = values.next().map(|(_, value)| value.as_str());
        if values.next().is_some() {
            return Err(QueryError(
                "usage",
                format!("{flag} may only be given once"),
            ));
        }
        Ok(value)
    }

    pub(super) fn switch(&self, flag: &str) -> bool {
        self.switches.iter().any(|name| name == flag)
    }
}

pub(super) struct Record {
    pub kind: &'static str,
    pub fields: Vec<(&'static str, String)>,
}

impl Record {
    pub(super) fn get(&self, name: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|(field, _)| *field == name)
            .map(|(_, value)| value.as_str())
    }
}

pub(super) fn run(
    args: impl Iterator<Item = OsString>,
    out: &mut impl Write,
    help: &str,
    value_flags: &[&str],
    query: impl FnOnce(Arguments) -> Result<Vec<Record>, QueryError>,
) -> Result<(), String> {
    run_report(
        args,
        out,
        help,
        value_flags,
        &[],
        query,
        |out, records, json| {
            report(out, records, json)?;
            Ok(0)
        },
    )
    .map(|_| ())
}

pub(super) fn run_report<T, W: Write>(
    args: impl Iterator<Item = OsString>,
    out: &mut W,
    help: &str,
    value_flags: &[&str],
    switches: &[&str],
    query: impl FnOnce(Arguments) -> Result<T, QueryError>,
    render: impl FnOnce(&mut W, &T, bool) -> io::Result<u8>,
) -> Result<u8, String> {
    let args: Vec<_> = args.collect();
    if scan_help(&args, value_flags) {
        return out
            .write_all(help.as_bytes())
            .and_then(|()| out.flush())
            .map(|()| 0)
            .map_err(|e| e.to_string());
    }
    let json = scan_flag(&args, value_flags, "--json");
    let result = parse(args, value_flags, switches).and_then(query);
    match result {
        Ok(report) => {
            let status = render(out, &report, json).map_err(|e| e.to_string())?;
            out.flush().map_err(|e| e.to_string())?;
            Ok(status)
        }
        Err(QueryError(code, message)) => {
            if json {
                write_error(out, code, &message)
                    .and_then(|()| out.flush())
                    .map_err(|e| e.to_string())?;
            }
            Err(message)
        }
    }
}

fn write_error(out: &mut impl Write, code: &str, message: &str) -> io::Result<()> {
    out.write_all(b"{\"error\":{\"code\":")?;
    json_string(out, Some(code))?;
    out.write_all(b",\"message\":")?;
    json_string(out, Some(message))?;
    writeln!(out, "}}}}")
}

fn scan_help(args: &[OsString], value_flags: &[&str]) -> bool {
    scan_flag_with(args, value_flags, |arg| is_help(arg))
}

fn scan_flag(args: &[OsString], value_flags: &[&str], target: &str) -> bool {
    scan_flag_with(args, value_flags, |arg| arg == target)
}

fn scan_flag_with(
    args: &[OsString],
    value_flags: &[&str],
    predicate: impl Fn(&OsString) -> bool,
) -> bool {
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if arg == "--" {
            break;
        }
        if predicate(arg) {
            return true;
        }
        if arg.to_str().is_some_and(|flag| value_flags.contains(&flag)) {
            i += 2;
        } else {
            i += 1;
        }
    }
    false
}

fn parse(
    args: Vec<OsString>,
    value_flags: &[&str],
    switches: &[&str],
) -> Result<Arguments, QueryError> {
    let mut parsed = Arguments {
        positional: vec![],
        options: vec![],
        switches: vec![],
    };
    let mut args = args.into_iter();
    let mut options = true;
    while let Some(arg) = args.next() {
        let arg = arg
            .into_string()
            .map_err(|_| QueryError("usage", "expected UTF-8 arguments".into()))?;
        if options && arg == "--" {
            options = false;
        } else if options && arg == "--json" {
            continue;
        } else if options && value_flags.contains(&arg.as_str()) {
            let value = args
                .next()
                .and_then(|v| v.into_string().ok())
                .ok_or_else(|| QueryError("usage", format!("{arg} expects a value")))?;
            parsed.options.push((arg, value));
        } else if options && switches.contains(&arg.as_str()) {
            parsed.switches.push(arg);
        } else if options && arg.starts_with('-') {
            return Err(QueryError("usage", format!("unknown option {arg}")));
        } else {
            parsed.positional.push(arg);
        }
    }
    Ok(parsed)
}

pub(super) fn report(out: &mut impl Write, records: &[Record], json: bool) -> io::Result<()> {
    if json {
        out.write_all(b"{\"records\":[")?;
    }
    for (i, r) in records.iter().enumerate() {
        if json {
            if i > 0 {
                out.write_all(b",")?;
            }
            write!(out, "{{\"kind\":\"{}\"", r.kind)?;
            for (name, value) in &r.fields {
                write!(out, ",\"{name}\":")?;
                json_string(out, Some(value))?;
            }
            out.write_all(b"}")?;
        } else {
            write!(out, "{}", r.kind)?;
            for (name, value) in &r.fields {
                write!(out, "  {name}={value}")?;
            }
            writeln!(out)?;
        }
    }
    if json {
        writeln!(out, "]}}")?;
    }
    Ok(())
}
