// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Generate the optional USDA parser from the checked-in grammar.

#[cfg(feature = "arbeto")]
use arbeto::{Grammar, RuleShape, codegen};
#[cfg(feature = "arbeto")]
use std::{env, fs, path::PathBuf};

#[cfg(not(feature = "arbeto"))]
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
}

#[cfg(feature = "arbeto")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=src/usda/usda.arbeto");
    println!("cargo:rerun-if-changed=src/usda/import.arbeto");
    let source = include_str!("src/usda/usda.arbeto");
    let mut grammar = Grammar::compile(source)?;
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::write(out.join("file.rs"), codegen::parser(&grammar, "file")?)?;
    fs::write(
        out.join("editor.rs"),
        codegen::document_roots(source, &[], &["prim", "property"])?,
    )?;
    grammar.push_layer(arbeto::parse_grammar_source(include_str!(
        "src/usda/import.arbeto"
    )))?;
    // Lower structural nodes, plus the tokens and inline captures used by
    // the importer. Trivia and separators never need a reduction callback.
    let keep = |name: &str| {
        matches!(
            name,
            "asset" | "path" | "ident" | "name" | "coordinate" | "field"
        ) || grammar
            .rule(name)
            .is_some_and(|rule| rule.shape == RuleShape::Node)
    };
    for (module, entry) in [("value.rs", "unpack"), ("import.rs", "file")] {
        fs::write(
            out.join(module),
            codegen::parser_with_reductions(&grammar, entry, keep)?,
        )?;
    }
    Ok(())
}
